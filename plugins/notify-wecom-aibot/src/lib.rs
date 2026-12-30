//! 企业微信智能机器人（AIBot）notification channel plugin for `notify-core`.

use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_http::HttpClient;
use notify_core::channels::{HttpChannel, HttpChannelConfig, WireFormat};
use notify_core::{ChannelResult, NotificationChannel, NotificationMessage};

#[derive(Clone)]
pub struct WecomAibotChannel {
    manifest: PluginManifest,
    inner: HttpChannel,
}

impl WecomAibotChannel {
    pub fn new(transport: Arc<dyn HttpClient>, config: HttpChannelConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("notify.wecom_aibot")
                .name("企业微信智能机器人")
                .description("企业微信智能机器人 (AIBot) notification channel")
                .provides("notify.channel")
                .capability("network.http:qyapi.weixin.qq.com")
                .build(),
            inner: HttpChannel::new(
                "wecom_aibot",
                "企业微信智能机器人",
                WireFormat::WecomMarkdown,
                config,
                transport,
            ),
        }
    }

    pub fn with_timestamp(mut self, timestamp: i64) -> Self {
        self.inner = self.inner.with_timestamp(timestamp);
        self
    }
}

#[async_trait]
impl NotificationChannel for WecomAibotChannel {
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
impl Plugin for WecomAibotChannel {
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
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use std::collections::HashMap;

    fn ok() -> FixtureResponse {
        FixtureResponse {
            status: 200,
            headers: HashMap::new(),
            body: "{\"errcode\":0,\"errmsg\":\"ok\"}".into(),
        }
    }

    #[test]
    fn manifest_declares_channel_provision() {
        let channel = WecomAibotChannel::new(
            Arc::new(FixtureTransport::default()),
            HttpChannelConfig::new("https://example.test/aibot"),
        );
        assert_eq!(channel.manifest().id, "notify.wecom_aibot");
        assert!(
            channel
                .manifest()
                .provides
                .contains(&"notify.channel".to_owned())
        );
        assert!(channel.manifest().validate().is_ok());
        assert_eq!(NotificationChannel::id(&channel), "wecom_aibot");
        assert!(NotificationChannel::is_configured(&channel));
    }

    #[test]
    fn empty_endpoint_is_not_configured() {
        let channel = WecomAibotChannel::new(
            Arc::new(FixtureTransport::default()),
            HttpChannelConfig::new(""),
        );
        assert!(!NotificationChannel::is_configured(&channel));
    }

    #[tokio::test]
    async fn sends_through_injected_transport() {
        let transport = Arc::new(FixtureTransport::default());
        let url = "https://example.test/aibot";
        transport.add(format!("POST {url}"), ok());
        let channel = WecomAibotChannel::new(transport, HttpChannelConfig::new(url));
        let outcome = channel
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        assert!(outcome.success);
    }
}
