//! Notification domain kernel.
//!
//! Defines the channel contract that every delivery plugin implements, a
//! registry the host uses to find enabled channels, and a delivery service
//! that applies templates, deduplication, quiet hours and retry policy.
//! Core never depends on a specific vendor transport.

pub mod channels;
pub mod service;

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationMessage {
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub markdown: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl NotificationMessage {
    pub fn new(title: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            content: content.into(),
            markdown: true,
            idempotency_key: None,
            tags: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    AcceptedUnconfirmed,
    Confirmed,
    Failed,
}

impl std::fmt::Display for ReceiptStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::AcceptedUnconfirmed => "accepted_unconfirmed",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
        })
    }
}

fn receipt_for_legacy(receipt: Option<ReceiptStatus>, success: bool) -> ReceiptStatus {
    receipt.unwrap_or(if success {
        ReceiptStatus::AcceptedUnconfirmed
    } else {
        ReceiptStatus::Failed
    })
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChannelOutcome {
    pub success: bool,
    pub receipt: ReceiptStatus,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub diagnostics: Option<String>,
    #[serde(default)]
    pub attempts: u32,
}

#[derive(serde::Deserialize)]
struct ChannelOutcomeFields {
    success: bool,
    #[serde(default)]
    receipt: Option<ReceiptStatus>,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    retryable: bool,
    #[serde(default)]
    diagnostics: Option<String>,
    #[serde(default)]
    attempts: u32,
}

impl<'de> serde::Deserialize<'de> for ChannelOutcome {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let fields = <ChannelOutcomeFields as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self {
            success: fields.success,
            receipt: receipt_for_legacy(fields.receipt, fields.success),
            error_code: fields.error_code,
            retryable: fields.retryable,
            diagnostics: fields.diagnostics,
            attempts: fields.attempts,
        })
    }
}

impl ChannelOutcome {
    pub fn ok(attempts: u32) -> Self {
        Self {
            success: true,
            receipt: ReceiptStatus::AcceptedUnconfirmed,
            error_code: None,
            retryable: false,
            diagnostics: None,
            attempts: attempts.max(1),
        }
    }

    pub fn failed(code: impl Into<String>, retryable: bool, diagnostics: Option<String>) -> Self {
        Self {
            success: false,
            receipt: ReceiptStatus::Failed,
            error_code: Some(code.into()),
            retryable,
            diagnostics,
            attempts: 1,
        }
    }
}

pub type ChannelResult = std::result::Result<ChannelOutcome, NotifyError>;

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("通知渠道未配置：{0}")]
    NotConfigured(String),
    #[error("通知内容无效：{0}")]
    Validation(String),
    #[error("传输错误：{0}")]
    Transport(String),
    #[error("存储错误：{0}")]
    Storage(String),
    #[error("通知渠道不存在：{0}")]
    NotFound(String),
}

/// A delivery channel provided by a `notify-<channel>` plugin.
#[async_trait]
pub trait NotificationChannel: Send + Sync {
    /// Stable channel id, e.g. `wecom`, `telegram`, `email`.
    fn id(&self) -> &str;
    /// Human readable name for diagnostics and settings UI.
    fn display_name(&self) -> &str;
    /// Whether the channel has everything it needs to attempt a send.
    fn is_configured(&self) -> bool {
        true
    }
    async fn send(&self, message: &NotificationMessage) -> ChannelResult;
}

/// Registry of compiled-in channels. Disabled plugins stay registered but are
/// flagged so the service can skip them without failing unrelated channels.
#[derive(Clone, Default)]
pub struct ChannelRegistry {
    channels: Arc<RwLock<Vec<RegisteredChannel>>>,
}

struct RegisteredChannel {
    channel: Arc<dyn NotificationChannel>,
    enabled: bool,
}

impl ChannelRegistry {
    pub fn register(&self, channel: Arc<dyn NotificationChannel>) {
        let mut guard = self.channels.write().expect("channel registry poisoned");
        if let Some(existing) = guard.iter_mut().find(|c| c.channel.id() == channel.id()) {
            existing.channel = channel;
            return;
        }
        guard.push(RegisteredChannel {
            channel,
            enabled: true,
        });
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) {
        let mut guard = self.channels.write().expect("channel registry poisoned");
        if let Some(entry) = guard.iter_mut().find(|c| c.channel.id() == id) {
            entry.enabled = enabled;
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.channels
            .read()
            .expect("channel registry poisoned")
            .iter()
            .find(|c| c.channel.id() == id)
            .map(|c| c.enabled)
            .unwrap_or(false)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn NotificationChannel>> {
        self.channels
            .read()
            .expect("channel registry poisoned")
            .iter()
            .find(|c| c.channel.id() == id && c.enabled)
            .map(|c| c.channel.clone())
    }

    pub fn ids(&self) -> Vec<String> {
        self.channels
            .read()
            .expect("channel registry poisoned")
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.channel.id().to_owned())
            .collect()
    }
}

#[derive(Clone)]
pub struct NotifyCore {
    manifest: PluginManifest,
    pub registry: ChannelRegistry,
}

impl NotifyCore {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builder("notify-core")
                .name("Notify Core")
                .description("Notification channels, routing, templates, dedupe and retries")
                .provides("notify.service")
                .capability("network.http:webhook")
                .build(),
            registry: ChannelRegistry::default(),
        }
    }

    pub fn service(&self) -> service::NotifyService {
        service::NotifyService::new(self.registry.clone())
    }
}

impl Default for NotifyCore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Plugin for NotifyCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeChannel {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl NotificationChannel for FakeChannel {
        fn id(&self) -> &str {
            "fake"
        }
        fn display_name(&self) -> &str {
            "Fake"
        }
        async fn send(&self, _message: &NotificationMessage) -> ChannelResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ChannelOutcome::ok(1))
        }
    }

    #[tokio::test]
    async fn registry_respects_enabled_flag() {
        let registry = ChannelRegistry::default();
        registry.register(Arc::new(FakeChannel {
            calls: AtomicUsize::new(0),
        }));
        assert!(registry.get("fake").is_some());
        registry.set_enabled("fake", false);
        assert!(registry.get("fake").is_none());
        assert!(!registry.is_enabled("fake"));
    }
}
