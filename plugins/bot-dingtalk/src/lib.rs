//! 钉钉 Stream 机器人平台插件。
//!
//! 通过钉钉开放平台的 Stream 模式长连接接收群消息与 @ 机器人事件。

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};

/// 钉钉机器人平台配置。
#[derive(Debug, Clone, Default)]
pub struct DingtalkBotConfig {
    /// 应用 AppKey（Client ID）。
    pub client_id: String,
    /// 应用 AppSecret（Client Secret）。
    pub client_secret: String,
    /// 机器人回调订阅的机器人编码。
    pub robot_code: String,
}

impl DingtalkBotConfig {
    pub fn is_configured(&self) -> bool {
        !self.client_id.trim().is_empty() && !self.client_secret.trim().is_empty()
    }
}

/// 钉钉机器人平台插件。
#[derive(Clone)]
pub struct DingtalkBot {
    manifest: PluginManifest,
    config: DingtalkBotConfig,
}

impl DingtalkBot {
    pub fn new(config: DingtalkBotConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.dingtalk")
                .name("钉钉机器人")
                .description("钉钉 Stream 模式机器人平台")
                .provides("bot.platform")
                .capability("network.http:api.dingtalk.com")
                .build(),
            config,
        }
    }

    pub fn platform(&self) -> &'static str {
        "dingtalk"
    }

    pub fn config(&self) -> &DingtalkBotConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }
}

#[async_trait]
impl Plugin for DingtalkBot {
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
        let bot = DingtalkBot::new(DingtalkBotConfig::default());
        assert_eq!(bot.manifest().id, "bot.dingtalk");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(bot.platform(), "dingtalk");
    }

    #[test]
    fn config_requires_client_credentials() {
        let empty = DingtalkBot::new(DingtalkBotConfig::default());
        assert!(!empty.is_configured());
        let configured = DingtalkBot::new(DingtalkBotConfig {
            client_id: "app-key".into(),
            client_secret: "secret".into(),
            robot_code: "robot".into(),
        });
        assert!(configured.is_configured());
    }
}
