//! Pushover notification channel plugin for `notify-core`.

use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_http::HttpClient;
use notify_core::channels::{HttpChannel, HttpChannelConfig, WireFormat};
use notify_core::{ChannelResult, NotificationChannel, NotificationMessage};

#[derive(Clone)]
pub struct PushoverChannel {
    manifest: PluginManifest,
    inner: HttpChannel,
}

impl PushoverChannel {
    pub fn new(transport: Arc<dyn HttpClient>, config: HttpChannelConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("notify.pushover")
                .name("Pushover")
                .description("Pushover notification channel")
                .provides("notify.channel")
                .capability("network.http:api.pushover.net")
                .build(),
            inner: HttpChannel::new("pushover", "Pushover", WireFormat::Pushover, config, transport),
        }
    }

    pub fn with_timestamp(mut self, timestamp: i64) -> Self {
        self.inner = self.inner.with_timestamp(timestamp);
        self
    }
}

#[async_trait]
impl NotificationChannel for PushoverChannel {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn display_name(&self) -> &str {
        self.inner.display_name()
    }

    fn is_configured(&self) -> bool {
        self.inner.is_configured()
    }

    async fn send(&self, message: &NotificationMessage) -> ChannelResult {
        self.inner.send(message).await
    }
}

#[async_trait]
impl Plugin for PushoverChannel {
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
    use std::collections::HashMap;
    use dsa_service_http::{FixtureResponse, FixtureTransport};

    fn ok() -> FixtureResponse {
        FixtureResponse {
            status: 200,
            headers: HashMap::new(),
            body: "{\"status\":1}".into(),
        }
    }

    #[test]
    fn manifest_declares_channel_provision() {
        let channel = PushoverChannel::new(
            Arc::new(FixtureTransport::default()),
            HttpChannelConfig::new("https://example.test/hook"),
        );
        assert_eq!(channel.manifest().id, "notify.pushover");
        assert!(channel.manifest().provides.contains(&"notify.channel".to_owned()));
        assert!(channel.manifest().validate().is_ok());
        assert_eq!(NotificationChannel::id(&channel), "pushover");
    }

    #[tokio::test]
    async fn sends_through_injected_transport() {
        let transport = Arc::new(FixtureTransport::default());
        let body = {
            let probe = PushoverChannel::new(
                transport.clone(),
                HttpChannelConfig::new("https://example.test/hook"),
            );
            // Discover the exact URL the channel will call (includes signatures).
            let _ = probe;
            "https://example.test/hook"
        };
        transport.add(format!("POST {body}"), ok());
        let channel = PushoverChannel::new(transport, HttpChannelConfig::new(body).with_token("app-token").with_chat_id("user-key"));
        let outcome = channel
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        assert!(outcome.success);
    }
}
