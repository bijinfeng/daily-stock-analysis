//! Command parsing and routing shared by every bot platform.

use std::sync::Arc;

use async_trait::async_trait;
use dsa_service_storage::Database;

use crate::{BotError, BotMessage, BotReply, BotSessionStore, bot_session_id};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotCommand {
    Help,
    Status,
    Quote(String),
    Analyze(String),
    Unknown(String),
    Chat(String),
}

/// Parses `/command args` (also accepts `!` and full-width `！` prefixes).
pub fn parse_command(text: &str) -> BotCommand {
    let trimmed = text.trim();
    let Some(rest) = trimmed
        .strip_prefix('/')
        .or_else(|| trimmed.strip_prefix('!'))
        .or_else(|| trimmed.strip_prefix('！'))
    else {
        return BotCommand::Chat(trimmed.to_owned());
    };
    let mut parts = rest.split_whitespace();
    let name = parts.next().unwrap_or_default().to_ascii_lowercase();
    let argument = parts.collect::<Vec<_>>().join(" ");
    match name.as_str() {
        "" | "help" | "帮助" => BotCommand::Help,
        "status" | "状态" => BotCommand::Status,
        "quote" | "q" | "行情" => BotCommand::Quote(argument),
        "analyze" | "analysis" | "分析" => BotCommand::Analyze(argument),
        other => BotCommand::Unknown(other.to_owned()),
    }
}

pub fn help_text() -> &'static str {
    "可用命令：\n\
     /help - 查看命令说明\n\
     /status - 查看服务状态\n\
     /quote <代码> - 查询实时行情，例如 /quote 600519\n\
     /analyze <代码> - 查看最近一次分析报告，例如 /analyze 600519\n\
     直接发送消息即可与策略分析助手对话（需配置 LLM）。"
}

/// Service bridge implemented by the server composition root so `bot-core`
/// stays independent of market/analysis/agent crates.
#[async_trait]
pub trait BotBackend: Send + Sync {
    fn status(&self) -> String {
        "DSA bot online".to_owned()
    }

    fn chat_available(&self) -> bool {
        false
    }

    async fn quote(&self, symbol: &str) -> Result<String, BotError>;
    async fn analyze(&self, symbol: &str) -> Result<String, BotError>;

    async fn chat(&self, session_id: &str, text: &str) -> Result<String, BotError> {
        let _ = (session_id, text);
        Err(BotError::Unavailable("agent chat is not available".into()))
    }
}

#[derive(Clone)]
pub struct BotDispatcher {
    sessions: BotSessionStore,
    backend: Arc<dyn BotBackend>,
}

impl BotDispatcher {
    pub fn new(db: Arc<Database>, backend: Arc<dyn BotBackend>) -> Self {
        Self {
            sessions: BotSessionStore::new(db),
            backend,
        }
    }

    pub fn sessions(&self) -> &BotSessionStore {
        &self.sessions
    }

    /// Handles one inbound message: dedupe, persist, route, persist reply.
    pub async fn dispatch(&self, message: BotMessage) -> Result<Option<BotReply>, BotError> {
        if message.text.trim().is_empty() {
            return Ok(None);
        }
        if !self.sessions.record_inbound(&message)? {
            return Ok(None);
        }
        let session_id = bot_session_id(&message.platform, &message.user_id, &message.chat_id);
        let text = self.respond(&session_id, &message.text).await;
        let reply = BotReply {
            chat_id: message.chat_id.clone(),
            text,
            reply_to: (!message.message_id.trim().is_empty()).then(|| message.message_id.clone()),
            markdown: true,
        };
        self.sessions.record_outbound(
            &message.platform,
            &message.user_id,
            &message.chat_id,
            &reply,
        )?;
        Ok(Some(reply))
    }

    /// Produces reply text for a command or free-text message.
    pub async fn respond(&self, session_id: &str, text: &str) -> String {
        let text = text.trim();
        if text.is_empty() {
            return help_text().to_owned();
        }
        match parse_command(text) {
            BotCommand::Help => help_text().to_owned(),
            BotCommand::Status => self.backend.status(),
            BotCommand::Quote(symbol) => {
                let symbol = symbol.trim();
                if symbol.is_empty() {
                    "用法：/quote <代码>，例如 /quote 600519".to_owned()
                } else {
                    match self.backend.quote(symbol).await {
                        Ok(reply) => reply,
                        Err(error) => format!("行情查询失败：{error}"),
                    }
                }
            }
            BotCommand::Analyze(symbol) => {
                let symbol = symbol.trim();
                if symbol.is_empty() {
                    "用法：/analyze <代码>，例如 /analyze 600519".to_owned()
                } else {
                    match self.backend.analyze(symbol).await {
                        Ok(reply) => reply,
                        Err(error) => format!("分析查询失败：{error}"),
                    }
                }
            }
            BotCommand::Unknown(name) => {
                format!("未知命令：/{name}\n\n{}", help_text())
            }
            BotCommand::Chat(text) => {
                if self.backend.chat_available() {
                    match self.backend.chat(session_id, &text).await {
                        Ok(reply) if !reply.trim().is_empty() => reply,
                        Ok(_) => format!("暂时没有返回内容。\n\n{}", help_text()),
                        Err(error) => {
                            format!("分析助手暂时不可用：{error}\n\n{}", help_text())
                        }
                    }
                } else {
                    format!(
                        "未配置分析助手（LLM），当前仅支持命令模式。\n\n{}",
                        help_text()
                    )
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_service_storage::Database;

    struct FakeBackend {
        chat: bool,
    }

    #[async_trait]
    impl BotBackend for FakeBackend {
        fn status(&self) -> String {
            "status: ok".into()
        }

        fn chat_available(&self) -> bool {
            self.chat
        }

        async fn quote(&self, symbol: &str) -> Result<String, BotError> {
            Ok(format!("quote {symbol}"))
        }

        async fn analyze(&self, symbol: &str) -> Result<String, BotError> {
            Ok(format!("analyze {symbol}"))
        }

        async fn chat(&self, session_id: &str, text: &str) -> Result<String, BotError> {
            Ok(format!("chat {session_id}: {text}"))
        }
    }

    fn database() -> Arc<Database> {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        db
    }

    #[test]
    fn parses_supported_commands_and_prefixes() {
        assert_eq!(parse_command("/help"), BotCommand::Help);
        assert_eq!(parse_command("!status"), BotCommand::Status);
        assert_eq!(
            parse_command("/quote 600519"),
            BotCommand::Quote("600519".into())
        );
        assert_eq!(
            parse_command("/analyze 000001"),
            BotCommand::Analyze("000001".into())
        );
        assert_eq!(
            parse_command("/unknown"),
            BotCommand::Unknown("unknown".into())
        );
        assert_eq!(
            parse_command("hello there"),
            BotCommand::Chat("hello there".into())
        );
    }

    #[tokio::test]
    async fn dispatches_commands_and_free_text() {
        let db = database();
        let dispatcher = BotDispatcher::new(db.clone(), Arc::new(FakeBackend { chat: true }));
        assert!(dispatcher.respond("s", "/help").await.contains("/quote"));
        assert_eq!(dispatcher.respond("s", "/status").await, "status: ok");
        assert_eq!(
            dispatcher.respond("s", "/quote 600519").await,
            "quote 600519"
        );
        assert_eq!(
            dispatcher.respond("s", "/analyze 600519").await,
            "analyze 600519"
        );
        assert_eq!(
            dispatcher.respond("s", "今天大盘怎么样").await,
            "chat s: 今天大盘怎么样"
        );
        assert!(dispatcher.respond("s", "/quote").await.contains("用法"));
        assert!(dispatcher.respond("s", "/nope").await.contains("未知命令"));
    }

    #[tokio::test]
    async fn free_text_falls_back_to_help_without_agent() {
        let dispatcher = BotDispatcher::new(database(), Arc::new(FakeBackend { chat: false }));
        let reply = dispatcher.respond("s", "hello").await;
        assert!(reply.contains("未配置分析助手"));
        assert!(reply.contains("/help"));
    }

    #[tokio::test]
    async fn dispatch_persists_bot_session_and_dedupes_message_ids() {
        let db = database();
        let dispatcher = BotDispatcher::new(db.clone(), Arc::new(FakeBackend { chat: false }));
        let message = BotMessage::new("discord", "chan-1", "/status")
            .with_user("user-1")
            .with_message_id("m-1");
        let first = dispatcher.dispatch(message.clone()).await.unwrap();
        assert!(first.is_some());
        let second = dispatcher.dispatch(message).await.unwrap();
        assert!(second.is_none(), "duplicate message_id must be ignored");

        let session_id = dispatcher
            .sessions()
            .session_for("discord", "user-1", "chan-1")
            .unwrap()
            .expect("bot session persisted");
        assert_eq!(session_id, "bot:v2:[\"discord\",\"user-1\",\"chan-1\"]");
        let history = dispatcher
            .sessions()
            .history("discord", "user-1", "chan-1", 10)
            .unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, "user");
        assert_eq!(history[1].role, "assistant");

        let conn = db.connection().unwrap();
        let kind: String = conn
            .query_row(
                "SELECT kind FROM conversation_sessions WHERE id = ?1",
                [&session_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kind, "bot");
    }
}
