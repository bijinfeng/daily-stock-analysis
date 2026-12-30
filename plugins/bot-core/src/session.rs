//! SQLite-backed bot session mapping.
//!
//! `(platform, chat_id)` maps deterministically to a `conversation_sessions`
//! row with `kind = 'bot'`; inbound and outbound messages are stored in
//! `conversation_messages` and inbound `message_id` values are deduplicated
//! through `metadata_json`.

use std::sync::Arc;

use chrono::Utc;
use dsa_service_storage::Database;
use rusqlite::{params, OptionalExtension};
use serde_json::json;

use crate::{BotError, BotMessage, BotReply};

pub const BOT_SESSION_KIND: &str = "bot";

/// Deterministic conversation session id for a bot chat.
pub fn bot_session_id(platform: &str, chat_id: &str) -> String {
    format!("bot:{}:{}", platform.trim(), chat_id.trim())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotHistoryEntry {
    pub role: String,
    pub content: String,
}

#[derive(Clone)]
pub struct BotSessionStore {
    db: Arc<Database>,
}

impl BotSessionStore {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    fn storage(error: impl std::fmt::Display) -> BotError {
        BotError::Storage(error.to_string())
    }

    /// Ensures the `kind='bot'` session row exists and refreshes `updated_at`.
    pub fn ensure_session(&self, platform: &str, chat_id: &str) -> Result<String, BotError> {
        let session_id = bot_session_id(platform, chat_id);
        let now = Utc::now().to_rfc3339();
        let conn = self.db.connection().map_err(Self::storage)?;
        conn.execute(
            "INSERT OR IGNORE INTO conversation_sessions(id, title, kind, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![
                session_id,
                format!("{} {}", platform.trim(), chat_id.trim()),
                BOT_SESSION_KIND,
                now
            ],
        )
        .map_err(Self::storage)?;
        conn.execute(
            "UPDATE conversation_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )
        .map_err(Self::storage)?;
        Ok(session_id)
    }

    pub fn session_for(
        &self,
        platform: &str,
        chat_id: &str,
    ) -> Result<Option<String>, BotError> {
        let session_id = bot_session_id(platform, chat_id);
        let conn = self.db.connection().map_err(Self::storage)?;
        let found: Option<String> = conn
            .query_row(
                "SELECT id FROM conversation_sessions WHERE id = ?1 AND kind = ?2",
                params![session_id, BOT_SESSION_KIND],
                |row| row.get(0),
            )
            .optional()
            .map_err(Self::storage)?;
        Ok(found)
    }

    /// Records an inbound user message. Returns `false` when the platform
    /// message id was already processed for this chat.
    pub fn record_inbound(&self, message: &BotMessage) -> Result<bool, BotError> {
        let session_id = self.ensure_session(&message.platform, &message.chat_id)?;
        let conn = self.db.connection().map_err(Self::storage)?;
        if !message.message_id.trim().is_empty() {
            let duplicate: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM conversation_messages \
                     WHERE session_id = ?1 AND role = 'user' \
                       AND json_extract(metadata_json, '$.message_id') = ?2 LIMIT 1",
                    params![session_id, message.message_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(Self::storage)?;
            if duplicate.is_some() {
                return Ok(false);
            }
        }
        let now = Utc::now().to_rfc3339();
        let metadata = json!({
            "platform": message.platform,
            "message_id": message.message_id,
            "user_id": message.user_id,
            "chat_type": message.chat_type,
            "mentioned": message.mentioned,
        });
        conn.execute(
            "INSERT INTO conversation_messages(session_id, role, content, metadata_json, created_at) \
             VALUES (?1, 'user', ?2, ?3, ?4)",
            params![session_id, message.text, metadata.to_string(), now],
        )
        .map_err(Self::storage)?;
        conn.execute(
            "UPDATE conversation_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )
        .map_err(Self::storage)?;
        Ok(true)
    }

    pub fn record_outbound(
        &self,
        platform: &str,
        chat_id: &str,
        reply: &BotReply,
    ) -> Result<String, BotError> {
        let session_id = self.ensure_session(platform, chat_id)?;
        let now = Utc::now().to_rfc3339();
        let metadata = json!({
            "platform": platform,
            "in_reply_to": reply.reply_to,
            "markdown": reply.markdown,
        });
        let conn = self.db.connection().map_err(Self::storage)?;
        conn.execute(
            "INSERT INTO conversation_messages(session_id, role, content, metadata_json, created_at) \
             VALUES (?1, 'assistant', ?2, ?3, ?4)",
            params![session_id, reply.text, metadata.to_string(), now],
        )
        .map_err(Self::storage)?;
        conn.execute(
            "UPDATE conversation_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )
        .map_err(Self::storage)?;
        Ok(session_id)
    }

    pub fn history(
        &self,
        platform: &str,
        chat_id: &str,
        limit: usize,
    ) -> Result<Vec<BotHistoryEntry>, BotError> {
        let session_id = bot_session_id(platform, chat_id);
        let conn = self.db.connection().map_err(Self::storage)?;
        let mut stmt = conn
            .prepare(
                "SELECT role, content FROM conversation_messages WHERE session_id = ?1 \
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(Self::storage)?;
        let mut rows = stmt
            .query_map(params![session_id, limit as i64], |row| {
                Ok(BotHistoryEntry {
                    role: row.get(0)?,
                    content: row.get(1)?,
                })
            })
            .map_err(Self::storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Self::storage)?;
        rows.reverse();
        Ok(rows)
    }
}
