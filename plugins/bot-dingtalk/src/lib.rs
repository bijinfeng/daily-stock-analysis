//! 钉钉 Stream 机器人平台插件。
//!
//! 通过钉钉开放平台的 Stream 模式长连接接收群消息与 @ 机器人事件：
//! 使用 AppKey/AppSecret 换取连接 endpoint + ticket，解析 CALLBACK 帧并回执，
//! 回复优先走回调携带的 `sessionWebhook`，也支持机器人 OpenAPI 兜底发送。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bot_core::ws::WebSocketConnection;
use bot_core::{BotConnection, BotError, BotMessage, BotPlatform, BotReply};
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_http::HttpClient;
use serde_json::{Value, json};

pub const PLATFORM_ID: &str = "dingtalk";
pub const PLATFORM_MANIFEST_ID: &str = "bot.dingtalk";
pub const DEFAULT_API_BASE: &str = "https://api.dingtalk.com";
const BOT_MESSAGE_TOPIC: &str = "/v1.0/im/bot/messages/get";

/// 钉钉机器人平台配置。
#[derive(Debug, Clone)]
pub struct DingtalkBotConfig {
    /// 应用 AppKey（Client ID），来自 `DINGTALK_APP_KEY`。
    pub client_id: String,
    /// 应用 AppSecret（Client Secret），来自 `DINGTALK_APP_SECRET`。
    pub client_secret: String,
    /// 机器人回调订阅的机器人编码，来自 `DINGTALK_ROBOT_CODE`（可选）。
    pub robot_code: String,
    /// 是否启用 Stream 长连接，来自 `DINGTALK_STREAM_ENABLED`，默认开启。
    pub stream_enabled: bool,
    /// 钉钉 OpenAPI 根地址。
    pub api_base: String,
}

impl Default for DingtalkBotConfig {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            client_secret: String::new(),
            robot_code: String::new(),
            stream_enabled: true,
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

fn env_bool(name: &str, default: bool) -> bool {
    match env(name) {
        Some(raw) => matches!(
            raw.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        None => default,
    }
}

impl DingtalkBotConfig {
    pub fn from_env() -> Self {
        Self {
            client_id: env("DINGTALK_APP_KEY").unwrap_or_default(),
            client_secret: env("DINGTALK_APP_SECRET").unwrap_or_default(),
            robot_code: env("DINGTALK_ROBOT_CODE").unwrap_or_default(),
            stream_enabled: env_bool("DINGTALK_STREAM_ENABLED", true),
            api_base: env("DINGTALK_API_BASE").unwrap_or_else(|| DEFAULT_API_BASE.into()),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.client_id.trim().is_empty()
            && !self.client_secret.trim().is_empty()
            && self.stream_enabled
    }
}

#[derive(Debug, Clone)]
struct CachedToken {
    token: String,
    expires_at: Instant,
}

/// 钉钉机器人平台插件。
#[derive(Clone)]
pub struct DingtalkBot {
    manifest: PluginManifest,
    config: DingtalkBotConfig,
    transport: Arc<dyn HttpClient>,
    session_webhooks: Arc<Mutex<HashMap<String, String>>>,
    token: Arc<Mutex<Option<CachedToken>>>,
}

impl DingtalkBot {
    pub fn new(config: DingtalkBotConfig, transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.dingtalk")
                .name("钉钉机器人")
                .description("钉钉 Stream 模式机器人平台")
                .provides("bot.platform")
                .capability("network.http:api.dingtalk.com")
                .build(),
            config,
            transport,
            session_webhooks: Arc::new(Mutex::new(HashMap::new())),
            token: Arc::new(Mutex::new(None)),
        }
    }

    pub fn platform(&self) -> &'static str {
        PLATFORM_ID
    }

    pub fn config(&self) -> &DingtalkBotConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    /// Exchanges AppKey/AppSecret for a cached OpenAPI access token.
    pub fn access_token(&self) -> Result<String, BotError> {
        if let Some(cached) = self.token.lock().unwrap().as_ref() {
            if cached.expires_at > Instant::now() {
                return Ok(cached.token.clone());
            }
        }
        let url = format!(
            "{}/v1.0/oauth2/accessToken",
            self.config.api_base.trim_end_matches('/')
        );
        let body = json!({
            "appKey": self.config.client_id,
            "appSecret": self.config.client_secret,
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
                "dingtalk token request failed: HTTP {}",
                response.status
            )));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        let token = value
            .get("accessToken")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                BotError::InvalidEvent("dingtalk token response missing accessToken".into())
            })?
            .to_owned();
        let expire_in = value
            .get("expireIn")
            .and_then(Value::as_u64)
            .unwrap_or(7200);
        let ttl = Duration::from_secs(expire_in.saturating_sub(60).max(1));
        *self.token.lock().unwrap() = Some(CachedToken {
            token: token.clone(),
            expires_at: Instant::now() + ttl,
        });
        Ok(token)
    }

    /// Opens a Stream connection and returns the WebSocket URL with ticket.
    pub fn stream_ws_url(&self) -> Result<String, BotError> {
        let url = format!(
            "{}/v1.0/gateway/connections/open",
            self.config.api_base.trim_end_matches('/')
        );
        let body = json!({
            "clientId": self.config.client_id,
            "clientSecret": self.config.client_secret,
            "subscriptions": [{"type": "CALLBACK", "topic": BOT_MESSAGE_TOPIC}],
            "ua": "dsa-bot",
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
                "dingtalk stream open failed: HTTP {}",
                response.status
            )));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        let endpoint = value
            .get("endpoint")
            .and_then(Value::as_str)
            .filter(|endpoint| !endpoint.trim().is_empty())
            .ok_or_else(|| {
                BotError::InvalidEvent("dingtalk stream response missing endpoint".into())
            })?;
        let ticket = value
            .get("ticket")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let separator = if endpoint.contains('?') { '&' } else { '?' };
        Ok(format!("{}{}ticket={ticket}", endpoint, separator))
    }

    fn send_webhook(&self, webhook: &str, payload: &Value) -> Result<(), BotError> {
        let body = payload.to_string();
        let response = self
            .transport
            .send_with_headers(
                "POST",
                webhook,
                &[("Content-Type", "application/json")],
                Some(&body),
            )
            .map_err(BotError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::Upstream(format!(
                "dingtalk webhook reply failed: HTTP {}",
                response.status
            )));
        }
        if let Ok(value) = serde_json::from_str::<Value>(&response.body) {
            if let Some(errcode) = value.get("errcode").and_then(Value::as_i64) {
                if errcode != 0 {
                    return Err(BotError::Upstream(format!(
                        "dingtalk webhook reply rejected: errcode {errcode}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn send_robot_group_message(&self, chat_id: &str, text: &str) -> Result<(), BotError> {
        let token = self.access_token()?;
        let url = format!(
            "{}/v1.0/robot/groupMessages/send",
            self.config.api_base.trim_end_matches('/')
        );
        let body = json!({
            "robotCode": self.config.robot_code,
            "openConversationId": chat_id,
            "msgKey": "sampleText",
            "msgParam": json!({"content": text}).to_string(),
        })
        .to_string();
        let response = self
            .transport
            .send_with_headers(
                "POST",
                &url,
                &[
                    ("Content-Type", "application/json"),
                    ("x-acs-dingtalk-access-token", token.as_str()),
                ],
                Some(&body),
            )
            .map_err(BotError::Transport)?;
        if (200..300).contains(&response.status) {
            Ok(())
        } else {
            Err(BotError::Upstream(format!(
                "dingtalk robot send failed: HTTP {}",
                response.status
            )))
        }
    }
}

pub fn build_dingtalk_reply(reply: &BotReply) -> Value {
    json!({
        "msgtype": "text",
        "text": {"content": reply.text},
    })
}

#[async_trait]
impl BotPlatform for DingtalkBot {
    fn id(&self) -> &str {
        PLATFORM_ID
    }

    fn manifest_id(&self) -> &str {
        PLATFORM_MANIFEST_ID
    }

    fn display_name(&self) -> &str {
        "钉钉机器人"
    }

    fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError> {
        if !self.config.stream_enabled {
            return Err(BotError::Unavailable(
                "dingtalk HTTP webhook ingress capability unavailable; enable Stream".into(),
            ));
        }
        if !self.config.is_configured() {
            return Err(BotError::NotConfigured(PLATFORM_ID.into()));
        }
        let ws_url = self.stream_ws_url()?;
        let ws = WebSocketConnection::connect(&ws_url).await?;
        Ok(buffer_stream(Box::new(ws)))
    }

    fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError> {
        let Some((message, webhook)) = parse_dingtalk_payload(event)? else {
            return Ok(None);
        };
        if let Some(webhook) = webhook {
            self.session_webhooks
                .lock()
                .unwrap()
                .insert(message.chat_id.clone(), webhook);
        }
        Ok(Some(message))
    }

    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
        let payload = build_dingtalk_reply(reply);
        let webhook = self
            .session_webhooks
            .lock()
            .unwrap()
            .get(reply.chat_id.trim())
            .cloned();
        if let Some(webhook) = webhook {
            return self.send_webhook(&webhook, &payload);
        }
        if !self.config.robot_code.trim().is_empty() {
            return self.send_robot_group_message(reply.chat_id.trim(), &reply.text);
        }
        Err(BotError::Unavailable(
            "dingtalk reply needs a cached sessionWebhook or DINGTALK_ROBOT_CODE".into(),
        ))
    }
}

#[async_trait]
impl Plugin for DingtalkBot {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

fn parse_dingtalk_payload(event: &Value) -> Result<Option<(BotMessage, Option<String>)>, BotError> {
    // Stream frames carry the callback body as a JSON string in `data`; plain
    // webhook payloads arrive directly.
    let payload = match event.get("data") {
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?,
        Some(value @ Value::Object(_)) => value.clone(),
        _ => event.clone(),
    };
    let Some(object) = payload.as_object() else {
        return Ok(None);
    };
    let chat_id = object
        .get("conversationId")
        .or_else(|| object.get("conversation_id"))
        .or_else(|| object.get("openConversationId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if chat_id.is_empty() {
        return Ok(None);
    }
    let text = object
        .get("text")
        .and_then(|text| text.get("content"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if text.is_empty() {
        return Ok(None);
    }
    let message_id = object
        .get("msgId")
        .or_else(|| object.get("msgid"))
        .or_else(|| object.get("messageId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_id = object
        .get("senderStaffId")
        .or_else(|| object.get("senderId"))
        .or_else(|| object.get("sender_staff_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chat_type = match object.get("conversationType").and_then(Value::as_str) {
        Some("1") => "direct",
        _ => "group",
    };
    let mentioned = object
        .get("isInAtList")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || object
            .get("atUsers")
            .and_then(Value::as_array)
            .map(|users| !users.is_empty())
            .unwrap_or(false);
    let webhook = object
        .get("sessionWebhook")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|webhook| !webhook.is_empty())
        .map(str::to_owned);
    Ok(Some((
        BotMessage {
            platform: PLATFORM_ID.into(),
            chat_id,
            chat_type: chat_type.into(),
            user_id,
            text,
            message_id,
            mentioned,
        },
        webhook,
    )))
}

fn buffer_stream(inner: Box<dyn BotConnection>) -> Box<dyn BotConnection> {
    let mut stream = DingtalkStreamConnection { inner };
    let (sender, events) = tokio::sync::mpsc::channel(128);
    let reader = tokio::spawn(async move {
        loop {
            // Reserve acceptance space BEFORE reading/ACKing a callback. A full
            // queue must not acknowledge a message we cannot retain for dispatch.
            let Ok(permit) = sender.reserve().await else {
                break;
            };
            match stream.next_event().await {
                Ok(Some(event)) => permit.send(Ok(event)),
                Ok(None) => break,
                Err(error) => {
                    permit.send(Err(error));
                    break;
                }
            }
        }
    });
    Box::new(BufferedStream { events, reader })
}

struct BufferedStream {
    events: tokio::sync::mpsc::Receiver<Result<Value, BotError>>,
    reader: tokio::task::JoinHandle<()>,
}
impl Drop for BufferedStream {
    fn drop(&mut self) {
        self.reader.abort();
    }
}
#[async_trait]
impl BotConnection for BufferedStream {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        self.events.recv().await.transpose()
    }
}

/// Wraps the Stream WebSocket: acknowledges SYSTEM/CALLBACK frames and
/// surfaces parsed CALLBACK payloads.
struct DingtalkStreamConnection {
    inner: Box<dyn BotConnection>,
}

#[async_trait]
impl BotConnection for DingtalkStreamConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        loop {
            let Some(frame) = self.inner.next_event().await? else {
                return Ok(None);
            };
            let frame_type = frame
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let message_id = frame
                .get("headers")
                .and_then(|headers| headers.get("messageId"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match frame_type {
                "CALLBACK" => {
                    if !message_id.is_empty() {
                        let ack = json!({
                            "code": 200,
                            "headers": {
                                "contentType": "application/json",
                                "messageId": message_id
                            },
                            "data": "{\"response\":null}"
                        });
                        self.inner.send_event(&ack).await?;
                    }
                    if frame["headers"]["topic"].as_str() != Some(BOT_MESSAGE_TOPIC) {
                        continue;
                    }
                    let mut data = match frame.get("data") {
                        Some(Value::String(text)) => {
                            let Ok(data) = serde_json::from_str::<Value>(text) else {
                                continue; // ACKed malformed delivery; transport remains healthy.
                            };
                            data
                        }
                        Some(other) => other.clone(),
                        None => continue,
                    };
                    if let Some(object) = data.as_object_mut() {
                        let has_id = ["msgId", "msgid", "messageId"].iter().any(|key| {
                            object
                                .get(*key)
                                .and_then(Value::as_str)
                                .is_some_and(|id| !id.is_empty())
                        });
                        if !has_id {
                            if message_id.is_empty() {
                                continue; // Cannot safely dispatch or ACK this delivery.
                            }
                            object.insert("msgId".into(), Value::String(message_id));
                        }
                    }
                    return Ok(Some(data));
                }
                "SYSTEM" => {
                    if !message_id.is_empty() {
                        let ack = json!({
                            "code": 200,
                            "headers": {
                                "contentType": "application/json",
                                "messageId": message_id
                            },
                            "data": "{}"
                        });
                        self.inner.send_event(&ack).await?;
                    }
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

    #[tokio::test]
    async fn stream_topic_and_envelope_identity_are_preserved_after_ack() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let callback =
            json!({"conversationId":"chat", "senderStaffId":"user", "text":{"content":"/status"}})
                .to_string();
        let mut stream = DingtalkStreamConnection {
            inner: Box::new(ScriptedConnection {
                inbound: VecDeque::from([
                    json!({"type":"CALLBACK", "headers":{"messageId":"other", "topic":"unrelated"}, "data": callback}),
                    json!({"type":"CALLBACK", "headers":{"messageId":"delivery", "topic":BOT_MESSAGE_TOPIC}, "data": callback}),
                ]),
                sent: sent.clone(),
            }),
        };
        let event = stream.next_event().await.unwrap().unwrap();
        let (message, _) = parse_dingtalk_payload(&event).unwrap().unwrap();
        assert_eq!(message.message_id, "delivery");
        assert_eq!(
            sent.lock().unwrap().len(),
            2,
            "ACK both callbacks before dispatch"
        );
    }

    #[tokio::test]
    async fn malformed_callback_does_not_stop_healthy_stream() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut connection = buffer_stream(Box::new(ScriptedConnection {
            inbound: VecDeque::from([
                json!({"type":"CALLBACK", "headers":{"messageId":"bad", "topic":BOT_MESSAGE_TOPIC}, "data":"{invalid"}),
                json!({"type":"CALLBACK", "headers":{"topic":BOT_MESSAGE_TOPIC}, "data":{"conversationId":"chat", "text":{"content":"/analyze 600519"}}}),
                json!({"type":"CALLBACK", "headers":{"messageId":"good", "topic":BOT_MESSAGE_TOPIC}, "data":{"conversationId":"chat", "text":{"content":"/help"}}}),
            ]),
            sent: sent.clone(),
        }));
        let event = connection
            .next_event()
            .await
            .expect("malformed event terminated transport")
            .unwrap();
        assert_eq!(
            parse_dingtalk_payload(&event)
                .unwrap()
                .unwrap()
                .0
                .message_id,
            "good"
        );
        assert_eq!(sent.lock().unwrap().len(), 2, "both deliveries need ACKs");
    }

    struct RejectAck;
    #[async_trait]
    impl BotConnection for RejectAck {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            Ok(Some(
                json!({"type":"CALLBACK", "headers":{"messageId":"id", "topic":BOT_MESSAGE_TOPIC}, "data":{}}),
            ))
        }
        async fn send_event(&mut self, _: &Value) -> Result<(), BotError> {
            Err(BotError::Transport("ack failed".into()))
        }
    }
    #[tokio::test]
    async fn failed_ack_is_observable_and_webhook_ingress_is_unavailable() {
        let mut stream = DingtalkStreamConnection {
            inner: Box::new(RejectAck),
        };
        assert!(matches!(
            stream.next_event().await,
            Err(BotError::Transport(_))
        ));
        let bot = DingtalkBot::new(
            DingtalkBotConfig {
                stream_enabled: false,
                ..Default::default()
            },
            Arc::new(FixtureTransport::default()),
        );
        assert!(matches!(bot.connect().await, Err(BotError::Unavailable(_))));
    }

    #[tokio::test]
    async fn webhook_rejection_is_not_success() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://local.test/reply",
            response(200, r#"{"errcode":400}"#),
        );
        let bot = DingtalkBot::new(Default::default(), transport);
        bot.parse_event(&json!({"conversationId":"chat", "text":{"content":"/status"}, "sessionWebhook":"https://local.test/reply"})).unwrap();
        assert!(matches!(
            bot.send_reply(&BotReply::text("chat", "pong")).await,
            Err(BotError::Upstream(_))
        ));
    }

    #[tokio::test]
    async fn stream_acknowledgements_continue_while_runtime_is_busy() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let body = json!({"msgId":"same-message", "conversationId":"chat", "text":{"content":"/chat hello"}});
        let callback = json!({"type":"CALLBACK", "headers":{"messageId":"delivery", "topic":BOT_MESSAGE_TOPIC}, "data":body});
        let inner = ScriptedConnection {
            inbound: VecDeque::from([callback.clone(), callback]),
            sent: sent.clone(),
        };
        let _connection = buffer_stream(Box::new(inner));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            sent.lock().unwrap().len(),
            2,
            "duplicate deliveries are ACKed without runtime polling"
        );
    }

    #[test]
    fn manifest_declares_bot_platform() {
        let bot = DingtalkBot::new(
            DingtalkBotConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        assert_eq!(bot.manifest().id, "bot.dingtalk");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(BotPlatform::id(&bot), "dingtalk");
    }

    #[test]
    fn config_requires_client_credentials_and_stream_flag() {
        let empty = DingtalkBot::new(
            DingtalkBotConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        assert!(!empty.is_configured());
        let configured = DingtalkBot::new(
            DingtalkBotConfig {
                client_id: "app-key".into(),
                client_secret: "secret".into(),
                robot_code: "robot".into(),
                stream_enabled: true,
                api_base: DEFAULT_API_BASE.into(),
            },
            Arc::new(FixtureTransport::default()),
        );
        assert!(configured.is_configured());
        let disabled = DingtalkBot::new(
            DingtalkBotConfig {
                client_id: "app-key".into(),
                client_secret: "secret".into(),
                robot_code: String::new(),
                stream_enabled: false,
                api_base: DEFAULT_API_BASE.into(),
            },
            Arc::new(FixtureTransport::default()),
        );
        assert!(!disabled.is_configured());
    }

    #[test]
    fn parses_callback_payload_and_caches_webhook() {
        let bot = DingtalkBot::new(
            DingtalkBotConfig::default(),
            Arc::new(FixtureTransport::default()),
        );
        let event = json!({
            "msgId": "m-1",
            "conversationId": "cid-1",
            "conversationType": "2",
            "senderStaffId": "staff-1",
            "text": {"content": "/quote 600519 "},
            "atUsers": [{"dingtalkId": "bot"}],
            "isInAtList": true,
            "sessionWebhook": "https://oapi.dingtalk.test/robot/send?session=abc"
        });
        let message = BotPlatform::parse_event(&bot, &event).unwrap().unwrap();
        assert_eq!(message.platform, "dingtalk");
        assert_eq!(message.chat_id, "cid-1");
        assert_eq!(message.chat_type, "group");
        assert_eq!(message.user_id, "staff-1");
        assert_eq!(message.text, "/quote 600519");
        assert_eq!(message.message_id, "m-1");
        assert!(message.mentioned);
        assert!(bot.session_webhooks.lock().unwrap().contains_key("cid-1"));
    }

    #[test]
    fn builds_reply_payload() {
        let payload = build_dingtalk_reply(&BotReply::text("cid-1", "pong"));
        assert_eq!(payload["msgtype"], "text");
        assert_eq!(payload["text"]["content"], "pong");
    }

    #[tokio::test]
    async fn sends_reply_through_cached_session_webhook() {
        let transport = Arc::new(FixtureTransport::default());
        let webhook = "https://oapi.dingtalk.test/robot/send?session=abc";
        transport.add(
            format!("POST {webhook}"),
            response(200, r#"{"errcode":0,"errmsg":"ok"}"#),
        );
        let bot = DingtalkBot::new(DingtalkBotConfig::default(), transport);
        let event = json!({
            "msgId": "m-1",
            "conversationId": "cid-1",
            "conversationType": "1",
            "text": {"content": "hi"},
            "sessionWebhook": webhook
        });
        BotPlatform::parse_event(&bot, &event).unwrap().unwrap();
        let reply = BotReply::text("cid-1", "pong");
        assert!(BotPlatform::send_reply(&bot, &reply).await.is_ok());
    }

    #[tokio::test]
    async fn sends_reply_through_robot_api_with_access_token() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://api.dingtalk.test/v1.0/oauth2/accessToken",
            response(200, r#"{"accessToken":"tok-1","expireIn":7200}"#),
        );
        transport.add(
            "POST https://api.dingtalk.test/v1.0/robot/groupMessages/send",
            response(200, r#"{"processQueryKey":"k"}"#),
        );
        let bot = DingtalkBot::new(
            DingtalkBotConfig {
                client_id: "key".into(),
                client_secret: "secret".into(),
                robot_code: "robot-1".into(),
                stream_enabled: true,
                api_base: "https://api.dingtalk.test".into(),
            },
            transport,
        );
        assert_eq!(bot.access_token().unwrap(), "tok-1");
        let reply = BotReply::text("cid-1", "pong");
        assert!(BotPlatform::send_reply(&bot, &reply).await.is_ok());
    }

    #[tokio::test]
    async fn stream_ws_url_includes_ticket_and_connection_acks_frames() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://api.dingtalk.test/v1.0/gateway/connections/open",
            response(
                200,
                r#"{"endpoint":"wss://api.dingtalk.com/ws","ticket":"t-1"}"#,
            ),
        );
        let bot = DingtalkBot::new(
            DingtalkBotConfig {
                client_id: "key".into(),
                client_secret: "secret".into(),
                robot_code: String::new(),
                stream_enabled: true,
                api_base: "https://api.dingtalk.test".into(),
            },
            transport,
        );
        assert_eq!(
            bot.stream_ws_url().unwrap(),
            "wss://api.dingtalk.com/ws?ticket=t-1"
        );

        let sent = Arc::new(Mutex::new(Vec::new()));
        let inner = ScriptedConnection {
            inbound: VecDeque::from([
                json!({"type": "SYSTEM", "headers": {"messageId": "sys-1"}}),
                json!({
                    "type": "CALLBACK",
                    "headers": {"messageId": "cb-1", "topic": BOT_MESSAGE_TOPIC},
                    "data": "{\"msgId\":\"m-1\",\"conversationId\":\"cid-1\",\"text\":{\"content\":\"hi\"}}"
                }),
            ]),
            sent: sent.clone(),
        };
        let mut connection = DingtalkStreamConnection {
            inner: Box::new(inner),
        };
        let event = connection.next_event().await.unwrap().unwrap();
        assert_eq!(event["msgId"], "m-1");
        let sent = sent.lock().unwrap();
        assert!(
            sent.iter()
                .any(|frame| frame["headers"]["messageId"] == "sys-1")
        );
        assert!(
            sent.iter()
                .any(|frame| frame["headers"]["messageId"] == "cb-1")
        );
    }
}
