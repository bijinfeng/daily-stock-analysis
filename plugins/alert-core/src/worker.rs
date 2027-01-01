//! Alert evaluation worker with DB cooldowns and per-day trigger dedupe.

use std::{collections::HashSet, sync::Arc};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::service::{
    AlertRule, AlertService, RuleFilter, TargetResult, TestContext, sanitize_message,
};

pub const DEFAULT_COOLDOWN_SECONDS: i64 = 24 * 60 * 60;
/// Page size supported by AlertService (the former 1000 was clamped to 100).
pub const ALERT_WORKER_RULE_LIMIT: i64 = 100;
/// A safety bound, not a silent rule cap: hitting it reports incomplete loading.
pub const ALERT_WORKER_MAX_PAGES: i64 = 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerStats {
    pub loaded: u64,
    pub evaluated: u64,
    pub recorded: u64,
    pub triggered: u64,
    pub notified: u64,
    pub skipped: u64,
    pub degraded: u64,
    pub failed: u64,
    pub notification_attempts: u64,
    pub cooldown_suppressed: u64,
    /// Stable diagnostic when enumeration stopped before exhausting the rules.
    /// Already-loaded rules are still evaluated; existing counters keep their meaning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_load_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelAttempt {
    pub channel: String,
    pub success: bool,
    pub error_code: Option<String>,
    pub retryable: bool,
    pub latency_ms: Option<i64>,
    pub diagnostics: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NotificationDispatch {
    pub dispatched: bool,
    pub success: bool,
    pub status: String,
    pub message: Option<String>,
    pub channel_results: Vec<ChannelAttempt>,
}

impl NotificationDispatch {
    pub fn has_real_channel_success(&self) -> bool {
        self.dispatched
            && self
                .channel_results
                .iter()
                .any(|attempt| attempt.success && !attempt.channel.starts_with("__"))
    }
}

#[derive(Debug, Clone)]
pub struct AlertTargetContext {
    pub target: String,
    pub context: TestContext,
}

#[async_trait]
pub trait AlertContextProvider: Send + Sync {
    async fn context_for(&self, rule: &AlertRule) -> TestContext;

    async fn contexts_for(&self, rule: &AlertRule) -> Vec<AlertTargetContext> {
        vec![AlertTargetContext {
            target: rule.target.clone(),
            context: self.context_for(rule).await,
        }]
    }
}

#[async_trait]
pub trait AlertNotifier: Send + Sync {
    async fn dispatch(&self, rule: &AlertRule, result: &TargetResult) -> NotificationDispatch;
}

pub struct AlertWorker {
    pub service: AlertService,
    pub provider: Arc<dyn AlertContextProvider>,
    pub notifier: Arc<dyn AlertNotifier>,
}

impl AlertWorker {
    pub fn new(
        service: AlertService,
        provider: Arc<dyn AlertContextProvider>,
        notifier: Arc<dyn AlertNotifier>,
    ) -> Self {
        Self {
            service,
            provider,
            notifier,
        }
    }

    /// Runs one exception-contained polling cycle.
    pub async fn run_once(&self) -> WorkerStats {
        let mut stats = WorkerStats::default();
        // Enumerate before any provider/notifier await so this worker's delivery
        // work cannot move the enabled-rule set between offset-based page reads.
        let (rules, load_error) = load_enabled_rules(|filter| self.service.list_rules(filter));
        stats.rule_load_error = load_error.map(str::to_owned);
        stats.loaded = rules.len() as u64;
        for rule in rules {
            stats.evaluated += 1;
            let contexts = self.provider.contexts_for(&rule).await;
            let contexts = if contexts.is_empty() {
                vec![AlertTargetContext {
                    target: rule.target.clone(),
                    context: TestContext {
                        evaluation_error: Some(format!(
                            "target scope '{}' has no available targets",
                            rule.target_scope
                        )),
                        ..Default::default()
                    },
                }]
            } else {
                contexts
            };
            for target_context in contexts {
                let evaluation_rule = rule_with_target(&rule, &target_context.target);
                let result = self.service.evaluate_rule_for_target(
                    &rule,
                    &target_context.target,
                    &target_context.context,
                );
                let status = result
                    .record_status
                    .clone()
                    .unwrap_or_else(|| result.status.clone());
                let writable = matches!(
                    status.as_str(),
                    "triggered" | "skipped" | "degraded" | "failed"
                );
                let mut trigger_id = None;
                if writable {
                    let source = target_context
                        .context
                        .data_source
                        .as_deref()
                        .unwrap_or("unknown");
                    if let Ok((id, created)) = self.service.record_trigger_if_absent(
                        &evaluation_rule,
                        &result,
                        source,
                        target_context.context.data_timestamp.as_deref(),
                    ) {
                        trigger_id = Some(id);
                        if created {
                            stats.recorded += 1;
                        }
                    }
                    match status.as_str() {
                        "skipped" => stats.skipped += 1,
                        "degraded" => stats.degraded += 1,
                        "failed" => stats.failed += 1,
                        _ => {}
                    }
                }
                if status != "triggered" {
                    continue;
                }
                stats.triggered += 1;
                let cooldown = cooldown_seconds(&evaluation_rule);
                if cooldown > 0
                    && self
                        .service
                        .cooldown_active(
                            evaluation_rule.id,
                            &evaluation_rule.target,
                            &evaluation_rule.severity,
                        )
                        .unwrap_or(false)
                {
                    stats.cooldown_suppressed += 1;
                    stats.notification_attempts += 1;
                    let _ = self.service.record_notification(
                        trigger_id.unwrap_or_default(),
                        "__cooldown__",
                        1,
                        false,
                        Some("cooldown_active"),
                        false,
                        None,
                    );
                    continue;
                }
                let dispatch = self.notifier.dispatch(&evaluation_rule, &result).await;
                let attempts = record_attempts(&self.service, trigger_id, &dispatch);
                stats.notification_attempts += attempts;
                if dispatch.has_real_channel_success() {
                    let _ = self.service.upsert_cooldown(
                        evaluation_rule.id,
                        &evaluation_rule.target,
                        &evaluation_rule.severity,
                        cooldown,
                        Some(&sanitize_message(&result.message)),
                    );
                    stats.notified += 1;
                }
            }
        }
        stats
    }
}

fn rule_with_target(rule: &AlertRule, target: &str) -> AlertRule {
    let mut scoped = rule.clone();
    scoped.target = target.to_owned();
    if matches!(rule.target_scope.as_str(), "watchlist" | "portfolio_holdings") {
        scoped.target_scope = "single_symbol".into();
    }
    scoped
}

fn load_enabled_rules(
    mut list_rules: impl FnMut(&RuleFilter) -> crate::service::Result<crate::service::RulePage>,
) -> (Vec<AlertRule>, Option<&'static str>) {
    let mut rules = Vec::new();
    let mut seen = HashSet::new();
    for page_number in 1..=ALERT_WORKER_MAX_PAGES {
        let page = match list_rules(&RuleFilter {
            enabled: Some(true),
            page: page_number,
            page_size: ALERT_WORKER_RULE_LIMIT,
            ..Default::default()
        }) {
            Ok(page) => page,
            Err(_) => return (rules, Some("list_rules_failed")),
        };
        // Numbered pages are the existing API contract; there is no cursor.
        if page.page != page_number || page.page_size != ALERT_WORKER_RULE_LIMIT {
            return (rules, Some("invalid_rule_page"));
        }
        if page.items.is_empty() {
            let error = ((rules.len() as u64) < page.total).then_some("empty_rule_page");
            return (rules, error);
        }
        let before = rules.len();
        rules.extend(page.items.into_iter().filter(|rule| seen.insert(rule.id)));
        if rules.len() == before {
            return (rules, Some("rule_page_no_progress"));
        }
        if rules.len() as u64 >= page.total {
            return (rules, None);
        }
    }
    (rules, Some("rule_page_limit_reached"))
}

pub fn cooldown_seconds(rule: &AlertRule) -> i64 {
    rule.cooldown_policy
        .as_ref()
        .and_then(|policy| policy.get("cooldown_seconds"))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .map(|value| value.max(0))
        .unwrap_or(DEFAULT_COOLDOWN_SECONDS)
}

fn record_attempts(
    service: &AlertService,
    trigger_id: Option<i64>,
    dispatch: &NotificationDispatch,
) -> u64 {
    let Some(trigger_id) = trigger_id else {
        return 0;
    };
    let attempts = if dispatch.channel_results.is_empty() {
        vec![ChannelAttempt {
            channel: match dispatch.status.as_str() {
                "noise_suppressed" => "__noise_suppressed__".into(),
                "no_channel" => "__no_channel__".into(),
                "exception" => "__dispatch__".into(),
                _ => "__dispatch__".into(),
            },
            success: dispatch.success,
            error_code: (!dispatch.success).then(|| dispatch.status.clone()),
            retryable: !matches!(dispatch.status.as_str(), "noise_suppressed" | "no_channel"),
            latency_ms: None,
            diagnostics: dispatch.message.clone(),
        }]
    } else {
        dispatch.channel_results.clone()
    };
    let mut recorded = 0;
    for (index, attempt) in attempts.into_iter().enumerate() {
        if service
            .record_notification(
                trigger_id,
                attempt
                    .channel
                    .chars()
                    .take(32)
                    .collect::<String>()
                    .as_str(),
                index as i64 + 1,
                attempt.success,
                attempt.error_code.as_deref(),
                attempt.retryable,
                attempt.latency_ms,
            )
            .is_ok()
        {
            recorded += 1;
        }
    }
    recorded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{NotificationFilter, RuleInput, TriggerFilter};
    use dsa_service_storage::Database;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct FixedProvider;

    #[async_trait]
    impl AlertContextProvider for FixedProvider {
        async fn context_for(&self, _rule: &AlertRule) -> TestContext {
            TestContext {
                price: Some(1900.0),
                change_percent: Some(1.0),
                data_timestamp: Some("2026-01-05T15:00:00".into()),
                data_source: Some("fixture".into()),
                ..Default::default()
            }
        }
    }

    struct MultiTargetProvider {
        contexts: Vec<AlertTargetContext>,
    }

    #[async_trait]
    impl AlertContextProvider for MultiTargetProvider {
        async fn context_for(&self, _rule: &AlertRule) -> TestContext {
            self.contexts
                .first()
                .map(|item| item.context.clone())
                .unwrap_or_default()
        }

        async fn contexts_for(&self, _rule: &AlertRule) -> Vec<AlertTargetContext> {
            self.contexts.clone()
        }
    }

    struct ScopedProvider;

    #[async_trait]
    impl AlertContextProvider for ScopedProvider {
        async fn context_for(&self, _rule: &AlertRule) -> TestContext {
            TestContext {
                price: Some(1900.0),
                data_timestamp: Some("2026-01-05T15:00:00".into()),
                data_source: Some("fixture".into()),
                ..Default::default()
            }
        }

        async fn contexts_for(&self, rule: &AlertRule) -> Vec<AlertTargetContext> {
            let context = if rule.target_scope == "watchlist" {
                TestContext {
                    evaluation_error: Some("watchlist data source is unavailable".into()),
                    ..Default::default()
                }
            } else {
                self.context_for(rule).await
            };
            vec![AlertTargetContext {
                target: rule.target.clone(),
                context,
            }]
        }
    }

    struct CountingNotifier {
        calls: AtomicU32,
    }

    #[async_trait]
    impl AlertNotifier for CountingNotifier {
        async fn dispatch(
            &self,
            _rule: &AlertRule,
            _result: &TargetResult,
        ) -> NotificationDispatch {
            self.calls.fetch_add(1, Ordering::SeqCst);
            NotificationDispatch {
                dispatched: true,
                success: true,
                status: "sent".into(),
                message: None,
                channel_results: vec![ChannelAttempt {
                    channel: "fixture".into(),
                    success: true,
                    error_code: None,
                    retryable: false,
                    latency_ms: Some(2),
                    diagnostics: None,
                }],
            }
        }
    }

    fn setup() -> (AlertService, AlertRule) {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let service = AlertService::new(db);
        let rule = service
            .create_rule(&RuleInput {
                name: Some("breakout".into()),
                target: Some("600519".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":1800})),
                cooldown_policy: Some(json!({"cooldown_seconds": 3600})),
                ..Default::default()
            })
            .unwrap();
        (service, rule)
    }

    #[tokio::test]
    async fn worker_records_once_then_suppresses_within_cooldown() {
        let (service, _) = setup();
        let notifier = Arc::new(CountingNotifier {
            calls: AtomicU32::new(0),
        });
        let worker = AlertWorker::new(service.clone(), Arc::new(FixedProvider), notifier.clone());
        let first = worker.run_once().await;
        assert_eq!(first.triggered, 1);
        assert_eq!(first.notified, 1);
        let second = worker.run_once().await;
        assert_eq!(second.cooldown_suppressed, 1);
        assert_eq!(second.notified, 0);
        assert_eq!(notifier.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            service
                .list_triggers(&TriggerFilter {
                    status: Some("triggered".into()),
                    ..Default::default()
                })
                .unwrap()
                .total,
            1
        );
        let attempts = service
            .list_notifications(&NotificationFilter {
                channel: Some("fixture".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(attempts.total, 1);
    }

    #[tokio::test]
    async fn worker_evaluates_supported_portfolio_holdings_scope() {
        let (service, existing) = setup();
        service.set_enabled(existing.id, false).unwrap();
        let rule = service
            .create_rule(&RuleInput {
                target_scope: Some("portfolio_holdings".into()),
                target: Some("all".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":1800})),
                cooldown_policy: Some(json!({"cooldown_seconds": 0})),
                ..Default::default()
            })
            .unwrap();
        let notifier = Arc::new(CountingNotifier {
            calls: AtomicU32::new(0),
        });
        let worker = AlertWorker::new(service.clone(), Arc::new(FixedProvider), notifier.clone());

        let stats = worker.run_once().await;

        assert_eq!(stats.triggered, 1, "supported holdings scope must be evaluated");
        assert_eq!(stats.skipped, 0);
        assert_eq!(stats.recorded, 1);
        assert_eq!(stats.notified, 1);
        assert_eq!(notifier.calls.load(Ordering::SeqCst), 1);
        let trigger = service
            .list_triggers(&TriggerFilter {
                rule_id: Some(rule.id),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(trigger.total, 1);
        assert_eq!(trigger.items[0].status, "triggered");
    }

    #[tokio::test]
    async fn worker_evaluates_each_target_and_records_sibling_errors() {
        let (service, existing) = setup();
        service.set_enabled(existing.id, false).unwrap();
        let rule = service
            .create_rule(&RuleInput {
                target_scope: Some("portfolio_holdings".into()),
                target: Some("all".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":1800})),
                cooldown_policy: Some(json!({"cooldown_seconds": 0})),
                ..Default::default()
            })
            .unwrap();
        let notifier = Arc::new(CountingNotifier {
            calls: AtomicU32::new(0),
        });
        let provider = MultiTargetProvider {
            contexts: vec![
                AlertTargetContext {
                    target: "600519".into(),
                    context: TestContext {
                        price: Some(1900.0),
                        data_timestamp: Some("2026-01-05T15:00:00".into()),
                        data_source: Some("fixture".into()),
                        ..Default::default()
                    },
                },
                AlertTargetContext {
                    target: "000001".into(),
                    context: TestContext {
                        price: Some(1700.0),
                        data_timestamp: Some("2026-01-05T15:00:00".into()),
                        data_source: Some("fixture".into()),
                        ..Default::default()
                    },
                },
                AlertTargetContext {
                    target: "300999".into(),
                    context: TestContext {
                        evaluation_error: Some("quote unavailable".into()),
                        ..Default::default()
                    },
                },
            ],
        };
        let worker = AlertWorker::new(service.clone(), Arc::new(provider), notifier.clone());

        let stats = worker.run_once().await;

        assert_eq!(stats.evaluated, 1);
        assert_eq!(stats.triggered, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.recorded, 2);
        assert_eq!(stats.notified, 1);
        assert_eq!(notifier.calls.load(Ordering::SeqCst), 1);
        let triggers = service
            .list_triggers(&TriggerFilter {
                rule_id: Some(rule.id),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(triggers.total, 2);
        assert!(triggers
            .items
            .iter()
            .any(|item| item.target == "600519" && item.status == "triggered"));
        assert!(triggers
            .items
            .iter()
            .any(|item| item.target == "300999" && item.status == "failed"));
    }

    #[tokio::test]
    async fn worker_reports_empty_scope_without_defaulting_to_triggered() {
        let (service, existing) = setup();
        service.set_enabled(existing.id, false).unwrap();
        let rule = service
            .create_rule(&RuleInput {
                target_scope: Some("portfolio_holdings".into()),
                target: Some("all".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":1800})),
                ..Default::default()
            })
            .unwrap();
        let worker = AlertWorker::new(
            service.clone(),
            Arc::new(MultiTargetProvider { contexts: Vec::new() }),
            Arc::new(NoChannelNotifier),
        );

        let stats = worker.run_once().await;

        assert_eq!(stats.triggered, 0);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.recorded, 1);
        let trigger = service
            .list_triggers(&TriggerFilter {
                rule_id: Some(rule.id),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(trigger.total, 1);
        assert_eq!(trigger.items[0].status, "failed");
        assert!(trigger.items[0]
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("no available targets"));
    }

    #[tokio::test]
    async fn worker_preserves_single_symbol_and_unavailable_scope_statuses() {
        let (service, existing) = setup();
        service.set_enabled(existing.id, false).unwrap();
        let single = service
            .create_rule(&RuleInput {
                target: Some("600519".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":1800})),
                cooldown_policy: Some(json!({"cooldown_seconds": 0})),
                ..Default::default()
            })
            .unwrap();
        let watchlist = service
            .create_rule(&RuleInput {
                target_scope: Some("watchlist".into()),
                target: Some("default".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":1800})),
                ..Default::default()
            })
            .unwrap();
        let market = service
            .create_rule(&RuleInput {
                target_scope: Some("market".into()),
                target: Some("cn".into()),
                alert_type: Some("market_light_status".into()),
                parameters: Some(json!({"statuses":["red"]})),
                ..Default::default()
            })
            .unwrap();
        let worker = AlertWorker::new(
            service.clone(),
            Arc::new(ScopedProvider),
            Arc::new(NoChannelNotifier),
        );

        let stats = worker.run_once().await;

        assert_eq!(stats.evaluated, 3);
        assert_eq!(stats.triggered, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.skipped, 1);
        for (rule, status) in [(single, "triggered"), (watchlist, "failed"), (market, "skipped")] {
            let triggers = service
                .list_triggers(&TriggerFilter {
                    rule_id: Some(rule.id),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(triggers.total, 1);
            assert_eq!(triggers.items[0].status, status);
        }
    }

    #[tokio::test]
    async fn worker_evaluates_all_enabled_rule_pages_and_preserves_cooldown() {
        let (service, oldest) = setup();
        let mut newest = oldest.clone();
        for index in 1..205 {
            newest = service
                .create_rule(&RuleInput {
                    name: Some(format!("breakout {index}")),
                    target: Some("600519".into()),
                    alert_type: Some("price_cross".into()),
                    parameters: Some(json!({"direction":"above","price":1800})),
                    cooldown_policy: Some(json!({"cooldown_seconds": 3600})),
                    ..Default::default()
                })
                .unwrap();
        }
        // Disabled rules must not consume an enabled-rule page slot.
        let disabled = service
            .create_rule(&RuleInput {
                target: Some("000001".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":10})),
                enabled: Some(false),
                ..Default::default()
            })
            .unwrap();
        let notifier = Arc::new(CountingNotifier {
            calls: AtomicU32::new(0),
        });
        let worker = AlertWorker::new(service.clone(), Arc::new(FixedProvider), notifier.clone());

        let first = worker.run_once().await;
        assert_eq!(
            first.loaded, 205,
            "rules beyond the first 100 must be loaded"
        );
        assert_eq!(first.evaluated, 205);
        assert_eq!(first.recorded, 205);
        assert_eq!(first.triggered, 205);
        assert_eq!(first.notified, 205);
        assert_eq!(first.notification_attempts, 205);
        for rule in [&oldest, &newest] {
            assert_eq!(
                service
                    .list_triggers(&TriggerFilter {
                        rule_id: Some(rule.id),
                        ..Default::default()
                    })
                    .unwrap()
                    .total,
                1,
                "both oldest and newest enabled rules must be processed"
            );
        }
        assert_eq!(
            service
                .list_triggers(&TriggerFilter {
                    rule_id: Some(disabled.id),
                    ..Default::default()
                })
                .unwrap()
                .total,
            0
        );

        let second = worker.run_once().await;
        assert_eq!(second.loaded, 205);
        assert_eq!(second.evaluated, 205);
        assert_eq!(second.recorded, 0, "trigger dedup must work on every page");
        assert_eq!(second.cooldown_suppressed, 205);
        assert_eq!(second.notified, 0);
        assert_eq!(second.notification_attempts, 205);
        assert_eq!(notifier.calls.load(Ordering::SeqCst), 205);
        assert_eq!(
            service
                .list_triggers(&TriggerFilter::default())
                .unwrap()
                .total,
            205
        );
        assert_eq!(
            service
                .list_notifications(&NotificationFilter {
                    channel: Some("fixture".into()),
                    ..Default::default()
                })
                .unwrap()
                .total,
            205
        );
    }

    struct NoChannelNotifier;

    #[async_trait]
    impl AlertNotifier for NoChannelNotifier {
        async fn dispatch(
            &self,
            _rule: &AlertRule,
            _result: &TargetResult,
        ) -> NotificationDispatch {
            NotificationDispatch {
                status: "no_channel".into(),
                ..Default::default()
            }
        }
    }

    #[tokio::test]
    async fn paginated_worker_preserves_unavailable_scope_and_no_channel_status() {
        let (service, first) = setup();
        service.set_enabled(first.id, false).unwrap();
        let watchlist = service
            .create_rule(&RuleInput {
                target_scope: Some("watchlist".into()),
                target: Some("default".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"price":1800})),
                ..Default::default()
            })
            .unwrap();
        for _ in 0..104 {
            service
                .create_rule(&RuleInput {
                    target: Some("600519".into()),
                    alert_type: Some("price_cross".into()),
                    parameters: Some(json!({"price":1800})),
                    ..Default::default()
                })
                .unwrap();
        }
        let worker = AlertWorker::new(
            service.clone(),
            Arc::new(ScopedProvider),
            Arc::new(NoChannelNotifier),
        );
        for _ in 0..2 {
            let stats = worker.run_once().await;
            assert_eq!(stats.loaded, 105);
            assert_eq!(stats.evaluated, 105);
            assert_eq!(stats.failed, 1, "watchlist data remains explicitly unavailable");
            assert_eq!(stats.triggered, 104);
            assert_eq!(stats.notified, 0);
            assert_eq!(
                stats.cooldown_suppressed, 0,
                "no channel success must not start cooldown"
            );
            assert_eq!(stats.notification_attempts, 104);
            assert_eq!(stats.rule_load_error, None);
        }
        assert_eq!(
            service
                .list_triggers(&TriggerFilter {
                    rule_id: Some(watchlist.id),
                    status: Some("failed".into()),
                    ..Default::default()
                })
                .unwrap()
                .total,
            2
        );
        assert_eq!(
            service
                .list_triggers(&TriggerFilter {
                    status: Some("triggered".into()),
                    ..Default::default()
                })
                .unwrap()
                .total,
            104
        );
        assert_eq!(
            service
                .list_notifications(&NotificationFilter {
                    channel: Some("__no_channel__".into()),
                    success: Some(false),
                    ..Default::default()
                })
                .unwrap()
                .total,
            208
        );
    }

    #[tokio::test]
    async fn worker_reports_rule_loading_failure_without_evaluating() {
        let (service, _) = setup();
        service
            .db
            .connection()
            .unwrap()
            .execute("DROP TABLE alert_rules", [])
            .unwrap();
        let notifier = Arc::new(CountingNotifier {
            calls: AtomicU32::new(0),
        });
        let worker = AlertWorker::new(service, Arc::new(FixedProvider), notifier.clone());
        let stats = worker.run_once().await;
        assert_eq!(stats.loaded, 0);
        assert_eq!(stats.evaluated, 0);
        assert_eq!(notifier.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            serde_json::to_value(&stats).unwrap()["rule_load_error"],
            "list_rules_failed"
        );
    }

    fn fixture_page(
        rule: &AlertRule,
        page: i64,
        ids: &[i64],
        total: u64,
    ) -> crate::service::RulePage {
        crate::service::RulePage {
            items: ids
                .iter()
                .map(|id| AlertRule {
                    id: *id,
                    ..rule.clone()
                })
                .collect(),
            total,
            page,
            page_size: 100,
            rule_sources: None,
        }
    }

    #[test]
    fn loading_stops_on_empty_pages_and_exact_full_final_pages() {
        let (_, rule) = setup();
        for total in [0, 100, 200] {
            let mut calls = 0;
            let (rules, error) = load_enabled_rules(|filter| {
                calls += 1;
                assert_eq!(filter.enabled, Some(true));
                assert_eq!(filter.page, calls);
                assert_eq!(filter.page_size, 100);
                let ids: Vec<i64> =
                    ((filter.page - 1) * 100..total.min(filter.page * 100)).collect();
                Ok(fixture_page(&rule, filter.page, &ids, total as u64))
            });
            assert_eq!(rules.len(), total as usize);
            assert_eq!(error, None);
            assert_eq!(calls, if total == 200 { 2 } else { 1 });
        }
    }

    #[test]
    fn loading_deduplicates_overlapping_pages() {
        let (_, rule) = setup();
        let (rules, error) = load_enabled_rules(|filter| {
            Ok(match filter.page {
                1 => fixture_page(&rule, 1, &[3, 2], 3),
                2 => fixture_page(&rule, 2, &[2, 1], 3),
                _ => fixture_page(&rule, filter.page, &[], 3),
            })
        });
        assert_eq!(
            rules.iter().map(|rule| rule.id).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert_eq!(error, None);
    }

    #[test]
    fn loading_stops_on_repeated_rule_ids_without_progress() {
        let (_, rule) = setup();
        let mut calls = 0;
        let (rules, error) = load_enabled_rules(|filter| {
            calls += 1;
            // The finite fallback also makes a missing guard fail rather than hang.
            let ids: &[i64] = if calls <= 2 { &[3, 2] } else { &[] };
            Ok(fixture_page(&rule, filter.page, ids, 1000))
        });
        assert_eq!(rules.len(), 2);
        assert_eq!(calls, 2);
        assert_eq!(error, Some("rule_page_no_progress"));
    }

    #[test]
    fn loading_rejects_repeated_page_numbers_and_invalid_page_sizes() {
        let (_, rule) = setup();
        for (response_page, response_size) in [(1, 100), (2, 0), (2, -1), (2, 101)] {
            let mut calls = 0;
            let (rules, error) = load_enabled_rules(|filter| {
                calls += 1;
                let mut page = match filter.page {
                    1 => fixture_page(&rule, 1, &[3], 1000),
                    2 => fixture_page(&rule, response_page, &[2], 1000),
                    _ => fixture_page(&rule, filter.page, &[], 1000),
                };
                if filter.page == 2 {
                    page.page_size = response_size;
                }
                Ok(page)
            });
            assert_eq!(rules.len(), 1);
            assert_eq!(calls, 2);
            assert_eq!(error, Some("invalid_rule_page"));
        }
    }

    #[test]
    fn loading_reports_empty_page_before_advertised_total() {
        let (_, rule) = setup();
        let (rules, error) = load_enabled_rules(|filter| {
            Ok(fixture_page(
                &rule,
                filter.page,
                if filter.page == 1 { &[1] } else { &[] },
                200,
            ))
        });
        assert_eq!(rules.len(), 1);
        assert_eq!(error, Some("empty_rule_page"));
    }

    #[test]
    fn loading_preserves_prior_pages_on_service_error() {
        let (_, rule) = setup();
        let (rules, error) = load_enabled_rules(|filter| {
            if filter.page == 1 {
                Ok(fixture_page(&rule, 1, &[3, 2], 3))
            } else {
                Err(crate::service::AlertError::Storage(
                    "fixture failure".into(),
                ))
            }
        });
        assert_eq!(
            rules.iter().map(|rule| rule.id).collect::<Vec<_>>(),
            vec![3, 2]
        );
        assert_eq!(error, Some("list_rules_failed"));
    }

    #[test]
    fn loading_enforces_maximum_pages_without_claiming_completion() {
        let (_, rule) = setup();
        let mut calls = 0;
        let (rules, error) = load_enabled_rules(|filter| {
            calls += 1;
            let ids: Vec<i64> = if calls <= 1001 {
                vec![filter.page]
            } else {
                vec![]
            };
            Ok(fixture_page(&rule, filter.page, &ids, 100_001))
        });
        assert_eq!(calls, 1000);
        assert_eq!(rules.len(), 1000);
        assert_eq!(error, Some("rule_page_limit_reached"));
    }

    #[test]
    fn cooldown_policy_defaults_and_zero_disable() {
        let (service, rule) = setup();
        assert_eq!(cooldown_seconds(&rule), 3600);
        let disabled = service
            .create_rule(&RuleInput {
                target: Some("000001".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":10})),
                cooldown_policy: Some(json!({"cooldown_seconds": 0})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(cooldown_seconds(&disabled), 0);
        let defaulted = service
            .create_rule(&RuleInput {
                target: Some("000002".into()),
                alert_type: Some("price_cross".into()),
                parameters: Some(json!({"direction":"above","price":10})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(cooldown_seconds(&defaulted), DEFAULT_COOLDOWN_SECONDS);
    }
}
