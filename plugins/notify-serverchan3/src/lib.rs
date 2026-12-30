//! Server酱 notification channel plugin for `notify-core`.

use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_http::HttpClient;
use notify_core::channels::{HttpChannel, HttpChannelConfig, WireFormat};
use notify_core::{ChannelResult, NotificationChannel, NotificationMessage};

#[derive(Clone)]
pub struct Serverchan3Channel {
    manifest: PluginManifest,
    inner: HttpChannel,
}

impl Serverchan3Channel {
    pub fn new(transport: Arc<dyn HttpClient>, config: HttpChannelConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("notify.serverchan3")
                .name("Server酱")
                .description("Server酱 notification channel")
                .provides("notify.channel")
                .capability("network.http:sctapi.ftqq.com")
                .build(),
            inner: HttpChannel::new("serverchan3", "Server酱", WireFormat::Serverchan, config, transport),
        }
    }

    pub fn with_timestamp(mut self, timestamp: i64) -> Self {
        self.inner = self.inner.with_timestamp(timestamp);
        self
    }
}

#[async_trait]
impl NotificationChannel for Serverchan3Channel {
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
impl Plugin for Serverchan3Channel {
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
            body: "{\"ok\":true}".into(),
        }
    }

    #[test]
    fn manifest_declares_channel_provision() {
        let channel = Serverchan3Channel::new(
            Arc::new(FixtureTransport::default()),
            HttpChannelConfig::new("https://example.test/hook"),
        );
        assert_eq!(channel.manifest().id, "notify.serverchan3");
        assert!(channel.manifest().provides.contains(&"notify.channel".to_owned()));
        assert!(channel.manifest().validate().is_ok());
        assert_eq!(NotificationChannel::id(&channel), "serverchan3");
    }

    #[tokio::test]
    async fn sends_through_injected_transport() {
        let transport = Arc::new(FixtureTransport::default());
        let body = {
            let probe = Serverchan3Channel::new(
                transport.clone(),
                HttpChannelConfig::new("https://example.test/hook"),
            );
            // Discover the exact URL the channel will call (includes signatures).
            let _ = probe;
            "https://example.test/hook"
        };
        transport.add(format!("POST {body}"), ok());
        let channel = Serverchan3Channel::new(transport, HttpChannelConfig::new(body).with_token("SCTkey"));
        let outcome = channel
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        assert!(outcome.success);
    }
}
