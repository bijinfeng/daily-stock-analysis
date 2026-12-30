//! 企业微信智能机器人（AIBot）平台插件。
//!
//! 通过企业微信 AIBot 回调接收单聊/群聊消息，支持流式回复。

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};

/// 企业微信智能机器人配置。
#[derive(Debug, Clone, Default)]
pub struct WecomAibotConfig {
    /// 机器人 Bot ID。
    pub bot_id: String,
    /// 机器人 Secret。
    pub secret: String,
    /// 推送目标会话 ID，可选。
    pub push_chat_id: Option<String>,
    /// 是否启用流式回复。
    pub reply_stream: bool,
}

impl WecomAibotConfig {
    pub fn is_configured(&self) -> bool {
        !self.bot_id.trim().is_empty() && !self.secret.trim().is_empty()
    }
}

/// 企业微信智能机器人平台插件。
#[derive(Clone)]
pub struct WecomAibotBot {
    manifest: PluginManifest,
    config: WecomAibotConfig,
}

impl WecomAibotBot {
    pub fn new(config: WecomAibotConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.wecom_aibot")
                .name("企业微信智能机器人")
                .description("企业微信 AIBot 长连接机器人平台")
                .provides("bot.platform")
                .capability("network.http:qyapi.weixin.qq.com")
                .build(),
            config,
        }
    }

    pub fn platform(&self) -> &'static str {
        "wecom_aibot"
    }

    pub fn config(&self) -> &WecomAibotConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }
}

#[async_trait]
impl Plugin for WecomAibotBot {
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

    #[test]
    fn manifest_declares_bot_platform() {
        let bot = WecomAibotBot::new(WecomAibotConfig::default());
        assert_eq!(bot.manifest().id, "bot.wecom_aibot");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(bot.platform(), "wecom_aibot");
    }

    #[test]
    fn config_requires_bot_credentials() {
        let bot = WecomAibotBot::new(WecomAibotConfig::default());
        assert!(!bot.is_configured());
        let bot = WecomAibotBot::new(WecomAibotConfig {
            bot_id: "bot".into(),
            secret: "secret".into(),
            push_chat_id: Some("chat".into()),
            reply_stream: true,
        });
        assert!(bot.is_configured());
    }
}
