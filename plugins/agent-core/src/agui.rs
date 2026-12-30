//! AG-UI 1.0 event encoder.
//!
//! Maps the agent-core event vocabulary onto the frozen AG-UI 1.0 SSE wire
//! contract (`data: <json>\n\n`).

use serde_json::{json, Value};
use uuid::Uuid;

pub const BASIC_CATALOG_V1_ID: &str =
    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

/// Encodes one run's events. Emits the AG-UI event shapes documented in
/// `docs/AGENT_FRAMEWORK_AGUI_A2UI_EVALUATION.md` and the frontend contract.
pub struct AgUiEncoder {
    pub thread_id: String,
    pub run_id: String,
    pub message_id: String,
    text_started: bool,
    text_ended: bool,
}

impl AgUiEncoder {
    pub fn new(thread_id: impl Into<String>, run_id: impl Into<String>) -> Self {
        Self {
            thread_id: thread_id.into(),
            run_id: run_id.into(),
            message_id: format!("msg_{}", Uuid::new_v4().simple()),
            text_started: false,
            text_ended: false,
        }
    }

    pub fn run_started(&self) -> Value {
        json!({
            "type": "RUN_STARTED",
            "threadId": self.thread_id,
            "runId": self.run_id,
        })
    }

    /// Start the assistant text message if it has not started yet.
    pub fn text_started(&mut self) -> Option<Value> {
        if self.text_started {
            return None;
        }
        self.text_started = true;
        Some(json!({
            "type": "TEXT_MESSAGE_START",
            "messageId": self.message_id,
            "role": "assistant",
        }))
    }

    /// Emit a text delta; starts the message first if needed.
    pub fn text_delta(&mut self, delta: &str) -> Vec<Value> {
        let mut events = Vec::new();
        if delta.is_empty() {
            return events;
        }
        if let Some(start) = self.text_started() {
            events.push(start);
        }
        events.push(json!({
            "type": "TEXT_MESSAGE_CONTENT",
            "messageId": self.message_id,
            "delta": delta,
        }));
        events
    }

    /// Close the assistant text message if it was opened.
    pub fn text_end(&mut self) -> Option<Value> {
        if !self.text_started || self.text_ended {
            return None;
        }
        self.text_ended = true;
        Some(json!({
            "type": "TEXT_MESSAGE_END",
            "messageId": self.message_id,
        }))
    }

    pub fn tool_call_start(&self, tool_call_id: &str, name: &str) -> Value {
        json!({
            "type": "TOOL_CALL_START",
            "toolCallId": tool_call_id,
            "toolCallName": name,
            "parentMessageId": self.message_id,
        })
    }

    pub fn tool_call_args(&self, tool_call_id: &str, delta: &str) -> Value {
        json!({
            "type": "TOOL_CALL_ARGS",
            "toolCallId": tool_call_id,
            "delta": delta,
        })
    }

    pub fn tool_call_end(&self, tool_call_id: &str) -> Value {
        json!({
            "type": "TOOL_CALL_END",
            "toolCallId": tool_call_id,
        })
    }

    pub fn tool_call_result(&self, tool_call_id: &str, content: &str) -> Value {
        json!({
            "type": "TOOL_CALL_RESULT",
            "messageId": self.message_id,
            "toolCallId": tool_call_id,
            "content": content,
            "role": "tool",
        })
    }

    pub fn activity_snapshot(&self, activity_type: &str, content: Value) -> Value {
        json!({
            "type": "ACTIVITY_SNAPSHOT",
            "messageId": self.message_id,
            "activityType": activity_type,
            "content": content,
            "replace": true,
        })
    }

    pub fn run_finished(&self) -> Value {
        json!({
            "type": "RUN_FINISHED",
            "threadId": self.thread_id,
            "runId": self.run_id,
        })
    }

    pub fn run_error(&self, message: &str, code: &str) -> Value {
        json!({
            "type": "RUN_ERROR",
            "message": message,
            "code": code,
        })
    }
}

/// Serialize one AG-UI event as an SSE frame.
pub fn sse_frame(event: &Value) -> String {
    format!(
        "data: {}\n\n",
        serde_json::to_string(event).unwrap_or_else(|_| "{}".into())
    )
}
