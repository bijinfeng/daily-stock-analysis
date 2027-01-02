//! Shared server composition for desktop (in-process) and standalone Web deployment.

pub mod alert_worker;
pub mod bot;
pub mod llm;
pub mod logging;
pub mod notify;
pub mod search;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, RwLock};

use axum::Router;
use dsa_plugin_api::Plugin;
use dsa_plugin_host::PluginHost;
use dsa_service_api::{router_with, ApiState, AuthState, DesktopProof};
use dsa_service_http::{HttpClient, HttpPolicy, LiveHttpClient};
use dsa_service_security::SessionCodec;
use dsa_service_storage::{Database, StorageError};
use dsa_ui_api::{NavigationContribution, PageContribution, UiRegistry};
use market_core::{MarketDataProvider, MarketRegistry, SqliteHistoryStore};

pub struct BuiltinRuntime {
    pub market_registry: Arc<MarketRegistry>,
    pub database: Arc<Database>,
    pub backtest: Option<backtest_core::service::BacktestService>,
    pub alerts: Option<alert_core::service::AlertService>,
    pub portfolio: Option<portfolio_core::service::PortfolioService>,
    pub analysis: Option<analysis_core::service::AnalysisService>,
    pub decision_signals: Option<decision_signals_core::DecisionSignals>,
    pub notify: Option<notify_core::service::NotifyService>,
    pub screening: Option<screening_core::ScreeningService>,
    pub llm: llm_core::LlmRegistry,
    pub search: search_core::SearchRegistry,
    pub bot: bot::BotRuntime,
    pub usage: Option<usage_core::UsageService>,
    #[cfg(feature = "agent-core")]
    pub agent: Option<agent_core::AgentService>,
}

impl BuiltinRuntime {
    pub fn set_provider_enabled(&self, id: &str, enabled: bool) {
        self.market_registry.set_enabled(id, enabled);
    }

    /// Restricts lookup to the given provider ids. Intended for deterministic
    /// fixture runs and operator diagnostics; disabled plugins stay registered
    /// in the host so their status remains visible.
    pub fn only_providers(&self, ids: &[&str]) {
        for id in self.market_registry.ids() {
            self.market_registry
                .set_enabled(&id, ids.contains(&id.as_str()));
        }
    }
}

pub struct AppRuntime {
    pub router: Router,
    pub host: Arc<PluginHost>,
    pub state: Arc<ApiState>,
    pub bound: SocketAddr,
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Outbound HTTP policy. Loopback is allowed so local model servers (Ollama,
/// LM Studio, local relays) work; every other egress rule still applies.
fn egress_policy() -> HttpPolicy {
    HttpPolicy {
        allow_loopback: true,
        ..HttpPolicy::default()
    }
}

pub fn open_database() -> Result<Arc<Database>, StorageError> {
    let path = env_nonempty("DSA_DATABASE_PATH").map(std::path::PathBuf::from);
    let backup_dir = env_nonempty("DSA_DATABASE_BACKUP_DIR").map(std::path::PathBuf::from);
    open_database_with(path.as_deref(), backup_dir.as_deref())
}

/// Opens (or creates) the runtime database and applies pending migrations with
/// an integrity check and pre-migration backup. A failed migration restores
/// the backup before returning an error, so the caller must abort startup.
pub fn open_database_with(
    path: Option<&std::path::Path>,
    backup_dir: Option<&std::path::Path>,
) -> Result<Arc<Database>, StorageError> {
    let database = match path {
        Some(path) => Database::open(path)?,
        None => Database::in_memory()?,
    };
    let outcome = database.migrate_with_backup(backup_dir)?;
    if let Some(backup) = &outcome.backup_path {
        tracing::info!(
            backup = %backup.display(),
            applied = outcome.applied.len(),
            "database backed up before pending migrations"
        );
    }
    Ok(Arc::new(database))
}

/// `dsa-server --backup-db <dest>`: integrity-checked online backup of the
/// configured database file.
pub fn backup_database_file(
    db_path: &std::path::Path,
    dest: &std::path::Path,
) -> Result<std::path::PathBuf, StorageError> {
    let database = Database::open(db_path)?;
    database.integrity_check()?;
    database.backup_to(dest)
}

/// `dsa-server --restore-db <src>`: restores a backup after validating its
/// integrity, then re-checks the target database.
pub fn restore_database_file(
    db_path: &std::path::Path,
    source: &std::path::Path,
) -> Result<(), StorageError> {
    let database = Database::open(db_path)?;
    database.restore_from(source)?;
    database.integrity_check()
}

fn add_provider<P>(host: &PluginHost, registry: &MarketRegistry, provider: P)
where
    P: MarketDataProvider + Plugin + Clone + 'static,
{
    let shared: Arc<dyn MarketDataProvider> = Arc::new(provider.clone());
    if let Err(error) = host.register(Box::new(provider)) {
        tracing::warn!(%error, "failed to register market plugin in host");
    }
    registry.register(shared);
}

fn register_providers(
    host: &PluginHost,
    registry: &MarketRegistry,
    transport: Arc<dyn HttpClient>,
) {
    #[cfg(feature = "market-tencent")]
    add_provider(
        host,
        registry,
        market_tencent::TencentProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-sina")]
    add_provider(
        host,
        registry,
        market_sina::SinaProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-eastmoney")]
    add_provider(
        host,
        registry,
        market_eastmoney::EastmoneyProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-stooq")]
    add_provider(
        host,
        registry,
        market_stooq::StooqProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-finnhub")]
    add_provider(
        host,
        registry,
        market_finnhub::FinnhubProvider::new(
            transport.clone(),
            env_nonempty("FINNHUB_API_KEY"),
        ),
    );

    #[cfg(feature = "market-alphavantage")]
    add_provider(
        host,
        registry,
        market_alphavantage::AlphaVantageProvider::new(
            transport.clone(),
            env_nonempty("ALPHAVANTAGE_API_KEY"),
        ),
    );

    #[cfg(feature = "market-tickplus")]
    add_provider(
        host,
        registry,
        market_tickplus::TickPlusProvider::new(
            transport.clone(),
            env_nonempty("TICKPLUS_API_KEY"),
        ),
    );

    #[cfg(feature = "market-tushare")]
    {
        let mut provider = market_tushare::TushareProvider::new(
            transport.clone(),
            env_nonempty("TUSHARE_TOKEN"),
        );
        if let Some(endpoint) = env_nonempty("TUSHARE_HTTP_URL") {
            provider = provider.with_endpoint(endpoint);
        }
        add_provider(host, registry, provider);
    }

    #[cfg(feature = "market-hithink")]
    add_provider(
        host,
        registry,
        market_hithink::HiThinkProvider::new(
            transport.clone(),
            env_nonempty("HITHINK_FINANCE_API_KEY"),
        ),
    );

    #[cfg(feature = "market-miaoxiang")]
    add_provider(
        host,
        registry,
        market_miaoxiang::MiaoxiangProvider::new(
            transport.clone(),
            env_nonempty("MX_APIKEY"),
        ),
    );

    #[cfg(feature = "market-tw-institutional")]
    add_provider(
        host,
        registry,
        market_tw_institutional::TwInstitutionalProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-akshare")]
    add_provider(
        host,
        registry,
        market_akshare::AkshareProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-efinance")]
    add_provider(
        host,
        registry,
        market_efinance::EfinanceProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-yfinance")]
    add_provider(
        host,
        registry,
        market_yfinance::YfinanceProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-ecb")]
    add_provider(
        host,
        registry,
        market_ecb::EcbProvider::new(transport.clone()),
    );

    #[cfg(feature = "market-tickflow")]
    {
        let mut provider = market_tickflow::TickflowProvider::new(
            transport.clone(),
            env_nonempty("TICKFLOW_API_KEY"),
        );
        if let Some(base_url) = env_nonempty("TICKFLOW_BASE_URL") {
            provider = provider.with_base_url(base_url);
        }
        add_provider(host, registry, provider);
    }

    #[cfg(feature = "market-longbridge")]
    {
        let mut provider =
            market_longbridge::LongbridgeProvider::new(market_longbridge::Credentials::from_env());
        if let Some(url) = env_nonempty("LONGBRIDGE_HTTP_URL") {
            provider = provider.with_http_url(url);
        }
        add_provider(host, registry, provider);
    }

    #[cfg(feature = "market-baostock")]
    {
        let server = env_nonempty("BAOSTOCK_SERVER")
            .unwrap_or_else(|| "public-api.baostock.com:10030".into());
        let io: Arc<dyn market_baostock::BaostockIo> =
            Arc::new(market_baostock::TcpIo::new(server));
        add_provider(
            host,
            registry,
            market_baostock::BaostockProvider::new(io, env_nonempty("BAOSTOCK_API_KEY")),
        );
    }

    #[cfg(feature = "market-pytdx")]
    {
        let servers = pytdx_servers();
        let io: Arc<dyn market_pytdx::TdxIo> =
            Arc::new(market_pytdx::TcpTdxIo::new(servers));
        add_provider(host, registry, market_pytdx::PytdxProvider::new(io));
    }

    #[cfg(feature = "market-futu")]
    {
        let host_addr = env_nonempty("FUTU_OPEND_HOST").unwrap_or_else(|| "127.0.0.1".into());
        let port = env_nonempty("FUTU_OPEND_PORT")
            .and_then(|value| value.parse().ok())
            .unwrap_or(11111);
        let client_id = env_nonempty("FUTU_CLIENT_ID").unwrap_or_else(|| "dsa-rust".into());
        add_provider(
            host,
            registry,
            market_futu::FutuProvider::new(host_addr, port, client_id),
        );
    }

    let _ = transport;
}

#[cfg(feature = "market-pytdx")]
fn pytdx_servers() -> Vec<String> {
    if let Some(list) = env_nonempty("PYTDX_SERVERS") {
        return list
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect();
    }
    match (env_nonempty("PYTDX_HOST"), env_nonempty("PYTDX_PORT")) {
        (Some(host), Some(port)) => vec![format!("{host}:{port}")],
        _ => Vec::new(),
    }
}

/// Registers the compiled-in plugins and opens the configured SQLite store.
pub fn register_builtin_plugins(
    host: &PluginHost,
    features: &str,
) -> Result<BuiltinRuntime, StorageError> {
    let transport: Arc<dyn HttpClient> =
        Arc::new(LiveHttpClient::new(egress_policy()));
    let database = open_database()?;
    Ok(register_builtin_plugins_with(
        host, features, transport, database,
    ))
}

/// Registers the compiled-in plugins against an already-open database. Used by
/// the embedded desktop server, which chooses its own data directory instead of
/// reading `DSA_DATABASE_PATH`.
pub fn register_builtin_plugins_with_database(
    host: &PluginHost,
    features: &str,
    database: Arc<Database>,
) -> BuiltinRuntime {
    let transport: Arc<dyn HttpClient> =
        Arc::new(LiveHttpClient::new(egress_policy()));
    register_builtin_plugins_with(host, features, transport, database)
}

/// Composition helper used by fixture tests and embedded hosts. The feature
/// set is fixed at compile time; `features` is retained for status logging.
pub fn register_builtin_plugins_with(
    host: &PluginHost,
    features: &str,
    transport: Arc<dyn HttpClient>,
    database: Arc<Database>,
) -> BuiltinRuntime {
    let market_core = market_core::MarketCore::default();
    let registry = market_core.registry.clone();
    if let Err(error) = host.register(Box::new(market_core)) {
        tracing::warn!(%error, "failed to register market-core");
    }
    {
        let registry_for_host = registry.clone();
        host.on_enabled_change(move |id, enabled| {
            registry_for_host.set_enabled(id, enabled);
        });
    }
    registry.attach_history_store(Arc::new(SqliteHistoryStore::new(database.clone())));
    register_providers(host, &registry, transport.clone());
    let backtest = backtest_core::BacktestCore::new(database.clone());
    let backtest_service = backtest.service();
    if let Err(error) = host.register(Box::new(backtest)) {
        tracing::warn!(%error, "failed to register backtest-core");
    }
    let alerts = alert_core::AlertCore::new(database.clone());
    let alert_service = alerts.service();
    if let Err(error) = host.register(Box::new(alerts)) {
        tracing::warn!(%error, "failed to register alert-core");
    }
    let portfolio = portfolio_core::PortfolioCore::new(database.clone());
    let portfolio_service = portfolio.service();
    if let Err(error) = host.register(Box::new(portfolio)) {
        tracing::warn!(%error, "failed to register portfolio-core");
    }
    let analysis = analysis_core::AnalysisCore::new(database.clone());
    let analysis_service = analysis.service();
    if let Err(error) = host.register(Box::new(analysis)) {
        tracing::warn!(%error, "failed to register analysis-core");
    }
    let decision_signals = decision_signals_core::DecisionSignalsCore::new(database.clone());
    let decision_signals_service = decision_signals.service();
    if let Err(error) = host.register(Box::new(decision_signals)) {
        tracing::warn!(%error, "failed to register decision-signals-core");
    }
    let screening = screening_core::ScreeningCore::new(database.clone());
    let screening_service = screening.service();
    if let Err(error) = host.register(Box::new(screening)) {
        tracing::warn!(%error, "failed to register screening-core");
    }
    let notify_service = Some(notify::register_notify_plugins(host, transport.clone()));
    let usage_core = usage_core::UsageCore::new(database.clone());
    let usage_service = usage_core.service();
    if let Err(error) = host.register(Box::new(usage_core)) {
        tracing::warn!(%error, "failed to register usage-core");
    }
    #[cfg(feature = "import-core")]
    {
        let import = import_core::ImportCore::new();
        if let Err(error) = host.register(Box::new(import)) {
            tracing::warn!(%error, "failed to register import-core");
        }
    }
    let usage_sink: Arc<dyn llm_core::UsageSink> = Arc::new(usage_service.clone());
    let llm_registry = llm::register_llm_plugins(host, transport.clone(), Some(usage_sink.clone()));
    let saved_llm = dsa_service_config::load_system_config(&database);
    let saved_builder =
        llm::settings_builder(&llm_registry, transport.clone(), Some(usage_sink.clone()));
    llm::apply_saved_settings(host, &llm_registry, &saved_llm, &saved_builder);
    let llm_registry_for_runtime = llm_registry.clone();
    let search_registry = search::register_search_plugins(host, transport.clone());
    #[cfg(feature = "agent-core")]
    let agent_service = {
        let agent =
            agent_core::AgentService::new(database.clone()).with_usage_sink(usage_sink.clone());
        if let Err(error) = host.register(Box::new(agent.clone())) {
            tracing::warn!(%error, "failed to register agent-core");
        }
        Some(agent)
    };
    let bot_runtime = bot::register_bot_plugins_with_llm(
        host,
        transport.clone(),
        database.clone(),
        Some(registry.clone()),
        Some(analysis_service.clone()),
        Some(llm_registry.clone()),
        #[cfg(feature = "agent-core")]
        agent_service.clone(),
    );
    tracing::info!(
        feature_set = %features,
        providers = registry.ids().len(),
        "registered builtin market plugins"
    );
    BuiltinRuntime {
        market_registry: registry,
        database,
        backtest: Some(backtest_service),
        alerts: Some(alert_service),
        portfolio: Some(portfolio_service),
        analysis: Some(analysis_service),
        decision_signals: Some(decision_signals_service),
        notify: notify_service,
        screening: Some(screening_service),
        llm: llm_registry_for_runtime,
        search: search_registry,
        bot: bot_runtime,
        usage: Some(usage_service),
        #[cfg(feature = "agent-core")]
        agent: agent_service,
    }
}

pub fn default_ui_registry() -> UiRegistry {
    let mut registry = UiRegistry::default();
    let pages = [
        ("home", "今日概览", "dashboard", "/", "ui.home"),
        ("agent", "策略问股", "bot", "/agent", "ui.agent"),
        ("screener", "智能选股", "list-filter", "/screener", "ui.screening"),
        ("holdings", "真实持仓", "briefcase", "/portfolio", "ui.portfolio"),
        ("signals", "决策信号", "activity", "/signals", "ui.decision-signals"),
        ("backtest", "历史回测", "history", "/backtest", "ui.backtest"),
        ("alerts", "提醒", "bell", "/alerts", "ui.alerts"),
        ("data", "数据中心", "database", "/data", "ui.data"),
        ("usage", "Token 用量", "gauge", "/usage", "ui.usage"),
        ("settings", "系统设置", "settings", "/settings", "ui.settings"),
        ("gallery", "组件画廊", "sparkles", "/gallery", "ui.gallery"),
    ];
    for (order, (id, label, icon, route, plugin_id)) in pages.into_iter().enumerate() {
        let _ = registry.register_page(PageContribution {
            id: id.into(),
            title: label.into(),
            route: route.into(),
            plugin_id: plugin_id.into(),
            slot: "main".into(),
        });
        let _ = registry.register_navigation(NavigationContribution {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            route: route.into(),
            section: if order < 3 {
                "research"
            } else if order < 7 {
                "portfolio"
            } else {
                "system"
            }
            .into(),
            order: order as i32,
            plugin_id: plugin_id.into(),
        });
    }
    registry
}

fn api_state(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    desktop: DesktopProof,
    canonical_database: Option<Arc<Database>>,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    analysis: Option<analysis_core::service::AnalysisService>,
    decision_signals: Option<decision_signals_core::DecisionSignals>,
    notify: Option<notify_core::service::NotifyService>,
    screening: Option<screening_core::ScreeningService>,
    llm: Option<llm_core::LlmRegistry>,
    usage: Option<usage_core::UsageService>,
    search: Option<search_core::SearchRegistry>,
    transport: Option<Arc<dyn HttpClient>>,
) -> Arc<ApiState> {
    let state = ApiState::new(host, ui, Arc::new(auth), Arc::new(desktop));
    let database = canonical_database.or_else(|| {
        backtest
            .as_ref()
            .map(|service| service.db.clone())
            .or_else(|| portfolio.as_ref().map(|service| service.db.clone()))
            .or_else(|| alerts.as_ref().map(|service| service.db.clone()))
            .or_else(|| screening.as_ref().map(|service| service.database.clone()))
            .or_else(|| analysis.as_ref().map(|service| service.database().clone()))
            .or_else(|| {
                decision_signals
                    .as_ref()
                    .map(|service| service.database.clone())
            })
    });
    let mut auth_state_loaded = true;
    if let Some(database) = database {
        state.extensions.insert_arc(database.clone());
        auth_state_loaded = match dsa_service_api::load_persisted_auth(&state, &database) {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(%error, "persisted authentication state is invalid; startup is fail-closed");
                false
            }
        };
        let persisted_config = dsa_service_config::load_system_config(&database);
        dsa_service_api::apply_system_config(&state, &persisted_config);
        if !auth_state_loaded {
            dsa_service_api::fail_closed_auth(&state);
        }
        match dsa_service_agent_api::recover_agent_runs_once(&database) {
            Ok(recovered) if recovered > 0 => {
                tracing::info!(recovered, "recovered interrupted agent runs")
            }
            Ok(_) => {}
            Err(error) => panic!("failed to recover interrupted agent runs: {error}"),
        }
        #[cfg(feature = "agent-core")]
        {
            let mut agent = agent_core::AgentService::new(database);
            if let Some(usage) = usage.as_ref() {
                let sink: Arc<dyn llm_core::UsageSink> = Arc::new(usage.clone());
                agent = agent.with_usage_sink(sink);
            }
            state.extensions.insert(agent);
        }
    }
    state
        .extensions
        .insert(dsa_service_jobs::JobQueue::default());
    if let Some(alerts) = alerts.as_ref() {
        let worker = alert_worker::build_alert_worker(
            alerts.clone(),
            market.clone(),
            portfolio.clone(),
            notify.clone(),
        );
        let scheduler = alert_worker::scheduler_for_worker(worker);
        state.extensions.insert_arc(scheduler.clone());
        alert_worker::spawn_scheduler(scheduler, alerts.db.clone());
    }
    if let Some(registry) = market {
        state.extensions.insert_arc(registry);
    }
    if let Some(service) = backtest {
        state.extensions.insert(service);
    }
    if let Some(service) = alerts {
        state.extensions.insert(service);
    }
    if let Some(service) = portfolio {
        state.extensions.insert(service);
    }
    if let Some(service) = analysis {
        let queue = state
            .extension::<dsa_service_jobs::JobQueue>()
            .expect("job queue attached before domain services");
        match dsa_service_analysis_api::portfolio_jobs::PortfolioAnalysisJobs::new(
            service.clone(),
            (*queue).clone(),
        ) {
            Ok(runtime) => state.extensions.insert(runtime),
            Err(error) => tracing::error!(?error, "portfolio analysis executor unavailable"),
        }
        state.extensions.insert(service);
    }
    if let Some(service) = decision_signals {
        state.extensions.insert(service);
    }
    if let Some(service) = notify {
        state.extensions.insert(service);
    }
    if let Some(service) = screening {
        state.extensions.insert(service);
    }
    if let Some(registry) = llm {
        if let Some(transport) = transport.as_ref() {
            let sink = usage
                .as_ref()
                .map(|service| Arc::new(service.clone()) as Arc<dyn llm_core::UsageSink>);
            state
                .extensions
                .insert(llm::settings_builder(&registry, transport.clone(), sink));
        }
        state.extensions.insert(registry);
    }
    state
        .extensions
        .insert(dsa_service_system_api::EffectiveConfig::default());
    if let Some(db) = state.extension::<Database>() {
        let values = dsa_service_config::load_system_config(&db);
        // A persisted toggle is not authority to undo fail-closed recovery of
        // malformed authentication state. Other settings can still be applied.
        let keys = values.keys()
            .filter(|key| auth_state_loaded || key.as_str() != "admin_auth_enabled")
            .cloned().collect::<Vec<_>>();
        dsa_service_system_api::apply_effective_config(&state, &values, &keys, true);
    }
    if let Some(registry) = search {
        state.extensions.insert(registry);
    }
    if let Some(transport) = transport {
        state
            .extensions
            .insert(dsa_service_llm_api::LlmProbe::new(transport));
    }
    if let Some(usage) = usage {
        state.extensions.insert(usage);
    }
    Arc::new(state)
}

pub fn build_router(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    market: Option<Arc<MarketRegistry>>,
) -> Router {
    build_router_with_domains(host, ui, auth, market, None, None, None)
}

pub fn build_router_with_backtest(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
) -> Router {
    build_router_with_domains(host, ui, auth, market, backtest, None, None)
}

/// Full domain-router constructor used by `main` and embedded hosts.
pub fn build_router_with_domains(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
) -> Router {
    build_router_full(
        host, ui, auth, market, backtest, alerts, portfolio, None, None, None, None, None, None,
        None,
    )
}

/// Full constructor including the analysis and decision-signals domains.
#[allow(clippy::too_many_arguments)]
pub fn build_router_full(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    analysis: Option<analysis_core::service::AnalysisService>,
    decision_signals: Option<decision_signals_core::DecisionSignals>,
    notify: Option<notify_core::service::NotifyService>,
    screening: Option<screening_core::ScreeningService>,
    llm: Option<llm_core::LlmRegistry>,
    usage: Option<usage_core::UsageService>,
    search: Option<search_core::SearchRegistry>,
) -> Router {
    build_router_full_with_desktop(
        host,
        ui,
        auth,
        DesktopProof::disabled(),
        market,
        backtest,
        alerts,
        portfolio,
        analysis,
        decision_signals,
        notify,
        screening,
        llm,
        usage,
        search,
    )
}

pub fn build_router_full_with_desktop(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    desktop: DesktopProof,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    analysis: Option<analysis_core::service::AnalysisService>,
    decision_signals: Option<decision_signals_core::DecisionSignals>,
    notify: Option<notify_core::service::NotifyService>,
    screening: Option<screening_core::ScreeningService>,
    llm: Option<llm_core::LlmRegistry>,
    usage: Option<usage_core::UsageService>,
    search: Option<search_core::SearchRegistry>,
) -> Router {
    let probe_transport: Arc<dyn HttpClient> =
        Arc::new(LiveHttpClient::new(egress_policy()));
    let state = api_state(
        host,
        ui,
        auth,
        desktop,
        None,
        market,
        backtest,
        alerts,
        portfolio,
        analysis,
        decision_signals,
        notify,
        screening,
        llm,
        usage,
        search,
        Some(probe_transport),
    );
    router_with(state, domain_routes())
}

/// Full router constructor for hosts that have a canonical shared database.
/// The canonical database is used for auth/config state even if optional domain
/// services are absent or expose their own database handles.
#[allow(clippy::too_many_arguments)]
pub fn build_router_full_with_desktop_and_database(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    auth: AuthState,
    desktop: DesktopProof,
    database: Arc<Database>,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    analysis: Option<analysis_core::service::AnalysisService>,
    decision_signals: Option<decision_signals_core::DecisionSignals>,
    notify: Option<notify_core::service::NotifyService>,
    screening: Option<screening_core::ScreeningService>,
    llm: Option<llm_core::LlmRegistry>,
    usage: Option<usage_core::UsageService>,
    search: Option<search_core::SearchRegistry>,
) -> Router {
    let probe_transport: Arc<dyn HttpClient> = Arc::new(LiveHttpClient::new(egress_policy()));
    let state = api_state(
        host,
        ui,
        auth,
        desktop,
        Some(database),
        market,
        backtest,
        alerts,
        portfolio,
        analysis,
        decision_signals,
        notify,
        screening,
        llm,
        usage,
        search,
        Some(probe_transport),
    );
    router_with(state, domain_routes())
}

fn domain_routes() -> Router<Arc<ApiState>> {
    dsa_service_market_api::routes()
        .merge(dsa_service_backtest_api::routes())
        .merge(dsa_service_alert_api::routes())
        .merge(dsa_service_portfolio_api::routes())
        .merge(dsa_service_analysis_api::routes())
        .merge(dsa_service_decision_signals_api::routes())
        .merge(dsa_service_notify_api::routes())
        .merge(dsa_service_screening_api::routes())
        .merge(dsa_service_llm_api::routes())
        .merge(dsa_service_agent_api::routes())
        .merge(dsa_service_intelligence_api::routes())
        .merge(dsa_service_system_api::routes())
        .merge(dsa_service_usage_api::routes())
}

pub async fn bind_local(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    market: Option<Arc<MarketRegistry>>,
) -> std::io::Result<AppRuntime> {
    bind_local_full(host, ui, market, None, None, None, None, None, None, None).await
}

pub async fn bind_local_with_backtest(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
) -> std::io::Result<AppRuntime> {
    bind_local_full(host, ui, market, backtest, None, None, None, None, None, None).await
}

pub async fn bind_local_with_domains(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
) -> std::io::Result<AppRuntime> {
    bind_local_full(
        host, ui, market, backtest, alerts, portfolio, None, None, None, None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn bind_local_full(
    host: Arc<PluginHost>,
    ui: Arc<RwLock<UiRegistry>>,
    market: Option<Arc<MarketRegistry>>,
    backtest: Option<backtest_core::service::BacktestService>,
    alerts: Option<alert_core::service::AlertService>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    analysis: Option<analysis_core::service::AnalysisService>,
    decision_signals: Option<decision_signals_core::DecisionSignals>,
    notify: Option<notify_core::service::NotifyService>,
    screening: Option<screening_core::ScreeningService>,
) -> std::io::Result<AppRuntime> {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let bound = listener.local_addr()?;
    let auth = AuthState {
        enabled: false,
        credential: None,
        sessions: SessionCodec::random_secret(),
        rate_limit: Default::default(),
    };
    let desktop = DesktopProof::new(format!(
        "{:016x}{:016x}",
        rand::random::<u64>(),
        rand::random::<u64>()
    ));
    let state = api_state(
        host.clone(),
        ui,
        auth,
        desktop,
        None,
        market,
        backtest,
        alerts,
        portfolio,
        analysis,
        decision_signals,
        notify,
        screening,
        None,
        None,
        None,
        None,
    );
    let app = router_with(state.clone(), domain_routes());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(AppRuntime {
        router: Router::new(),
        host,
        state,
        bound,
    })
}

/// Starts the full DSA server in-process on `listener`, storing SQLite data in
/// `data_dir/dsa.db` (with pre-migration backups in `data_dir/backups`). Used by
/// the desktop app's embedded server; runs until the listener/server stops.
pub async fn serve_embedded(
    listener: std::net::TcpListener,
    data_dir: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    serve_embedded_until(listener, data_dir, std::future::pending::<()>()).await
}

/// Same as [`serve_embedded`], but stops gracefully when `shutdown` resolves.
pub async fn serve_embedded_until<F>(
    listener: std::net::TcpListener,
    data_dir: &Path,
    shutdown: F,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    std::fs::create_dir_all(data_dir)?;
    let db_path = data_dir.join("dsa.db");
    let backup_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backup_dir)?;
    let database = open_database_with(Some(&db_path), Some(&backup_dir))?;
    let host = Arc::new(PluginHost::new());
    let feature_set = if cfg!(feature = "full") {
        "full"
    } else if cfg!(feature = "standard") {
        "standard"
    } else {
        "lite"
    };
    let mut builtin = register_builtin_plugins_with_database(&host, feature_set, database);
    host.init().await?;
    host.start().await?;
    builtin.bot.start();

    let ui = Arc::new(RwLock::new(default_ui_registry()));
    let auth = AuthState::disabled();
    let desktop = DesktopProof::disabled();
    let app = build_router_full_with_desktop_and_database(
        host.clone(),
        ui,
        auth,
        desktop,
        builtin.database.clone(),
        Some(builtin.market_registry.clone()),
        builtin.backtest.clone(),
        builtin.alerts.clone(),
        builtin.portfolio.clone(),
        builtin.analysis.clone(),
        builtin.decision_signals.clone(),
        builtin.notify.clone(),
        builtin.screening.clone(),
        Some(builtin.llm.clone()),
        builtin.usage.clone(),
        Some(builtin.search.clone()),
    );
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    tracing::info!(
        "embedded dsa-server listening on http://{}",
        listener.local_addr()?
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    builtin.bot.shutdown().await;
    let _ = host.stop_all().await;
    Ok(())
}

#[cfg(all(test, feature = "market-ecb"))]
mod ecb_fx_tests;

#[cfg(test)]
mod llm_security_tests;
#[cfg(test)]
mod llm_correctness_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use http_body_util::BodyExt;
    use std::collections::HashMap;
    use tower::ServiceExt;

    fn response(body: impl Into<String>) -> FixtureResponse {
        FixtureResponse {
            status: 200,
            headers: HashMap::new(),
            body: body.into(),
        }
    }

    pub(super) fn fixture_runtime_with(
        host: &PluginHost,
        transport: Arc<dyn HttpClient>,
    ) -> BuiltinRuntime {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        register_builtin_plugins_with(host, "test", transport, db)
    }

    #[tokio::test]
    async fn security_corrupt_auth_stays_closed_after_effective_config_startup() {
        for saved_disabled in [false, true] {
            let db = Arc::new(Database::in_memory().unwrap());
            db.migrate().unwrap();
            db.connection().unwrap().execute("INSERT INTO dsa_runtime_meta(key,value) VALUES ('auth_state','{broken')", []).unwrap();
            if saved_disabled {
                dsa_service_config::save_system_config(&db, &std::collections::BTreeMap::from([("admin_auth_enabled".into(), serde_json::json!(false))])).unwrap();
            }
            let app = build_router_full_with_desktop_and_database(
                Arc::new(PluginHost::new()), Arc::new(RwLock::new(default_ui_registry())),
                AuthState::disabled(), DesktopProof::disabled(), db,
                None, None, None, None, None, None, None, None, None, None, None,
            );
            let response = app.oneshot(Request::builder().uri("/api/v1/system/config").body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "saved_disabled={saved_disabled}");
        }
    }

    #[test]
    fn agent_runs_recover_before_serving() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let database = runtime.database.clone();
        let conn = database.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES ('startup-run', 'startup-session', 'running', 'startup-session', '2027-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        drop(conn);

        let _app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            None,
            None,
            None,
        );

        let conn = database.connection().unwrap();
        let row: (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT status, error, finished_at FROM agent_runs WHERE run_id = 'startup-run'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row.0, "failed");
        assert!(row.1.as_deref().unwrap().contains("interrupted"));
        assert!(row.2.is_some());
    }

    #[tokio::test]
    async fn persisted_admin_auth_config_applies_during_router_bootstrap() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let mut values = std::collections::BTreeMap::new();
        values.insert("admin_auth_enabled".to_owned(), serde_json::json!(true));
        dsa_service_config::save_system_config(&runtime.database, &values).unwrap();

        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            None,
            None,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/plugins")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn backtest_only_composition_loads_persisted_auth_from_backtest_database() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let mut values = std::collections::BTreeMap::new();
        values.insert("admin_auth_enabled".to_owned(), serde_json::json!(true));
        dsa_service_config::save_system_config(&runtime.database, &values).unwrap();

        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            None,
            runtime.backtest,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/plugins")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn ui_registry_contains_all_eleven_workspace_pages() {
        assert_eq!(default_ui_registry().pages().len(), 11);
        assert_eq!(default_ui_registry().navigation().len(), 11);
    }

    #[test]
    fn builtin_registration_exposes_compiled_providers() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let ids = runtime.market_registry.ids();
        assert_eq!(
            ids.contains(&"market.ecb".into()),
            cfg!(feature = "market-ecb")
        );
        assert!(ids.contains(&"market.tencent".into()));
        #[cfg(feature = "standard")]
        assert!(ids.contains(&"market.efinance".into()));
        #[cfg(feature = "full")]
        assert!(ids.contains(&"market.futu".into()));
        assert!(host.report().statuses.iter().any(|s| s.id == "market-core"));
        #[cfg(feature = "import-core")]
        assert!(host.report().statuses.iter().any(|s| s.id == "import-core"));
    }

    #[tokio::test]
    async fn in_process_server_binds_loopback_and_serves_health() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let ui = Arc::new(RwLock::new(default_ui_registry()));
        let app_runtime = bind_local(host, ui, Some(runtime.market_registry))
            .await
            .unwrap();
        assert!(app_runtime.bound.ip().is_loopback());
        assert_ne!(app_runtime.bound.port(), 0);
        let app = router_with(app_runtime.state.clone(), dsa_service_market_api::routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&bytes).contains("\"status\":\"ok\""));
    }

    #[tokio::test]
    async fn alert_routes_are_mounted_and_core_is_registered() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        assert!(host
            .report()
            .statuses
            .iter()
            .any(|status| status.id == "alert-core"));
        let app = build_router_with_domains(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/alerts/rules")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["total"], 0);
    }

    #[cfg(feature = "market-tencent")]
    #[tokio::test]
    async fn scheduler_run_now_evaluates_alert_rules_and_reports_stats() {
        use alert_core::service::{RuleInput, TriggerFilter};

        let host = Arc::new(PluginHost::new());
        let transport = Arc::new(FixtureTransport::default());
        let code = "sh600519";
        let quote_body = format!(
            "v_{code}=\"1~贵州茅台~600519~1728.00~1700.00~0~10~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~2026-12-28 15:00:00~1.65~0.10~0~0~0~0~0~0~0~0~100.0\";"
        );
        transport.add(
            format!("GET https://qt.gtimg.cn/q={code}"),
            response(quote_body),
        );
        let runtime = fixture_runtime_with(&host, transport);
        runtime.only_providers(&["market.tencent"]);
        let alerts = runtime.alerts.clone().expect("alerts service");
        let rule = alerts
            .create_rule(&RuleInput {
                name: Some("茅台突破".into()),
                target_scope: Some("single_symbol".into()),
                target: Some("600519".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(serde_json::json!({"direction": "above", "price": 1600.0})),
                severity: Some("warning".into()),
                enabled: Some(true),
                ..Default::default()
            })
            .unwrap();

        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            Some(alerts.clone()),
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            None,
            None,
            None,
        );

        let get = |uri: &str| {
            Request::builder()
                .uri(uri)
                .body(Body::empty())
                .unwrap()
        };
        let response = app.clone().oneshot(get("/api/v1/system/scheduler/status")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let initial: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(initial["enabled"], false);
        assert_eq!(initial["running"], false);
        assert!(initial["last_run_at"].is_null());

        let config_body = serde_json::json!({
            "items": [
                {"key": "scheduler_enabled", "value": true},
                {"key": "scheduler_interval_minutes", "value": 5}
            ]
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/system/config")
                    .header("content-type", "application/json")
                    .body(Body::from(config_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/system/scheduler/run-now")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let run: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(run["accepted"], true, "{run}");
        assert_eq!(run["stats"]["loaded"], 1);
        assert_eq!(run["stats"]["evaluated"], 1);
        assert_eq!(run["stats"]["triggered"], 1, "run={run}");
        assert_eq!(run["stats"]["recorded"], 1, "run={run}");
        assert_eq!(run["stats"]["notified"], 0);
        assert!(run["stats"]["notification_attempts"].as_u64().unwrap_or(0) >= 1, "run={run}");
        assert_eq!(run["running"], false);
        assert!(run["finished_at"].is_string());

        let triggers = alerts.list_triggers(&TriggerFilter::default()).unwrap();
        assert_eq!(triggers.items.len(), 1, "triggers={triggers:?}");
        assert_eq!(triggers.items[0].rule_id, Some(rule.id));

        let response = app
            .oneshot(get("/api/v1/system/scheduler/status"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let status: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(status["enabled"], true);
        assert_eq!(status["interval_minutes"], 5);
        assert_eq!(status["running"], false);
        assert_eq!(status["stats"]["triggered"], 1);
        assert!(status["last_run_at"].is_string());
        assert!(status["last_finished_at"].is_string());
        assert!(status["next_run_at"].is_string());
    }

    #[cfg(feature = "market-tencent")]
    #[tokio::test]
    async fn quote_and_history_work_through_server_router_with_fixture() {
        let host = Arc::new(PluginHost::new());
        let transport = Arc::new(FixtureTransport::default());
        let code = "sh600519";
        let quote_body = format!(
            "v_{code}=\"1~贵州茅台~600519~1728.00~1700.00~0~10~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~2026-12-28 15:00:00~1.65~0.10~0~0~0~0~0~0~0~0~100.0\";"
        );
        transport.add(
            format!("GET https://qt.gtimg.cn/q={code}"),
            response(quote_body),
        );
        let history_url = format!(
            "GET https://web.ifzq.gtimg.cn/appstock/app/fqkline/get?param={code},day,,,30,qfq"
        );
        transport.add(
            history_url,
            response(format!(
                r#"{{"data":{{"{code}":{{"qfqday":[["2026-12-24","1700","1710","1720","1690","100","170000"],["2026-12-25","1710","1728","1735","1705","120","200000"]]}}}}}}"#
            )),
        );
        let runtime = fixture_runtime_with(&host, transport);
        runtime.only_providers(&["market.tencent"]);
        let ui = Arc::new(RwLock::new(default_ui_registry()));
        let app = build_router(
            host.clone(),
            ui,
            AuthState::disabled(),
            Some(runtime.market_registry.clone()),
        );

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/600519/quote")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let quote: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(quote["stock_name"], "贵州茅台");
        assert_eq!(quote["current_price"], 1728.0);

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/600519/history?period=daily&days=30")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let history: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(history["data"].as_array().unwrap().len(), 2);
        assert_eq!(history["data"][1]["close"], 1728.0);

        // A second history request after disabling every provider is served
        // from SQLite instead of failing with a missing provision.
        runtime.only_providers(&[]);
        runtime.market_registry.clear_cache();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/600519/history?period=daily&days=30")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cached: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(cached["data"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn screening_routes_are_mounted_and_core_is_registered() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        assert!(host
            .report()
            .statuses
            .iter()
            .any(|status| status.id == "screening-core"));
        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            None,
            None,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/screening/strategies")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["strategies"].as_array().unwrap().len(), 12);
    }

    #[cfg(feature = "market-tencent")]
    #[test]
    fn disabled_provider_does_not_break_server_startup() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        runtime.set_provider_enabled("market.tencent", false);
        assert!(!runtime.market_registry.is_enabled("market.tencent"));
        assert!(runtime.market_registry.provider("market.tencent").is_none());
    }

    #[cfg(feature = "market-tencent")]
    #[test]
    fn host_toggle_is_synced_to_market_registry() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("market.tencent", false).unwrap();
        assert!(!runtime.market_registry.is_enabled("market.tencent"));
        assert!(runtime.market_registry.provider("market.tencent").is_none());
        assert!(!host.is_enabled("market.tencent"));
        host.set_enabled("market.tencent", true).unwrap();
        assert!(runtime.market_registry.is_enabled("market.tencent"));
        assert!(runtime.market_registry.provider("market.tencent").is_some());
        assert!(host.is_enabled("market.tencent"));
    }

    #[tokio::test]
    async fn unsupported_or_invalid_deferred_provider_is_not_promised_a_restart() {
        let host=Arc::new(PluginHost::new());
        let transport=Arc::new(FixtureTransport::default());
        let runtime=fixture_runtime_with(&host,transport.clone());
        let state=api_state(host,Arc::new(RwLock::new(default_ui_registry())),AuthState::disabled(),DesktopProof::disabled(),Some(runtime.database.clone()),None,None,None,None,None,None,None,None,Some(runtime.llm.clone()),None,None,Some(transport));
        let app=router_with(state,domain_routes());
        for (provider,supported) in [("local-cli",false),("openai",true)] {
            let response=app.clone().oneshot(Request::builder().method("PUT").uri("/api/v1/system/config").header("content-type","application/json").body(Body::from(serde_json::json!({"reload_now":false,"items":[{"key":"llm_provider","value":provider},{"key":"llm_api_keys","value":[]}]}).to_string())).unwrap()).await.unwrap();
            let output:serde_json::Value=serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
            assert_eq!(output["restart_required"],false,"{output}");
            let field=output["effective"]["fields"].as_array().unwrap().iter().find(|f|f["key"]=="llm_provider").unwrap();
            assert_eq!(field["status"],"failed");
            assert_eq!(field["supported"],supported);
        }
    }

    #[tokio::test]
    async fn saved_llm_settings_are_consumed_at_startup_reload_and_isolated_smoke() {
        let host = Arc::new(PluginHost::new());
        let transport = Arc::new(FixtureTransport::default());
        for model in ["startup", "reloaded", "draft"] {
            transport.add(
                format!("POST http://localhost/{model}/chat/completions"),
                response(format!(
                    r#"{{"choices":[{{"message":{{"content":"{model}"}}}}]}}"#
                )),
            );
        }
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        dsa_service_config::save_system_config(
            &db,
            &std::collections::BTreeMap::from([
                ("llm_provider".into(), serde_json::json!("openai")),
                ("llm_model".into(), serde_json::json!("fixture-model")),
                (
                    "llm_base_url".into(),
                    serde_json::json!("http://localhost/startup"),
                ),
                (
                    "llm_api_keys".into(),
                    serde_json::json!(["fixture-startup"]),
                ),
            ]),
        )
        .unwrap();
        let runtime = register_builtin_plugins_with(&host, "test", transport.clone(), db.clone());
        let startup = runtime
            .llm
            .chat(
                Some("openai"),
                &llm_core::ChatRequest {
                    messages: vec![llm_core::ChatMessage::user("ping")],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(startup.content, "startup");
        let state = api_state(
            host.clone(),
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            DesktopProof::disabled(),
            Some(db.clone()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(runtime.llm.clone()),
            None,
            None,
            Some(transport),
        );
        let request = |uri: &str, method: &str, body: serde_json::Value| {
            Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let app = router_with(state, domain_routes());
        let saved = app.clone().oneshot(request("/api/v1/system/config", "PUT", serde_json::json!({"items":[
            {"key":"llm_base_url","value":"http://localhost/reloaded"},{"key":"llm_api_keys","value":["fixture-reloaded"]}
        ]}))).await.unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&saved.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(saved["reloaded"], true, "{saved}");
        assert_eq!(
            runtime.llm.get("openai").unwrap().descriptor().base_url,
            "http://localhost/reloaded"
        );
        let before = dsa_service_config::load_system_config(&db);
        let smoke = app.clone().oneshot(request("/api/v1/system/config/generation-backends/smoke-test", "POST", serde_json::json!({"items":[
            {"key":"llm_base_url","value":"http://localhost/draft"},{"key":"llm_api_keys","value":["fixture-draft"]}
        ]}))).await.unwrap();
        let smoke: serde_json::Value =
            serde_json::from_slice(&smoke.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(smoke["success"], true, "{smoke}");
        assert_eq!(dsa_service_config::load_system_config(&db), before);
        let live = runtime
            .llm
            .chat(
                Some("openai"),
                &llm_core::ChatRequest {
                    messages: vec![llm_core::ChatMessage::user("ping")],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(live.content, "reloaded");
    }

    #[test]
    fn saved_multi_key_configuration_rotates_then_uses_real_registry_fallback() {
        struct KeyAware(std::sync::Mutex<Vec<String>>);
        impl HttpClient for KeyAware {
            fn send(&self, _: &str, _: &str, _: Option<&str>) -> Result<FixtureResponse, String> {
                panic!("headers required")
            }
            fn send_with_headers(
                &self,
                _: &str,
                url: &str,
                headers: &[(&str, &str)],
                _: Option<&str>,
            ) -> Result<FixtureResponse, String> {
                let key = headers
                    .iter()
                    .find(|(name, _)| *name == "Authorization")
                    .unwrap()
                    .1;
                self.0.lock().unwrap().push(key.into());
                Ok(FixtureResponse {
                    status: if url == "http://localhost/backup/chat/completions" {
                        200
                    } else {
                        401
                    },
                    headers: Default::default(),
                    body: if url == "http://localhost/backup/chat/completions" {
                        r#"{"choices":[{"message":{"content":"fallback"}}]}"#
                    } else {
                        r#"{"error":"bad key"}"#
                    }
                    .into(),
                })
            }
        }
        let host = PluginHost::new();
        let transport = Arc::new(KeyAware(std::sync::Mutex::new(Vec::new())));
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        dsa_service_config::save_system_config(
            &db,
            &std::collections::BTreeMap::from([
                ("llm_provider".into(), serde_json::json!("openai")),
                ("llm_model".into(), serde_json::json!("fixture-model")),
                (
                    "llm_base_url".into(),
                    serde_json::json!("http://localhost/primary"),
                ),
                (
                    "llm_api_keys".into(),
                    serde_json::json!(["fixture-one", "fixture-two"]),
                ),
                (
                    "llm_fallback_providers".into(),
                    serde_json::json!(["deepseek"]),
                ),
            ]),
        )
        .unwrap();
        let runtime = register_builtin_plugins_with(&host, "test", transport.clone(), db);
        runtime
            .llm
            .register(Arc::new(llm_core::GenericProvider::new(
                llm_core::ProviderConfig::new("deepseek", "Backup", llm_core::LlmProtocol::OpenAi)
                    .with_base_url("http://localhost/backup")
                    .with_models(["m"], "m")
                    .with_keys(["fixture-backup"]),
                transport.clone(),
                None,
            )));
        let result = runtime
            .llm
            .chat(
                None,
                &llm_core::ChatRequest {
                    messages: vec![llm_core::ChatMessage::user("ping")],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(result.provider, "deepseek");
        assert_eq!(result.content, "fallback");
        assert_eq!(
            *transport.0.lock().unwrap(),
            [
                "Bearer fixture-one",
                "Bearer fixture-two",
                "Bearer fixture-backup"
            ]
        );
    }

    #[test]
    fn startup_provider_disable_remains_a_gate_with_plugin_enable() {
        let host = PluginHost::new();
        let transport = Arc::new(FixtureTransport::default());
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        dsa_service_config::save_system_config(
            &db,
            &std::collections::BTreeMap::from([
                ("llm_provider".into(), serde_json::json!("openai")),
                ("llm_enabled".into(), serde_json::json!(false)),
                (
                    "plugin_enabled".into(),
                    serde_json::json!({"llm.openai":true}),
                ),
            ]),
        )
        .unwrap();
        let runtime = register_builtin_plugins_with(&host, "test", transport, db);
        assert!(host.is_enabled("llm.openai"));
        assert!(!runtime.llm.is_enabled("openai"));
    }

    #[tokio::test]
    async fn provider_disable_cannot_be_overridden_by_plugin_gate_and_failures_survive_readback() {
        let host = Arc::new(PluginHost::new());
        let transport = Arc::new(FixtureTransport::default());
        let runtime = fixture_runtime_with(&host, transport.clone());
        let state = api_state(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            DesktopProof::disabled(),
            Some(runtime.database.clone()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(runtime.llm.clone()),
            None,
            None,
            Some(transport),
        );
        let app = router_with(state, domain_routes());
        let put = |items: serde_json::Value| {
            Request::builder()
                .method("PUT")
                .uri("/api/v1/system/config")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::json!({"items":items}).to_string()))
                .unwrap()
        };
        let response = app.clone().oneshot(put(serde_json::json!([
            {"key":"llm_provider","value":"openai"},{"key":"llm_base_url","value":"http://localhost/fixture"},{"key":"llm_model","value":"m"},{"key":"llm_api_keys","value":["fixture-one","fixture-two"]},{"key":"llm_enabled","value":false}
        ]))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!runtime.llm.is_enabled("openai"));
        let _ = app
            .clone()
            .oneshot(put(
                serde_json::json!([{ "key":"plugin_enabled","value":{"llm.openai":true}}]),
            ))
            .await
            .unwrap();
        assert!(
            !runtime.llm.is_enabled("openai"),
            "provider disable must remain a routing gate"
        );
        let response=app.clone().oneshot(put(serde_json::json!([{ "key":"llm_enabled","value":true},{"key":"llm_extra_headers","value":{"Host":"forbidden"}}]))).await.unwrap();
        let failed: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(failed["reloaded"], false, "{failed}");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/system/config")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let after: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let header = after["effective"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "llm_extra_headers")
            .unwrap();
        assert_eq!(header["status"], "failed");
        assert!(!after.to_string().contains("fixture-one"));
        assert!(!runtime.llm.is_enabled("openai"));
    }

    #[test]
    fn builtin_registration_exposes_llm_core_and_providers() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let statuses = host.report().statuses;
        assert!(statuses.iter().any(|s| s.id == "llm-core"));
        let ids = runtime.llm.ids();
        assert!(ids.contains(&"ollama".to_owned()));
        assert!(ids.contains(&"openai".to_owned()));
        assert!(ids.contains(&"deepseek".to_owned()));
        assert!(ids.contains(&"anthropic".to_owned()));
    }

    #[test]
    fn disabling_llm_core_degrades_without_breaking_other_plugins() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("llm-core", false).unwrap();
        // unrelated domains are still registered and enabled
        assert!(host.is_enabled("market-core"));
        assert!(runtime.llm.is_enabled("openai") || runtime.llm.ids().contains(&"openai".to_owned()));
    }

    #[test]
    fn host_toggle_is_synced_to_llm_registry() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("llm.openai", false).unwrap();
        let descriptor = runtime
            .llm
            .descriptors()
            .into_iter()
            .find(|item| item.id == "openai")
            .expect("openai provider registered");
        assert!(!descriptor.enabled);
        assert!(!descriptor.configured);
        host.set_enabled("llm.openai", true).unwrap();
        assert!(runtime.llm.is_enabled("openai"));
    }

    #[test]
    fn builtin_registration_exposes_search_core_and_providers() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let statuses = host.report().statuses;
        assert!(statuses.iter().any(|status| status.id == "search-core"));
        for plugin_id in [
            "search.bocha",
            "search.tavily",
            "search.brave",
            "search.serpapi",
            "search.minimax",
            "search.searxng",
            "search.sentiment",
        ] {
            assert!(
                statuses.iter().any(|status| status.id == plugin_id),
                "missing search plugin {plugin_id}"
            );
        }
        assert_eq!(
            runtime.search.ids(),
            vec![
                "bocha",
                "tavily",
                "brave",
                "serpapi",
                "minimax",
                "searxng",
                "sentiment",
            ]
        );
    }

    #[test]
    fn host_toggle_is_synced_to_search_registry() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("search.bocha", false).unwrap();
        let descriptor = runtime
            .search
            .descriptors()
            .into_iter()
            .find(|item| item.id == "bocha")
            .expect("bocha provider registered");
        assert!(!descriptor.enabled);
        assert!(!descriptor.configured);
        host.set_enabled("search.bocha", true).unwrap();
        assert!(runtime.search.is_enabled("bocha"));
    }

    #[test]
    fn api_state_exposes_search_registry_extension() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let state = api_state(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            DesktopProof::disabled(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(runtime.search),
            Some(Arc::new(FixtureTransport::default())),
        );
        assert!(state.extension::<search_core::SearchRegistry>().is_some());
    }

    #[cfg(feature = "standard")]
    #[test]
    fn builtin_registration_exposes_bot_core_and_platforms() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let statuses = host.report().statuses;
        assert!(statuses.iter().any(|status| status.id == "bot-core"));
        for plugin_id in [
            "bot.feishu_stream",
            "bot.dingtalk",
            "bot.wecom_aibot",
            "bot.discord",
        ] {
            assert!(
                statuses.iter().any(|status| status.id == plugin_id),
                "missing bot plugin {plugin_id}"
            );
        }
        assert_eq!(
            runtime.bot.registry.ids(),
            vec!["feishu_stream", "dingtalk", "wecom_aibot", "discord"]
        );
        // Without credentials the platforms stay registered but inactive.
        assert_eq!(runtime.bot.active_count(), 0);
        assert_eq!(runtime.bot.task_count(), 0);
    }

    #[cfg(feature = "standard")]
    #[test]
    fn host_toggle_is_synced_to_bot_registry() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("bot.discord", false).unwrap();
        assert!(!runtime.bot.registry.is_enabled("discord"));
        host.set_enabled("bot.discord", true).unwrap();
        assert!(runtime.bot.registry.is_enabled("discord"));
    }

    #[cfg(feature = "standard")]
    #[tokio::test]
    async fn bot_dispatcher_answers_help_and_status_without_network() {
        let host = PluginHost::new();
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let help = runtime.bot.dispatcher.respond("bot:test:1", "/help").await;
        assert!(help.contains("/quote"));
        assert!(help.contains("/analyze"));
        let status = runtime.bot.dispatcher.respond("bot:test:1", "/status").await;
        assert!(status.contains("DSA bot online"));
        let unknown = runtime.bot.dispatcher.respond("bot:test:1", "/nope").await;
        assert!(unknown.contains("未知命令"));
        let chat = runtime.bot.dispatcher.respond("bot:test:1", "hello").await;
        assert!(chat.contains("分析助手"));
    }

    #[tokio::test]
    async fn llm_routes_are_mounted_and_return_models_and_status() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            Some(runtime.llm),
            None,
            None,
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/agent/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(body["models"].as_array().is_some());
        assert!(!body["models"].as_array().unwrap().is_empty());

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/agent/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["backend"], "agent-core");
        assert_eq!(body["available"], false);
        assert_eq!(body["error_code"], "llm_not_configured");
    }

    #[tokio::test]
    async fn agent_status_falls_back_to_llm_core_without_agent_service() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(runtime.llm),
            None,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/agent/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["backend"], "llm-core");
    }

    #[tokio::test]
    async fn llm_routes_return_503_when_core_is_disabled() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("llm-core", false).unwrap();
        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            Some(runtime.llm),
            None,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/agent/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn llm_test_channel_reports_unconfigured_channel() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            Some(runtime.llm),
            None,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/system/config/llm/test-channel")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"name":"probe","protocol":"openai","base_url":"","api_key":""}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["success"], false);
        assert_eq!(body["error_code"], "not_configured");
    }

    #[tokio::test]
    async fn usage_routes_are_mounted_and_record_provider_events() {
        let host = Arc::new(PluginHost::new());
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST http://localhost:11434/api/chat",
            response(r#"{"message":{"content":"你好"},"done_reason":"stop","prompt_eval_count":12,"eval_count":5}"#),
        );
        let runtime = fixture_runtime_with(&host, transport);
        // A real provider call must flow through llm-core's UsageSink into SQLite.
        runtime
            .llm
            .chat(
                Some("ollama"),
                &llm_core::ChatRequest {
                    model: "qwen3:8b".into(),
                    messages: vec![llm_core::ChatMessage::user("hi")],
                    call_type: Some("analysis".into()),
                    ..Default::default()
                },
            )
            .expect("fixture provider responds");
        let usage = runtime.usage.clone().expect("usage service attached");
        let summary = usage.summary("today");
        assert_eq!(summary.total_calls, 1);
        assert_eq!(summary.total_tokens, 17);

        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            Some(runtime.llm),
            runtime.usage,
            None,
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/usage/dashboard?period=today&limit=10")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["total_calls"], 1);
        assert_eq!(body["recent_calls"][0]["model"], "qwen3:8b");
        assert_eq!(body["recent_calls"][0]["provider"], "ollama");

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/usage/summary?period=bogus")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["period"], "month");
    }

    #[tokio::test]
    async fn usage_routes_return_503_when_plugin_is_disabled() {
        let host = Arc::new(PluginHost::new());
        let runtime = fixture_runtime_with(&host, Arc::new(FixtureTransport::default()));
        host.set_enabled("usage-core", false).unwrap();
        let app = build_router_full(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            Some(runtime.market_registry),
            runtime.backtest,
            runtime.alerts,
            runtime.portfolio,
            runtime.analysis,
            runtime.decision_signals,
            runtime.notify,
            runtime.screening,
            Some(runtime.llm),
            runtime.usage,
            None,
        );
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/usage/summary")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn open_database_with_backs_up_before_pending_migrations() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("runtime.sqlite");
        let backup_dir = dir.path().join("backups");
        let db = open_database_with(Some(&db_path), Some(&backup_dir)).unwrap();
        db.integrity_check().unwrap();
        let entries: Vec<_> = std::fs::read_dir(&backup_dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(entries[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("pre-migrate-"));
        drop(db);

        // No pending migrations on the second start: no additional backup.
        let reopened = open_database_with(Some(&db_path), Some(&backup_dir)).unwrap();
        reopened.integrity_check().unwrap();
        assert_eq!(std::fs::read_dir(&backup_dir).unwrap().count(), 1);
    }

    #[test]
    fn open_database_with_restores_backup_when_migration_fails() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("broken.sqlite");
        {
            let db = Database::open(&db_path).unwrap();
            db.connection()
                .unwrap()
                .execute_batch(
                    "CREATE TABLE stock_daily (id INTEGER PRIMARY KEY);\n\
                     CREATE TABLE marker (value TEXT);\n\
                     INSERT INTO marker(value) VALUES ('before');",
                )
                .unwrap();
        }
        let backup_dir = dir.path().join("backups");
        let error = open_database_with(Some(&db_path), Some(&backup_dir)).unwrap_err();
        assert!(
            matches!(error, StorageError::MigrationRolledBack { .. }),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(&backup_dir).unwrap().count(), 1);
        let db = Database::open(&db_path).unwrap();
        let conn = db.connection().unwrap();
        let marker: String = conn
            .query_row("SELECT value FROM marker", [], |row| row.get(0))
            .unwrap();
        assert_eq!(marker, "before");
        let ledger: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(ledger, 0, "failed startup must not leave partial migrations");
    }

    #[test]
    fn in_memory_database_startup_is_harmless() {
        let db = open_database_with(None, None).unwrap();
        db.integrity_check().unwrap();
        assert!(db.applied_migrations().unwrap().len() >= 1);
    }

    #[test]
    fn backup_and_restore_database_file_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("live.sqlite");
        let backup_path = dir.path().join("snapshot.sqlite");
        {
            let db = Database::open(&db_path).unwrap();
            db.migrate().unwrap();
            db.connection()
                .unwrap()
                .execute(
                    "INSERT INTO dsa_runtime_meta(key, value) VALUES ('probe', 'original')",
                    [],
                )
                .unwrap();
        }
        let written = backup_database_file(&db_path, &backup_path).unwrap();
        assert_eq!(written, backup_path);
        {
            let db = Database::open(&db_path).unwrap();
            db.connection()
                .unwrap()
                .execute("UPDATE dsa_runtime_meta SET value='mutated' WHERE key='probe'", [])
                .unwrap();
        }
        restore_database_file(&db_path, &backup_path).unwrap();
        let db = Database::open(&db_path).unwrap();
        db.integrity_check().unwrap();
        let value: String = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT value FROM dsa_runtime_meta WHERE key='probe'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, "original");
    }
}
