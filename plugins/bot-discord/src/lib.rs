//! Discord 机器人平台插件。
//!
//! 实现 Discord Gateway 长连接协议（HELLO / IDENTIFY / HEARTBEAT / DISPATCH）、
//! `MESSAGE_CREATE` 事件解析，以及通过 REST API 发送回复。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INTERACTION_TTL: Duration = Duration::from_secs(14 * 60);
const MAX_INTERACTIONS: usize = 1024;
const INTERACTION_PREFIX: &str = "interaction:";

#[derive(Clone)]
struct InteractionContext {
    application_id: String,
    token: String,
    created: Instant,
    // The worker retains this lock until an already-issued synchronous request
    // finishes, even if its async delivery owner is cancelled.
    responded: Arc<tokio::sync::Mutex<Option<bool>>>,
}

// Aborting a queued blocking task prevents it from starting. Tokio cannot abort
// a running synchronous request; the request's worker retains its I/O lock until
// it exits. Only the async owner is allowed to schedule another request.
struct HttpWorkerOwner(tokio::task::AbortHandle);
impl Drop for HttpWorkerOwner {
    fn drop(&mut self) {
        self.0.abort();
    }
}

use async_trait::async_trait;
use bot_core::ws::WebSocketConnection;
use bot_core::{BotConnection, BotError, BotMessage, BotPlatform, BotReply};
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_http::HttpClient;
use serde_json::{Value, json};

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
    interactions: Arc<Mutex<HashMap<(String, String), InteractionContext>>>,
    // Serialize admission/deduplication without holding the context map over I/O.
    defer_lock: Arc<tokio::sync::Mutex<()>>,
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
            interactions: Arc::new(Mutex::new(HashMap::new())),
            defer_lock: Arc::new(tokio::sync::Mutex::new(())),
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

    fn wrap_gateway(&self, inner: Box<dyn BotConnection>) -> PumpedGateway {
        let mut gateway = DiscordGatewayConnection::new(inner, self.config.bot_token.clone());
        gateway.platform = Some(self.clone());
        let (sender, events) = tokio::sync::mpsc::channel(128);
        let reader = tokio::spawn(async move {
            loop {
                // Never defer a command without bounded acceptance space.
                let Ok(permit) = sender.reserve().await else {
                    break;
                };
                match gateway.next_event().await {
                    Ok(Some(event)) => permit.send(Ok(event)),
                    Ok(None) => break,
                    Err(error) => {
                        permit.send(Err(error));
                        break;
                    }
                }
            }
        });
        PumpedGateway { events, reader }
    }

    fn request(
        &self,
        method: &str,
        url: &str,
        payload: &Value,
        authenticated: bool,
    ) -> Result<(), BotError> {
        let auth = format!("Bot {}", self.config.bot_token);
        let mut headers = vec![("Content-Type", "application/json")];
        if authenticated {
            headers.push(("Authorization", auth.as_str()));
        }
        let response = self
            .transport
            .send_with_headers(method, url, &headers, Some(&payload.to_string()))
            // Transport errors may include the webhook URL/token. Never forward them.
            .map_err(|_| BotError::Transport("discord HTTP request failed".into()))?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::Upstream(format!(
                "discord reply failed: HTTP {}",
                response.status
            )));
        }
        Ok(())
    }

    /// Gateway interactions must be deferred before BotRuntime starts any slow
    /// backend. HTTP interactions ingress/automatic command registration is not
    /// provided here; commands must already be registered on the application.
    async fn defer_interaction(&self, event: &Value) -> Result<(), BotError> {
        let Some(message) = parse_discord_interaction(&self.config, event)? else {
            return Ok(());
        };
        let payload = &event["d"];
        let key = (message.chat_id, message.message_id);
        let admission = self.defer_lock.clone().lock_owned().await;
        {
            let mut contexts = self.interactions.lock().unwrap();
            contexts.retain(|_, ctx| ctx.created.elapsed() < INTERACTION_TTL);
            if contexts.contains_key(&key) {
                return Ok(());
            }
        }
        let context = InteractionContext {
            application_id: payload["application_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            token: payload["token"].as_str().unwrap_or_default().to_owned(),
            created: Instant::now(),
            responded: Arc::new(tokio::sync::Mutex::new(Some(false))),
        };
        let url = format!(
            "{}/interactions/{}/{}/callback",
            self.config.api_base.trim_end_matches('/'),
            payload["id"].as_str().unwrap_or_default(),
            context.token
        );
        let (result, admission) = self
            .defer_request(url.clone(), json!({"type":5}), admission)
            .await?;
        let _admission = if let Err(error) = result {
            // Fallback sequencing belongs to the gateway future, not a detached
            // worker. Cancellation cannot unsend the first callback but prevents
            // a subsequent fallback and prevents publishing its reply context.
            let _ = self.defer_request(url, json!({"type":4,"data":{"content":"Bot capability unavailable: defer failed", "allowed_mentions":{"parse":[]}}}), admission).await?;
            return Err(error);
        } else {
            admission
        };
        // Commit only successful admissions. Failed defers neither evict a live
        // completion nor leave a pending entry that can poison a later retry.
        let mut contexts = self.interactions.lock().unwrap();
        contexts.retain(|_, ctx| ctx.created.elapsed() < INTERACTION_TTL);
        if contexts.len() >= MAX_INTERACTIONS {
            if let Some(oldest) = contexts
                .iter()
                .min_by_key(|(_, ctx)| ctx.created)
                .map(|(key, _)| key.clone())
            {
                contexts.remove(&oldest);
            }
        }
        contexts.insert(key, context);
        Ok(())
    }

    async fn defer_request(
        &self,
        url: String,
        payload: Value,
        admission: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(Result<(), BotError>, tokio::sync::OwnedMutexGuard<()>), BotError> {
        let bot = self.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let result = bot.request("POST", &url, &payload, false);
            (result, admission)
        });
        let _owner = HttpWorkerOwner(worker.abort_handle());
        worker
            .await
            .map_err(|_| BotError::Transport("discord HTTP worker failed".into()))
    }

    fn gateway_url(&self) -> Result<String, BotError> {
        let url = format!("{}/gateway/bot", self.config.api_base.trim_end_matches('/'));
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
        Ok(Box::new(self.wrap_gateway(Box::new(ws))))
    }

    fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError> {
        parse_discord_event(&self.config, event)
    }

    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
        self.send_reply_chunks(reply).await
    }
}

impl DiscordBot {
    async fn send_reply_chunks(&self, reply: &BotReply) -> Result<(), BotError> {
        let chunks = discord_chunks(&reply.text);
        if reply
            .reply_to
            .as_deref()
            .is_some_and(|id| id.starts_with(INTERACTION_PREFIX))
        {
            let context = {
                let mut contexts = self.interactions.lock().unwrap();
                contexts.retain(|_, ctx| ctx.created.elapsed() < INTERACTION_TTL);
                let key = (
                    reply.chat_id.clone(),
                    reply.reply_to.clone().unwrap_or_default(),
                );
                contexts.get(&key).cloned().ok_or_else(|| BotError::Unavailable(
                    "discord interaction context missing/expired; terminal delivery after restart or token expiry unavailable".into()))?
            };
            let mut responded = context.responded.clone().lock_owned().await;
            if responded.is_none() {
                return Err(BotError::Unavailable(
                    "discord interaction was not deferred".into(),
                ));
            }
            let base = format!(
                "{}/webhooks/{}/{}",
                self.config.api_base.trim_end_matches('/'),
                context.application_id,
                context.token
            );
            for chunk in chunks {
                let payload = json!({"content":chunk, "allowed_mentions":{"parse":[]}});
                let (method, url) = if *responded == Some(true) {
                    ("POST", base.clone())
                } else {
                    ("PATCH", format!("{base}/messages/@original"))
                };
                let bot = self.clone();
                // One worker can issue only one request. The async owner alone
                // advances the chunk loop. An issued synchronous request cannot
                // be unsent: it retains serialization until completion/HTTP
                // timeout and updates edit state even if delivery was dropped.
                let worker = tokio::task::spawn_blocking(move || {
                    let result = bot.request(method, &url, &payload, false);
                    if result.is_ok() {
                        *responded = Some(true);
                    }
                    (result, responded)
                });
                let _owner = HttpWorkerOwner(worker.abort_handle());
                let (result, state) = worker
                    .await
                    .map_err(|_| BotError::Transport("discord HTTP worker failed".into()))?;
                responded = state;
                result?;
            }
        } else {
            let url = format!(
                "{}/channels/{}/messages",
                self.config.api_base.trim_end_matches('/'),
                reply.chat_id.trim()
            );
            for chunk in chunks {
                let mut part = reply.clone();
                part.text = chunk.to_owned();
                let payload = build_discord_reply(&part);
                let bot = self.clone();
                let url = url.clone();
                let worker =
                    tokio::task::spawn_blocking(move || bot.request("POST", &url, &payload, true));
                let _owner = HttpWorkerOwner(worker.abort_handle());
                worker
                    .await
                    .map_err(|_| BotError::Transport("discord HTTP worker failed".into()))??;
            }
        }
        Ok(())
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

fn discord_chunks(text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        if units + ch.len_utf16() > MAX_MESSAGE_CHARS {
            chunks.push(&text[start..index]);
            start = index;
            units = 0;
        }
        units += ch.len_utf16();
    }
    chunks.push(&text[start..]);
    chunks
}

fn parse_discord_interaction(
    config: &DiscordBotConfig,
    event: &Value,
) -> Result<Option<BotMessage>, BotError> {
    let data = &event["d"];
    if data["type"].as_u64() != Some(2) {
        return Ok(None);
    }
    let required = |field: &str| data[field].as_str().filter(|s| !s.is_empty());
    let (Some(id), Some(chat_id), Some(_), Some(_)) = (
        required("id"),
        required("channel_id"),
        required("application_id"),
        required("token"),
    ) else {
        return Err(BotError::InvalidEvent(
            "discord interaction missing routing context".into(),
        ));
    };
    if !config.allowed_channel_ids.is_empty()
        && !config
            .allowed_channel_ids
            .iter()
            .any(|allowed| allowed == chat_id)
    {
        return Ok(None);
    }
    let user = data
        .get("member")
        .and_then(|member| member.get("user"))
        .or_else(|| data.get("user"));
    let Some(user_id) = user
        .and_then(|user| user["id"].as_str())
        .filter(|s| !s.is_empty())
    else {
        return Err(BotError::InvalidEvent(
            "discord interaction missing user identity".into(),
        ));
    };
    let Some(name) = data["data"]["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(None);
    };
    fn append(parts: &mut Vec<String>, options: &Value, depth: usize) {
        if depth > 16 {
            return;
        }
        if let Some(options) = options.as_array() {
            for option in options {
                if let Some(nested) = option
                    .get("options")
                    .filter(|v| v.as_array().is_some_and(|v| !v.is_empty()))
                {
                    if let Some(name) = option["name"].as_str() {
                        parts.push(name.to_owned());
                    }
                    append(parts, nested, depth + 1);
                } else {
                    match option.get("value") {
                        Some(Value::Bool(true)) => {
                            if let Some(name) = option["name"].as_str() {
                                parts.push(name.to_owned());
                            }
                        }
                        Some(Value::String(s)) => parts.push(s.clone()),
                        Some(Value::Number(n)) => parts.push(n.to_string()),
                        _ => {}
                    }
                }
            }
        }
    }
    let mut parts = vec![format!("/{name}")];
    append(&mut parts, &data["data"]["options"], 0);
    Ok(Some(
        BotMessage::new(PLATFORM_ID, chat_id, parts.join(" "))
            .with_user(user_id)
            .with_message_id(format!("{INTERACTION_PREFIX}{id}"))
            .with_chat_type(if data["guild_id"].as_str().is_some() {
                "channel"
            } else {
                "direct"
            }),
    ))
}

fn parse_discord_event(
    config: &DiscordBotConfig,
    event: &Value,
) -> Result<Option<BotMessage>, BotError> {
    if event["t"] == "INTERACTION_CREATE" {
        return parse_discord_interaction(config, event);
    }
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
        "content": discord_chunks(&reply.text)[0],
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

/// Owns independent protocol progress while BotRuntime is awaiting a backend.
struct PumpedGateway {
    events: tokio::sync::mpsc::Receiver<Result<Value, BotError>>,
    reader: tokio::task::JoinHandle<()>,
}
impl Drop for PumpedGateway {
    fn drop(&mut self) {
        self.reader.abort();
    }
}
#[async_trait]
impl BotConnection for PumpedGateway {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        self.events.recv().await.transpose()
    }
}

/// Wraps the Gateway WebSocket: handles HELLO/IDENTIFY, heartbeats and only
/// surfaces DISPATCH frames to the dispatcher.
struct DiscordGatewayConnection {
    inner: Box<dyn BotConnection>,
    token: String,
    heartbeat_interval: Option<Duration>,
    heartbeat_deadline: Option<tokio::time::Instant>,
    awaiting_heartbeat_ack: bool,
    last_seq: Option<u64>,
    identified: bool,
    platform: Option<DiscordBot>,
}

impl DiscordGatewayConnection {
    fn new(inner: Box<dyn BotConnection>, token: String) -> Self {
        Self {
            inner,
            token,
            heartbeat_interval: None,
            heartbeat_deadline: None,
            awaiting_heartbeat_ack: false,
            last_seq: None,
            identified: false,
            platform: None,
        }
    }
}

#[async_trait]
impl BotConnection for DiscordGatewayConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        loop {
            let frame = match self.heartbeat_interval {
                Some(interval) if self.identified => {
                    let deadline = *self
                        .heartbeat_deadline
                        .get_or_insert_with(|| tokio::time::Instant::now() + interval);
                    if tokio::time::Instant::now() >= deadline {
                        if self.awaiting_heartbeat_ack {
                            return Err(BotError::Unavailable(
                                "discord heartbeat ACK timeout".into(),
                            ));
                        }
                        self.inner
                            .send_event(&json!({"op":1,"d":self.last_seq}))
                            .await?;
                        self.awaiting_heartbeat_ack = true;
                        self.heartbeat_deadline = Some(tokio::time::Instant::now() + interval);
                        continue;
                    }
                    match tokio::time::timeout_at(deadline, self.inner.next_event()).await {
                        Ok(result) => result?,
                        Err(_) => continue,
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
                    self.heartbeat_interval = Some(Duration::from_millis(interval_ms.max(1_000)));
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
                    let event = json!({"t": t, "d": d});
                    if t == "INTERACTION_CREATE" {
                        if let Some(platform) = &self.platform {
                            platform.defer_interaction(&event).await?;
                        }
                    }
                    return Ok(Some(event));
                }
                7 | 9 => {
                    return Err(BotError::Unavailable(
                        "discord gateway requested reconnect/reidentify".into(),
                    ));
                }
                11 => self.awaiting_heartbeat_ack = false,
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

    #[derive(Default)]
    struct RecordingHttp {
        calls: Mutex<Vec<(String, String, Value)>>,
        reject: bool,
    }
    impl HttpClient for RecordingHttp {
        fn send(
            &self,
            method: &str,
            url: &str,
            body: Option<&str>,
        ) -> Result<FixtureResponse, String> {
            self.calls.lock().unwrap().push((
                method.into(),
                url.into(),
                serde_json::from_str(body.unwrap_or("{}")).unwrap(),
            ));
            Ok(response(if self.reject { 500 } else { 200 }, "{}"))
        }
    }
    fn slash() -> Value {
        json!({"op":0, "t":"INTERACTION_CREATE", "d":{
            "type":2, "id":"interaction-1", "application_id":"app", "token":"private-token", "channel_id":"chat", "guild_id":"guild",
            "member":{"user":{"id":"user"}}, "data":{"name":"history", "options":[{"name":"detail", "type":1,"options":[{"name":"id","value":"abc"}, {"name":"full","value":true}, {"name":"ignored","value":false}]}]}
        }})
    }
    fn live_http_stub(
        delay_edit: bool,
    ) -> (
        String,
        tokio::sync::mpsc::UnboundedReceiver<(String, Value)>,
        Arc<std::sync::atomic::AtomicBool>,
        std::sync::mpsc::Sender<()>,
    ) {
        live_http_stub_response(if delay_edit { "PATCH " } else { "never" }, 200)
    }

    fn live_http_stub_response(
        delayed_prefix: &'static str,
        status: u16,
    ) -> (
        String,
        tokio::sync::mpsc::UnboundedReceiver<(String, Value)>,
        Arc<std::sync::atomic::AtomicBool>,
        std::sync::mpsc::Sender<()>,
    ) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = Arc::new(Mutex::new(wait));
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = finished.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                let tx = tx.clone();
                let wait = wait.clone();
                let done = done.clone();
                std::thread::spawn(move || {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let mut buffer = [0; 2048];
                    let (head, body) = loop {
                        let n = stream.read(&mut buffer).unwrap();
                        if n == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&buffer[..n]);
                        if let Some(split) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&bytes[..split]).into_owned();
                            let length: usize = head
                                .lines()
                                .find_map(|line| {
                                    line.to_ascii_lowercase()
                                        .strip_prefix("content-length: ")
                                        .and_then(|s| s.parse().ok())
                                })
                                .unwrap_or(0);
                            if bytes.len() >= split + 4 + length {
                                break (head, bytes[split + 4..].to_vec());
                            }
                        }
                    };
                    assert!(
                        head.to_ascii_lowercase()
                            .contains("content-type: application/json")
                    );
                    assert!(!head.to_ascii_lowercase().contains("authorization:"));
                    let delayed = head.starts_with(delayed_prefix);
                    let _ = tx.send((
                        head.lines().next().unwrap().to_owned(),
                        serde_json::from_slice(&body).unwrap(),
                    ));
                    if delayed {
                        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(1));
                        done.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    let _ = stream.write_all(
                        format!("HTTP/1.1 {status} Response\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")
                            .as_bytes(),
                    );
                });
            }
        });
        (base, rx, finished, release)
    }

    fn live_bot(base: String) -> DiscordBot {
        DiscordBot::new(
            DiscordBotConfig {
                api_base: base,
                ..Default::default()
            },
            Arc::new(dsa_service_http::LiveHttpClient::new(
                dsa_service_http::HttpPolicy {
                    allow_loopback: true,
                    timeout: Duration::from_secs(2),
                    ..Default::default()
                },
            )),
        )
    }

    #[tokio::test]
    async fn live_gateway_defer_then_edit_original() {
        let (base, mut requests, _, _) = live_http_stub(false);
        let bot = live_bot(base);
        let mut gateway = bot.wrap_gateway(Box::new(ScriptedConnection {
            inbound: VecDeque::from([slash()]),
            sent: Arc::new(Mutex::new(Vec::new())),
        }));
        let event = gateway.next_event().await.unwrap().unwrap();
        let message = bot.parse_event(&event).unwrap().unwrap();
        let result = bot
            .send_reply(
                &BotReply::text("chat", "actual transport").with_reply_to(Some(message.message_id)),
            )
            .await;
        assert!(
            result.is_ok(),
            "LiveHttpClient edit-original failed: {result:?}"
        );
        let defer = requests.recv().await.unwrap();
        let edit = requests.recv().await.unwrap();
        assert_eq!(
            defer.0,
            "POST /interactions/interaction-1/private-token/callback HTTP/1.1"
        );
        assert_eq!(defer.1, json!({"type":5}));
        assert_eq!(
            edit.0,
            "PATCH /webhooks/app/private-token/messages/@original HTTP/1.1"
        );
        assert_eq!(
            edit.1,
            json!({"content":"actual transport", "allowed_mentions":{"parse":[]}})
        );
    }

    // Removing cancellation ownership must fail: after the first real HTTP
    // request is issued, dropping delivery must not issue the remaining chunks.
    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_live_delivery_stops_after_in_flight_chunk() {
        let (base, mut requests, _, release) = live_http_stub(true);
        let bot = live_bot(base);
        let mut gateway = bot.wrap_gateway(Box::new(ScriptedConnection {
            inbound: VecDeque::from([slash()]),
            sent: Arc::new(Mutex::new(Vec::new())),
        }));
        gateway.next_event().await.unwrap().unwrap();
        assert_eq!(requests.recv().await.unwrap().1["type"], 5);
        let replying = bot.clone();
        let delivery = tokio::spawn(async move {
            replying
                .send_reply(
                    &BotReply::text("chat", "x".repeat(4100))
                        .with_reply_to(Some("interaction:interaction-1".into())),
                )
                .await
        });
        assert!(requests.recv().await.unwrap().0.starts_with("PATCH "));
        delivery.abort();
        assert!(delivery.await.unwrap_err().is_cancelled());
        // A new legitimate delivery must still wait for the already-issued
        // request: cancellation cannot release its serialization prematurely.
        let following = bot.clone();
        let followup = tokio::spawn(async move {
            following
                .send_reply(
                    &BotReply::text("chat", "legitimate followup")
                        .with_reply_to(Some("interaction:interaction-1".into())),
                )
                .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), requests.recv())
                .await
                .is_err(),
            "cancellation released serialization while synchronous HTTP was in flight"
        );
        // The synchronous request already reached HTTP; only later requests
        // can be prevented. Release it, then observe the production boundary.
        release.send(()).unwrap();
        let request = tokio::time::timeout(Duration::from_millis(500), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(request.0, "POST /webhooks/app/private-token HTTP/1.1");
        assert_eq!(
            request.1["content"], "legitimate followup",
            "cancelled delivery started another chunk request"
        );
        followup.await.unwrap().unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), requests.recv())
                .await
                .is_err(),
            "cancelled delivery started another chunk request"
        );
    }

    #[test]
    fn cancelled_queued_http_workers_never_issue_requests() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            for mode in ["channel", "interaction", "defer"] {
                let http = Arc::new(RecordingHttp::default());
                let bot = DiscordBot::new(Default::default(), http.clone());
                if mode == "interaction" {
                    bot.defer_interaction(&slash()).await.unwrap();
                    http.calls.lock().unwrap().clear();
                }
                let (started, waiting) = tokio::sync::oneshot::channel();
                let (release, blocked) = std::sync::mpsc::channel();
                let blocker = tokio::task::spawn_blocking(move || {
                    started.send(()).unwrap();
                    blocked.recv().unwrap();
                });
                waiting.await.unwrap();
                let worker = tokio::spawn(async move {
                    match mode {
                        "defer" => bot.defer_interaction(&slash()).await,
                        "interaction" => {
                            bot.send_reply(
                                &BotReply::text("chat", "queued reply")
                                    .with_reply_to(Some("interaction:interaction-1".into())),
                            )
                            .await
                        }
                        _ => {
                            bot.send_reply(&BotReply::text("chat", "queued reply"))
                                .await
                        }
                    }
                });
                tokio::task::yield_now().await;
                assert!(!worker.is_finished());
                worker.abort();
                assert!(worker.await.unwrap_err().is_cancelled());
                release.send(()).unwrap();
                blocker.await.unwrap();
                // Drain the single-worker queue before inspecting HTTP effects.
                tokio::task::spawn_blocking(|| ()).await.unwrap();
                assert!(
                    http.calls.lock().unwrap().is_empty(),
                    "cancelled queued HTTP worker issued a request (mode={mode})"
                );
            }
        });
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_gateway_defer_does_not_fallback_or_publish_context() {
        // A failed initial request normally triggers a visible fallback. A dead
        // gateway must not initiate that second request or retain a context.
        for status in [200, 500] {
            let (base, mut requests, finished, release) = live_http_stub_response("POST ", status);
            let bot = live_bot(base);
            let gateway = bot.wrap_gateway(Box::new(ScriptedConnection {
                inbound: VecDeque::from([slash()]),
                sent: Arc::new(Mutex::new(Vec::new())),
            }));
            assert_eq!(requests.recv().await.unwrap().1["type"], 5);
            // PumpedGateway drop aborts its reader, the real production owner.
            drop(gateway);
            tokio::task::yield_now().await;
            release.send(()).unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(150), requests.recv())
                    .await
                    .is_err(),
                "dead gateway started a fallback callback"
            );
            assert!(finished.load(std::sync::atomic::Ordering::SeqCst));
            assert!(
                bot.send_reply(
                    &BotReply::text("chat", "must not publish")
                        .with_reply_to(Some("interaction:interaction-1".into()))
                )
                .await
                .is_err(),
                "dead gateway published a pending reply context"
            );
        }
    }

    struct ChannelGateway {
        inbound: tokio::sync::mpsc::Receiver<Value>,
        sent: tokio::sync::mpsc::UnboundedSender<Value>,
    }
    #[async_trait]
    impl BotConnection for ChannelGateway {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            Ok(self.inbound.recv().await)
        }
        async fn send_event(&mut self, value: &Value) -> Result<(), BotError> {
            let _ = self.sent.send(value.clone());
            Ok(())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn delayed_live_reply_does_not_block_other_slash_ack_or_heartbeat() {
        let (base, mut requests, finished, release) = live_http_stub(true);
        let bot = live_bot(base);
        let (inject, inbound) = tokio::sync::mpsc::channel(8);
        let (sent, mut outgoing) = tokio::sync::mpsc::unbounded_channel();
        let mut gateway = bot.wrap_gateway(Box::new(ChannelGateway { inbound, sent }));
        inject.send(slash()).await.unwrap();
        gateway.next_event().await.unwrap().unwrap();
        assert_eq!(requests.recv().await.unwrap().1["type"], 5);
        let replying = bot.clone();
        let reply = tokio::spawn(async move {
            replying
                .send_reply(
                    &BotReply::text("chat", "A")
                        .with_reply_to(Some("interaction:interaction-1".into())),
                )
                .await
        });
        let patch = requests.recv().await.unwrap();
        assert!(patch.0.starts_with("PATCH "));
        let mut second = slash();
        second["d"]["id"] = json!("interaction-2");
        inject.send(second).await.unwrap();
        inject.send(json!({"op":1})).await.unwrap();
        let callback = tokio::time::timeout(Duration::from_millis(500), requests.recv()).await;
        let heartbeat = tokio::time::timeout(Duration::from_millis(500), outgoing.recv()).await;
        let completed_before_b = finished.load(std::sync::atomic::Ordering::SeqCst);
        let _ = release.send(());
        reply.await.unwrap().unwrap();
        assert!(
            callback.is_ok(),
            "B did not receive a defer while A was pending"
        );
        assert_eq!(callback.unwrap().unwrap().1["type"], 5);
        assert_eq!(heartbeat.unwrap().unwrap()["op"], 1);
        assert!(
            !completed_before_b,
            "B ACK/heartbeat waited for A's delayed HTTP response (or blocking I/O stalled current-thread runtime)"
        );
        // A's second response must remain a followup, not another original edit.
        bot.send_reply(
            &BotReply::text("chat", "A followup")
                .with_reply_to(Some("interaction:interaction-1".into())),
        )
        .await
        .unwrap();
        assert_eq!(
            requests.recv().await.unwrap().0,
            "POST /webhooks/app/private-token HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn failed_defer_at_capacity_preserves_oldest_reply_and_allows_retry() {
        struct ToggleHttp {
            reject: std::sync::atomic::AtomicBool,
            recording: RecordingHttp,
        }
        impl HttpClient for ToggleHttp {
            fn send(
                &self,
                method: &str,
                url: &str,
                body: Option<&str>,
            ) -> Result<FixtureResponse, String> {
                let mut result = self.recording.send(method, url, body)?;
                if self.reject.load(std::sync::atomic::Ordering::SeqCst) {
                    result.status = 500;
                }
                Ok(result)
            }
        }
        let http = Arc::new(ToggleHttp {
            reject: std::sync::atomic::AtomicBool::new(false),
            recording: RecordingHttp::default(),
        });
        let bot = DiscordBot::new(Default::default(), http.clone());
        for index in 0..1024 {
            let mut event = slash();
            event["d"]["id"] = json!(format!("existing-{index}"));
            bot.defer_interaction(&event).await.unwrap();
        }
        let mut failed = slash();
        failed["d"]["id"] = json!("failed-admission");
        http.reject.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(bot.defer_interaction(&failed).await.is_err());
        http.reject
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let oldest = bot
            .send_reply(
                &BotReply::text("chat", "oldest completion")
                    .with_reply_to(Some("interaction:existing-0".into())),
            )
            .await;
        assert!(
            oldest.is_ok(),
            "failed defer evicted unrelated oldest reply: {oldest:?}"
        );
        assert_eq!(bot.interactions.lock().unwrap().len(), 1024);
        assert!(
            !bot.interactions
                .lock()
                .unwrap()
                .contains_key(&("chat".into(), "interaction:failed-admission".into())),
            "failed admission retained poisoned pending context"
        );
        // The failed identity can subsequently be admitted, deduped, and used.
        bot.defer_interaction(&failed).await.unwrap();
        let before_duplicate = http.recording.calls.lock().unwrap().len();
        bot.defer_interaction(&failed).await.unwrap();
        assert_eq!(http.recording.calls.lock().unwrap().len(), before_duplicate);
        assert_eq!(bot.interactions.lock().unwrap().len(), 1024);
        bot.send_reply(
            &BotReply::text("chat", "retried completion")
                .with_reply_to(Some("interaction:failed-admission".into())),
        )
        .await
        .unwrap();
    }

    #[test]
    fn slash_options_preserve_command_identity() {
        let message = parse_discord_event(&DiscordBotConfig::default(), &slash())
            .unwrap()
            .expect("slash command normalized");
        assert_eq!(message.text, "/history detail abc full");
        assert_eq!(message.user_id, "user");
        assert!(message.message_id.starts_with("interaction:"));
        let mut empty = slash();
        empty["d"]["data"] = json!({"name":"help"});
        assert_eq!(
            parse_discord_event(&DiscordBotConfig::default(), &empty)
                .unwrap()
                .unwrap()
                .text,
            "/help"
        );
    }
    #[tokio::test]
    async fn channel_reply_chunks_preserve_all_unicode_content() {
        let http = Arc::new(RecordingHttp::default());
        let bot = DiscordBot::new(Default::default(), http.clone());
        let text = "股🦀".repeat(1500);
        bot.send_reply(&BotReply::text("chat", &text))
            .await
            .unwrap();
        let calls = http.calls.lock().unwrap();
        assert!(calls.len() > 1);
        assert!(
            calls
                .iter()
                .all(|(_, _, v)| v["content"].as_str().unwrap().encode_utf16().count() <= 2000)
        );
        assert_eq!(
            calls
                .iter()
                .map(|(_, _, v)| v["content"].as_str().unwrap())
                .collect::<String>(),
            text
        );
    }
    #[tokio::test]
    async fn reconnect_and_invalid_session_end_gateway_connection() {
        for opcode in [7, 9] {
            let inner = ScriptedConnection {
                inbound: VecDeque::from([json!({"op":opcode, "d":false})]),
                sent: Arc::new(Mutex::new(Vec::new())),
            };
            let mut gateway = DiscordGatewayConnection::new(Box::new(inner), "token".into());
            assert!(matches!(
                gateway.next_event().await,
                Err(BotError::Unavailable(_))
            ));
        }
    }

    #[tokio::test]
    async fn gateway_defers_before_dispatch_edits_original_and_sends_followups() {
        let http = Arc::new(RecordingHttp::default());
        let bot = DiscordBot::new(Default::default(), http.clone());
        let inner = ScriptedConnection {
            inbound: VecDeque::from([slash(), slash()]),
            sent: Arc::new(Mutex::new(Vec::new())),
        };
        let mut gateway = bot.wrap_gateway(Box::new(inner));
        let event = gateway.next_event().await.unwrap().unwrap();
        {
            let calls = http.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].2["type"], 5);
        }
        let message = bot.parse_event(&event).unwrap().unwrap();
        bot.send_reply(
            &BotReply::text("chat", "x".repeat(2100))
                .with_reply_to(Some(message.message_id.clone())),
        )
        .await
        .unwrap();
        gateway.next_event().await.unwrap().unwrap();
        {
            let calls = http.calls.lock().unwrap();
            assert_eq!(calls.len(), 3, "duplicates are not deferred twice");
            assert_eq!(calls[1].0, "PATCH");
            assert!(
                calls[1]
                    .1
                    .ends_with("/webhooks/app/private-token/messages/@original")
            );
            assert_eq!(calls[2].0, "POST");
            assert!(calls[2].1.ends_with("/webhooks/app/private-token"));
        }
        assert!(
            bot.send_reply(
                &BotReply::text("wrong-chat", "failure")
                    .with_reply_to(Some(message.message_id.clone()))
            )
            .await
            .is_err()
        );
        let fresh = DiscordBot::new(Default::default(), http.clone());
        assert!(
            fresh
                .send_reply(
                    &BotReply::text("chat", "failure")
                        .with_reply_to(Some(message.message_id.clone()))
                )
                .await
                .is_err()
        );
        // Backend failures remain visible via the same deferred reply path.
        bot.send_reply(
            &BotReply::text("chat", "分析任务提交失败").with_reply_to(Some(message.message_id)),
        )
        .await
        .unwrap();
        assert_eq!(
            http.calls.lock().unwrap().last().unwrap().2["content"],
            "分析任务提交失败"
        );
    }

    #[tokio::test]
    async fn gateway_defers_queued_interactions_without_runtime_polling() {
        let http = Arc::new(RecordingHttp::default());
        let bot = DiscordBot::new(Default::default(), http.clone());
        let mut second = slash();
        second["d"]["id"] = json!("interaction-2");
        let inner = ScriptedConnection {
            inbound: VecDeque::from([slash(), second]),
            sent: Arc::new(Mutex::new(Vec::new())),
        };
        let _gateway = bot.wrap_gateway(Box::new(inner));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            http.calls.lock().unwrap().len(),
            2,
            "backend wait must not prevent next defer"
        );
    }

    #[tokio::test]
    async fn rejected_defer_never_reaches_backend_and_redacts_transport_context() {
        let http = Arc::new(RecordingHttp {
            reject: true,
            ..Default::default()
        });
        let bot = DiscordBot::new(Default::default(), http.clone());
        let inner = ScriptedConnection {
            inbound: VecDeque::from([slash()]),
            sent: Arc::new(Mutex::new(Vec::new())),
        };
        let mut gateway = bot.wrap_gateway(Box::new(inner));
        let error = gateway.next_event().await.unwrap_err();
        assert!(!error.to_string().contains("private-token"));
        let calls = http.calls.lock().unwrap();
        assert_eq!(calls[1].2["type"], 4, "attempt a visible failure callback");
    }

    struct BusyGateway {
        sent: Arc<Mutex<Vec<Value>>>,
        ack: bool,
    }
    #[async_trait]
    impl BotConnection for BusyGateway {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            if self.ack {
                self.ack = false;
                return Ok(Some(json!({"op":11})));
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
            Ok(Some(json!({"op":0,"t":"MESSAGE_CREATE","s":1,"d":{}})))
        }
        async fn send_event(&mut self, value: &Value) -> Result<(), BotError> {
            self.sent.lock().unwrap().push(value.clone());
            self.ack = value["op"] == 1;
            Ok(())
        }
    }
    #[tokio::test]
    async fn busy_gateway_does_not_postpone_heartbeats_forever() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut gateway = DiscordGatewayConnection::new(
            Box::new(BusyGateway {
                sent: sent.clone(),
                ack: false,
            }),
            "token".into(),
        );
        gateway.identified = true;
        gateway.heartbeat_interval = Some(Duration::from_millis(10));
        for _ in 0..12 {
            gateway.next_event().await.unwrap();
        }
        assert!(sent.lock().unwrap().iter().any(|frame| frame["op"] == 1));
    }

    #[tokio::test]
    async fn bounded_ingress_does_not_defer_an_interaction_it_cannot_retain() {
        let http = Arc::new(RecordingHttp::default());
        let bot = DiscordBot::new(Default::default(), http.clone());
        let inbound = (0..129)
            .map(|index| {
                let mut event = slash();
                event["d"]["id"] = json!(format!("id-{index}"));
                event
            })
            .collect();
        let _gateway = bot.wrap_gateway(Box::new(ScriptedConnection {
            inbound,
            sent: Arc::new(Mutex::new(Vec::new())),
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(http.calls.lock().unwrap().len(), 128);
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
        assert!(
            parse_discord_event(&config, &other_channel)
                .unwrap()
                .is_none()
        );

        let other_event = json!({"t": "TYPING_START", "d": {}});
        assert!(
            parse_discord_event(&config, &other_event)
                .unwrap()
                .is_none()
        );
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
