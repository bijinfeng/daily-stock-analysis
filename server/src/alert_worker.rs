//! Server-side alert worker composition: market-backed context provider,
//! notify-core delivery adapter and the background scheduler loop.

use std::collections::BTreeSet;
use std::sync::Arc;

use alert_core::service::{AlertRule, AlertService, TargetResult, TestContext};
use alert_core::worker::{
    AlertContextProvider, AlertNotifier, AlertTargetContext, AlertWorker, ChannelAttempt,
    NotificationDispatch,
};
use chrono::{Duration, Local, Utc};
use dsa_service_storage::Database;
use dsa_service_system_api::{Scheduler, SchedulerJob, scheduler_settings};
use market_core::MarketRegistry;
use notify_core::service::{NotifyService, QuietHours, RetryPolicy, SendOptions};
use notify_core::NotificationMessage;
use serde_json::Value;

/// Builds rule contexts from the live market registry (quote for price rules,
/// daily bars for indicator rules) using the same adapter as dry-run tests.
pub struct MarketAlertContextProvider {
    registry: Option<Arc<MarketRegistry>>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    database: Arc<Database>,
}

impl MarketAlertContextProvider {
    pub fn new(
        registry: Option<Arc<MarketRegistry>>,
        portfolio: Option<portfolio_core::service::PortfolioService>,
        database: Arc<Database>,
    ) -> Self {
        Self {
            registry,
            portfolio,
            database,
        }
    }

    fn unavailable(rule: &AlertRule, message: impl Into<String>) -> Vec<AlertTargetContext> {
        vec![AlertTargetContext {
            target: rule.target.clone(),
            context: TestContext {
                evaluation_error: Some(message.into()),
                ..Default::default()
            },
        }]
    }

    async fn watchlist_contexts(&self, rule: &AlertRule) -> Vec<AlertTargetContext> {
        let codes: BTreeSet<String> = dsa_service_config::load_watchlist(&self.database)
            .into_iter()
            .map(|code| market_core::symbol::normalize(&code))
            .filter(|code| !code.is_empty())
            .collect();
        if codes.is_empty() {
            return Self::unavailable(rule, "watchlist is empty");
        }
        let mut contexts = Vec::with_capacity(codes.len());
        for code in codes {
            let mut symbol_rule = rule.clone();
            symbol_rule.target_scope = "single_symbol".into();
            symbol_rule.target = code.clone();
            let context =
                dsa_service_alert_api::market_context_for(self.registry.as_deref(), &symbol_rule)
                    .await;
            contexts.push(AlertTargetContext {
                target: code,
                context,
            });
        }
        contexts
    }

    async fn portfolio_holdings_contexts(&self, rule: &AlertRule) -> Vec<AlertTargetContext> {
        let Some(portfolio) = self.portfolio.as_ref() else {
            return Self::unavailable(
                rule,
                "portfolio holdings data service is unavailable",
            );
        };
        let account_id = if rule.target == "all" {
            None
        } else {
            match rule.target.parse::<i64>().ok().filter(|value| *value > 0) {
                Some(value) => Some(value),
                None => return Self::unavailable(rule, "portfolio holdings account is invalid"),
            }
        };
        let snapshot = match portfolio.snapshot(account_id, Local::now().date_naive(), "fifo") {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Self::unavailable(
                    rule,
                    format!("portfolio holdings snapshot unavailable: {error}"),
                )
            }
        };
        let symbols: BTreeSet<String> = snapshot
            .accounts
            .iter()
            .flat_map(|account| account.positions.iter())
            .filter(|position| position.quantity > 0.0)
            .map(|position| market_core::symbol::normalize(&position.symbol))
            .filter(|symbol| !symbol.is_empty())
            .collect();
        if symbols.is_empty() {
            return Self::unavailable(rule, "portfolio holdings are empty");
        }
        let mut contexts = Vec::with_capacity(symbols.len());
        for symbol in symbols {
            let mut symbol_rule = rule.clone();
            symbol_rule.target_scope = "single_symbol".into();
            symbol_rule.target = symbol.clone();
            let context =
                dsa_service_alert_api::market_context_for(self.registry.as_deref(), &symbol_rule)
                    .await;
            contexts.push(AlertTargetContext {
                target: symbol,
                context,
            });
        }
        contexts
    }
}

#[async_trait::async_trait]
impl AlertContextProvider for MarketAlertContextProvider {
    async fn context_for(&self, rule: &AlertRule) -> TestContext {
        self.contexts_for(rule)
            .await
            .into_iter()
            .next()
            .map(|item| item.context)
            .unwrap_or_default()
    }

    async fn contexts_for(&self, rule: &AlertRule) -> Vec<AlertTargetContext> {
        match rule.target_scope.as_str() {
            "single_symbol" => Self::single_symbol_context(self.registry.as_deref(), rule).await,
            "watchlist" => self.watchlist_contexts(rule).await,
            "portfolio_holdings" => self.portfolio_holdings_contexts(rule).await,
            scope => Self::unavailable(
                rule,
                format!("target scope '{scope}' data source is unavailable"),
            ),
        }
    }
}

impl MarketAlertContextProvider {
    async fn single_symbol_context(
        registry: Option<&MarketRegistry>,
        rule: &AlertRule,
    ) -> Vec<AlertTargetContext> {
        vec![AlertTargetContext {
            target: rule.target.clone(),
            context: dsa_service_alert_api::market_context_for(registry, rule).await,
        }]
    }
}

/// Delivers triggered alerts through `notify-core`. When no notifier or no
/// configured channel exists it reports `dispatched: false` with a clear
/// status instead of failing the evaluation cycle.
pub struct NotifyAlertNotifier {
    notify: Option<NotifyService>,
}

impl NotifyAlertNotifier {
    pub fn new(notify: Option<NotifyService>) -> Self {
        Self { notify }
    }
}

fn policy_channels(rule: &AlertRule) -> Option<Vec<String>> {
    let policy = rule.notification_policy.as_ref()?;
    if let Some(items) = policy.get("channels").and_then(Value::as_array) {
        let channels: Vec<String> = items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect();
        if !channels.is_empty() {
            return Some(channels);
        }
    }
    policy
        .get("channel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| vec![value.to_owned()])
}

fn policy_disabled(rule: &AlertRule) -> bool {
    rule.notification_policy
        .as_ref()
        .and_then(|policy| policy.get("enabled"))
        .and_then(Value::as_bool)
        == Some(false)
}

fn policy_send_options(rule: &AlertRule, channels: Vec<String>) -> SendOptions {
    let Some(policy) = rule.notification_policy.as_ref() else {
        return SendOptions {
            channels,
            ..Default::default()
        };
    };
    let retry = RetryPolicy {
        max_attempts: policy
            .get("retry")
            .and_then(|retry| retry.get("max_attempts"))
            .and_then(Value::as_u64)
            .map(|value| value as u32)
            .unwrap_or(1),
        backoff_seconds: policy
            .get("retry")
            .and_then(|retry| retry.get("backoff_seconds"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };
    let quiet = policy.get("quiet_hours");
    let quiet_hours = QuietHours {
        enabled: quiet
            .and_then(|value| value.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        start: quiet
            .and_then(|value| value.get("start"))
            .and_then(Value::as_str)
            .unwrap_or("22:00")
            .to_owned(),
        end: quiet
            .and_then(|value| value.get("end"))
            .and_then(Value::as_str)
            .unwrap_or("08:00")
            .to_owned(),
    };
    SendOptions {
        channels,
        retry,
        quiet_hours,
        dedupe: policy.get("dedupe").and_then(Value::as_bool).unwrap_or(false),
    }
}

fn no_dispatch(status: &str, message: &str) -> NotificationDispatch {
    NotificationDispatch {
        dispatched: false,
        success: false,
        status: status.to_owned(),
        message: Some(message.to_owned()),
        channel_results: Vec::new(),
    }
}

#[async_trait::async_trait]
impl AlertNotifier for NotifyAlertNotifier {
    async fn dispatch(&self, rule: &AlertRule, result: &TargetResult) -> NotificationDispatch {
        if policy_disabled(rule) {
            return no_dispatch("disabled_by_policy", "notification disabled by rule policy");
        }
        let Some(service) = self.notify.as_ref() else {
            return no_dispatch("no_notifier", "notification service is not available");
        };
        let configured: Vec<String> = service
            .available_channels()
            .into_iter()
            .filter(|id| {
                service
                    .channel(id)
                    .map(|channel| channel.is_configured())
                    .unwrap_or(false)
            })
            .collect();
        let channels = match policy_channels(rule) {
            Some(requested) => requested,
            None => configured,
        };
        if channels.is_empty() {
            return no_dispatch("no_channel", "no notification channel is configured");
        }
        let message = NotificationMessage {
            title: format!("提醒：{}", rule.name),
            content: result.message.clone(),
            markdown: true,
            idempotency_key: None,
            tags: vec!["alert".to_owned(), rule.severity.clone()],
        };
        let options = policy_send_options(rule, channels);
        let outcome = service
            .dispatch(&message, &options, Utc::now().naive_utc())
            .await;
        if let Some(reason) = outcome.suppressed {
            return no_dispatch(
                &reason,
                &format!("notification suppressed: {reason}"),
            );
        }
        if outcome.attempts.is_empty() {
            return no_dispatch("no_channel", "no notification channel is configured");
        }
        let channel_results: Vec<ChannelAttempt> = outcome
            .attempts
            .into_iter()
            .map(|attempt| ChannelAttempt {
                channel: attempt.channel,
                success: attempt.success,
                error_code: attempt.error_code,
                retryable: attempt.retryable,
                latency_ms: None,
                diagnostics: attempt.diagnostics,
            })
            .collect();
        let failed = channel_results
            .iter()
            .filter(|attempt| !attempt.success)
            .count();
        let success = outcome.delivered;
        NotificationDispatch {
            dispatched: true,
            success,
            status: if success { "sent" } else { "failed" }.to_owned(),
            message: if success {
                None
            } else {
                Some(format!("{failed} notification channel(s) failed"))
            },
            channel_results,
        }
    }
}

/// Builds the real alert worker for the server composition.
pub fn build_alert_worker(
    alerts: AlertService,
    market: Option<Arc<MarketRegistry>>,
    portfolio: Option<portfolio_core::service::PortfolioService>,
    notify: Option<NotifyService>,
) -> AlertWorker {
    let database = alerts.db.clone();
    AlertWorker::new(
        alerts,
        Arc::new(MarketAlertContextProvider::new(market, portfolio, database)),
        Arc::new(NotifyAlertNotifier::new(notify)),
    )
}

/// Wraps a worker as a scheduler job returning its `WorkerStats` as JSON.
pub fn scheduler_for_worker(worker: AlertWorker) -> Arc<Scheduler> {
    let worker = Arc::new(worker);
    let job: SchedulerJob = Arc::new(move || {
        let worker = worker.clone();
        Box::pin(async move {
            let stats = worker.run_once().await;
            serde_json::to_value(&stats).map_err(|error| error.to_string())
        })
    });
    Scheduler::new(job)
}

/// Spawns the background scheduler loop when a tokio runtime is available.
/// With `scheduler_enabled=false` the loop parks on the wake channel and does
/// no evaluation work until config enables it (or the scheduler shuts down).
pub fn spawn_scheduler(scheduler: Arc<Scheduler>, database: Arc<Database>) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        tracing::warn!("no tokio runtime: alert scheduler loop was not spawned");
        return;
    };
    handle.spawn(run_scheduler_loop(scheduler, database));
}

pub async fn run_scheduler_loop(scheduler: Arc<Scheduler>, database: Arc<Database>) {
    let mut wake = scheduler.subscribe_wake();
    let mut shutdown = scheduler.subscribe_shutdown();
    loop {
        if *shutdown.borrow() {
            break;
        }
        let settings = scheduler_settings(&database);
        if !settings.enabled {
            scheduler.set_next_run_at(None);
            tokio::select! {
                changed = wake.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
            continue;
        }
        let interval_secs = (settings.interval_minutes.max(1) as u64) * 60;
        let next = Utc::now() + Duration::seconds(interval_secs as i64);
        scheduler.set_next_run_at(Some(next.to_rfc3339()));
        let sleep = tokio::time::sleep(std::time::Duration::from_secs(interval_secs));
        tokio::pin!(sleep);
        let mut due = true;
        tokio::select! {
            _ = &mut sleep => {}
            changed = wake.changed() => {
                if changed.is_err() {
                    break;
                }
                due = false;
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                due = false;
            }
        }
        if !due {
            continue;
        }
        let report = scheduler.run_now().await;
        match report {
            Ok(report) => {
                if let Some(error) = report.error {
                    tracing::warn!(%error, "scheduled alert evaluation failed");
                }
            }
            Err(_) => {
                tracing::debug!("scheduled alert tick skipped: previous run still active");
            }
        }
        let next = Utc::now() + Duration::seconds(interval_secs as i64);
        scheduler.set_next_run_at(Some(next.to_rfc3339()));
    }
    scheduler.set_next_run_at(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use notify_core::ChannelResult;
    use notify_core::{ChannelOutcome, NotificationChannel, NotifyCore};
    use portfolio_core::service::{AccountInput, PortfolioService, TradeInput};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeChannel {
        id: &'static str,
        sent: AtomicUsize,
        title: std::sync::Mutex<Option<String>>,
        configured: bool,
    }

    impl FakeChannel {
        fn new(id: &'static str, configured: bool) -> Arc<Self> {
            Arc::new(Self {
                id,
                sent: AtomicUsize::new(0),
                title: std::sync::Mutex::new(None),
                configured,
            })
        }
    }

    #[async_trait]
    impl NotificationChannel for FakeChannel {
        fn id(&self) -> &str {
            self.id
        }
        fn display_name(&self) -> &str {
            "Fake"
        }
        fn is_configured(&self) -> bool {
            self.configured
        }
        async fn send(&self, message: &NotificationMessage) -> ChannelResult {
            self.sent.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut title) = self.title.lock() {
                *title = Some(message.title.clone());
            }
            Ok(ChannelOutcome::ok(1))
        }
    }

    fn rule(policy: Option<Value>) -> AlertRule {
        AlertRule {
            id: 1,
            name: "茅台突破".into(),
            target_scope: "single_symbol".into(),
            target: "600519".into(),
            alert_type: "price_cross".into(),
            parameters: Default::default(),
            severity: "warning".into(),
            enabled: true,
            source: "api".into(),
            cooldown_policy: None,
            notification_policy: policy,
            last_triggered_at: None,
            cooldown_until: None,
            cooldown_active: false,
            created_at: None,
            updated_at: None,
        }
    }

    fn result() -> TargetResult {
        TargetResult {
            target: "600519".into(),
            display_target: None,
            status: "triggered".into(),
            record_status: None,
            triggered: true,
            observed_value: Some(1728.0),
            threshold: Some(1600.0),
            message: "贵州茅台 1728.00 触发条件".into(),
        }
    }

    #[tokio::test]
    async fn notifier_reports_no_channel_without_service_or_configured_channel() {
        let notifier = NotifyAlertNotifier::new(None);
        let dispatch = notifier.dispatch(&rule(None), &result()).await;
        assert!(!dispatch.dispatched);
        assert_eq!(dispatch.status, "no_notifier");

        let core = NotifyCore::new();
        core.registry
            .register(FakeChannel::new("unconfigured", false));
        let notifier = NotifyAlertNotifier::new(Some(core.service()));
        let dispatch = notifier.dispatch(&rule(None), &result()).await;
        assert!(!dispatch.dispatched);
        assert_eq!(dispatch.status, "no_channel");
        assert!(!dispatch.has_real_channel_success());
    }

    #[tokio::test]
    async fn notifier_dispatches_through_configured_channel_and_policy() {
        let core = NotifyCore::new();
        let channel = FakeChannel::new("fake", true);
        core.registry.register(channel.clone());
        core.registry.register(FakeChannel::new("other", true));
        let notifier = NotifyAlertNotifier::new(Some(core.service()));
        let dispatch = notifier
            .dispatch(
                &rule(Some(json!({"channels": ["fake"], "retry": {"max_attempts": 2}}))),
                &result(),
            )
            .await;
        assert!(dispatch.dispatched);
        assert!(dispatch.success);
        assert_eq!(dispatch.status, "sent");
        assert_eq!(dispatch.channel_results.len(), 1);
        assert_eq!(dispatch.channel_results[0].channel, "fake");
        assert!(dispatch.has_real_channel_success());
        assert_eq!(channel.sent.load(Ordering::SeqCst), 1);
        assert_eq!(
            channel.title.lock().unwrap().as_deref(),
            Some("提醒：茅台突破")
        );
    }

    #[tokio::test]
    async fn notifier_respects_disabled_policy() {
        let core = NotifyCore::new();
        core.registry.register(FakeChannel::new("fake", true));
        let notifier = NotifyAlertNotifier::new(Some(core.service()));
        let dispatch = notifier
            .dispatch(&rule(Some(json!({"enabled": false}))), &result())
            .await;
        assert!(!dispatch.dispatched);
        assert_eq!(dispatch.status, "disabled_by_policy");
    }

    #[tokio::test]
    async fn scheduler_loop_waits_when_disabled_and_shuts_down_cleanly() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_job = calls.clone();
        let job: SchedulerJob = Arc::new(move || {
            let calls = calls_for_job.clone();
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"ok": true}))
            })
        });
        let scheduler = Scheduler::new(job);
        let handle = tokio::spawn(run_scheduler_loop(scheduler.clone(), db.clone()));
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(scheduler.status(false, 5)["next_run_at"].is_null());

        let mut values = dsa_service_config::load_system_config(&db);
        values.insert("scheduler_enabled".into(), json!(true));
        values.insert("scheduler_interval_minutes".into(), json!(60));
        dsa_service_config::save_system_config(&db, &values).unwrap();
        scheduler.wake();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(scheduler.status(true, 60)["next_run_at"].is_string());
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        scheduler.request_shutdown();
        tokio::time::timeout(std::time::Duration::from_secs(1), handle)
            .await
            .expect("scheduler loop shut down")
            .unwrap();
        assert!(scheduler.is_shutdown());
    }

    #[tokio::test]
    async fn provider_reports_error_without_market_registry() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let provider = MarketAlertContextProvider::new(None, None, db);
        let context = provider.context_for(&rule(None)).await;
        assert!(context.evaluation_error.is_some());
        let mut aggregated = rule(None);
        aggregated.target_scope = "watchlist".into();
        let context = provider.context_for(&aggregated).await;
        assert!(context.evaluation_error.is_some());
    }

    #[tokio::test]
    async fn provider_reports_unavailable_portfolio_holdings_context() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let provider = MarketAlertContextProvider::new(None, None, db);
        let mut holdings = rule(None);
        holdings.target_scope = "portfolio_holdings".into();
        holdings.target = "all".into();
        let contexts = provider.contexts_for(&holdings).await;
        assert_eq!(contexts.len(), 1);
        assert!(contexts[0]
            .context
            .evaluation_error
            .as_deref()
            .unwrap_or_default()
            .contains("portfolio holdings"));
    }

    #[tokio::test]
    async fn provider_reports_empty_portfolio_holdings_context() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let portfolio = PortfolioService::new(db.clone());
        let provider = MarketAlertContextProvider::new(None, Some(portfolio), db);
        let mut holdings = rule(None);
        holdings.target_scope = "portfolio_holdings".into();
        holdings.target = "all".into();
        let contexts = provider.contexts_for(&holdings).await;
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0].target, "all");
        assert!(contexts[0]
            .context
            .evaluation_error
            .as_deref()
            .unwrap_or_default()
            .contains("holdings are empty"));
    }

    #[tokio::test]
    async fn provider_expands_positive_portfolio_positions_only() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let portfolio = PortfolioService::new(db.clone());
        let account = portfolio
            .create_account(&AccountInput {
                name: Some("Main".into()),
                ..Default::default()
            })
            .unwrap();
        let trade_date = Local::now().date_naive();
        for trade in [
            TradeInput {
                account_id: account.id,
                symbol: "600519".into(),
                trade_date,
                side: "buy".into(),
                quantity: 10.0,
                price: 100.0,
                fee: 0.0,
                tax: 0.0,
                market: None,
                currency: None,
                trade_uid: None,
                note: None,
                dedup_hash: None,
            },
            TradeInput {
                account_id: account.id,
                symbol: "000001".into(),
                trade_date,
                side: "buy".into(),
                quantity: 5.0,
                price: 10.0,
                fee: 0.0,
                tax: 0.0,
                market: None,
                currency: None,
                trade_uid: None,
                note: None,
                dedup_hash: None,
            },
            TradeInput {
                account_id: account.id,
                symbol: "000001".into(),
                trade_date,
                side: "sell".into(),
                quantity: 5.0,
                price: 10.0,
                fee: 0.0,
                tax: 0.0,
                market: None,
                currency: None,
                trade_uid: None,
                note: None,
                dedup_hash: None,
            },
        ] {
            portfolio.record_trade(&trade).unwrap();
        }
        let provider = MarketAlertContextProvider::new(None, Some(portfolio), db);
        let mut holdings = rule(None);
        holdings.target_scope = "portfolio_holdings".into();
        holdings.target = account.id.to_string();
        let contexts = provider.contexts_for(&holdings).await;
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0].target, "600519");
        assert!(contexts[0].context.evaluation_error.is_some());
    }

    #[tokio::test]
    async fn provider_deduplicates_watchlist_exchange_aliases() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        dsa_service_config::save_watchlist(&db, &["600519".into(), "SH.600519".into()])
            .unwrap();
        let provider = MarketAlertContextProvider::new(None, None, db);
        let mut watchlist = rule(None);
        watchlist.target_scope = "watchlist".into();
        watchlist.target = "default".into();

        let contexts = provider.contexts_for(&watchlist).await;

        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0].target, "600519");
    }

    #[tokio::test]
    async fn provider_expands_persisted_watchlist_symbols() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        dsa_service_config::save_watchlist(
            &db,
            &["600519".into(), "000001.SZ".into(), "600519.SH".into()],
        )
        .unwrap();
        let provider = MarketAlertContextProvider::new(None, None, db);
        let mut watchlist = rule(None);
        watchlist.target_scope = "watchlist".into();
        watchlist.target = "default".into();
        let contexts = provider.contexts_for(&watchlist).await;
        assert_eq!(
            contexts.iter().map(|item| item.target.as_str()).collect::<Vec<_>>(),
            vec!["000001", "600519"]
        );
        assert!(contexts
            .iter()
            .all(|item| item.context.evaluation_error.is_some()));
    }
}
