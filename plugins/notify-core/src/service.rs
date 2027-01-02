//! Notification delivery policy: templates, deduplication, quiet hours, retry.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Datelike, NaiveDateTime, NaiveTime, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    ChannelOutcome, ChannelRegistry, NotificationChannel, NotificationMessage, ReceiptStatus,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RetryPolicy {
    /// Maximum attempts per channel including the first.
    pub max_attempts: u32,
    /// Base delay in seconds between attempts (exponential backoff).
    pub backoff_seconds: u64,
}

impl RetryPolicy {
    pub fn bounded(&self) -> Self {
        Self {
            max_attempts: self.max_attempts.clamp(1, 5),
            backoff_seconds: self.backoff_seconds.min(60),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuietHours {
    pub enabled: bool,
    /// HH:MM in local/UTC interpretation supplied by caller; we compare UTC time.
    pub start: String,
    pub end: String,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start: "22:00".into(),
            end: "08:00".into(),
        }
    }
}

impl QuietHours {
    /// Tests whether the supplied UTC datetime falls in the configured window.
    /// Supports windows that cross midnight (start > end).
    pub fn is_quiet_at(&self, now: NaiveDateTime) -> bool {
        if !self.enabled {
            return false;
        }
        let (Some(start), Some(end)) = (parse_hhmm(&self.start), parse_hhmm(&self.end)) else {
            return false;
        };
        let current = now.time();
        if start <= end {
            current >= start && current < end
        } else {
            current >= start || current < end
        }
    }
}

fn parse_hhmm(value: &str) -> Option<NaiveTime> {
    let (h, m) = value.trim().split_once(':')?;
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelAttempt {
    pub channel: String,
    pub success: bool,
    pub receipt: ReceiptStatus,
    pub error_code: Option<String>,
    pub retryable: bool,
    pub attempts: u32,
    pub diagnostics: Option<String>,
}

#[derive(Deserialize)]
struct ChannelAttemptFields {
    channel: String,
    success: bool,
    #[serde(default)]
    receipt: Option<ReceiptStatus>,
    error_code: Option<String>,
    retryable: bool,
    attempts: u32,
    diagnostics: Option<String>,
}

impl<'de> Deserialize<'de> for ChannelAttempt {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let fields = <ChannelAttemptFields as Deserialize>::deserialize(deserializer)?;
        Ok(Self {
            channel: fields.channel,
            success: fields.success,
            receipt: crate::receipt_for_legacy(fields.receipt, fields.success),
            error_code: fields.error_code,
            retryable: fields.retryable,
            attempts: fields.attempts,
            diagnostics: fields.diagnostics,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchResult {
    pub delivered: bool,
    pub suppressed: Option<String>,
    pub attempts: Vec<ChannelAttempt>,
}

#[derive(Debug, Clone, Default)]
pub struct SendOptions {
    pub channels: Vec<String>,
    pub retry: RetryPolicy,
    pub quiet_hours: QuietHours,
    pub dedupe: bool,
}

/// Template placeholder replacement: `{{symbol}}`, `{{title}}`, etc.
pub fn render_template(template: &str, values: &[(String, String)]) -> String {
    let mut out = template.to_owned();
    for (key, value) in values {
        let needle = format!("{{{{{key}}}}}");
        out = out.replace(&needle, value);
    }
    out
}

#[derive(Clone)]
pub struct NotifyService {
    registry: ChannelRegistry,
    seen: Arc<Mutex<HashSet<String>>>,
}

impl NotifyService {
    pub fn new(registry: ChannelRegistry) -> Self {
        Self {
            registry,
            seen: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn available_channels(&self) -> Vec<String> {
        self.registry.ids()
    }

    pub fn channel(&self, id: &str) -> Option<Arc<dyn NotificationChannel>> {
        self.registry.get(id)
    }

    /// Sends a message to the selected channels (all enabled channels when
    /// `channels` is empty), honoring quiet hours, dedupe and retries.
    pub async fn dispatch(
        &self,
        message: &NotificationMessage,
        options: &SendOptions,
        now_utc: NaiveDateTime,
    ) -> DispatchResult {
        if options.quiet_hours.is_quiet_at(now_utc) {
            return DispatchResult {
                delivered: false,
                suppressed: Some("quiet_hours".into()),
                attempts: Vec::new(),
            };
        }
        let key = message
            .idempotency_key
            .clone()
            .or_else(|| Some(message.title.clone()));
        if options.dedupe {
            if let Some(key) = key.as_ref() {
                let mut seen = self.seen.lock().expect("dedupe set poisoned");
                if !seen.insert(key.clone()) {
                    return DispatchResult {
                        delivered: false,
                        suppressed: Some("duplicate".into()),
                        attempts: Vec::new(),
                    };
                }
            }
        }

        let targets: Vec<String> = if options.channels.is_empty() {
            self.registry.ids()
        } else {
            options.channels.clone()
        };
        let retry = options.retry.bounded();
        let mut attempts = Vec::new();
        let mut delivered = false;

        for channel_id in targets {
            let Some(channel) = self.registry.get(&channel_id) else {
                attempts.push(ChannelAttempt {
                    channel: channel_id,
                    success: false,
                    receipt: ReceiptStatus::Failed,
                    error_code: Some("channel_unavailable".into()),
                    retryable: false,
                    attempts: 0,
                    diagnostics: None,
                });
                continue;
            };
            let mut invocation_count = 0u32;
            let mut wire_attempts = 0u32;
            let mut outcome: Option<ChannelOutcome> = None;
            while invocation_count < retry.max_attempts {
                invocation_count += 1;
                let result = match channel.send(message).await {
                    Ok(result) => result,
                    Err(error) => {
                        let (code, retryable, count) = match error {
                            crate::NotifyError::Transport(_) => ("transport_error", true, 1),
                            crate::NotifyError::Validation(_) => ("validation_error", false, 0),
                            crate::NotifyError::NotConfigured(_) => ("not_configured", false, 0),
                            crate::NotifyError::NotFound(_) => ("channel_unavailable", false, 0),
                            crate::NotifyError::Storage(_) => ("storage_error", false, 0),
                        };
                        let mut result = ChannelOutcome::failed(code, retryable, None);
                        result.attempts = count;
                        result
                    }
                };
                wire_attempts = wire_attempts.saturating_add(result.attempts);
                let should_retry =
                    !result.success && result.retryable && invocation_count < retry.max_attempts;
                let provider_delay = crate::channels::retry_after_seconds(&result).unwrap_or(0);
                outcome = Some(result);
                if !should_retry {
                    break;
                }
                // No durable scheduler exists here. Never shorten a provider's
                // delay: leave long hints in a failed/retryable receipt instead
                // of blocking an inline dispatch for hours or retrying early.
                if provider_delay > 60 {
                    break;
                }
                let backoff = retry
                    .backoff_seconds
                    .saturating_mul(1u64 << invocation_count.saturating_sub(1))
                    .min(60);
                let delay = backoff.max(provider_delay);
                if delay > 0 {
                    tokio_sleep(Duration::from_secs(delay)).await;
                }
            }
            let outcome = outcome.unwrap_or_else(|| {
                let mut result = ChannelOutcome::failed("no_attempt", false, None);
                result.attempts = 0;
                result
            });
            if outcome.success {
                delivered = true;
            }
            attempts.push(ChannelAttempt {
                channel: channel_id,
                success: outcome.success,
                receipt: outcome.receipt,
                error_code: outcome.error_code,
                retryable: outcome.retryable,
                attempts: wire_attempts,
                diagnostics: outcome.diagnostics,
            });
        }

        if options.dedupe && !delivered {
            if let Some(key) = key {
                self.seen.lock().expect("dedupe set poisoned").remove(&key);
            }
        }
        DispatchResult {
            delivered,
            suppressed: None,
            attempts,
        }
    }

    /// Clears the in-memory deduplication set (for tests / daily rollover).
    pub fn reset_dedupe(&self) {
        self.seen.lock().expect("dedupe set poisoned").clear();
    }
}

async fn tokio_sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

#[allow(dead_code)]
fn _unused(_: NaiveDateTime) -> (i32, u32) {
    (Utc::now().year(), Utc::now().hour())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChannelResult;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Flaky {
        failures: AtomicU32,
        calls: AtomicU32,
    }

    #[async_trait]
    impl NotificationChannel for Flaky {
        fn id(&self) -> &str {
            "flaky"
        }
        fn display_name(&self) -> &str {
            "Flaky"
        }
        async fn send(&self, _message: &NotificationMessage) -> ChannelResult {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n < self.failures.load(Ordering::SeqCst) {
                Ok(ChannelOutcome::failed("http_500", true, None))
            } else {
                Ok(ChannelOutcome::ok(1))
            }
        }
    }

    #[test]
    fn legacy_receipt_payloads_deserialize_from_success() {
        let outcome: ChannelOutcome =
            serde_json::from_str(r#"{"success":false,"retryable":false}"#).unwrap();
        assert_eq!(outcome.receipt, ReceiptStatus::Failed);

        let result: DispatchResult = serde_json::from_str(
            r#"{"delivered":true,"suppressed":null,"attempts":[{"channel":"email","success":true,"error_code":null,"retryable":false,"attempts":1,"diagnostics":null}]}"#,
        )
        .unwrap();
        assert_eq!(
            result.attempts[0].receipt,
            ReceiptStatus::AcceptedUnconfirmed
        );
    }

    #[tokio::test]
    async fn retries_transient_failures_then_succeeds() {
        let registry = ChannelRegistry::default();
        registry.register(Arc::new(Flaky {
            failures: AtomicU32::new(2),
            calls: AtomicU32::new(0),
        }));
        let service = NotifyService::new(registry);
        let message = NotificationMessage::new("t", "c");
        let result = service
            .dispatch(
                &message,
                &SendOptions {
                    channels: vec!["flaky".into()],
                    retry: RetryPolicy {
                        max_attempts: 3,
                        backoff_seconds: 0,
                    },
                    ..Default::default()
                },
                Utc::now().naive_utc(),
            )
            .await;
        assert!(result.delivered);
        assert_eq!(result.attempts[0].attempts, 3);
    }

    #[tokio::test]
    async fn failed_dispatch_does_not_consume_idempotency_key() {
        struct AlwaysFail {
            calls: AtomicU32,
        }
        #[async_trait]
        impl NotificationChannel for AlwaysFail {
            fn id(&self) -> &str {
                "always-fail"
            }
            fn display_name(&self) -> &str {
                "Always fail"
            }
            async fn send(&self, _message: &NotificationMessage) -> ChannelResult {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(ChannelOutcome::failed("smtp_connection", false, None))
            }
        }
        let registry = ChannelRegistry::default();
        let channel = Arc::new(AlwaysFail {
            calls: AtomicU32::new(0),
        });
        registry.register(channel.clone());
        let service = NotifyService::new(registry);
        let mut message = NotificationMessage::new("t", "c");
        message.idempotency_key = Some("retry-me".into());
        let options = SendOptions {
            channels: vec!["always-fail".into()],
            dedupe: true,
            ..Default::default()
        };
        let first = service
            .dispatch(&message, &options, Utc::now().naive_utc())
            .await;
        assert!(!first.delivered);
        let second = service
            .dispatch(&message, &options, Utc::now().naive_utc())
            .await;
        assert!(!second.delivered);
        assert_eq!(second.suppressed, None);
        assert_eq!(channel.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn quiet_hours_and_dedupe_suppress_delivery() {
        let registry = ChannelRegistry::default();
        registry.register(Arc::new(Flaky {
            failures: AtomicU32::new(0),
            calls: AtomicU32::new(0),
        }));
        let service = NotifyService::new(registry);
        let message = NotificationMessage::new("t", "c");
        let quiet = SendOptions {
            channels: vec!["flaky".into()],
            quiet_hours: QuietHours {
                enabled: true,
                start: "22:00".into(),
                end: "08:00".into(),
            },
            ..Default::default()
        };
        let night = NaiveTime::from_hms_opt(23, 0, 0).unwrap();
        let now = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
            .unwrap()
            .and_time(night);
        let result = service.dispatch(&message, &quiet, now).await;
        assert_eq!(result.suppressed.as_deref(), Some("quiet_hours"));

        let dedupe = SendOptions {
            channels: vec!["flaky".into()],
            dedupe: true,
            ..Default::default()
        };
        let day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
            .unwrap()
            .and_time(NaiveTime::from_hms_opt(10, 0, 0).unwrap());
        assert!(service.dispatch(&message, &dedupe, day).await.delivered);
        assert_eq!(
            service
                .dispatch(&message, &dedupe, day)
                .await
                .suppressed
                .as_deref(),
            Some("duplicate")
        );
    }

    #[tokio::test]
    async fn wire_attempts_are_summed_across_channel_retries() {
        struct ChunkAttempts(AtomicU32);
        #[async_trait]
        impl NotificationChannel for ChunkAttempts {
            fn id(&self) -> &str {
                "chunks"
            }
            fn display_name(&self) -> &str {
                "Chunks"
            }
            async fn send(&self, _: &NotificationMessage) -> ChannelResult {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    let mut outcome = ChannelOutcome::failed("http_503", true, None);
                    outcome.attempts = 2;
                    Ok(outcome)
                } else {
                    Ok(ChannelOutcome::ok(3))
                }
            }
        }
        let registry = ChannelRegistry::default();
        registry.register(Arc::new(ChunkAttempts(AtomicU32::new(0))));
        let result = NotifyService::new(registry)
            .dispatch(
                &NotificationMessage::new("title", "body"),
                &SendOptions {
                    retry: RetryPolicy {
                        max_attempts: 2,
                        backoff_seconds: 0,
                    },
                    ..Default::default()
                },
                Utc::now().naive_utc(),
            )
            .await;
        assert!(result.delivered);
        assert_eq!(result.attempts[0].attempts, 5);
    }

    #[tokio::test]
    async fn validation_errors_are_not_retried_or_counted_as_wire_attempts() {
        struct Invalid(AtomicU32);
        #[async_trait]
        impl NotificationChannel for Invalid {
            fn id(&self) -> &str {
                "invalid"
            }
            fn display_name(&self) -> &str {
                "Invalid"
            }
            async fn send(&self, _: &NotificationMessage) -> ChannelResult {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(crate::NotifyError::Validation("invalid local input".into()))
            }
        }
        let channel = Arc::new(Invalid(AtomicU32::new(0)));
        let registry = ChannelRegistry::default();
        registry.register(channel.clone());
        let result = NotifyService::new(registry)
            .dispatch(
                &NotificationMessage::new("title", "body"),
                &SendOptions {
                    retry: RetryPolicy {
                        max_attempts: 3,
                        backoff_seconds: 0,
                    },
                    ..Default::default()
                },
                Utc::now().naive_utc(),
            )
            .await;
        assert!(!result.delivered);
        assert_eq!(channel.0.load(Ordering::SeqCst), 1);
        assert_eq!(result.attempts[0].attempts, 0);
        assert!(!result.attempts[0].retryable);
        assert_eq!(
            result.attempts[0].error_code.as_deref(),
            Some("validation_error")
        );
    }

    #[tokio::test]
    async fn retry_after_beyond_inline_budget_is_not_shortened() {
        struct Deferred(AtomicU32);
        #[async_trait]
        impl NotificationChannel for Deferred {
            fn id(&self) -> &str {
                "deferred"
            }
            fn display_name(&self) -> &str {
                "Deferred"
            }
            async fn send(&self, _: &NotificationMessage) -> ChannelResult {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(ChannelOutcome::failed("http_429", true, Some(
                    r#"{"notify_http":{"retry_after_seconds":86400,"provider_code":429,"formatting_error":false,"completed_parts":0}}"#.into(),
                )))
            }
        }
        let channel = Arc::new(Deferred(AtomicU32::new(0)));
        let registry = ChannelRegistry::default();
        registry.register(channel.clone());
        let result = NotifyService::new(registry)
            .dispatch(
                &NotificationMessage::new("title", "body"),
                &SendOptions {
                    retry: RetryPolicy {
                        max_attempts: 3,
                        backoff_seconds: 0,
                    },
                    ..Default::default()
                },
                Utc::now().naive_utc(),
            )
            .await;
        assert!(!result.delivered);
        assert_eq!(channel.0.load(Ordering::SeqCst), 1);
        assert!(result.attempts[0].retryable);
        assert_eq!(result.attempts[0].attempts, 1);
        assert_eq!(
            crate::channels::retry_after_seconds(&ChannelOutcome {
                success: false,
                receipt: result.attempts[0].receipt,
                error_code: result.attempts[0].error_code.clone(),
                retryable: true,
                diagnostics: result.attempts[0].diagnostics.clone(),
                attempts: 1,
            }),
            Some(86400)
        );
    }

    #[test]
    fn template_placeholder_replacement() {
        let rendered = render_template(
            "你好 {{name}}，收益 {{pct}}%",
            &[
                ("name".into(), "张三".into()),
                ("pct".into(), "+2.1".into()),
            ],
        );
        assert_eq!(rendered, "你好 张三，收益 +2.1%");
    }
}
