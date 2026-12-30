//! Discord 机器人平台插件。
//!
//! 实现 Discord Gateway 长连接协议（HELLO / IDENTIFY / HEARTBEAT / DISPATCH）、
//! `MESSAGE_CREATE` 事件解析，以及通过 REST API 发送回复。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bot_core::ws::WebSocketConnection;
use bot_core::{BotConnection, BotError, BotMessage, BotPlatform, BotReply};
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_http::HttpClient;
use serde_json::{json, Value};

pub const PLATFORM_ID: &str = "discord";
pub const PLATFORM_MANIFEST_ID: &str = "bot.discord";
pub const DEFAULT_API_BASE: &str = "https://discord.com/api/v10";
/// GUILDS | GUILD_MESSAGES | DIRECT_MESSAGES | MESSAGE_CONTENT.
const GATEWAY_INTENTS: u64 = (1 << 0) | (1 << 9) | (1 << 12) | (1 << 15);
const MAX_MESSAGE_CHARS: usize = 2000;

/// Discord 机器人平台配置。
#[derive(Debug, Clone)]
pub struct DiscordBotConfig {
    /// Bot Token（`DISCORD_BOT_TOKEN`）。
    pub bot_token: String,
    /// 允许响应的频道 ID 白名单（`DISCORD_MAIN_CHANNEL_ID`）；为空表示全部频道。
    pub allowed_channel_ids: Vec<String>,
    /// 命令前缀，默认 `!`。
    pub command_prefix: String,
    /// Discord REST API 根地址，默认 `https://discord.com/api/v10`。
    pub api_base: String,
}

impl Default for DiscordBotConfig {
    fn default() -> Self {
        Self {
            bot_token: String::new(),
            allowed_channel_ids: Vec::new(),
            command_prefix: "!".into(),
            api_base: DEFAULT_API_BASE.into(),
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

impl DiscordBotConfig {
    pub fn from_env() -> Self {
        let allowed_channel_ids = env("DISCORD_MAIN_CHANNEL_ID")
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            bot_token: env("DISCORD_BOT_TOKEN").unwrap_or_default(),
            allowed_channel_ids,
            command_prefix: env("DISCORD_COMMAND_PREFIX").unwrap_or_else(|| "!".into()),
            api_base: env("DISCORD_API_BASE").unwrap_or_else(|| DEFAULT_API_BASE.into()),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.bot_token.trim().is_empty() && !self.api_base.trim().is_empty()
    }
}

/// Discord 机器人平台插件。
#[derive(Clone)]
pub struct DiscordBot {
    manifest: PluginManifest,
    config: DiscordBotConfig,
    transport: Arc<dyn HttpClient>,
}

impl DiscordBot {
    pub fn new(config: DiscordBotConfig, transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.discord")
                .name("Discord 机器人")
                .description("Discord Gateway 机器人平台")
                .provides("bot.platform")
                .capability("network.http:discord.com")
                .build(),
            config,
            transport,
        }
    }

    pub fn platform(&self) -> &'static str {
        PLATFORM_ID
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

    fn gateway_url(&self) -> Result<String, BotError> {
        let url = format!(
            "{}/gateway/bot",
            self.config.api_base.trim_end_matches('/')
        );
        let auth = format!("Bot {}", self.config.bot_token);
        let response = self
            .transport
            .send_with_headers(
                "GET",
                &url,
                &[
                    ("Authorization", auth.as_str()),
                    ("Content-Type", "application/json"),
                ],
                None,
            )
            .map_err(BotError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::Upstream(format!(
                "discord gateway lookup failed: HTTP {}",
                response.status
            )));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        value
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| BotError::InvalidEvent("discord gateway response missing url".into()))
    }

    /// Builds the authenticated Gateway WebSocket URL from `/gateway/bot`.
    pub fn gateway_ws_url(&self) -> Result<String, BotError> {
        let base = self.gateway_url()?;
        Ok(format!(
            "{}/?v=10&encoding=json",
            base.trim_end_matches('/'),
        ))
    }
}

#[async_trait]
impl BotPlatform for DiscordBot {
    fn id(&self) -> &str {
        PLATFORM_ID
    }

    fn manifest_id(&self) -> &str {
        PLATFORM_MANIFEST_ID
    }

    fn display_name(&self) -> &str {
        "Discord 机器人"
    }

    fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError> {
        if !self.config.is_configured() {
            return Err(BotError::NotConfigured(PLATFORM_ID.into()));
        }
        let ws_url = self.gateway_ws_url()?;
        let ws = WebSocketConnection::connect(&ws_url).await?;
        Ok(Box::new(DiscordGatewayConnection::new(
            Box::new(ws),
            self.config.bot_token.clone(),
        )))
    }

    fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError> {
        parse_discord_event(&self.config, event)
    }

    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
        let payload = build_discord_reply(reply);
        let url = format!(
            "{}/channels/{}/messages",
            self.config.api_base.trim_end_matches('/'),
            reply.chat_id.trim()
        );
        let body = serde_json::to_string(&payload)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        let auth = format!("Bot {}", self.config.bot_token);
        let response = self
            .transport
            .send_with_headers(
                "POST",
                &url,
                &[
                    ("Authorization", auth.as_str()),
                    ("Content-Type", "application/json"),
                ],
                Some(&body),
            )
            .map_err(BotError::Transport)?;
        if (200..300).contains(&response.status) {
            Ok(())
        } else {
            Err(BotError::Upstream(format!(
                "discord reply failed: HTTP {}: {}",
                response.status,
                truncate_chars(response.body.trim(), 200)
            )))
        }
    }
}

#[async_trait]
impl Plugin for DiscordBot {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars().take(limit).collect()
}

fn parse_discord_event(
    config: &DiscordBotConfig,
    event: &Value,
) -> Result<Option<BotMessage>, BotError> {
    // Accept either a Gateway DISPATCH envelope (`{"t": ..., "d": ...}`) or a
    // raw message object.
    let payload = match event.get("t") {
        Some(t) => {
            if t.as_str() != Some("MESSAGE_CREATE") {
                return Ok(None);
            }
            event.get("d").cloned().unwrap_or(Value::Null)
        }
        None => event.clone(),
    };
    let Some(object) = payload.as_object() else {
        return Ok(None);
    };
    if object
        .get("author")
        .and_then(|author| author.get("bot"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let chat_id = object
        .get("channel_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if chat_id.is_empty() {
        return Ok(None);
    }
    if !config.allowed_channel_ids.is_empty()
        && !config.allowed_channel_ids.iter().any(|id| id == &chat_id)
    {
        return Ok(None);
    }
    let content = object
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let prefix = if config.command_prefix.is_empty() {
        "!"
    } else {
        config.command_prefix.as_str()
    };
    let mut text = content.trim().to_owned();
    if prefix != "/" {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = format!("/{}", rest.trim_start());
        }
    }
    if text.is_empty() {
        return Ok(None);
    }
    let message_id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_id = object
        .get("author")
        .and_then(|author| author.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chat_type = if object.get("guild_id").and_then(Value::as_str).is_some() {
        "channel"
    } else {
        "direct"
    };
    let mentioned = object
        .get("mentions")
        .and_then(Value::as_array)
        .map(|mentions| !mentions.is_empty())
        .unwrap_or(false)
        || content.contains("<@");
    Ok(Some(BotMessage {
        platform: PLATFORM_ID.into(),
        chat_id,
        chat_type: chat_type.into(),
        user_id,
        text,
        message_id,
        mentioned,
    }))
}

pub fn build_discord_reply(reply: &BotReply) -> Value {
    let mut payload = json!({
        "content": truncate_chars(&reply.text, MAX_MESSAGE_CHARS),
        "allowed_mentions": {"parse": []},
    });
    if let Some(message_id) = reply
        .reply_to
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        payload["message_reference"] = json!({"message_id": message_id});
    }
    payload
}

/// Wraps the Gateway WebSocket: handles HELLO/IDENTIFY, heartbeats and only
/// surfaces DISPATCH frames to the dispatcher.
struct DiscordGatewayConnection {
    inner: Box<dyn BotConnection>,
    token: String,
    heartbeat_interval: Option<Duration>,
    last_seq: Option<u64>,
    identified: bool,
}

impl DiscordGatewayConnection {
    fn new(inner: Box<dyn BotConnection>, token: String) -> Self {
        Self {
            inner,
            token,
            heartbeat_interval: None,
            last_seq: None,
            identified: false,
        }
    }
}

#[async_trait]
impl BotConnection for DiscordGatewayConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        loop {
            let frame = match self.heartbeat_interval {
                Some(interval) if self.identified => {
                    match tokio::time::timeout(interval, self.inner.next_event()).await {
                        Ok(result) => result?,
                        Err(_) => {
                            self.inner
                                .send_event(&json!({"op": 1, "d": self.last_seq}))
                                .await?;
                            continue;
                        }
                    }
                }
                _ => self.inner.next_event().await?,
            };
            let Some(frame) = frame else {
                return Ok(None);
            };
            if let Some(seq) = frame.get("s").and_then(Value::as_u64) {
                self.last_seq = Some(seq);
            }
            let op = frame.get("op").and_then(Value::as_u64).unwrap_or(u64::MAX);
            match op {
                10 => {
                    let interval_ms = frame
                        .get("d")
                        .and_then(|d| d.get("heartbeat_interval"))
                        .and_then(Value::as_u64)
                        .unwrap_or(41_250);
                    self.heartbeat_interval =
                        Some(Duration::from_millis(interval_ms.max(1_000)));
                    if !self.identified {
                        let identify = json!({
                            "op": 2,
                            "d": {
                                "token": self.token,
                                "intents": GATEWAY_INTENTS,
                                "properties": {
                                    "os": "linux",
                                    "browser": "dsa",
                                    "device": "dsa"
                                }
                            }
                        });
                        self.inner.send_event(&identify).await?;
                        self.identified = true;
                    }
                }
                1 => {
                    self.inner
                        .send_event(&json!({"op": 1, "d": self.last_seq}))
                        .await?;
                }
                0 => {
                    let t = frame.get("t").and_then(Value::as_str).unwrap_or_default();
                    let d = frame.get("d").cloned().unwrap_or(Value::Null);
                    return Ok(Some(json!({"t": t, "d": d})));
                }
                _ => {}
            }
        }
    }

    async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
        self.inner.send_event(payload).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    fn response(status: u16, body: &str) -> FixtureResponse {
        FixtureResponse {
            status,
            headers: HashMap::new(),
            body: body.into(),
        }
    }

    struct ScriptedConnection {
        inbound: VecDeque<Value>,
        sent: Arc<Mutex<Vec<Value>>>,
    }

    #[async_trait]
    impl BotConnection for ScriptedConnection {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            Ok(self.inbound.pop_front())
        }

        async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
            self.sent.lock().unwrap().push(payload.clone());
            Ok(())
        }
    }

    #[test]
    fn manifest_declares_bot_platform() {
        let bot = DiscordBot::new(
            DiscordBotConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        assert_eq!(bot.manifest().id, "bot.discord");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(BotPlatform::id(&bot), "discord");
    }

    #[test]
    fn token_controls_configuration_and_prefix_defaults() {
        let bot = DiscordBot::new(
            DiscordBotConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        assert!(!bot.is_configured());
        assert_eq!(bot.command_prefix(), "!");
        let bot = DiscordBot::new(
            DiscordBotConfig {
                bot_token: "token".into(),
                allowed_channel_ids: vec!["123".into()],
                command_prefix: "/".into(),
                api_base: DEFAULT_API_BASE.into(),
            },
            Arc::new(FixtureTransport::default()),
        );
        assert!(bot.is_configured());
        assert_eq!(bot.command_prefix(), "/");
    }

    #[test]
    fn parses_message_create_and_filters_bots_and_channels() {
        let config = DiscordBotConfig {
            bot_token: "token".into(),
            allowed_channel_ids: vec!["chan-1".into()],
            command_prefix: "!".into(),
            api_base: DEFAULT_API_BASE.into(),
        };
        let event = json!({
            "t": "MESSAGE_CREATE",
            "d": {
                "id": "msg-1",
                "channel_id": "chan-1",
                "guild_id": "guild-1",
                "content": "!quote 600519",
                "author": {"id": "user-1", "bot": false},
                "mentions": [{"id": "bot-1"}]
            }
        });
        let message = parse_discord_event(&config, &event).unwrap().unwrap();
        assert_eq!(message.platform, "discord");
        assert_eq!(message.chat_id, "chan-1");
        assert_eq!(message.chat_type, "channel");
        assert_eq!(message.user_id, "user-1");
        assert_eq!(message.text, "/quote 600519");
        assert_eq!(message.message_id, "msg-1");
        assert!(message.mentioned);

        let bot_author = json!({
            "t": "MESSAGE_CREATE",
            "d": {"id": "m", "channel_id": "chan-1", "content": "hi", "author": {"id": "b", "bot": true}}
        });
        assert!(parse_discord_event(&config, &bot_author).unwrap().is_none());

        let other_channel = json!({
            "t": "MESSAGE_CREATE",
            "d": {"id": "m", "channel_id": "chan-2", "content": "hi", "author": {"id": "u"}}
        });
        assert!(parse_discord_event(&config, &other_channel).unwrap().is_none());

        let other_event = json!({"t": "TYPING_START", "d": {}});
        assert!(parse_discord_event(&config, &other_event).unwrap().is_none());
    }

    #[test]
    fn builds_reply_payload_with_reference() {
        let reply = BotReply::text("chan-1", "hello").with_reply_to(Some("msg-1".into()));
        let payload = build_discord_reply(&reply);
        assert_eq!(payload["content"], "hello");
        assert_eq!(payload["message_reference"]["message_id"], "msg-1");
    }

    #[tokio::test]
    async fn send_reply_posts_to_discord_api() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://discord.test/api/v10/channels/chan-1/messages",
            response(200, "{}"),
        );
        let bot = DiscordBot::new(
            DiscordBotConfig {
                bot_token: "token".into(),
                allowed_channel_ids: Vec::new(),
                command_prefix: "!".into(),
                api_base: "https://discord.test/api/v10".into(),
            },
            transport,
        );
        let reply = BotReply::text("chan-1", "pong");
        assert!(BotPlatform::send_reply(&bot, &reply).await.is_ok());

        let failing = DiscordBot::new(
            DiscordBotConfig {
                bot_token: "token".into(),
                allowed_channel_ids: Vec::new(),
                command_prefix: "!".into(),
                api_base: "https://discord.test/api/v10".into(),
            },
            Arc::new(FixtureTransport::default()),
        );
        assert!(matches!(
            BotPlatform::send_reply(&failing, &reply).await,
            Err(BotError::Transport(_))
        ));
    }

    #[tokio::test]
    async fn gateway_handshake_sends_identify_and_returns_dispatch() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let inner = ScriptedConnection {
            inbound: VecDeque::from([
                json!({"op": 10, "d": {"heartbeat_interval": 30000}}),
                json!({"op": 0, "s": 7, "t": "MESSAGE_CREATE", "d": {"id": "m1"}}),
            ]),
            sent: sent.clone(),
        };
        let mut gateway = DiscordGatewayConnection::new(Box::new(inner), "secret".into());
        let event = gateway.next_event().await.unwrap().unwrap();
        assert_eq!(event["t"], "MESSAGE_CREATE");
        assert_eq!(event["d"]["id"], "m1");
        let sent = sent.lock().unwrap();
        let identify = sent
            .iter()
            .find(|frame| frame["op"] == 2)
            .expect("IDENTIFY frame sent after HELLO");
        assert_eq!(identify["d"]["token"], "secret");
    }

    #[tokio::test]
    async fn gateway_ws_url_uses_gateway_bot_endpoint() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "GET https://discord.test/api/v10/gateway/bot",
            response(200, r#"{"url":"wss://gateway.discord.gg"}"#),
        );
        let bot = DiscordBot::new(
            DiscordBotConfig {
                bot_token: "token".into(),
                allowed_channel_ids: Vec::new(),
                command_prefix: "!".into(),
                api_base: "https://discord.test/api/v10".into(),
            },
            transport,
        );
        assert_eq!(
            bot.gateway_ws_url().unwrap(),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );
    }
}
