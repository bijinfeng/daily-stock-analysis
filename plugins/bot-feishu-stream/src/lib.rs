//! 飞书长连接（Stream）机器人平台插件。
//!
//! 通过飞书开放平台的长连接接收 `im.message.receive_v1` 事件：
//! 使用 App ID / App Secret 获取 tenant_access_token 并换取 WebSocket
//! endpoint，解析事件 JSON，并通过 IM API 回复消息。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bot_core::ws::{WebSocketConnection, WebSocketFrame};

mod codec;
use bot_core::{BotConnection, BotError, BotMessage, BotPlatform, BotReply};
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_http::HttpClient;
use serde_json::{Value, json};

pub const PLATFORM_ID: &str = "feishu_stream";
pub const PLATFORM_MANIFEST_ID: &str = "bot.feishu_stream";
pub const DEFAULT_DOMAIN: &str = "https://open.feishu.cn";

/// 飞书长连接机器人配置。
#[derive(Debug, Clone)]
pub struct FeishuStreamConfig {
    /// 应用 App ID，来自 `FEISHU_APP_ID`。
    pub app_id: String,
    /// 应用 App Secret，来自 `FEISHU_APP_SECRET`。
    pub app_secret: String,
    /// 事件加密密钥（Encrypt Key），可选。
    pub encrypt_key: Option<String>,
    /// 事件校验 Token，可选。
    pub verification_token: Option<String>,
    /// 开放平台域名，来自 `FEISHU_DOMAIN`，默认 `https://open.feishu.cn`。
    pub domain: String,
    /// 是否启用 Stream 长连接，来自 `FEISHU_STREAM_ENABLED`，默认开启。
    pub stream_enabled: bool,
    /// 默认回复会话 ID，来自 `FEISHU_CHAT_ID`（可选）。
    pub chat_id: Option<String>,
}

impl Default for FeishuStreamConfig {
    fn default() -> Self {
        Self {
            app_id: String::new(),
            app_secret: String::new(),
            encrypt_key: None,
            verification_token: None,
            domain: DEFAULT_DOMAIN.into(),
            stream_enabled: true,
            chat_id: None,
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn env_bool(name: &str, default: bool) -> bool {
    match env(name) {
        Some(raw) => matches!(
            raw.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        None => default,
    }
}

fn normalize_domain(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    }
}

impl FeishuStreamConfig {
    pub fn from_env() -> Self {
        Self {
            app_id: env("FEISHU_APP_ID").unwrap_or_default(),
            app_secret: env("FEISHU_APP_SECRET").unwrap_or_default(),
            encrypt_key: env("FEISHU_ENCRYPT_KEY"),
            verification_token: env("FEISHU_VERIFICATION_TOKEN"),
            domain: env("FEISHU_DOMAIN")
                .map(|domain| normalize_domain(&domain))
                .unwrap_or_else(|| DEFAULT_DOMAIN.into()),
            stream_enabled: env_bool("FEISHU_STREAM_ENABLED", true),
            chat_id: env("FEISHU_CHAT_ID"),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.app_id.trim().is_empty() && !self.app_secret.trim().is_empty() && self.stream_enabled
    }
}

#[derive(Debug, Clone)]
struct CachedToken {
    token: String,
    expires_at: Instant,
}

/// 飞书长连接机器人平台插件。
#[derive(Clone)]
pub struct FeishuStreamBot {
    manifest: PluginManifest,
    config: FeishuStreamConfig,
    transport: Arc<dyn HttpClient>,
    token: Arc<Mutex<Option<CachedToken>>>,
}

impl FeishuStreamBot {
    pub fn new(config: FeishuStreamConfig, transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.feishu_stream")
                .name("飞书机器人")
                .description("飞书长连接 (Stream) 机器人平台")
                .provides("bot.platform")
                .capability("network.http:open.feishu.cn")
                .build(),
            config,
            transport,
            token: Arc::new(Mutex::new(None)),
        }
    }

    pub fn platform(&self) -> &'static str {
        PLATFORM_ID
    }

    pub fn config(&self) -> &FeishuStreamConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    /// Fetches (and caches) the tenant access token.
    pub fn tenant_access_token(&self) -> Result<String, BotError> {
        if let Some(cached) = self.token.lock().unwrap().as_ref() {
            if cached.expires_at > Instant::now() {
                return Ok(cached.token.clone());
            }
        }
        let url = format!(
            "{}/open-apis/auth/v3/tenant_access_token/internal",
            self.config.domain.trim_end_matches('/')
        );
        let body = json!({
            "app_id": self.config.app_id,
            "app_secret": self.config.app_secret,
        })
        .to_string();
        let response = self
            .transport
            .send_with_headers(
                "POST",
                &url,
                &[("Content-Type", "application/json")],
                Some(&body),
            )
            .map_err(BotError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::Upstream(format!(
                "feishu token request failed: HTTP {}",
                response.status
            )));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        if let Some(code) = value.get("code").and_then(Value::as_i64) {
            if code != 0 {
                return Err(BotError::Upstream(format!(
                    "feishu token rejected: code {code}"
                )));
            }
        }
        let token = value
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                BotError::InvalidEvent("feishu token response missing tenant_access_token".into())
            })?
            .to_owned();
        let expire = value.get("expire").and_then(Value::as_u64).unwrap_or(7200);
        let ttl = Duration::from_secs(expire.saturating_sub(60).max(1));
        *self.token.lock().unwrap() = Some(CachedToken {
            token: token.clone(),
            expires_at: Instant::now() + ttl,
        });
        Ok(token)
    }

    /// Resolves the long-connection WebSocket URL via `/callback/ws/endpoint`.
    pub fn stream_ws_url(&self) -> Result<String, BotError> {
        self.stream_endpoint().map(|(url, _)| url)
    }

    fn stream_endpoint(&self) -> Result<(String, Duration), BotError> {
        let url = format!(
            "{}/callback/ws/endpoint",
            self.config.domain.trim_end_matches('/')
        );
        let body = json!({
            "AppID": self.config.app_id,
            "AppSecret": self.config.app_secret,
        })
        .to_string();
        let response = self
            .transport
            .send_with_headers(
                "POST",
                &url,
                &[("Content-Type", "application/json")],
                Some(&body),
            )
            .map_err(BotError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::Upstream(format!(
                "feishu ws endpoint request failed: HTTP {}",
                response.status
            )));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        if let Some(code) = value.get("code").and_then(Value::as_i64) {
            if code != 0 {
                return Err(BotError::Upstream(format!(
                    "feishu ws endpoint rejected: code {code}"
                )));
            }
        }
        let ws_url = value
            .get("data")
            .and_then(|data| data.get("URL"))
            .or_else(|| value.get("URL"))
            .or_else(|| value.get("url"))
            .and_then(Value::as_str)
            .filter(|url| !url.trim().is_empty())
            .ok_or_else(|| {
                BotError::InvalidEvent("feishu ws endpoint response missing URL".into())
            })?;
        let ping_interval = codec::ping_interval(
            value
                .get("data")
                .and_then(|data| data.get("ClientConfig"))
                .and_then(|config| config.get("PingInterval")),
        )?
        .unwrap_or(Duration::from_secs(120));
        Ok((ws_url.trim().to_owned(), ping_interval))
    }

    fn post_message(&self, url: &str, payload: &Value) -> Result<(), BotError> {
        let token = self.tenant_access_token()?;
        let auth = format!("Bearer {token}");
        let body = payload.to_string();
        let response = self
            .transport
            .send_with_headers(
                "POST",
                url,
                &[
                    ("Authorization", auth.as_str()),
                    ("Content-Type", "application/json"),
                ],
                Some(&body),
            )
            .map_err(BotError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::Upstream(format!(
                "feishu reply failed: HTTP {}",
                response.status
            )));
        }
        if let Ok(value) = serde_json::from_str::<Value>(&response.body) {
            if let Some(code) = value.get("code").and_then(Value::as_i64) {
                if code != 0 {
                    return Err(BotError::Upstream(format!(
                        "feishu reply rejected: code {code}"
                    )));
                }
            }
        }
        Ok(())
    }
}

pub fn build_feishu_reply(reply: &BotReply) -> Value {
    json!({
        "msg_type": "text",
        "content": json!({"text": reply.text}).to_string(),
    })
}

#[async_trait]
impl BotPlatform for FeishuStreamBot {
    fn id(&self) -> &str {
        PLATFORM_ID
    }

    fn manifest_id(&self) -> &str {
        PLATFORM_MANIFEST_ID
    }

    fn display_name(&self) -> &str {
        "飞书机器人"
    }

    fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError> {
        if !self.config.is_configured() {
            return Err(BotError::NotConfigured(PLATFORM_ID.into()));
        }
        let (ws_url, ping_interval) = self.stream_endpoint()?;
        let service_id = feishu_service_id(&ws_url)?;
        let ws = WebSocketConnection::connect(&ws_url).await?;
        Ok(Box::new(FeishuConnection::new(
            ws,
            service_id,
            ping_interval,
        )))
    }

    fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError> {
        parse_feishu_event(event)
    }

    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
        let payload = build_feishu_reply(reply);
        let domain = self.config.domain.trim_end_matches('/');
        if let Some(message_id) = reply
            .reply_to
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let url = format!("{domain}/open-apis/im/v1/messages/{message_id}/reply");
            return self.post_message(&url, &payload);
        }
        let chat_id = if reply.chat_id.trim().is_empty() {
            self.config.chat_id.clone().unwrap_or_default()
        } else {
            reply.chat_id.trim().to_owned()
        };
        if chat_id.is_empty() {
            return Err(BotError::Unavailable(
                "feishu reply needs a chat_id or FEISHU_CHAT_ID".into(),
            ));
        }
        let url = format!("{domain}/open-apis/im/v1/messages?receive_id_type=chat_id");
        let mut body = payload;
        body["receive_id"] = json!(chat_id);
        self.post_message(&url, &body)
    }
}

#[async_trait]
impl Plugin for FeishuStreamBot {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

fn parse_feishu_event(event: &Value) -> Result<Option<BotMessage>, BotError> {
    if event.get("type").and_then(Value::as_str) == Some("url_verification") {
        return Ok(None);
    }
    if let Some(event_type) = event
        .get("header")
        .and_then(|header| header.get("event_type"))
        .and_then(Value::as_str)
    {
        if event_type != "im.message.receive_v1" {
            return Ok(None);
        }
    }
    let body = event.get("event").unwrap_or(event);
    let message = body.get("message").unwrap_or(&Value::Null);
    let chat_id = message
        .get("chat_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if chat_id.is_empty() {
        return Ok(None);
    }
    let message_type = message
        .get("message_type")
        .and_then(Value::as_str)
        .unwrap_or("text");
    if message_type != "text" {
        return Ok(None);
    }
    let raw_content = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let content: Value =
        serde_json::from_str(raw_content).unwrap_or_else(|_| json!({"text": raw_content}));
    let mut text = content
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(mentions) = message.get("mentions").and_then(Value::as_array) {
        for mention in mentions {
            if let Some(key) = mention.get("key").and_then(Value::as_str) {
                text = text.replace(key, "");
            }
        }
    }
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Ok(None);
    }
    let message_id = message
        .get("message_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_id = body
        .get("sender")
        .and_then(|sender| sender.get("sender_id"))
        .and_then(|ids| ids.get("open_id").or_else(|| ids.get("user_id")))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chat_type = match message.get("chat_type").and_then(Value::as_str) {
        Some("p2p") => "direct",
        _ => "group",
    };
    let mentioned = message
        .get("mentions")
        .and_then(Value::as_array)
        .map(|mentions| !mentions.is_empty())
        .unwrap_or(false);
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

fn feishu_service_id(url: &str) -> Result<u32, BotError> {
    let mut ids = url
        .split_once('?')
        .map(|(_, query)| query.split('#').next().unwrap_or(query))
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter_map(|pair| pair.split_once('='))
        .filter(|(key, _)| *key == "service_id");
    let value = ids
        .next()
        .and_then(|(_, value)| value.parse::<u32>().ok())
        .filter(|value| *value <= i32::MAX as u32);
    if ids.next().is_some() {
        return Err(BotError::InvalidEvent("duplicate feishu service_id".into()));
    }
    value.ok_or_else(|| BotError::InvalidEvent("missing or invalid feishu service_id".into()))
}

/// Production pbbp2 connection. ACK is quick JSON acceptance, not a promise
/// that the downstream dispatcher has committed a business operation.
struct FeishuConnection {
    events: tokio::sync::mpsc::Receiver<Result<Value, BotError>>,
    commands: tokio::sync::mpsc::Sender<ControlRequest>,
    task: tokio::task::JoinHandle<()>,
}
type ControlRequest = (Value, tokio::sync::oneshot::Sender<Result<(), BotError>>);
impl FeishuConnection {
    fn new(inner: WebSocketConnection, service_id: u32, ping_interval: Duration) -> Self {
        let (events_tx, events) = tokio::sync::mpsc::channel(32);
        let (commands, commands_rx) = tokio::sync::mpsc::channel(8);
        let transport = FeishuTransport {
            inner,
            codec: codec::Codec::default(),
            service_id,
            ping_interval,
            next_ping: tokio::time::Instant::now(),
        };
        let task = tokio::spawn(async move {
            if let Err(error) = transport.run(&events_tx, commands_rx).await {
                let _ = events_tx.send(Err(error)).await;
            }
        });
        Self {
            events,
            commands,
            task,
        }
    }
}
impl Drop for FeishuConnection {
    fn drop(&mut self) {
        self.task.abort();
    }
}
#[async_trait]
impl BotConnection for FeishuConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        self.events.recv().await.transpose()
    }
    async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.commands
            .send((payload.clone(), tx))
            .await
            .map_err(|_| BotError::Transport("feishu connection closed".into()))?;
        rx.await
            .map_err(|_| BotError::Transport("feishu connection closed".into()))?
    }
}

// Own the socket in one task: heartbeats and quick ACKs must keep flowing while
// the outer runner awaits a business callback. The bounded queue is acceptance,
// not durable business delivery; overflow closes the socket without ACKing it.
struct FeishuTransport {
    inner: WebSocketConnection,
    codec: codec::Codec,
    service_id: u32,
    ping_interval: Duration,
    next_ping: tokio::time::Instant,
}
impl FeishuTransport {
    async fn run(
        mut self,
        events: &tokio::sync::mpsc::Sender<Result<Value, BotError>>,
        mut commands: tokio::sync::mpsc::Receiver<ControlRequest>,
    ) -> Result<(), BotError> {
        loop {
            // A due heartbeat is sent before reading more input so a busy
            // event stream cannot starve the protocol heartbeat.
            if tokio::time::Instant::now() >= self.next_ping {
                self.inner
                    .send_frame(WebSocketFrame::Binary(codec::ping(self.service_id)))
                    .await?;
                self.next_ping = tokio::time::Instant::now() + self.ping_interval;
            }
            let frame = tokio::select! {
                frame = self.inner.next_frame() => frame?,
                _ = tokio::time::sleep_until(self.next_ping) => continue,
                command = commands.recv() => {
                    match command {
                        Some((payload, response)) => { let _ = response.send(self.inner.send_event(&payload).await); }
                        None => return Ok(()),
                    }
                    continue;
                }
            };
            match frame {
                None => return Ok(()),
                Some(WebSocketFrame::Text(text)) => {
                    let value = serde_json::from_str(&text)
                        .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
                    events.try_send(Ok(value)).map_err(|_| {
                        BotError::Unavailable(
                            "feishu accepted-event queue is full or closed".into(),
                        )
                    })?;
                }
                Some(WebSocketFrame::Binary(bytes)) => {
                    match self.codec.receive(&bytes, Instant::now())? {
                        codec::Incoming::Pending => {}
                        codec::Incoming::Control(interval) => {
                            if let Some(interval) = interval {
                                self.ping_interval = interval;
                                self.next_ping = tokio::time::Instant::now() + interval;
                            }
                        }
                        codec::Incoming::Event { value, ack } => {
                            let permit = if value.is_some() {
                                Some(events.try_reserve().map_err(|_| {
                                    BotError::Unavailable(
                                        "feishu accepted-event queue is full or closed".into(),
                                    )
                                })?)
                            } else {
                                None
                            };
                            self.inner.send_frame(WebSocketFrame::Binary(ack)).await?;
                            if let (Some(value), Some(permit)) = (value, permit) {
                                permit.send(Ok(value));
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod transport_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use std::collections::HashMap;

    fn response(status: u16, body: &str) -> FixtureResponse {
        FixtureResponse {
            status,
            headers: HashMap::new(),
            body: body.into(),
        }
    }

    fn configured_bot(transport: Arc<FixtureTransport>) -> FeishuStreamBot {
        FeishuStreamBot::new(
            FeishuStreamConfig {
                app_id: "cli_xxx".into(),
                app_secret: "secret".into(),
                encrypt_key: None,
                verification_token: None,
                domain: "https://open.feishu.test".into(),
                stream_enabled: true,
                chat_id: Some("oc_default".into()),
            },
            transport,
        )
    }

    #[test]
    fn manifest_declares_bot_platform() {
        let bot = FeishuStreamBot::new(
            FeishuStreamConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        assert_eq!(bot.manifest().id, "bot.feishu_stream");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(BotPlatform::id(&bot), "feishu_stream");
    }

    #[test]
    fn config_requires_app_credentials_and_stream_flag() {
        let bot = FeishuStreamBot::new(
            FeishuStreamConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        assert!(!bot.is_configured());
        let bot = configured_bot(Arc::new(FixtureTransport::default()));
        assert!(bot.is_configured());
        let disabled = FeishuStreamBot::new(
            FeishuStreamConfig {
                app_id: "cli_xxx".into(),
                app_secret: "secret".into(),
                stream_enabled: false,
                ..Default::default()
            },
            Arc::new(FixtureTransport::default()),
        );
        assert!(!disabled.is_configured());
    }

    #[test]
    fn parses_message_receive_event_and_strips_mentions() {
        let event = json!({
            "schema": "2.0",
            "header": {"event_type": "im.message.receive_v1"},
            "event": {
                "sender": {"sender_id": {"open_id": "ou_1"}},
                "message": {
                    "message_id": "om_1",
                    "chat_id": "oc_1",
                    "chat_type": "group",
                    "message_type": "text",
                    "content": "{\"text\":\"@_user_1 /quote 600519\"}",
                    "mentions": [{"key": "@_user_1"}]
                }
            }
        });
        let message = parse_feishu_event(&event).unwrap().unwrap();
        assert_eq!(message.platform, "feishu_stream");
        assert_eq!(message.chat_id, "oc_1");
        assert_eq!(message.chat_type, "group");
        assert_eq!(message.user_id, "ou_1");
        assert_eq!(message.text, "/quote 600519");
        assert_eq!(message.message_id, "om_1");
        assert!(message.mentioned);

        let ignored = json!({"header": {"event_type": "im.chat.updated_v1"}, "event": {}});
        assert!(parse_feishu_event(&ignored).unwrap().is_none());
        let challenge = json!({"type": "url_verification", "challenge": "abc"});
        assert!(parse_feishu_event(&challenge).unwrap().is_none());
    }

    #[test]
    fn builds_reply_payload() {
        let payload = build_feishu_reply(&BotReply::text("oc_1", "pong"));
        assert_eq!(payload["msg_type"], "text");
        let content: Value = serde_json::from_str(payload["content"].as_str().unwrap()).unwrap();
        assert_eq!(content["text"], "pong");
    }

    #[tokio::test]
    async fn fetches_token_and_sends_reply_via_reply_endpoint() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://open.feishu.test/open-apis/auth/v3/tenant_access_token/internal",
            response(
                200,
                r#"{"code":0,"msg":"ok","tenant_access_token":"t-1","expire":7200}"#,
            ),
        );
        transport.add(
            "POST https://open.feishu.test/open-apis/im/v1/messages/om_1/reply",
            response(200, r#"{"code":0,"msg":"success"}"#),
        );
        let bot = configured_bot(transport);
        assert_eq!(bot.tenant_access_token().unwrap(), "t-1");
        let reply = BotReply::text("oc_1", "pong").with_reply_to(Some("om_1".into()));
        assert!(BotPlatform::send_reply(&bot, &reply).await.is_ok());
    }

    #[tokio::test]
    async fn sends_reply_to_chat_when_no_reply_id() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://open.feishu.test/open-apis/auth/v3/tenant_access_token/internal",
            response(
                200,
                r#"{"code":0,"tenant_access_token":"t-1","expire":7200}"#,
            ),
        );
        transport.add(
            "POST https://open.feishu.test/open-apis/im/v1/messages?receive_id_type=chat_id",
            response(200, r#"{"code":0}"#),
        );
        let bot = configured_bot(transport);
        let reply = BotReply::text("", "pong");
        assert!(BotPlatform::send_reply(&bot, &reply).await.is_ok());
    }

    #[test]
    fn service_id_is_required_unambiguous_and_schema_bounded() {
        assert_eq!(feishu_service_id("ws://localhost/?service_id=7"), Ok(7));
        for url in [
            "ws://localhost/",
            "ws://localhost/?service_id=",
            "ws://localhost/?service_id=-1",
            "ws://localhost/?service_id=2147483648",
            "ws://localhost/?service_id=7&service_id=8",
        ] {
            assert!(feishu_service_id(url).is_err(), "{url}");
        }
    }

    #[test]
    fn endpoint_ping_interval_is_consumed_in_seconds() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add("POST https://open.feishu.test/callback/ws/endpoint", response(200,
            r#"{"code":0,"data":{"URL":"ws://localhost/?service_id=7","ClientConfig":{"PingInterval":3}}}"#));
        assert_eq!(
            configured_bot(transport).stream_endpoint().unwrap().1,
            Duration::from_secs(3)
        );
        let transport = Arc::new(FixtureTransport::default());
        transport.add("POST https://open.feishu.test/callback/ws/endpoint", response(200,
            r#"{"code":0,"data":{"URL":"ws://localhost/?service_id=7","ClientConfig":{"PingInterval":0}}}"#));
        assert!(configured_bot(transport).stream_endpoint().is_err());
    }

    #[tokio::test]
    async fn resolves_ws_endpoint() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://open.feishu.test/callback/ws/endpoint",
            response(
                200,
                r#"{"code":0,"data":{"URL":"wss://ws.feishu.test/conn"}}"#,
            ),
        );
        let bot = configured_bot(transport);
        assert_eq!(bot.stream_ws_url().unwrap(), "wss://ws.feishu.test/conn");
    }
}
