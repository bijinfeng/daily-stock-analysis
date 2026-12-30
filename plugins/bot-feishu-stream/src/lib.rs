//! 飞书长连接（Stream）机器人平台插件。
//!
//! 通过飞书开放平台的长连接接收 `im.message.receive_v1` 事件。

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};

/// 飞书长连接机器人配置。
#[derive(Debug, Clone, Default)]
pub struct FeishuStreamConfig {
    /// 应用 App ID。
    pub app_id: String,
    /// 应用 App Secret。
    pub app_secret: String,
    /// 事件加密密钥（Encrypt Key），可选。
    pub encrypt_key: Option<String>,
    /// 事件校验 Token，可选。
    pub verification_token: Option<String>,
}

impl FeishuStreamConfig {
    pub fn is_configured(&self) -> bool {
        !self.app_id.trim().is_empty() && !self.app_secret.trim().is_empty()
    }
}

/// 飞书长连接机器人平台插件。
#[derive(Clone)]
pub struct FeishuStreamBot {
    manifest: PluginManifest,
    config: FeishuStreamConfig,
}

impl FeishuStreamBot {
    pub fn new(config: FeishuStreamConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.feishu_stream")
                .name("飞书机器人")
                .description("飞书长连接 (Stream) 机器人平台")
                .provides("bot.platform")
                .capability("network.http:open.feishu.cn")
                .build(),
            config,
        }
    }

    pub fn platform(&self) -> &'static str {
        "feishu_stream"
    }

    pub fn config(&self) -> &FeishuStreamConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }
}

#[async_trait]
impl Plugin for FeishuStreamBot {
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
        let bot = FeishuStreamBot::new(FeishuStreamConfig::default());
        assert_eq!(bot.manifest().id, "bot.feishu_stream");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(bot.platform(), "feishu_stream");
    }

    #[test]
    fn config_requires_app_credentials() {
        let bot = FeishuStreamBot::new(FeishuStreamConfig::default());
        assert!(!bot.is_configured());
        let bot = FeishuStreamBot::new(FeishuStreamConfig {
            app_id: "cli_xxx".into(),
            app_secret: "secret".into(),
            encrypt_key: None,
            verification_token: None,
        });
        assert!(bot.is_configured());
    }
}
