//! Composition of the bot long-connection domain: `bot-core` plus one
//! compiled-in plugin per platform. Connection loops are spawned only for
//! enabled and configured platforms, from `main` after plugin startup.

use std::sync::Mutex;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

struct BotDeliveries {
    shutdown: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}
impl Default for BotDeliveries {
    fn default() -> Self {
        Self {
            shutdown: watch::channel(false).0,
            tasks: Mutex::new(Vec::new()),
        }
    }
}

use bot_core::dispatcher::BotAnalysisSubmission;
use bot_core::{BotMessage, BotRegistry, BotReply, BotSessionStore};
use dsa_service_analysis_api::portfolio_jobs::{BotAnalysisOrigin, PortfolioAnalysisJobs};
use llm_core::LlmRegistry;
use serde_json::Value;

use async_trait::async_trait;
pub use bot_core::BotRuntime;
use bot_core::{BotBackend, BotCore, BotDispatcher, BotError};
use dsa_plugin_host::PluginHost;
use dsa_service_http::HttpClient;
use dsa_service_storage::Database;
use market_core::MarketRegistry;

/// Bridges `/quote`, `/analyze` and free-text chat to services reachable from
/// the server composition root.
pub struct ServerBotBackend {
    market: Option<Arc<MarketRegistry>>,
    analysis_jobs: Option<PortfolioAnalysisJobs>,
    llm: Option<LlmRegistry>,
    registry: BotRegistry,
    sessions: BotSessionStore,
    analysis_enabled: Arc<AtomicBool>,
    llm_enabled: Arc<AtomicBool>,
    recovery_started: AtomicBool,
    deliveries: BotDeliveries,
    #[cfg(feature = "agent-core")]
    agent: Option<agent_core::AgentService>,
    platform_count: usize,
}

#[async_trait]
impl BotBackend for ServerBotBackend {
    fn status(&self) -> String {
        let mut parts = Vec::new();
        if let Some(market) = &self.market {
            parts.push(format!("market providers: {}", market.ids().len()));
        } else {
            parts.push("market: unavailable".into());
        }
        #[cfg(feature = "agent-core")]
        let agent_ready = self
            .agent
            .as_ref()
            .is_some_and(|agent| agent.resolve_model().is_ok());
        #[cfg(not(feature = "agent-core"))]
        let agent_ready = false;
        parts.push(format!(
            "agent: {}",
            if agent_ready { "ready" } else { "unavailable" }
        ));
        parts.push(format!("bot platforms: {}", self.platform_count));
        parts.push("DingTalk HTTP webhook ingress: unavailable; Discord HTTP interactions ingress/automatic slash registration: unavailable (Gateway only)".into());
        parts.push("analyze terminal context: WeCom callback req_id <=10min/current connection; Discord interaction token <=14min/current process; restart/expiry delivery unavailable, durable job remains queryable by task_id".into());
        format!("DSA bot online | {}", parts.join(" | "))
    }

    fn chat_available(&self) -> bool {
        #[cfg(feature = "agent-core")]
        {
            return self
                .agent
                .as_ref()
                .is_some_and(|agent| agent.resolve_model().is_ok());
        }
        #[cfg(not(feature = "agent-core"))]
        {
            false
        }
    }

    async fn quote(&self, symbol: &str) -> Result<String, BotError> {
        let market = self
            .market
            .as_ref()
            .ok_or_else(|| BotError::Unavailable("market registry is not attached".into()))?;
        let quote = market
            .lookup_quote(symbol.trim())
            .await
            .map_err(|error| BotError::Unavailable(error.to_string()))?;
        Ok(format!(
            "{} ({}) 最新价 {:.2}，涨跌 {:+.2} ({:+.2}%)，来源 {}，时间 {}",
            quote.name,
            quote.symbol,
            quote.price,
            quote.change,
            quote.change_percent,
            quote.source,
            quote.as_of
        ))
    }

    async fn analyze(&self, _symbol: &str) -> Result<String, BotError> {
        Err(BotError::Unavailable(
            "analysis submission requires Bot source context".into(),
        ))
    }

    async fn submit_analysis(
        &self,
        symbol: &str,
        source: &BotMessage,
    ) -> Result<BotAnalysisSubmission, BotError> {
        if *self.deliveries.shutdown.borrow() {
            return Err(BotError::Unavailable("Bot runtime is shut down".into()));
        }
        if !self.analysis_enabled.load(Ordering::SeqCst) {
            return Err(BotError::Unavailable("analysis-core is disabled".into()));
        }
        let jobs = self
            .analysis_jobs
            .as_ref()
            .ok_or_else(|| BotError::Unavailable("analysis jobs are not attached".into()))?;
        let platform = self
            .registry
            .get(&source.platform)
            .ok_or_else(|| BotError::Unavailable("source Bot platform is not attached".into()))?;
        if !self.registry.is_enabled(&source.platform) || !platform.is_configured() {
            return Err(BotError::Unavailable(
                "source Bot platform is disabled or unconfigured".into(),
            ));
        }
        self.resume_deliveries();
        let origin = BotAnalysisOrigin {
            platform: source.platform.clone(),
            user_id: source.user_id.clone(),
            chat_id: source.chat_id.clone(),
            chat_type: source.chat_type.clone(),
            message_id: source.message_id.clone(),
        };
        let llm = self
            .llm_enabled
            .load(Ordering::SeqCst)
            .then(|| self.llm.clone())
            .flatten();
        let (status, payload) = jobs
            .submit_bot_analysis(symbol, origin.clone(), llm)
            .map_err(|error| BotError::Unavailable(format!("{error:?}")))?;
        let duplicate = status == axum::http::StatusCode::CONFLICT;
        let task_id = payload[if duplicate {
            "existing_task_id"
        } else {
            "task_id"
        }]
        .as_str()
        .ok_or_else(|| BotError::Unavailable("analysis admission returned no task_id".into()))?
        .to_owned();
        if !duplicate {
            self.spawn_delivery(task_id.clone(), origin);
        }
        Ok(BotAnalysisSubmission { task_id, duplicate })
    }

    async fn shutdown(&self) {
        let handles = {
            let mut tasks = self
                .deliveries
                .tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.deliveries.shutdown.send_replace(true);
            std::mem::take(&mut *tasks)
        };
        for mut task in handles {
            if tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }

    #[cfg(feature = "agent-core")]
    async fn chat(&self, session_id: &str, text: &str) -> Result<String, BotError> {
        let Some(agent) = &self.agent else {
            return Err(BotError::Unavailable(
                "agent service is not attached".into(),
            ));
        };
        let outcome = agent
            .run(agent_core::StreamRequest::new(session_id, text))
            .await
            .map_err(|error| BotError::Unavailable(error.to_string()))?;
        Ok(outcome.content)
    }
}

impl ServerBotBackend {
    fn spawn_delivery(&self, task_id: String, origin: BotAnalysisOrigin) {
        let Some(jobs) = self.analysis_jobs.clone() else {
            return;
        };
        let registry = self.registry.clone();
        let sessions = self.sessions.clone();
        let mut tasks = self
            .deliveries
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *self.deliveries.shutdown.borrow() {
            return;
        }
        tasks.retain(|task| !task.is_finished());
        let mut shutdown = self.deliveries.shutdown.subscribe();
        let handle = tokio::spawn(async move {
            if *shutdown.borrow() {
                return;
            }
            let delivery = async {
                let Some(platform) = registry.get(&origin.platform) else {
                    return;
                };
                if !registry.is_enabled(&origin.platform) || !platform.is_configured() {
                    return;
                }
                loop {
                    match jobs.wait_bot_terminal_ready(&task_id, &origin).await {
                        Ok(_) => break,
                        Err(error) => {
                            tracing::warn!(%task_id, ?error, "Bot terminal observation will retry");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                }
                // Readiness did not consume delivery rights. Check again after
                // the await; unavailable platforms leave the task recoverable.
                let payload = loop {
                    if !registry.is_enabled(&origin.platform) || !platform.is_configured() {
                        return;
                    }
                    match jobs.claim_bot_terminal(&task_id, &origin) {
                        Ok(Some(payload)) => break payload,
                        Ok(None) => return,
                        Err(error) => {
                            tracing::warn!(%task_id, ?error, "Bot terminal claim unavailable; will retry");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                };
                // No await between eligibility/claim and entering send_reply.
                let reply = BotReply::text(&origin.chat_id, terminal_text(&task_id, &payload))
                    .with_reply_to(
                        (!origin.message_id.is_empty()).then(|| origin.message_id.clone()),
                    );
                match platform.send_reply(&reply).await {
                    Ok(()) => {
                        if let Err(error) = sessions.record_outbound(
                            &origin.platform,
                            &origin.user_id,
                            &origin.chat_id,
                            &reply,
                        ) {
                            tracing::warn!(%task_id, %error, "failed to persist Bot terminal history");
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%task_id, %error, "Bot terminal send failed; not resent")
                    }
                }
            };
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stopped| *stopped) => {}
                _ = delivery => {}
            }
        });
        tasks.push(handle);
    }

    fn resume_deliveries(&self) {
        if *self.deliveries.shutdown.borrow()
            || tokio::runtime::Handle::try_current().is_err()
            || self.recovery_started.swap(true, Ordering::SeqCst)
        {
            return;
        }
        let Some(jobs) = self.analysis_jobs.as_ref() else {
            return;
        };
        match jobs.pending_bot_deliveries() {
            Ok(tasks) => {
                for (id, origin) in tasks {
                    self.spawn_delivery(id, origin);
                }
            }
            Err(error) => {
                self.recovery_started.store(false, Ordering::SeqCst);
                tracing::warn!(?error, "Bot delivery recovery unavailable");
            }
        }
    }
}

fn terminal_text(task_id: &str, payload: &Value) -> String {
    let status = payload["status"].as_str().unwrap_or("failed");
    if status == "completed" {
        let summary = payload["report"]["summary"]["analysis_summary"]
            .as_str()
            .or_else(|| payload["message"].as_str())
            .unwrap_or("分析完成");
        format!("分析完成 completed，task_id: {task_id}\n{summary}")
    } else {
        let error = payload["error"]
            .as_str()
            .or_else(|| payload["message"].as_str())
            .unwrap_or("分析未完成");
        format!("分析失败 {status}，task_id: {task_id}\n{error}")
    }
}

/// Registers `bot-core` and every compiled-in platform plugin and returns the
/// runtime handle attached to `BuiltinRuntime`.
pub fn register_bot_plugins(
    host: &PluginHost,
    transport: Arc<dyn HttpClient>,
    database: Arc<Database>,
    market: Option<Arc<MarketRegistry>>,
    analysis: Option<analysis_core::service::AnalysisService>,
    #[cfg(feature = "agent-core")] agent: Option<agent_core::AgentService>,
) -> BotRuntime {
    register_bot_plugins_with_llm(
        host,
        transport,
        database,
        market,
        analysis,
        None,
        #[cfg(feature = "agent-core")]
        agent,
    )
}

pub fn register_bot_plugins_with_llm(
    host: &PluginHost,
    transport: Arc<dyn HttpClient>,
    database: Arc<Database>,
    market: Option<Arc<MarketRegistry>>,
    analysis: Option<analysis_core::service::AnalysisService>,
    llm: Option<LlmRegistry>,
    #[cfg(feature = "agent-core")] agent: Option<agent_core::AgentService>,
) -> BotRuntime {
    let core = BotCore::new();
    let registry = core.registry.clone();
    if let Err(error) = host.register(Box::new(core)) {
        tracing::warn!(%error, "failed to register bot-core");
    }

    macro_rules! register_platform {
        ($feature:literal, $bot:path, $config:expr) => {
            #[cfg(feature = $feature)]
            {
                let bot = <$bot>::new($config, transport.clone());
                let shared: Arc<dyn bot_core::BotPlatform> = Arc::new(bot.clone());
                let manifest_id = shared.manifest_id().to_owned();
                let platform_id = shared.id().to_owned();
                registry.register(shared);
                let registry_for_host = registry.clone();
                host.on_enabled_change(move |changed, enabled| {
                    if changed == manifest_id {
                        registry_for_host.set_enabled(&platform_id, enabled);
                    }
                });
                if let Err(error) = host.register(Box::new(bot)) {
                    tracing::warn!(
                        %error,
                        "failed to register {} bot plugin",
                        stringify!($bot)
                    );
                }
            }
        };
    }

    register_platform!(
        "bot-feishu-stream",
        bot_feishu_stream::FeishuStreamBot,
        bot_feishu_stream::FeishuStreamConfig::from_env()
    );
    register_platform!(
        "bot-dingtalk",
        bot_dingtalk::DingtalkBot,
        bot_dingtalk::DingtalkBotConfig::from_env()
    );
    register_platform!(
        "bot-wecom-aibot",
        bot_wecom_aibot::WecomAibotBot,
        bot_wecom_aibot::WecomAibotConfig::from_env()
    );
    register_platform!(
        "bot-discord",
        bot_discord::DiscordBot,
        bot_discord::DiscordBotConfig::from_env()
    );

    let analysis_jobs = analysis.and_then(|service| {
        PortfolioAnalysisJobs::new(service, dsa_service_jobs::JobQueue::default())
            .map_err(|error| tracing::error!(?error, "Bot analysis supervisor unavailable"))
            .ok()
    });
    let analysis_enabled = Arc::new(AtomicBool::new(host.is_enabled("analysis-core")));
    let llm_enabled = Arc::new(AtomicBool::new(host.is_enabled("llm-core")));
    let analysis_toggle = analysis_enabled.clone();
    let llm_toggle = llm_enabled.clone();
    host.on_enabled_change(move |id, enabled| {
        if id == "analysis-core" {
            analysis_toggle.store(enabled, Ordering::SeqCst);
        }
        if id == "llm-core" {
            llm_toggle.store(enabled, Ordering::SeqCst);
        }
    });
    let platform_count = registry.descriptors().len();
    let backend = Arc::new(ServerBotBackend {
        market,
        analysis_jobs,
        llm,
        registry: registry.clone(),
        sessions: BotSessionStore::new(database.clone()),
        analysis_enabled,
        llm_enabled,
        recovery_started: AtomicBool::new(false),
        deliveries: BotDeliveries::default(),
        #[cfg(feature = "agent-core")]
        agent,
        platform_count,
    });
    backend.resume_deliveries();
    let dispatcher = Arc::new(BotDispatcher::new(database, backend));
    BotRuntime::new(registry, dispatcher)
}

#[cfg(test)]
#[path = "bot_analyze_tests.rs"]
mod analyze_tests;

#[cfg(test)]
mod command_tests {
    use super::*;

    #[tokio::test]
    async fn server_exposes_protocol_and_terminal_delivery_limits() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let backend = Arc::new(ServerBotBackend {
            market: None,
            analysis_jobs: None,
            llm: None,
            registry: BotRegistry::default(),
            sessions: BotSessionStore::new(db.clone()),
            analysis_enabled: Arc::new(AtomicBool::new(false)),
            llm_enabled: Arc::new(AtomicBool::new(false)),
            recovery_started: AtomicBool::new(false),
            deliveries: BotDeliveries::default(),
            #[cfg(feature = "agent-core")]
            agent: None,
            platform_count: 0,
        });
        let dispatcher = BotDispatcher::new(db, backend);
        let status = dispatcher.respond("s", "/status").await;
        assert!(status.contains("webhook ingress: unavailable"), "{status}");
        assert!(status.contains("terminal context"), "{status}");
        for name in [
            "market",
            "batch",
            "ask",
            "research",
            "strategies",
            "history",
            "watchlist",
        ] {
            assert!(
                dispatcher
                    .respond("s", &format!("/{name}"))
                    .await
                    .contains("capability unavailable")
            );
        }
        assert!(
            dispatcher
                .respond("s", "/chat hello")
                .await
                .contains("未配置分析助手")
        );
    }
}
