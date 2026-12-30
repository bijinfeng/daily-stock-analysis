//! Agent chat API over `agent-core` (Rig runtime, AG-UI 1.0 SSE stream, A2UI
//! surfaces), the conversation tables and the embedded strategy packs.

use std::sync::Arc;

use agent_core::agui::sse_frame;
use agent_core::{AgentService, StreamRequest};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use dsa_service_api::{ApiError, ApiState};
use dsa_service_storage::Database;
use notify_core::service::{NotifyService, SendOptions};
use notify_core::NotificationMessage;
use rig_core::message::Message;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

fn strategy_packs(state: &ApiState) -> Vec<agent_core::StrategyPack> {
    state
        .extension::<AgentService>()
        .map(|service| service.strategies().to_vec())
        .unwrap_or_else(agent_core::strategy_packs)
}

fn default_skill_id(packs: &[agent_core::StrategyPack]) -> String {
    packs
        .iter()
        .find(|pack| pack.name == "bull_trend")
        .or_else(|| packs.first())
        .map(|pack| pack.name.clone())
        .unwrap_or_default()
}

fn database(state: &ApiState) -> Result<Arc<Database>, ApiError> {
    state
        .extension::<Database>()
        .ok_or_else(|| ApiError::service_unavailable("database is not attached"))
}

fn storage_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal_error(format!("storage: {error}"))
}

fn agent_service(state: &ApiState) -> Result<AgentService, ApiError> {
    let service = state
        .extension::<AgentService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("agent-core is not attached"))?;
    let status = service.status();
    if !status.available {
        return Err(ApiError::service_unavailable(status.message));
    }
    Ok(service)
}

async fn skills(State(state): State<Arc<ApiState>>) -> Json<Value> {
    let packs = strategy_packs(&state);
    let default = default_skill_id(&packs);
    let items: Vec<Value> = packs
        .iter()
        .map(|pack| {
            json!({
                "id": pack.name,
                "name": if pack.display_name.is_empty() { &pack.name } else { &pack.display_name },
                "description": pack.description,
                "category": pack.category,
                "version": pack.version,
            })
        })
        .collect();
    Json(json!({ "skills": items, "default_skill_id": default }))
}

async fn strategies(State(state): State<Arc<ApiState>>) -> Json<Value> {
    let packs = strategy_packs(&state);
    let default = default_skill_id(&packs);
    let items: Vec<Value> = packs
        .iter()
        .map(|pack| {
            json!({
                "id": pack.name,
                "name": if pack.display_name.is_empty() { &pack.name } else { &pack.display_name },
                "description": pack.description,
                "category": pack.category,
            })
        })
        .collect();
    Json(json!({ "strategies": items, "default_strategy_id": default }))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SessionsQuery {
    limit: Option<i64>,
    user_id: Option<String>,
}

async fn list_sessions(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SessionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let prefix = query
        .user_id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let conn = db.connection().map_err(storage_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT s.id, COALESCE(s.title, ''), \
             (SELECT COUNT(*) FROM conversation_messages m WHERE m.session_id = s.id), \
             s.created_at, s.updated_at \
             FROM conversation_sessions s \
             WHERE s.kind = 'agent' AND (?1 IS NULL OR s.id LIKE ?1 || '%') \
             ORDER BY s.updated_at DESC LIMIT ?2",
        )
        .map_err(storage_error)?;
    let rows = stmt
        .query_map(params![prefix, limit], |row| {
            Ok(json!({
                "session_id": row.get::<_, String>(0)?,
                "title": row.get::<_, String>(1)?,
                "message_count": row.get::<_, i64>(2)?,
                "created_at": row.get::<_, Option<String>>(3)?,
                "last_active": row.get::<_, Option<String>>(4)?,
            }))
        })
        .map_err(storage_error)?;
    let sessions = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    Ok(Json(json!({ "sessions": sessions })))
}

async fn get_session(
    State(state): State<Arc<ApiState>>,
    Path(session_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let conn = db.connection().map_err(storage_error)?;
    let exists: Option<String> = conn
        .query_row(
            "SELECT id FROM conversation_sessions WHERE id = ?1",
            [&session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_error)?;
    if exists.is_none() {
        return Err(ApiError::not_found(format!(
            "chat session not found: {session_id}"
        )));
    }
    let mut stmt = conn
        .prepare(
            "SELECT role, content, created_at FROM conversation_messages \
             WHERE session_id = ?1 ORDER BY id ASC LIMIT 200",
        )
        .map_err(storage_error)?;
    let messages = stmt
        .query_map([&session_id], |row| {
            Ok(json!({
                "role": row.get::<_, String>(0)?,
                "content": row.get::<_, String>(1)?,
                "created_at": row.get::<_, Option<String>>(2)?,
            }))
        })
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;

    let state_row: Option<(String, Option<String>, Option<String>, Option<String>, Option<String>, i64, Option<String>)> = conn
        .query_row(
            "SELECT selected_skill_ids_json, active_stock_code, active_stock_name, \
             active_stock_canonical_id, active_stock_asset_type, state_version, session_generation \
             FROM conversation_session_states WHERE session_id = ?1",
            [&session_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()
        .map_err(storage_error)?;

    let (selected_skills, active_stock_context, state_version, session_generation) =
        match state_row {
            Some((skills_json, code, name, canonical_id, asset_type, version, generation)) => {
                let selected: Vec<String> =
                    serde_json::from_str(&skills_json).unwrap_or_default();
                let active = code.map(|code| {
                    json!({
                        "stock_code": code,
                        "stock_name": name,
                        "canonical_id": canonical_id,
                        "asset_type": asset_type,
                    })
                });
                (selected, active, version, generation)
            }
            None => (Vec::new(), None, 0, None),
        };

    Ok(Json(json!({
        "session_id": session_id,
        "messages": messages,
        "session_state": { "selected_skill_ids": selected_skills },
        "active_stock_context": active_stock_context,
        "session_state_version": state_version,
        "session_generation": session_generation,
    })))
}

async fn delete_session(
    State(state): State<Arc<ApiState>>,
    Path(session_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let conn = db.connection().map_err(storage_error)?;
    let messages = conn
        .execute(
            "DELETE FROM conversation_messages WHERE session_id = ?1",
            [&session_id],
        )
        .map_err(storage_error)?;
    conn.execute(
        "DELETE FROM conversation_session_states WHERE session_id = ?1",
        [&session_id],
    )
    .map_err(storage_error)?;
    let sessions = conn
        .execute(
            "DELETE FROM conversation_sessions WHERE id = ?1",
            [&session_id],
        )
        .map_err(storage_error)?;
    Ok(Json(json!({ "deleted": sessions, "messages_deleted": messages })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct AgUiMessage {
    id: Option<String>,
    role: String,
    content: Value,
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                part.as_str().map(str::to_owned).or_else(|| {
                    part.get("text")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ChatBody {
    message: Option<String>,
    session_id: Option<String>,
    session_generation: Option<String>,
    request_id: Option<String>,
    #[serde(alias = "strategies")]
    skills: Option<Vec<String>>,
    context: Option<Value>,
    #[serde(rename = "threadId")]
    thread_id: Option<String>,
    #[serde(rename = "runId")]
    run_id: Option<String>,
    messages: Option<Vec<AgUiMessage>>,
    #[serde(rename = "forwardedProps", alias = "forwarded_props")]
    forwarded_props: Option<Value>,
    state: Option<Value>,
}

impl ChatBody {
    fn resolved_message(&self) -> String {
        if let Some(messages) = &self.messages {
            if let Some(last_user) = messages
                .iter()
                .rev()
                .find(|message| message.role.eq_ignore_ascii_case("user"))
            {
                return content_text(&last_user.content).trim().to_owned();
            }
        }
        self.message
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned()
    }

    fn resolved_session_id(&self) -> String {
        self.session_id
            .as_deref()
            .or(self.thread_id.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string())
    }

    fn resolved_skills(&self) -> Option<Vec<String>> {
        if let Some(skills) = &self.skills {
            return Some(skills.clone());
        }
        self.forwarded_props
            .as_ref()
            .and_then(|props| props.get("skills"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
    }
}

fn session_state(
    conn: &rusqlite::Connection,
    session_id: &str,
    requested_generation: Option<&str>,
    skills: Option<&[String]>,
    now: &str,
) -> Result<(Vec<String>, i64, String), ApiError> {
    let existing: Option<(String, i64, Option<String>)> = conn
        .query_row(
            "SELECT selected_skill_ids_json, state_version, session_generation \
             FROM conversation_session_states WHERE session_id = ?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage_error)?;
    if let Some((skills_json, version, generation)) = existing {
        if let (Some(expected), Some(actual)) = (requested_generation, generation.as_deref()) {
            if expected != actual {
                return Err(ApiError::conflict(
                    "session generation does not match the current session state",
                ));
            }
        }
        let selected: Vec<String> = skills
            .map(|list| list.to_vec())
            .unwrap_or_else(|| serde_json::from_str(&skills_json).unwrap_or_default());
        let next_version = version + 1;
        let generation = generation.unwrap_or_else(|| Uuid::new_v4().to_string());
        let encoded = serde_json::to_string(&selected).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "UPDATE conversation_session_states SET selected_skill_ids_json = ?1, \
             updated_at = ?2, state_version = ?3, session_generation = ?4 WHERE session_id = ?5",
            params![encoded, now, next_version, generation, session_id],
        )
        .map_err(storage_error)?;
        return Ok((selected, next_version, generation));
    }
    let selected: Vec<String> = skills.map(|list| list.to_vec()).unwrap_or_default();
    let generation = requested_generation
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let encoded = serde_json::to_string(&selected).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "INSERT INTO conversation_session_states(session_id, selected_skill_ids_json, \
         created_at, updated_at, state_version, session_generation) \
         VALUES (?1, ?2, ?3, ?3, 1, ?4)",
        params![session_id, encoded, now, generation],
    )
    .map_err(storage_error)?;
    Ok((selected, 1, generation))
}

struct PreparedChat {
    session_id: String,
    message: String,
    skills: Vec<String>,
    state_version: i64,
    generation: String,
    history: Vec<Message>,
}

fn prepare_chat(db: &Database, request: &ChatBody) -> Result<PreparedChat, ApiError> {
    let message = request.resolved_message();
    if message.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "message is required",
        ));
    }
    let now = Utc::now().to_rfc3339();
    let session_id = request.resolved_session_id();
    let title: String = message.chars().take(60).collect();
    let skills_input = request.resolved_skills();
    let (selected_skills, state_version, generation) = {
        let conn = db.connection().map_err(storage_error)?;
        conn.execute(
            "INSERT OR IGNORE INTO conversation_sessions(id, title, kind, created_at, updated_at) \
             VALUES (?1, ?2, 'agent', ?3, ?3)",
            params![session_id, title, now],
        )
        .map_err(storage_error)?;
        conn.execute(
            "INSERT INTO conversation_messages(session_id, role, content, created_at) \
             VALUES (?1, 'user', ?2, ?3)",
            params![session_id, message, now],
        )
        .map_err(storage_error)?;
        session_state(
            &conn,
            &session_id,
            request.session_generation.as_deref(),
            skills_input.as_deref(),
            &now,
        )?
    };
    let history = load_history(db, &session_id)?;
    Ok(PreparedChat {
        session_id,
        message,
        skills: selected_skills,
        state_version,
        generation,
        history,
    })
}

/// Load conversation history, excluding the just-persisted user message.
fn load_history(db: &Database, session_id: &str) -> Result<Vec<Message>, ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT role, content FROM conversation_messages \
             WHERE session_id = ?1 AND id < (SELECT COALESCE(MAX(id), 0) FROM conversation_messages WHERE session_id = ?1) \
             ORDER BY id DESC LIMIT 20",
        )
        .map_err(storage_error)?;
    let mut rows: Vec<(String, String)> = stmt
        .query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    rows.reverse();
    Ok(rows
        .into_iter()
        .map(|(role, content)| match role.as_str() {
            "assistant" => Message::assistant(content),
            _ => Message::user(content),
        })
        .collect())
}

fn persist_assistant(db: &Database, session_id: &str, content: &str) -> Result<(), ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let completed_at = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO conversation_messages(session_id, role, content, created_at) \
         VALUES (?1, 'assistant', ?2, ?3)",
        params![session_id, content, completed_at],
    )
    .map_err(storage_error)?;
    conn.execute(
        "UPDATE conversation_sessions SET updated_at = ?1 WHERE id = ?2",
        params![completed_at, session_id],
    )
    .map_err(storage_error)?;
    Ok(())
}

async fn run_chat(state: Arc<ApiState>, request: ChatBody) -> Result<Value, ApiError> {
    let service = agent_service(&state)?;
    let db = database(&state)?;
    let prepared = prepare_chat(&db, &request)?;
    let mut stream_request = StreamRequest::new(prepared.session_id.clone(), prepared.message.clone());
    stream_request.history = prepared.history;
    stream_request.skills = prepared.skills.clone();
    let (success, content, error, total_steps) = match service.run(stream_request).await {
        Ok(outcome) => {
            persist_assistant(&db, &prepared.session_id, &outcome.content)?;
            (true, outcome.content, None, outcome.total_steps)
        }
        Err(err) => (false, String::new(), Some(err.to_string()), 0),
    };
    Ok(json!({
        "success": success,
        "content": content,
        "session_id": prepared.session_id,
        "error": error,
        "total_steps": total_steps,
        "active_stock_context": null,
        "session_state_version": prepared.state_version,
        "session_generation": prepared.generation,
        "session_state": { "selected_skill_ids": prepared.skills },
    }))
}

async fn chat(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ChatBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(run_chat(state, request).await?))
}

async fn chat_stream(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ChatBody>,
) -> Result<Response, ApiError> {
    let service = agent_service(&state)?;
    let db = database(&state)?;
    let prepared = prepare_chat(&db, &request)?;
    let mut stream_request = StreamRequest::new(prepared.session_id.clone(), prepared.message.clone());
    stream_request.history = prepared.history;
    stream_request.skills = prepared.skills.clone();
    if let Some(run_id) = request
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        stream_request.run_id = run_id.to_owned();
    }
    let mut core_rx = service
        .stream(stream_request)
        .map_err(|err| ApiError::service_unavailable(err.to_string()))?;

    let (out_tx, out_rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(32);
    let session_id = prepared.session_id.clone();
    tokio::spawn(async move {
        let mut content = String::new();
        while let Some(event) = core_rx.recv().await {
            let kind = event["type"].as_str().unwrap_or_default();
            if kind == "TEXT_MESSAGE_CONTENT" {
                if let Some(delta) = event["delta"].as_str() {
                    content.push_str(delta);
                }
            }
            let frame = sse_frame(&event);
            let terminal = kind == "RUN_FINISHED" || kind == "RUN_ERROR";
            if out_tx.send(Ok(frame)).await.is_err() {
                break;
            }
            if kind == "RUN_FINISHED" {
                let _ = persist_assistant(&db, &session_id, &content);
                break;
            }
            if terminal {
                break;
            }
        }
    });
    let stream = futures_util::stream::unfold(out_rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .map_err(|error| ApiError::internal_error(error.to_string()))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SendBody {
    content: String,
    title: Option<String>,
}

async fn chat_send(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<SendBody>,
) -> Result<Json<Value>, ApiError> {
    let content = request.content.trim().to_owned();
    if content.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "content is required",
        ));
    }
    let Some(service) = state.extension::<NotifyService>().map(|s| (*s).clone()) else {
        return Ok(Json(json!({
            "success": false,
            "error": "no_channels",
            "message": "通知服务未挂载，请先在设置中配置通知渠道",
        })));
    };
    if service.available_channels().is_empty() {
        return Ok(Json(json!({
            "success": false,
            "error": "no_channels",
            "message": "未配置通知渠道，请先在设置中配置",
        })));
    }
    let title = request
        .title
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "策略问股".to_owned());
    let message = NotificationMessage::new(title, content);
    let options = SendOptions {
        dedupe: false,
        ..Default::default()
    };
    let result = service
        .dispatch(&message, &options, Utc::now().naive_utc())
        .await;
    if result.delivered {
        Ok(Json(json!({ "success": true, "attempts": result.attempts.len() })))
    } else if let Some(reason) = result.suppressed {
        Ok(Json(json!({
            "success": false,
            "error": reason,
            "message": "通知已被降噪规则跳过",
        })))
    } else {
        Ok(Json(json!({
            "success": false,
            "error": "all_failed",
            "message": "通知渠道发送失败，请查看服务日志后重试",
            "attempts": result.attempts.len(),
        })))
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ResearchBody {
    question: String,
    stock_code: Option<String>,
}

async fn research(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ResearchBody>,
) -> Result<Json<Value>, ApiError> {
    let question = request.question.trim().to_owned();
    if question.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "question is required",
        ));
    }
    let service = agent_service(&state)?;
    let prompt = match request
        .stock_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty())
    {
        Some(code) => format!("[Stock: {code}] {question}"),
        None => question,
    };
    let mut stream_request = StreamRequest::new(Uuid::new_v4().to_string(), prompt);
    stream_request.preamble_override = Some(
        "You are a deep research analyst. Produce a structured report with \
         thesis, catalysts, risks and invalidation levels. Use the read-only tools \
         when you need strategy details or cached quotes."
            .to_owned(),
    );
    match service.run(stream_request).await {
        Ok(outcome) => Ok(Json(json!({
            "success": true,
            "content": outcome.content,
            "sources": [],
            "token_usage": outcome.total_tokens,
            "error": null,
        }))),
        Err(err) => Ok(Json(json!({
            "success": false,
            "content": "",
            "sources": [],
            "token_usage": 0,
            "error": err.to_string(),
        }))),
    }
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/agent/skills", get(skills))
        .route("/api/v1/agent/strategies", get(strategies))
        .route("/api/v1/agent/chat", post(chat))
        .route("/api/v1/agent/chat/stream", post(chat_stream))
        .route("/api/v1/agent/chat/send", post(chat_send))
        .route("/api/v1/agent/chat/sessions", get(list_sessions))
        .route(
            "/api/v1/agent/chat/sessions/{session_id}",
            get(get_session).delete(delete_session),
        )
        .route("/api/v1/agent/research", post(research))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::test_utils::{MockCompletionModel, MockStreamEvent, MockTurn};
    use agent_core::{AgentConfig, AgentService};
    use axum::http::Request;
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{router_with, AuthState, DesktopProof};
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use std::sync::RwLock;
    use tower::ServiceExt;

    fn base_state() -> (Arc<ApiState>, Arc<Database>) {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(db.clone());
        (Arc::new(state), db)
    }

    fn state() -> Arc<ApiState> {
        base_state().0
    }

    fn state_with_model(db: Arc<Database>, model: MockCompletionModel) -> Arc<ApiState> {
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(db);
        let service = AgentService::with_config(
            state.extension::<Database>().unwrap(),
            AgentConfig {
                provider: None,
                model: None,
                max_turns: 4,
                token_budget: 10_000,
            },
        )
        .with_test_model(model, "mock", "mock-model");
        state.extensions.insert(service);
        Arc::new(state)
    }

    async fn call(
        state: Arc<ApiState>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        let body = if let Some(body) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(body.to_string())
        } else {
            Body::empty()
        };
        let response = router_with(state, routes())
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn post_stream(state: Arc<ApiState>, body: Value) -> (StatusCode, String) {
        let response = router_with(state, routes())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/agent/chat/stream")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    #[tokio::test]
    async fn skills_and_strategies_expose_embedded_packs() {
        let state = state();
        let (status, skills_body) = call(state.clone(), "GET", "/api/v1/agent/skills", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(skills_body["skills"].as_array().unwrap().len(), 20);
        assert_eq!(skills_body["default_skill_id"], "bull_trend");
        let (status, strategies_body) =
            call(state, "GET", "/api/v1/agent/strategies", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(strategies_body["strategies"].as_array().unwrap().len(), 20);
    }

    #[tokio::test]
    async fn chat_returns_503_without_agent_service() {
        let state = state();
        let (status, response) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/chat",
            Some(json!({"message": "hello", "skills": ["bull_trend"]})),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{response}");
        assert_eq!(response["error"], "service_unavailable");
        let (status, response) =
            post_stream(state, json!({"message": "hi"})).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{response}");
    }

    #[tokio::test]
    async fn chat_stream_emits_agui_events_and_persists_messages() {
        let (_, db) = base_state();
        let model = MockCompletionModel::from_stream_turns([[
            MockStreamEvent::text("多头"),
            MockStreamEvent::text("趋势"),
            MockStreamEvent::final_response_with_total_tokens(30),
        ]]);
        let state = state_with_model(db.clone(), model);
        let (status, text) = post_stream(
            state.clone(),
            json!({"message": "分析 600519", "skills": ["bull_trend"], "session_id": "sess-1"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let events: Vec<Value> = text
            .split("\n\n")
            .filter_map(|frame| frame.trim().strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).unwrap())
            .collect();
        let kinds: Vec<&str> = events
            .iter()
            .map(|event| event["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds.first().copied(), Some("RUN_STARTED"));
        assert_eq!(kinds.last().copied(), Some("RUN_FINISHED"));
        assert!(kinds.contains(&"TEXT_MESSAGE_START"));
        assert!(kinds.contains(&"TEXT_MESSAGE_CONTENT"));
        assert!(kinds.contains(&"TEXT_MESSAGE_END"));
        assert!(kinds.contains(&"ACTIVITY_SNAPSHOT"));
        let snapshot = events.iter().find(|e| e["type"] == "ACTIVITY_SNAPSHOT").unwrap();
        assert_eq!(snapshot["activityType"], "a2ui");
        agent_core::a2ui::validate_surface_message(&snapshot["content"]).expect("valid A2UI");

        let (status, detail) =
            call(state, "GET", "/api/v1/agent/chat/sessions/sess-1", None).await;
        assert_eq!(status, StatusCode::OK);
        let messages = detail["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"], "多头趋势");
    }

    #[tokio::test]
    async fn chat_returns_legacy_json_shape_and_handles_agui_request() {
        let (_, db) = base_state();
        let model = MockCompletionModel::from_turns([MockTurn::text("answer")]);
        let state = state_with_model(db, model);
        let (status, response) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/chat",
            Some(json!({
                "threadId": "thread-9",
                "runId": "run-9",
                "messages": [{"id": "m1", "role": "user", "content": "hello"}],
                "forwardedProps": {"skills": ["bull_trend"]}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(response["success"], true);
        assert_eq!(response["content"], "answer");
        assert_eq!(response["session_id"], "thread-9");
        assert!(response["total_steps"].as_u64().unwrap() >= 1);
        assert_eq!(response["session_state"]["selected_skill_ids"][0], "bull_trend");

        let (status, sessions) =
            call(state.clone(), "GET", "/api/v1/agent/chat/sessions", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(sessions["sessions"][0]["message_count"], 2);

        let (status, deleted) = call(
            state.clone(),
            "DELETE",
            "/api/v1/agent/chat/sessions/thread-9",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["deleted"], 1);
        let (status, _) = call(
            state,
            "GET",
            "/api/v1/agent/chat/sessions/thread-9",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn chat_send_reports_missing_channels() {
        let state = state();
        let (status, response) = call(
            state,
            "POST",
            "/api/v1/agent/chat/send",
            Some(json!({"content": "hello"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["success"], false);
        assert_eq!(response["error"], "no_channels");
    }
}
