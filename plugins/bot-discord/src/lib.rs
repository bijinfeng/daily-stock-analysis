//! Discord 机器人平台插件。
//!
//! 通过 Discord Gateway 长连接接收消息事件，并按频道路由分析指令。

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};

/// Discord 机器人平台配置。
#[derive(Debug, Clone, Default)]
pub struct DiscordBotConfig {
    /// Bot Token。
    pub bot_token: String,
    /// 允许响应的频道 ID 白名单；为空表示全部频道。
    pub allowed_channel_ids: Vec<String>,
    /// 命令前缀，默认 `!`。
    pub command_prefix: String,
}

impl DiscordBotConfig {
    pub fn is_configured(&self) -> bool {
        !self.bot_token.trim().is_empty()
    }
}

/// Discord 机器人平台插件。
#[derive(Clone)]
pub struct DiscordBot {
    manifest: PluginManifest,
    config: DiscordBotConfig,
}

impl DiscordBot {
    pub fn new(config: DiscordBotConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.discord")
                .name("Discord 机器人")
                .description("Discord Gateway 机器人平台")
                .provides("bot.platform")
                .capability("network.http:discord.com")
                .build(),
            config,
        }
    }

    pub fn platform(&self) -> &'static str {
        "discord"
    }

    pub fn config(&self) -> &DiscordBotConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    pub fn command_prefix(&self) -> &str {
        if self.config.command_prefix.is_empty() {
            "!"
        } else {
            &self.config.command_prefix
        }
    }
}

#[async_trait]
impl Plugin for DiscordBot {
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
        let bot = DiscordBot::new(DiscordBotConfig::default());
        assert_eq!(bot.manifest().id, "bot.discord");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(bot.platform(), "discord");
    }

    #[test]
    fn token_controls_configuration_and_prefix_defaults() {
        let bot = DiscordBot::new(DiscordBotConfig::default());
        assert!(!bot.is_configured());
        assert_eq!(bot.command_prefix(), "!");
        let bot = DiscordBot::new(DiscordBotConfig {
            bot_token: "token".into(),
            allowed_channel_ids: vec!["123".into()],
            command_prefix: "/".into(),
        });
        assert!(bot.is_configured());
        assert_eq!(bot.command_prefix(), "/");
    }
}
