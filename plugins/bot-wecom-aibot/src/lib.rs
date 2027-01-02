//! 企业微信智能机器人（AIBot）平台插件。
//!
//! 按企业微信 AIBot 长连接协议实现：连接 `wss://openws.work.weixin.qq.com`，
//! 发送 `aibot_subscribe` 订阅帧，接收 `aibot_msg_callback` 消息回调，并通过
//! `aibot_respond_msg` / `aibot_send_msg` 帧回复或推送消息。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CORRELATION_TTL: Duration = Duration::from_secs(600);
const MAX_CORRELATIONS: usize = 1024;

use async_trait::async_trait;
use bot_core::ws::WebSocketConnection;
use bot_core::{BotConnection, BotError, BotMessage, BotPlatform, BotReply};
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_http::HttpClient;
use serde_json::{Value, json};

pub const PLATFORM_ID: &str = "wecom_aibot";
pub const PLATFORM_MANIFEST_ID: &str = "bot.wecom_aibot";
pub const DEFAULT_WS_URL: &str = "wss://openws.work.weixin.qq.com";

type SharedConnection = Arc<SharedTransport>;

/// Keeps writes serialized without letting an idle receive monopolize the socket.
/// The production WebSocket receive can be cancelled and retried: unread frames
/// and any pending control-frame writes remain owned by the connection.
struct SharedTransport {
    connection: tokio::sync::Mutex<Box<dyn BotConnection>>,
    send_requested: tokio::sync::Notify,
}

impl SharedTransport {
    fn new(connection: Box<dyn BotConnection>) -> Self {
        Self {
            connection: tokio::sync::Mutex::new(connection),
            send_requested: tokio::sync::Notify::new(),
        }
    }

    async fn next_event(&self) -> Result<Option<Value>, BotError> {
        loop {
            let requested = self.send_requested.notified();
            let mut connection = self.connection.lock().await;
            tokio::select! {
                biased;
                _ = requested => {},
                event = connection.next_event() => return event,
            }
            // Drop the receive future and lock before retrying. A notified
            // sender is already in the fair mutex queue and gets the socket.
        }
    }

    async fn send_event(&self, payload: &Value) -> Result<(), BotError> {
        use std::future::{Future, poll_fn};

        let lock = self.connection.lock();
        tokio::pin!(lock);
        let mut connection = poll_fn(|cx| {
            let result = lock.as_mut().poll(cx);
            if result.is_pending() {
                // Register the lock waiter BEFORE waking receive; otherwise
                // receive could reacquire the lock and lose this wakeup.
                self.send_requested.notify_one();
            }
            result
        })
        .await;
        connection.send_event(payload).await
    }
}

/// A dedicated reader accepts ACKs even while BotRuntime awaits a command or
/// reply. SharedTransport retains PR #33's cancellation-safe write ownership.
struct AckSession {
    transport: SharedConnection,
    pending: Mutex<HashMap<String, tokio::sync::oneshot::Sender<Result<(), BotError>>>>,
    serial: tokio::sync::Mutex<()>,
    alive: std::sync::atomic::AtomicBool,
    timeout: Duration,
    closed: tokio::sync::Notify,
}

impl AckSession {
    fn close(&self) {
        self.alive.store(false, std::sync::atomic::Ordering::SeqCst);
        self.closed.notify_one();
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            let _ = waiter.send(Err(BotError::Unavailable("wecom connection closed".into())));
        }
    }

    async fn exchange(&self, frame: &Value) -> Result<(), BotError> {
        let _serial = self.serial.lock().await;
        if !self.alive.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(BotError::Unavailable(
                "wecom session is not authenticated/active".into(),
            ));
        }
        let req = frame["headers"]["req_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BotError::Unavailable("missing wecom request correlation".into()))?;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.pending.lock().unwrap().insert(req.to_owned(), sender);
        let _cleanup = PendingAck {
            session: self,
            req: req.to_owned(),
        };
        let result = tokio::time::timeout(self.timeout, async {
            self.transport.send_event(frame).await?;
            receiver
                .await
                .map_err(|_| BotError::Unavailable("wecom ACK channel closed".into()))?
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                // Same callback req_id is reused across chunks. A late ACK must
                // never acknowledge a subsequent write after an uncertain send.
                self.close();
                Err(BotError::Unavailable(
                    "wecom ACK timeout; delivery uncertain; reconnect required".into(),
                ))
            }
        }
    }
}

struct PendingAck<'a> {
    session: &'a AckSession,
    req: String,
}
impl Drop for PendingAck<'_> {
    fn drop(&mut self) {
        let unresolved = self
            .session
            .pending
            .lock()
            .unwrap()
            .remove(&self.req)
            .is_some();
        if unresolved {
            self.session.close();
        }
    }
}

struct ProtocolConnection {
    session: Arc<AckSession>,
    events: tokio::sync::mpsc::Receiver<Result<Value, BotError>>,
    reader: tokio::task::JoinHandle<()>,
}
impl Drop for ProtocolConnection {
    fn drop(&mut self) {
        self.session.close();
        self.reader.abort();
    }
}
#[async_trait]
impl BotConnection for ProtocolConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        if !self.session.alive.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(None);
        }
        let event = self.events.recv().await.transpose();
        // Closure invalidates buffered callbacks as well as future writes.
        if !self.session.alive.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(None);
        }
        event
    }
    async fn send_event(&mut self, frame: &Value) -> Result<(), BotError> {
        self.session.exchange(frame).await
    }
}

/// 企业微信智能机器人配置。
#[derive(Debug, Clone)]
pub struct WecomAibotConfig {
    /// 机器人 Bot ID，来自 `WECOM_AIBOT_BOT_ID`。
    pub bot_id: String,
    /// 机器人 Secret，来自 `WECOM_AIBOT_SECRET`。
    pub secret: String,
    /// 是否启用，来自 `WECOM_AIBOT_ENABLED`，默认开启。
    pub enabled: bool,
    /// 推送目标会话 ID，来自 `WECOM_AIBOT_PUSH_CHAT_ID`。
    pub push_chat_id: Option<String>,
    /// 是否允许主动推送，来自 `WECOM_AIBOT_PUSH_ENABLED`。
    pub push_enabled: bool,
    /// 是否使用流式回复帧，来自 `WECOM_AIBOT_REPLY_STREAM`。
    pub reply_stream: bool,
    /// 长连接地址，默认 `wss://openws.work.weixin.qq.com`。
    pub ws_url: String,
}

impl Default for WecomAibotConfig {
    fn default() -> Self {
        Self {
            bot_id: String::new(),
            secret: String::new(),
            enabled: true,
            push_chat_id: None,
            push_enabled: false,
            reply_stream: false,
            ws_url: DEFAULT_WS_URL.into(),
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

impl WecomAibotConfig {
    pub fn from_env() -> Self {
        Self {
            bot_id: env("WECOM_AIBOT_BOT_ID").unwrap_or_default(),
            secret: env("WECOM_AIBOT_SECRET").unwrap_or_default(),
            enabled: env_bool("WECOM_AIBOT_ENABLED", true),
            push_chat_id: env("WECOM_AIBOT_PUSH_CHAT_ID"),
            push_enabled: env_bool("WECOM_AIBOT_PUSH_ENABLED", false),
            reply_stream: env_bool("WECOM_AIBOT_REPLY_STREAM", false),
            ws_url: env("WECOM_AIBOT_WS_URL").unwrap_or_else(|| DEFAULT_WS_URL.into()),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.bot_id.trim().is_empty() && !self.secret.trim().is_empty() && self.enabled
    }
}

fn req_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("dsa-{nanos}")
}

/// 企业微信智能机器人平台插件。
#[derive(Clone)]
pub struct WecomAibotBot {
    manifest: PluginManifest,
    config: WecomAibotConfig,
    #[allow(dead_code)]
    transport: Arc<dyn HttpClient>,
    active: Arc<tokio::sync::Mutex<Option<SharedConnection>>>,
    requests: Arc<Mutex<HashMap<(String, String), (String, Instant)>>>,
    protocol: Arc<tokio::sync::Mutex<Option<Arc<AckSession>>>>,
}

impl WecomAibotBot {
    pub fn new(config: WecomAibotConfig, transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("bot.wecom_aibot")
                .name("企业微信智能机器人")
                .description("企业微信 AIBot 长连接机器人平台")
                .provides("bot.platform")
                .capability("network.http:qyapi.weixin.qq.com")
                .build(),
            config,
            transport,
            active: Arc::new(tokio::sync::Mutex::new(None)),
            requests: Arc::new(Mutex::new(HashMap::new())),
            protocol: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub fn platform(&self) -> &'static str {
        PLATFORM_ID
    }

    pub fn config(&self) -> &WecomAibotConfig {
        &self.config
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    pub fn subscribe_frame(&self) -> Value {
        json!({
            "cmd": "aibot_subscribe",
            "headers": {"req_id": req_id()},
            "body": {
                "bot_id": self.config.bot_id,
                "secret": self.config.secret,
            }
        })
    }

    pub fn build_reply_payload(&self, reply: &BotReply) -> Value {
        let mut requests = self.requests.lock().unwrap();
        requests.retain(|_, (_, created)| created.elapsed() < CORRELATION_TTL);
        let req = requests
            .get(&(
                reply.chat_id.clone(),
                reply.reply_to.clone().unwrap_or_default(),
            ))
            .map(|(req, _)| req.clone())
            .unwrap_or_else(|| reply.reply_to.clone().unwrap_or_default());
        let body = if self.config.reply_stream {
            json!({
                "msgid": reply.reply_to,
                "msgtype": "stream",
                "stream": {
                    "id": format!("stream-{req}"),
                    "finish": true,
                    "content": reply.text,
                }
            })
        } else {
            json!({
                "msgid": reply.reply_to,
                "msgtype": "text",
                "text": {"content": reply.text},
            })
        };
        json!({
            "cmd": "aibot_respond_msg",
            "headers": {"req_id": req},
            "body": body,
        })
    }

    pub fn build_push_payload(&self, chat_id: &str, text: &str) -> Value {
        json!({
            "cmd": "aibot_send_msg",
            "headers": {"req_id": req_id()},
            "body": {
                "chatid": chat_id,
                "msgtype": "text",
                "text": {"content": text},
            }
        })
    }

    /// Pushes a message to `WECOM_AIBOT_PUSH_CHAT_ID` when push is enabled.
    pub async fn push(&self, text: &str) -> Result<(), BotError> {
        if !self.config.push_enabled {
            return Err(BotError::Unavailable(
                "WECOM_AIBOT_PUSH_ENABLED is not enabled".into(),
            ));
        }
        let chat_id = self
            .config
            .push_chat_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| BotError::Unavailable("WECOM_AIBOT_PUSH_CHAT_ID is not set".into()))?;
        let frame = self.build_push_payload(chat_id, text);
        self.send_frame(&frame).await
    }

    async fn connect_transport(
        &self,
        inner: Box<dyn BotConnection>,
        timeout: Duration,
    ) -> Result<Box<dyn BotConnection>, BotError> {
        if let Some(old) = self.protocol.lock().await.take() {
            old.close();
        }
        *self.active.lock().await = None;
        self.requests.lock().unwrap().clear();
        let shared = Arc::new(SharedTransport::new(inner));
        let session = Arc::new(AckSession {
            transport: shared.clone(),
            pending: Mutex::new(HashMap::new()),
            serial: tokio::sync::Mutex::new(()),
            alive: std::sync::atomic::AtomicBool::new(true),
            timeout,
            closed: tokio::sync::Notify::new(),
        });
        let (sender, events) = tokio::sync::mpsc::channel(128);
        let receiving = session.clone();
        let reader = tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    _ = receiving.closed.notified() => break,
                    event = receiving.transport.next_event() => event,
                };
                let frame = match event {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(error) => {
                        let _ = sender.try_send(Err(error));
                        break;
                    }
                };
                if let Some(code) = frame["errcode"].as_i64() {
                    let req = frame["headers"]["req_id"].as_str().unwrap_or_default();
                    if let Some(waiter) = receiving.pending.lock().unwrap().remove(req) {
                        // Do not include remote error text: it may echo secrets.
                        let result = if code == 0 {
                            Ok(())
                        } else {
                            Err(BotError::Upstream(format!(
                                "wecom ACK rejected: errcode={code}"
                            )))
                        };
                        let _ = waiter.send(result);
                    }
                } else if frame["cmd"] == "ping" {
                    let pong = json!({"cmd":"pong", "headers":frame["headers"]});
                    if receiving.transport.send_event(&pong).await.is_err() {
                        break;
                    }
                } else if frame["cmd"] == "aibot_msg_callback"
                    && sender.try_send(Ok(frame)).is_err()
                {
                    break; // Bounded ingress; reconnect rather than silently lose commands.
                }
            }
            receiving.close();
        });
        let connection = ProtocolConnection {
            session: session.clone(),
            events,
            reader,
        };
        session.exchange(&self.subscribe_frame()).await?;
        *self.active.lock().await = Some(shared);
        *self.protocol.lock().await = Some(session);
        Ok(Box::new(connection))
    }

    async fn send_frame(&self, frame: &Value) -> Result<(), BotError> {
        if let Some(session) = self.protocol.lock().await.clone() {
            return session.exchange(frame).await;
        }
        let active = self.active.lock().await.clone();
        let Some(connection) = active else {
            return Err(BotError::Unavailable(
                "wecom aibot long connection is not active".into(),
            ));
        };
        connection.send_event(frame).await
    }
}

#[async_trait]
impl BotPlatform for WecomAibotBot {
    fn id(&self) -> &str {
        PLATFORM_ID
    }

    fn manifest_id(&self) -> &str {
        PLATFORM_MANIFEST_ID
    }

    fn display_name(&self) -> &str {
        "企业微信智能机器人"
    }

    fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError> {
        if !self.config.is_configured() {
            return Err(BotError::NotConfigured(PLATFORM_ID.into()));
        }
        let ws = WebSocketConnection::connect(&self.config.ws_url).await?;
        self.connect_transport(Box::new(ws), Duration::from_secs(15))
            .await
    }

    fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError> {
        let Some(message) = parse_wecom_event(event)? else {
            return Ok(None);
        };
        if message.message_id.trim().is_empty()
            || event["headers"]["req_id"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(BotError::InvalidEvent(
                "wecom callback missing message/request identity".into(),
            ));
        }
        if let Some(req) = event["headers"]["req_id"]
            .as_str()
            .filter(|req| !req.is_empty())
        {
            let mut requests = self.requests.lock().unwrap();
            requests.retain(|_, (_, created)| created.elapsed() < CORRELATION_TTL);
            let key = (message.chat_id.clone(), message.message_id.clone());
            if !requests.contains_key(&key) && requests.len() >= MAX_CORRELATIONS {
                if let Some(oldest) = requests
                    .iter()
                    .min_by_key(|(_, (_, created))| *created)
                    .map(|(key, _)| key.clone())
                {
                    requests.remove(&oldest);
                }
            }
            requests.insert(
                (message.chat_id.clone(), message.message_id.clone()),
                (req.to_owned(), Instant::now()),
            );
        }
        Ok(Some(message))
    }

    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
        if self.protocol.lock().await.is_some() {
            let mut requests = self.requests.lock().unwrap();
            requests.retain(|_, (_, created)| created.elapsed() < CORRELATION_TTL);
            let key = (
                reply.chat_id.clone(),
                reply.reply_to.clone().unwrap_or_default(),
            );
            if !requests.contains_key(&key) {
                return Err(BotError::Unavailable("wecom callback correlation missing/expired; terminal replies after restart are unavailable".into()));
            }
        }
        for chunk in byte_chunks(&reply.text, 4096) {
            let mut part = reply.clone();
            part.text = chunk.to_owned();
            let mut frame = self.build_reply_payload(&part);
            // The original adapter sends independent finished streams per chunk,
            // not deltas of a cumulative stream; never reuse an ID across chunks.
            if self.config.reply_stream {
                frame["body"]["stream"]["id"] = json!(req_id());
            }
            self.send_frame(&frame).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl Plugin for WecomAibotBot {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

fn byte_chunks(mut text: &str, max_bytes: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    while text.len() > max_bytes {
        let mut end = max_bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        chunks.push(&text[..end]);
        text = &text[end..];
    }
    chunks.push(text);
    chunks
}

fn parse_wecom_event(event: &Value) -> Result<Option<BotMessage>, BotError> {
    let payload = match event.get("cmd").and_then(Value::as_str) {
        Some("aibot_msg_callback") => event.get("body").unwrap_or(event),
        Some(_) => return Ok(None),
        None => event.get("body").unwrap_or(event),
    };
    let Some(object) = payload.as_object() else {
        return Ok(None);
    };
    let chat_id = object
        .get("chatid")
        .or_else(|| object.get("chat_id"))
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            if object
                .get("chattype")
                .or_else(|| object.get("chat_type"))
                .and_then(Value::as_str)
                == Some("group")
            {
                None
            } else {
                object
                    .get("from")?
                    .get("userid")
                    .or_else(|| object.get("from")?.get("user_id"))?
                    .as_str()
            }
        })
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
        .get("msgid")
        .or_else(|| object.get("msg_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_id = object
        .get("from")
        .and_then(|from| from.get("userid").or_else(|| from.get("user_id")))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chat_type = match object
        .get("chattype")
        .or_else(|| object.get("chat_type"))
        .and_then(Value::as_str)
    {
        Some("group") => "group",
        _ => "direct",
    };
    let mentioned = object
        .get("mentioned_list")
        .or_else(|| object.get("mentions"))
        .and_then(Value::as_array)
        .map(|items| !items.is_empty())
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

/// Wraps the AIBot WebSocket: filters `aibot_msg_callback` frames and answers
/// server pings.
#[cfg(test)]
struct WecomAibotConnection {
    inner: SharedConnection,
}

#[cfg(test)]
#[async_trait]
impl BotConnection for WecomAibotConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        loop {
            let frame = self.inner.next_event().await?;
            let Some(frame) = frame else {
                return Ok(None);
            };
            let cmd = frame.get("cmd").and_then(Value::as_str).unwrap_or_default();
            match cmd {
                "aibot_msg_callback" => return Ok(Some(frame)),
                "ping" => {
                    let req = frame
                        .get("headers")
                        .and_then(|headers| headers.get("req_id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let pong = json!({"cmd": "pong", "headers": {"req_id": req}});
                    self.inner.send_event(&pong).await?;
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
    use dsa_service_http::FixtureTransport;
    use std::collections::VecDeque;
    use std::sync::Mutex;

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

    struct WaitingConnection {
        entered: Option<tokio::sync::oneshot::Sender<()>>,
        inbound: tokio::sync::mpsc::Receiver<Value>,
        sent: Arc<Mutex<Vec<Value>>>,
    }

    #[async_trait]
    impl BotConnection for WaitingConnection {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            if let Some(entered) = self.entered.take() {
                let _ = entered.send(());
            }
            Ok(self.inbound.recv().await)
        }

        async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
            self.sent.lock().unwrap().push(payload.clone());
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn send_reply_progresses_while_receive_waits_without_an_inbound_frame() {
        use std::time::Duration;
        use tokio::time::timeout;

        let bot = make_bot(WecomAibotConfig::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (inbound_tx, inbound_rx) = tokio::sync::mpsc::channel(1);
        let shared: SharedConnection =
            Arc::new(SharedTransport::new(Box::new(WaitingConnection {
                entered: Some(entered_tx),
                inbound: inbound_rx,
                sent: sent.clone(),
            })));
        *bot.active.lock().await = Some(shared.clone());
        let mut receiver = WecomAibotConnection { inner: shared };
        let receiving = tokio::spawn(async move { receiver.next_event().await });
        timeout(Duration::from_secs(1), entered_rx)
            .await
            .expect("receive was never polled")
            .unwrap();

        let reply = BotReply::text("c-1", "analysis completed").with_reply_to(Some("m-1".into()));
        let sending = timeout(
            Duration::from_secs(1),
            BotPlatform::send_reply(&bot, &reply),
        )
        .await;
        let sent_without_inbound = sent.lock().unwrap().clone();
        let callback = json!({
            "cmd": "aibot_msg_callback",
            "body": {"msgid": "m-2", "chatid": "c-1", "text": {"content": "next"}}
        });
        // Release and join receive before asserting, including on the expected RED timeout.
        inbound_tx.send(callback.clone()).await.unwrap();
        let received = timeout(Duration::from_secs(1), receiving).await;

        assert!(
            sending.is_ok(),
            "send_reply waited for the next inbound frame while receive held the transport lock"
        );
        sending.unwrap().unwrap();
        assert_eq!(
            sent_without_inbound,
            vec![json!({
                "cmd": "aibot_respond_msg",
                "headers": {"req_id": "m-1"},
                "body": {"msgid": "m-1", "msgtype": "text", "text": {"content": "analysis completed"}}
            })]
        );
        assert_eq!(received.unwrap().unwrap().unwrap(), Some(callback));
    }

    struct ControlledSendConnection {
        receiving: WaitingConnection,
        started: tokio::sync::mpsc::Sender<Value>,
        completions: tokio::sync::mpsc::Receiver<Result<(), BotError>>,
    }

    #[async_trait]
    impl BotConnection for ControlledSendConnection {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            self.receiving.next_event().await
        }

        async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
            self.started.send(payload.clone()).await.unwrap();
            self.completions.recv().await.unwrap()
        }
    }

    #[tokio::test]
    async fn sends_keep_fifo_completion_errors_and_cancellation_while_receive_waits() {
        use std::future::{Future, poll_fn};
        use std::task::Poll;
        use std::time::Duration;
        use tokio::time::timeout;

        timeout(Duration::from_secs(2), async {
            let bot = make_bot(WecomAibotConfig::default());
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (inbound_tx, inbound_rx) = tokio::sync::mpsc::channel(1);
            let (started_tx, mut started_rx) = tokio::sync::mpsc::channel(4);
            let (complete_tx, complete_rx) = tokio::sync::mpsc::channel(4);
            let shared = Arc::new(SharedTransport::new(Box::new(ControlledSendConnection {
                receiving: WaitingConnection {
                    entered: Some(entered_tx),
                    inbound: inbound_rx,
                    sent: Arc::new(Mutex::new(Vec::new())),
                },
                started: started_tx,
                completions: complete_rx,
            })));
            *bot.active.lock().await = Some(shared.clone());
            let mut receiver = WecomAibotConnection { inner: shared.clone() };
            let mut receive = Box::pin(receiver.next_event());
            // Poll in this task so a failure drops all pending futures, not detached tasks.
            tokio::select! {
                event = &mut receive => panic!("unexpected receive: {event:?}"),
                entered = entered_rx => entered.unwrap(),
            }

            let first_reply = BotReply::text("chat", "first").with_reply_to(Some("m-1".into()));
            let mut first = Box::pin(bot.send_reply(&first_reply));
            let first_frame = tokio::select! {
                event = &mut receive => panic!("unexpected receive: {event:?}"),
                result = &mut first => panic!("acknowledged before transport completion: {result:?}"),
                frame = started_rx.recv() => frame.unwrap(),
            };
            assert_eq!(first_frame["body"]["text"]["content"], "first");

            let cancelled_reply = BotReply::text("chat", "cancelled");
            let mut cancelled = Box::pin(bot.send_reply(&cancelled_reply));
            poll_fn(|cx| {
                assert!(cancelled.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }).await;
            drop(cancelled);

            let second_reply = BotReply::text("chat", "second").with_reply_to(Some("m-2".into()));
            let mut second = Box::pin(bot.send_reply(&second_reply));
            poll_fn(|cx| {
                assert!(second.as_mut().poll(cx).is_pending());
                assert!(first.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }).await;
            assert!(started_rx.try_recv().is_err(), "concurrent writes bypassed serialization");
            complete_tx.send(Ok(())).await.unwrap();
            first.await.unwrap();
            let second_frame = tokio::select! {
                event = &mut receive => panic!("unexpected receive: {event:?}"),
                result = &mut second => panic!("acknowledged before transport completion: {result:?}"),
                frame = started_rx.recv() => frame.unwrap(),
            };
            assert_eq!(second_frame["headers"]["req_id"], "m-2");
            assert_eq!(second_frame["body"]["text"]["content"], "second");
            complete_tx.send(Err(BotError::Transport("local write failure".into()))).await.unwrap();
            assert!(matches!(second.await, Err(BotError::Transport(message)) if message == "local write failure"));
            assert!(started_rx.try_recv().is_err(), "cancelled send was executed");

            // Cancelling the receive also releases the transport; no helper task owns it.
            drop(receive);
            let push = json!({"cmd": "aibot_send_msg", "body": {"text": {"content": "after cancellation"}}});
            let mut send = Box::pin(receiver.send_event(&push));
            tokio::select! {
                result = &mut send => panic!("acknowledged before transport completion: {result:?}"),
                frame = started_rx.recv() => assert_eq!(frame.unwrap(), push),
            }
            complete_tx.send(Ok(())).await.unwrap();
            send.await.unwrap();
            drop(inbound_tx);
            assert!(receiver.next_event().await.unwrap().is_none());
        }).await.expect("transport serialization or cancellation stalled");
    }

    #[tokio::test]
    async fn receive_retries_preserve_ping_callbacks_and_connection_replacement() {
        use std::time::Duration;
        use tokio::time::timeout;

        timeout(Duration::from_secs(2), async {
            let bot = make_bot(WecomAibotConfig {
                push_enabled: true,
                push_chat_id: Some("push-chat".into()),
                ..Default::default()
            });
            let sent = Arc::new(Mutex::new(Vec::new()));
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (inbound_tx, inbound_rx) = tokio::sync::mpsc::channel(4);
            let shared = Arc::new(SharedTransport::new(Box::new(WaitingConnection {
                entered: Some(entered_tx),
                inbound: inbound_rx,
                sent: sent.clone(),
            })));
            *bot.active.lock().await = Some(shared.clone());
            let mut receiver = WecomAibotConnection { inner: shared };
            let mut receive = Box::pin(receiver.next_event());
            tokio::select! {
                event = &mut receive => panic!("unexpected receive: {event:?}"),
                entered = entered_rx => entered.unwrap(),
            }
            let mut push = Box::pin(bot.push("terminal push"));
            tokio::select! {
                event = &mut receive => panic!("unexpected receive: {event:?}"),
                result = &mut push => result.unwrap(),
            }
            assert_eq!(sent.lock().unwrap()[0]["cmd"], "aibot_send_msg");
            assert_eq!(sent.lock().unwrap()[0]["body"]["chatid"], "push-chat");
            inbound_tx
                .send(json!({"cmd": "ping", "headers": {"req_id": "heartbeat"}}))
                .await
                .unwrap();
            let first = json!({"cmd": "aibot_msg_callback", "body": {"msgid": "first"}});
            let second = json!({"cmd": "aibot_msg_callback", "body": {"msgid": "second"}});
            inbound_tx.send(first.clone()).await.unwrap();
            inbound_tx.send(second.clone()).await.unwrap();
            assert_eq!(receive.await.unwrap(), Some(first));
            assert_eq!(receiver.next_event().await.unwrap(), Some(second));
            assert_eq!(
                sent.lock().unwrap()[1],
                json!({"cmd": "pong", "headers": {"req_id": "heartbeat"}})
            );
            drop(inbound_tx);
            assert!(receiver.next_event().await.unwrap().is_none());

            let replacement_sent = Arc::new(Mutex::new(Vec::new()));
            *bot.active.lock().await = Some(Arc::new(SharedTransport::new(Box::new(
                ScriptedConnection {
                    inbound: VecDeque::new(),
                    sent: replacement_sent.clone(),
                },
            ))));
            bot.send_reply(&BotReply::text("chat", "new connection"))
                .await
                .unwrap();
            assert_eq!(
                sent.lock().unwrap().len(),
                2,
                "sent to the stale connection"
            );
            assert_eq!(
                replacement_sent.lock().unwrap().len(),
                1,
                "replayed old sends after replacement"
            );
        })
        .await
        .expect("receive retry or connection replacement stalled");
    }

    fn make_bot(config: WecomAibotConfig) -> WecomAibotBot {
        WecomAibotBot::new(config, Arc::new(FixtureTransport::default()))
    }

    struct AckConnection {
        inbound: tokio::sync::mpsc::Receiver<Value>,
        inject: tokio::sync::mpsc::Sender<Value>,
        sent: Arc<Mutex<Vec<Value>>>,
        auth_error: i64,
        reply_error: Option<i64>,
    }
    #[async_trait]
    impl BotConnection for AckConnection {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            Ok(self.inbound.recv().await)
        }
        async fn send_event(&mut self, frame: &Value) -> Result<(), BotError> {
            self.sent.lock().unwrap().push(frame.clone());
            let code = if frame["cmd"] == "aibot_subscribe" {
                Some(self.auth_error)
            } else {
                self.reply_error
            };
            if let Some(code) = code {
                self.inject
                    .send(json!({"headers":frame["headers"], "errcode":code}))
                    .await
                    .unwrap();
            }
            Ok(())
        }
    }
    fn ack_transport(
        auth_error: i64,
        reply_error: Option<i64>,
        sent: Arc<Mutex<Vec<Value>>>,
    ) -> Box<dyn BotConnection> {
        let (inject, inbound) = tokio::sync::mpsc::channel(16);
        Box::new(AckConnection {
            inbound,
            inject,
            sent,
            auth_error,
            reply_error,
        })
    }

    #[tokio::test]
    async fn protocol_authentication_reply_ack_rejection_timeout_and_stream_chunks() {
        let budget = Duration::from_millis(50);
        let bot = make_bot(WecomAibotConfig {
            reply_stream: true,
            ..Default::default()
        });
        let sent = Arc::new(Mutex::new(Vec::new()));
        assert!(
            bot.connect_transport(ack_transport(44001, Some(0), sent.clone()), budget)
                .await
                .is_err()
        );
        assert!(
            bot.send_reply(&BotReply::text("chat", "not ready"))
                .await
                .is_err()
        );
        let connection = bot
            .connect_transport(ack_transport(0, Some(0), sent.clone()), budget)
            .await
            .unwrap();
        bot.parse_event(&json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"r-1"}, "body":{"msgid":"m-1", "chatid":"chat", "text":{"content":"/status"}}})).unwrap();
        bot.send_reply(
            &BotReply::text("chat", "股🦀".repeat(1200)).with_reply_to(Some("m-1".into())),
        )
        .await
        .unwrap();
        {
            let frames = sent.lock().unwrap();
            let replies: Vec<_> = frames
                .iter()
                .filter(|f| f["cmd"] == "aibot_respond_msg")
                .collect();
            assert!(replies.len() > 1);
            assert!(
                replies
                    .iter()
                    .all(|f| f["headers"]["req_id"] == "r-1"
                        && f["body"]["stream"]["finish"] == true)
            );
            assert_ne!(
                replies[0]["body"]["stream"]["id"],
                replies[1]["body"]["stream"]["id"]
            );
            assert_eq!(
                replies
                    .iter()
                    .map(|f| f["body"]["stream"]["content"].as_str().unwrap())
                    .collect::<String>(),
                "股🦀".repeat(1200)
            );
        }
        assert!(
            bot.send_reply(
                &BotReply::text("wrong-chat", "no correlation").with_reply_to(Some("m-1".into()))
            )
            .await
            .is_err()
        );
        drop(connection);
        assert!(
            bot.send_reply(&BotReply::text("chat", "closed").with_reply_to(Some("m-1".into())))
                .await
                .is_err()
        );
        for error in [Some(400), None] {
            let _connection = bot
                .connect_transport(ack_transport(0, error, sent.clone()), budget)
                .await
                .unwrap();
            bot.parse_event(&json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"r-2"}, "body":{"msgid":"m-2", "chatid":"chat", "text":{"content":"/status"}}})).unwrap();
            let reply = BotReply::text("chat", "pong").with_reply_to(Some("m-2".into()));
            assert!(bot.send_reply(&reply).await.is_err());
            if error.is_none() {
                let count = sent.lock().unwrap().len();
                assert!(bot.send_reply(&reply).await.is_err());
                assert_eq!(
                    sent.lock().unwrap().len(),
                    count,
                    "ACK timeout invalidates session to prevent late ACK miscorrelation"
                );
            }
        }
    }

    #[tokio::test]
    async fn cancelled_unacknowledged_write_invalidates_protocol_session() {
        let bot = make_bot(Default::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let _connection = bot
            .connect_transport(ack_transport(0, None, sent.clone()), Duration::from_secs(1))
            .await
            .unwrap();
        bot.parse_event(&json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"r"}, "body":{"msgid":"m", "chatid":"c", "text":{"content":"/status"}}})).unwrap();
        let reply = BotReply::text("c", "reply").with_reply_to(Some("m".into()));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), bot.send_reply(&reply))
                .await
                .is_err()
        );
        let count = sent.lock().unwrap().len();
        let _ = tokio::time::timeout(Duration::from_millis(10), bot.send_reply(&reply)).await;
        assert_eq!(
            sent.lock().unwrap().len(),
            count,
            "a cancelled send must not leave an ambiguous ACK slot reusable"
        );
    }

    #[tokio::test]
    async fn closed_session_discards_queued_callbacks_after_timeout_or_cancel() {
        for cancel in [false, true] {
            let bot = make_bot(Default::default());
            let (inject, inbound) = tokio::sync::mpsc::channel(16);
            let mut connection = bot
                .connect_transport(
                    Box::new(AckConnection {
                        inbound,
                        inject: inject.clone(),
                        sent: Arc::new(Mutex::new(Vec::new())),
                        auth_error: 0,
                        reply_error: None,
                    }),
                    Duration::from_millis(20),
                )
                .await
                .unwrap();
            let callback = json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"r"}, "body":{"msgid":"m", "chatid":"c", "text":{"content":"/analyze 600519"}}});
            inject.send(callback.clone()).await.unwrap();
            // Receiving A ensures the reader is active; B must remain buffered.
            connection.next_event().await.unwrap().unwrap();
            bot.parse_event(&callback).unwrap();
            let mut queued = callback;
            queued["headers"]["req_id"] = json!("queued-r");
            queued["body"]["msgid"] = json!("queued-m");
            inject.send(queued).await.unwrap();
            tokio::task::yield_now().await;
            let reply = BotReply::text("c", "reply").with_reply_to(Some("m".into()));
            if cancel {
                assert!(
                    tokio::time::timeout(Duration::from_millis(5), bot.send_reply(&reply))
                        .await
                        .is_err()
                );
            } else {
                assert!(bot.send_reply(&reply).await.is_err());
            }
            assert!(
                connection.next_event().await.unwrap().is_none(),
                "closed session surfaced a queued command for dispatch"
            );
        }
    }

    #[tokio::test]
    async fn duplicate_at_capacity_preserves_unrelated_reply_correlation() {
        let bot = make_bot(Default::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let _connection = bot
            .connect_transport(
                ack_transport(0, Some(0), sent.clone()),
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        for i in 0..MAX_CORRELATIONS {
            bot.parse_event(&json!({"cmd":"aibot_msg_callback", "headers":{"req_id":format!("r-{i}")}, "body":{"msgid":format!("m-{i}"), "chatid":"c", "text":{"content":"/status"}}})).unwrap();
        }
        bot.parse_event(&json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"retry"}, "body":{"msgid":"m-1", "chatid":"c", "text":{"content":"/status"}}})).unwrap();
        bot.send_reply(&BotReply::text("c", "completion").with_reply_to(Some("m-0".into())))
            .await
            .expect("duplicate evicted an unrelated live reply");
        assert_eq!(
            sent.lock().unwrap().last().unwrap()["headers"]["req_id"],
            "r-0"
        );
    }

    #[test]
    fn callbacks_without_request_or_message_identity_fail_closed() {
        let bot = make_bot(Default::default());
        for event in [
            json!({"cmd":"aibot_msg_callback", "body":{"msgid":"m", "chatid":"c", "text":{"content":"/status"}}}),
            json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"r"}, "body":{"chatid":"c", "text":{"content":"/status"}}}),
        ] {
            assert!(bot.parse_event(&event).is_err());
        }
    }

    #[test]
    fn callback_request_identity_is_not_message_identity() {
        let bot = make_bot(Default::default());
        let event = json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"request"}, "body":{"msgid":"message", "chatid":"chat", "from":{"userid":"user"}, "text":{"content":"/status"}}});
        let message = bot.parse_event(&event).unwrap().unwrap();
        assert_eq!(message.message_id, "message");
        let reply = BotReply::text("chat", "pong").with_reply_to(Some("message".into()));
        assert_eq!(
            bot.build_reply_payload(&reply)["headers"]["req_id"],
            "request"
        );
        let direct = json!({"cmd":"aibot_msg_callback", "headers":{"req_id":"direct"}, "body":{"msgid":"m2", "chattype":"single", "from":{"userid":"user"}, "text":{"content":"/help"}}});
        assert_eq!(bot.parse_event(&direct).unwrap().unwrap().chat_id, "user");
    }

    #[tokio::test]
    async fn long_unicode_reply_is_split_without_loss() {
        let bot = make_bot(Default::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        *bot.active.lock().await = Some(Arc::new(SharedTransport::new(Box::new(
            ScriptedConnection {
                inbound: VecDeque::new(),
                sent: sent.clone(),
            },
        ))));
        let text = "股票🦀".repeat(1200);
        bot.send_reply(&BotReply::text("chat", &text))
            .await
            .unwrap();
        let frames = sent.lock().unwrap();
        assert!(frames.len() > 1);
        let chunks: Vec<&str> = frames
            .iter()
            .map(|frame| frame["body"]["text"]["content"].as_str().unwrap())
            .collect();
        assert!(chunks.iter().all(|chunk| chunk.len() <= 4096));
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn manifest_declares_bot_platform() {
        let bot = make_bot(WecomAibotConfig::default());
        assert_eq!(bot.manifest().id, "bot.wecom_aibot");
        assert!(bot.manifest().provides.contains(&"bot.platform".to_owned()));
        assert!(bot.manifest().validate().is_ok());
        assert_eq!(BotPlatform::id(&bot), "wecom_aibot");
    }

    #[test]
    fn config_requires_bot_credentials_and_enabled_flag() {
        let empty = make_bot(WecomAibotConfig::default());
        assert!(!empty.is_configured());
        let configured = make_bot(WecomAibotConfig {
            bot_id: "bot".into(),
            secret: "secret".into(),
            push_chat_id: Some("chat".into()),
            reply_stream: true,
            ..Default::default()
        });
        assert!(configured.is_configured());
        let disabled = make_bot(WecomAibotConfig {
            bot_id: "bot".into(),
            secret: "secret".into(),
            enabled: false,
            ..Default::default()
        });
        assert!(!disabled.is_configured());
    }

    #[test]
    fn parses_callback_envelope_and_body() {
        let event = json!({
            "cmd": "aibot_msg_callback",
            "headers": {"req_id": "r-1"},
            "body": {
                "msgid": "m-1",
                "chatid": "c-1",
                "chattype": "group",
                "from": {"userid": "u-1"},
                "text": {"content": "/status"},
                "mentioned_list": ["bot"]
            }
        });
        let message = parse_wecom_event(&event).unwrap().unwrap();
        assert_eq!(message.platform, "wecom_aibot");
        assert_eq!(message.chat_id, "c-1");
        assert_eq!(message.chat_type, "group");
        assert_eq!(message.user_id, "u-1");
        assert_eq!(message.text, "/status");
        assert_eq!(message.message_id, "m-1");
        assert!(message.mentioned);
        assert!(
            parse_wecom_event(&json!({"cmd": "aibot_subscribe", "body": {}}))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn builds_subscribe_reply_and_push_frames() {
        let bot = make_bot(WecomAibotConfig {
            bot_id: "bot-1".into(),
            secret: "secret".into(),
            reply_stream: false,
            ..Default::default()
        });
        let subscribe = bot.subscribe_frame();
        assert_eq!(subscribe["cmd"], "aibot_subscribe");
        assert_eq!(subscribe["body"]["bot_id"], "bot-1");

        let reply = BotReply::text("c-1", "pong").with_reply_to(Some("m-1".into()));
        let frame = bot.build_reply_payload(&reply);
        assert_eq!(frame["cmd"], "aibot_respond_msg");
        assert_eq!(frame["body"]["msgid"], "m-1");
        assert_eq!(frame["body"]["msgtype"], "text");
        assert_eq!(frame["body"]["text"]["content"], "pong");

        let stream_bot = make_bot(WecomAibotConfig {
            bot_id: "bot-1".into(),
            secret: "secret".into(),
            reply_stream: true,
            ..Default::default()
        });
        let frame = stream_bot.build_reply_payload(&reply);
        assert_eq!(frame["body"]["msgtype"], "stream");
        assert_eq!(frame["body"]["stream"]["finish"], true);
        assert_eq!(frame["body"]["stream"]["content"], "pong");

        let push = bot.build_push_payload("c-1", "hello");
        assert_eq!(push["cmd"], "aibot_send_msg");
        assert_eq!(push["body"]["chatid"], "c-1");
    }

    #[tokio::test]
    async fn connection_filters_callbacks_and_answers_ping() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let shared: SharedConnection =
            Arc::new(SharedTransport::new(Box::new(ScriptedConnection {
                inbound: VecDeque::from([
                    json!({"cmd": "aibot_subscribe", "headers": {"req_id": "s"}}),
                    json!({"cmd": "ping", "headers": {"req_id": "p-1"}}),
                    json!({
                        "cmd": "aibot_msg_callback",
                        "headers": {"req_id": "r-1"},
                        "body": {"msgid": "m-1", "chatid": "c-1", "text": {"content": "hi"}}
                    }),
                ]),
                sent: sent.clone(),
            })));
        let mut connection = WecomAibotConnection { inner: shared };
        let event = connection.next_event().await.unwrap().unwrap();
        assert_eq!(event["cmd"], "aibot_msg_callback");
        let sent = sent.lock().unwrap();
        assert!(
            sent.iter()
                .any(|frame| frame["cmd"] == "pong" && frame["headers"]["req_id"] == "p-1")
        );
    }

    #[tokio::test]
    async fn send_reply_uses_active_connection_and_requires_one() {
        let bot = make_bot(WecomAibotConfig {
            bot_id: "bot-1".into(),
            secret: "secret".into(),
            ..Default::default()
        });
        let reply = BotReply::text("c-1", "pong").with_reply_to(Some("m-1".into()));
        assert!(matches!(
            BotPlatform::send_reply(&bot, &reply).await,
            Err(BotError::Unavailable(_))
        ));

        let sent = Arc::new(Mutex::new(Vec::new()));
        let shared: SharedConnection =
            Arc::new(SharedTransport::new(Box::new(ScriptedConnection {
                inbound: VecDeque::new(),
                sent: sent.clone(),
            })));
        *bot.active.lock().await = Some(shared);
        BotPlatform::send_reply(&bot, &reply).await.unwrap();
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["cmd"], "aibot_respond_msg");
    }
}
