use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Normalized inbound message produced by a platform protocol adapter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotMessage {
    pub platform: String,
    pub chat_id: String,
    #[serde(default)]
    pub chat_type: String,
    #[serde(default)]
    pub user_id: String,
    pub text: String,
    #[serde(default)]
    pub message_id: String,
    #[serde(default)]
    pub mentioned: bool,
}

impl BotMessage {
    pub fn new(
        platform: impl Into<String>,
        chat_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            platform: platform.into(),
            chat_id: chat_id.into(),
            chat_type: "direct".into(),
            user_id: String::new(),
            text: text.into(),
            message_id: String::new(),
            mentioned: false,
        }
    }

    pub fn with_chat_type(mut self, chat_type: impl Into<String>) -> Self {
        self.chat_type = chat_type.into();
        self
    }

    pub fn with_user(mut self, user_id: impl Into<String>) -> Self {
        self.user_id = user_id.into();
        self
    }

    pub fn with_message_id(mut self, message_id: impl Into<String>) -> Self {
        self.message_id = message_id.into();
        self
    }

    pub fn with_mentioned(mut self, mentioned: bool) -> Self {
        self.mentioned = mentioned;
        self
    }
}

/// Outbound reply routed back through the originating platform.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotReply {
    pub chat_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub markdown: bool,
}

impl BotReply {
    pub fn text(chat_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            text: text.into(),
            reply_to: None,
            markdown: true,
        }
    }

    pub fn with_reply_to(mut self, reply_to: Option<String>) -> Self {
        self.reply_to = reply_to;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotPlatformDescriptor {
    pub id: String,
    pub plugin_id: String,
    pub display_name: String,
    pub configured: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum BotError {
    #[error("bot platform is not configured: {0}")]
    NotConfigured(String),
    #[error("bot platform is disabled: {0}")]
    Disabled(String),
    #[error("invalid event: {0}")]
    InvalidEvent(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("upstream error: {0}")]
    Upstream(String),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("unavailable: {0}")]
    Unavailable(String),
}

/// Long-connection abstraction. Real platform crates wrap a WebSocket
/// connection (or another streaming transport) behind this trait; tests use
/// scripted in-memory connections.
#[async_trait]
pub trait BotConnection: Send {
    /// Wait for the next inbound platform event. `Ok(None)` ends the stream.
    async fn next_event(&mut self) -> Result<Option<Value>, BotError>;

    /// Send a raw control payload (ack, heartbeat, identify, reply frame).
    async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
        let _ = payload;
        Err(BotError::Unsupported(
            "connection does not support sending".into(),
        ))
    }
}

/// Contract implemented by each `bot-<platform>` plugin.
#[async_trait]
pub trait BotPlatform: Send + Sync {
    /// Stable platform id without the `bot.` prefix, e.g. `discord`.
    fn id(&self) -> &str;
    /// Host plugin manifest id, e.g. `bot.discord`.
    fn manifest_id(&self) -> &str;
    fn display_name(&self) -> &str;
    /// Credentials present and the platform's enable flag is on.
    fn is_configured(&self) -> bool;
    /// Open the platform long connection.
    async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError>;
    /// Parse a raw platform event into a normalized message. Returns `None`
    /// for events that should be ignored (heartbeats, non-message events).
    fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError>;
    /// Send a reply through the platform's HTTP/WS API.
    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError>;
}
