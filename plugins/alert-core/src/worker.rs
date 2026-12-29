//! Alert evaluation worker with DB cooldowns and per-day trigger dedupe.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::service::{
    sanitize_message, AlertRule, AlertService, RuleFilter, TargetResult, TestContext,
};

pub const DEFAULT_COOLDOWN_SECONDS: i64 = 24 * 60 * 60;
pub const ALERT_WORKER_RULE_LIMIT: i64 = 1000;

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

#[async_trait]
pub trait AlertContextProvider: Send + Sync {
    async fn context_for(&self, rule: &AlertRule) -> TestContext;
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
        let rules = match self.service.list_rules(&RuleFilter {
            enabled: Some(true),
            page: 1,
            page_size: ALERT_WORKER_RULE_LIMIT,
            ..Default::default()
        }) {
            Ok(page) => page.items,
            Err(_) => return stats,
        };
        stats.loaded = rules.len() as u64;
        for rule in rules {
            stats.evaluated += 1;
            let context = self.provider.context_for(&rule).await;
            let result = self.service.evaluate_rule(&rule, &context);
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
                let source = context.data_source.as_deref().unwrap_or("unknown");
                if let Ok((id, created)) = self.service.record_trigger_if_absent(
                    &rule,
                    &result,
                    source,
                    context.data_timestamp.as_deref(),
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
            let cooldown = cooldown_seconds(&rule);
            if cooldown > 0
                && self
                    .service
                    .cooldown_active(rule.id, &rule.target, &rule.severity)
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
            let dispatch = self.notifier.dispatch(&rule, &result).await;
            let attempts = record_attempts(&self.service, trigger_id, &dispatch);
            stats.notification_attempts += attempts;
            if dispatch.has_real_channel_success() {
                let _ = self.service.upsert_cooldown(
                    rule.id,
                    &rule.target,
                    &rule.severity,
                    cooldown,
                    Some(&sanitize_message(&result.message)),
                );
                stats.notified += 1;
            }
        }
        stats
    }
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
                attempt.channel.chars().take(32).collect::<String>().as_str(),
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

    struct CountingNotifier {
        calls: AtomicU32,
    }

    #[async_trait]
    impl AlertNotifier for CountingNotifier {
        async fn dispatch(&self, _rule: &AlertRule, _result: &TargetResult) -> NotificationDispatch {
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
