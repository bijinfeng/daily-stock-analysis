//! Agent chat API over `agent-core` (Rig runtime, AG-UI 1.0 SSE stream, A2UI
//! surfaces), the conversation tables and the embedded strategy packs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use agent_core::agui::sse_frame;
use agent_core::{AgentError, AgentService, OrchestrateRole, StreamRequest};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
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

fn strategy_catalog(state: &ApiState) -> Vec<(agent_core::StrategyPack, &'static str)> {
    if let Some(service) = state.extension::<AgentService>() {
        return service.strategy_catalog();
    }
    let mut catalog: Vec<(agent_core::StrategyPack, &'static str)> = agent_core::strategy_packs()
        .into_iter()
        .map(|pack| (pack, "builtin"))
        .collect();
    if let Some(db) = state.extension::<Database>() {
        for custom in agent_core::custom_strategies(&db) {
            if !catalog.iter().any(|(pack, _)| pack.name == custom.name) {
                catalog.push((custom, "custom"));
            }
        }
    }
    catalog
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
    let catalog = strategy_catalog(&state);
    let packs: Vec<agent_core::StrategyPack> = catalog.iter().map(|(pack, _)| pack.clone()).collect();
    let default = default_skill_id(&packs);
    let items: Vec<Value> = catalog
        .iter()
        .map(|(pack, source)| {
            json!({
                "id": pack.name,
                "name": if pack.display_name.is_empty() { &pack.name } else { &pack.display_name },
                "description": pack.description,
                "category": pack.category,
                "source": source,
            })
        })
        .collect();
    Json(json!({ "strategies": items, "default_strategy_id": default }))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct CreateStrategyBody {
    name: String,
    yaml: Option<String>,
    content: Option<String>,
}

fn strategy_item(pack: &agent_core::StrategyPack, source: &str) -> Value {
    json!({
        "id": pack.name,
        "name": if pack.display_name.is_empty() { &pack.name } else { &pack.display_name },
        "description": pack.description,
        "category": pack.category,
        "source": source,
    })
}

async fn create_strategy(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<CreateStrategyBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = body.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request_code("validation_error", "策略名称不能为空"));
    }
    let yaml = body
        .yaml
        .or(body.content)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request_code("validation_error", "YAML 内容不能为空"))?;
    let pack = agent_core::validate_custom_strategy(&name, &yaml)
        .map_err(|message| ApiError::bad_request_code("validation_error", message))?;
    if agent_core::strategy_packs().iter().any(|builtin| builtin.name == name) {
        return Err(ApiError::conflict(format!(
            "策略名称与内置策略冲突：{name}"
        )));
    }
    let db = database(&state)?;
    {
        let conn = db.connection().map_err(storage_error)?;
        let exists: Option<String> = conn
            .query_row(
                "SELECT name FROM agent_custom_strategies WHERE name = ?1",
                [&name],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_error)?;
        if exists.is_some() {
            return Err(ApiError::conflict(format!(
                "自定义策略已存在：{name}"
            )));
        }
        conn.execute(
            "INSERT INTO agent_custom_strategies(name, yaml, created_at) VALUES (?1, ?2, ?3)",
            params![name, yaml, Utc::now().to_rfc3339()],
        )
        .map_err(storage_error)?;
    }
    Ok((StatusCode::CREATED, Json(strategy_item(&pack, "custom"))))
}

async fn delete_strategy(
    State(state): State<Arc<ApiState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if agent_core::strategy_packs().iter().any(|builtin| builtin.name == name) {
        return Err(ApiError::bad_request_code(
            "builtin_strategy",
            format!("内置策略不可删除：{name}"),
        ));
    }
    let db = database(&state)?;
    let deleted = {
        let conn = db.connection().map_err(storage_error)?;
        conn.execute(
            "DELETE FROM agent_custom_strategies WHERE name = ?1",
            [&name],
        )
        .map_err(storage_error)?
    };
    if deleted == 0 {
        return Err(ApiError::not_found(format!(
            "自定义策略不存在：{name}"
        )));
    }
    Ok(Json(json!({ "deleted": deleted })))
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
                    "会话版本与当前状态不一致",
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
    persist_assistant_with_metadata(db, session_id, content, None)
}

fn persist_assistant_with_metadata(
    db: &Database,
    session_id: &str,
    content: &str,
    metadata: Option<&Value>,
) -> Result<(), ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let completed_at = Utc::now().to_rfc3339();
    let metadata_json = metadata.map(|value| value.to_string());
    conn.execute(
        "INSERT INTO conversation_messages(session_id, role, content, metadata_json, created_at) \
         VALUES (?1, 'assistant', ?2, ?3, ?4)",
        params![session_id, content, metadata_json, completed_at],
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

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ExportQuery {
    format: Option<String>,
}

async fn export_session(
    State(state): State<Arc<ApiState>>,
    Path(session_id): Path<String>,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    let format = query
        .format
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("markdown")
        .to_ascii_lowercase();
    if format != "markdown" && format != "json" {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "format must be markdown or json",
        ));
    }
    let db = database(&state)?;
    let conn = db.connection().map_err(storage_error)?;
    let title: Option<Option<String>> = conn
        .query_row(
            "SELECT title FROM conversation_sessions WHERE id = ?1",
            [&session_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(storage_error)?;
    let Some(title) = title else {
        return Err(ApiError::not_found(format!(
            "chat session not found: {session_id}"
        )));
    };
    let title = title.unwrap_or_default();
    let mut stmt = conn
        .prepare(
            "SELECT role, content, created_at FROM conversation_messages \
             WHERE session_id = ?1 ORDER BY id ASC LIMIT 1000",
        )
        .map_err(storage_error)?;
    let messages: Vec<(String, String, Option<String>)> = stmt
        .query_map([&session_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    if format == "json" {
        let items: Vec<Value> = messages
            .iter()
            .map(|(role, content, created_at)| {
                json!({"role": role, "content": content, "created_at": created_at})
            })
            .collect();
        return Ok(Json(json!({
            "session_id": session_id,
            "title": title,
            "messages": items,
        }))
        .into_response());
    }
    let mut markdown = format!("# {}\n\n", if title.trim().is_empty() { session_id.as_str() } else { title.trim() });
    for (role, content, created_at) in &messages {
        markdown.push_str(&format!("## {role}"));
        if let Some(timestamp) = created_at.as_deref().filter(|value| !value.is_empty()) {
            markdown.push_str(&format!(" ({timestamp})"));
        }
        markdown.push_str(&format!("\n\n{content}\n\n"));
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"session-{session_id}.md\""),
        )
        .body(Body::from(markdown))
        .map_err(|error| ApiError::internal_error(error.to_string()))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RunCreateBody {
    message: Option<String>,
    session_id: Option<String>,
    #[serde(alias = "strategies")]
    skills: Option<Vec<String>>,
    session_generation: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RunsQuery {
    session_id: Option<String>,
    limit: Option<i64>,
}

fn run_row_json(
    run_id: String,
    session_id: String,
    status: String,
    content: Option<String>,
    error: Option<String>,
    created_at: String,
    finished_at: Option<String>,
) -> Value {
    json!({
        "run_id": run_id,
        "session_id": session_id,
        "status": status,
        "content": content,
        "error": error,
        "created_at": created_at,
        "finished_at": finished_at,
    })
}

const INTERRUPTED_RUN_ERROR: &str = "agent run interrupted by process restart";
const MISSING_TERMINAL_EVENT_ERROR: &str = "agent stream ended without a terminal event";

#[derive(Clone)]
struct PendingAgentRun {
    session_id: String,
    content: String,
    observed_finished: bool,
    error: Option<String>,
}

struct AgentRunRecoveryState {
    recovered: usize,
    pending: Mutex<HashMap<String, PendingAgentRun>>,
}

fn agent_run_state(db: &Database) -> Arc<AgentRunRecoveryState> {
    db.owner_local(|| {
        Ok::<_, String>(AgentRunRecoveryState {
            recovered: 0,
            pending: Mutex::new(HashMap::new()),
        })
    })
    .expect("agent run state initialization cannot fail")
}

fn queue_pending_agent_run(
    state: &Arc<AgentRunRecoveryState>,
    run_id: &str,
    pending: PendingAgentRun,
) {
    state
        .pending
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(run_id.to_owned(), pending);
}

/// Mark active persisted runs as interrupted without replaying them.
pub fn recover_agent_runs(db: &Database) -> Result<usize, String> {
    let mut conn = db.connection().map_err(|error| error.to_string())?;
    let tx = conn.transaction().map_err(|error| error.to_string())?;
    let changed = tx
        .execute(
            "UPDATE agent_runs SET status = 'failed', error = ?1, finished_at = ?2 \
             WHERE status IN ('queued', 'running')",
            params![INTERRUPTED_RUN_ERROR, Utc::now().to_rfc3339()],
        )
        .map_err(|error| error.to_string())?;
    let remaining: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM agent_runs WHERE status IN ('queued', 'running')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if remaining > 0 {
        tx.rollback().map_err(|error| error.to_string())?;
        return Err(format!("agent run recovery left {remaining} active rows"));
    }
    tx.commit().map_err(|error| error.to_string())?;
    Ok(changed)
}

/// Run recovery once for this process-local database owner.
pub fn recover_agent_runs_once(db: &Database) -> Result<usize, String> {
    db.owner_local::<AgentRunRecoveryState, String>(|| {
        recover_agent_runs(db).map(|recovered| AgentRunRecoveryState {
            recovered,
            pending: Mutex::new(HashMap::new()),
        })
    })
    .map(|state| state.recovered)
}

fn reconcile_pending_agent_runs(
    db: &Database,
    state: &Arc<AgentRunRecoveryState>,
) -> Result<(), String> {
    let pending: Vec<(String, PendingAgentRun)> = state
        .pending
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .map(|(run_id, run)| (run_id.clone(), run.clone()))
        .collect();
    for (run_id, run) in pending {
        finalize_agent_run(
            db,
            &run_id,
            &run.session_id,
            &run.content,
            run.observed_finished,
            run.error.as_deref(),
        )?;
        state
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&run_id);
    }
    Ok(())
}

/// Persist one terminal outcome, preserving rows already finalized by recovery.
fn finalize_agent_run(
    db: &Database,
    run_id: &str,
    session_id: &str,
    content: &str,
    observed_finished: bool,
    error: Option<&str>,
) -> Result<bool, String> {
    let failure = error.or_else(|| (!observed_finished).then_some(MISSING_TERMINAL_EVENT_ERROR));
    let mut conn = db.connection().map_err(|error| error.to_string())?;
    let tx = conn.transaction().map_err(|error| error.to_string())?;
    let current_status: Option<String> = tx
        .query_row(
            "SELECT status FROM agent_runs WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    match current_status.as_deref() {
        None => {
            tx.rollback().map_err(|error| error.to_string())?;
            return Err(format!("agent run not found: {run_id}"));
        }
        Some("queued" | "running") => {}
        Some(_) => {
            tx.rollback().map_err(|error| error.to_string())?;
            return Ok(false);
        }
    }
    let finished_at = Utc::now().to_rfc3339();

    if let Some(error) = failure {
        let changed = tx
            .execute(
                "UPDATE agent_runs SET status = 'failed', content = ?1, error = ?2, finished_at = ?3 \
                 WHERE run_id = ?4 AND status IN ('queued', 'running')",
                params![content, error, finished_at, run_id],
            )
            .map_err(|error| error.to_string())?;
        if changed != 1 {
            tx.rollback().map_err(|error| error.to_string())?;
            return Err(format!("agent run terminal transition affected {changed} rows"));
        }
        tx.commit().map_err(|error| error.to_string())?;
        return Ok(true);
    }

    let changed = tx
        .execute(
            "UPDATE agent_runs SET status = 'succeeded', content = ?1, finished_at = ?2 \
             WHERE run_id = ?3 AND status IN ('queued', 'running')",
            params![content, finished_at, run_id],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        tx.rollback().map_err(|error| error.to_string())?;
        return Err(format!("agent run terminal transition affected {changed} rows"));
    }
    tx.execute(
        "INSERT INTO conversation_messages(session_id, role, content, created_at) \
         VALUES (?1, 'assistant', ?2, ?3)",
        params![session_id, content, finished_at],
    )
    .map_err(|error| error.to_string())?;
    tx.execute(
        "UPDATE conversation_sessions SET updated_at = ?1 WHERE id = ?2",
        params![finished_at, session_id],
    )
    .map_err(|error| error.to_string())?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(true)
}

async fn create_run(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<RunCreateBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let service = agent_service(&state)?;
    let db = database(&state)?;
    let supervisor = agent_run_state(&db);
    let chat_body = ChatBody {
        message: body.message,
        session_id: body.session_id,
        skills: body.skills,
        session_generation: body.session_generation,
        ..Default::default()
    };
    let prepared = prepare_chat(&db, &chat_body)?;
    let run_id = Uuid::new_v4().to_string();
    let started_at = Utc::now().to_rfc3339();
    {
        let conn = db.connection().map_err(storage_error)?;
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) \
             VALUES (?1, ?2, 'running', ?3, ?4)",
            params![run_id, prepared.session_id, prepared.session_id, started_at],
        )
        .map_err(storage_error)?;
    }
    let mut stream_request =
        StreamRequest::new(prepared.session_id.clone(), prepared.message.clone());
    stream_request.run_id = run_id.clone();
    stream_request.history = prepared.history;
    stream_request.skills = prepared.skills.clone();
    let mut core_rx = match service.stream(stream_request) {
        Ok(rx) => rx,
        Err(error) => {
            let message = error.to_string();
            if let Err(finalization_error) = finalize_agent_run(
                &db,
                &run_id,
                &prepared.session_id,
                "",
                false,
                Some(&message),
            ) {
                queue_pending_agent_run(
                    &supervisor,
                    &run_id,
                    PendingAgentRun {
                        session_id: prepared.session_id.clone(),
                        content: String::new(),
                        observed_finished: false,
                        error: Some(message.clone()),
                    },
                );
                eprintln!(
                    "failed to persist agent stream startup failure: run_id={}, error={finalization_error}",
                    run_id
                );
            }
            return Err(ApiError::service_unavailable(message));
        }
    };
    let session_id = prepared.session_id.clone();
    let run_id_for_task = run_id.clone();
    let supervisor_for_task = supervisor.clone();
    tokio::spawn(async move {
        let mut content = String::new();
        let mut observed_finished = false;
        let mut error: Option<String> = None;
        while let Some(event) = core_rx.recv().await {
            match event["type"].as_str().unwrap_or_default() {
                "TEXT_MESSAGE_CONTENT" => {
                    if let Some(delta) = event["delta"].as_str() {
                        content.push_str(delta);
                    }
                }
                "RUN_FINISHED" => {
                    observed_finished = true;
                    break;
                }
                "RUN_ERROR" => {
                    error = Some(
                        event["message"]
                            .as_str()
                            .unwrap_or("agent run failed")
                            .to_owned(),
                    );
                    break;
                }
                _ => {}
            }
        }
        if let Err(finalization_error) = finalize_agent_run(
            &db,
            &run_id_for_task,
            &session_id,
            &content,
            observed_finished,
            error.as_deref(),
        ) {
            queue_pending_agent_run(
                &supervisor_for_task,
                &run_id_for_task,
                PendingAgentRun {
                    session_id: session_id.clone(),
                    content: content.clone(),
                    observed_finished,
                    error: error.clone(),
                },
            );
            if let Err(reconcile_error) =
                reconcile_pending_agent_runs(&db, &supervisor_for_task)
            {
                eprintln!(
                    "agent run terminal state pending: run_id={}, error={}, reconcile_error={reconcile_error}",
                    run_id_for_task, finalization_error
                );
            }
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "run_id": run_id,
            "session_id": prepared.session_id,
            "status": "running",
        })),
    ))
}

async fn get_run(
    State(state): State<Arc<ApiState>>,
    Path(run_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let supervisor = agent_run_state(&db);
    reconcile_pending_agent_runs(&db, &supervisor)
        .map_err(|error| ApiError::service_unavailable(format!("agent run terminal state unavailable: {error}")))?;
    let conn = db.connection().map_err(storage_error)?;
    let row = conn
        .query_row(
            "SELECT run_id, session_id, status, content, error, started_at, finished_at \
             FROM agent_runs WHERE run_id = ?1",
            [&run_id],
            |row| {
                Ok(run_row_json(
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
    match row {
        Some(value) => Ok(Json(value)),
        None => Err(ApiError::not_found(format!("agent run not found: {run_id}"))),
    }
}

async fn list_runs(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<RunsQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let supervisor = agent_run_state(&db);
    reconcile_pending_agent_runs(&db, &supervisor)
        .map_err(|error| ApiError::service_unavailable(format!("agent run terminal state unavailable: {error}")))?;
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let session_filter = query
        .session_id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let conn = db.connection().map_err(storage_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT run_id, session_id, status, content, error, started_at, finished_at \
             FROM agent_runs WHERE (?1 IS NULL OR session_id = ?1) \
             ORDER BY started_at DESC, rowid DESC LIMIT ?2",
        )
        .map_err(storage_error)?;
    let runs = stmt
        .query_map(params![session_filter, limit], |row| {
            Ok(run_row_json(
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    Ok(Json(json!({ "runs": runs })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct OrchestrateBody {
    message: Option<String>,
    session_id: Option<String>,
    #[serde(alias = "strategies")]
    skills: Option<Vec<String>>,
    session_generation: Option<String>,
    roles: Option<Vec<OrchestrateRole>>,
}

async fn orchestrate(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<OrchestrateBody>,
) -> Result<Json<Value>, ApiError> {
    let service = agent_service(&state)?;
    let db = database(&state)?;
    let message = body
        .message
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    if message.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "message is required",
        ));
    }
    let chat_body = ChatBody {
        message: Some(message.clone()),
        session_id: body.session_id,
        skills: body.skills,
        session_generation: body.session_generation,
        ..Default::default()
    };
    let prepared = prepare_chat(&db, &chat_body)?;
    let roles = body
        .roles
        .filter(|roles| !roles.is_empty())
        .unwrap_or_else(agent_core::default_orchestrate_roles);
    let roles: Vec<OrchestrateRole> = roles.into_iter().take(8).collect();
    let outcome = service
        .orchestrate(&prepared.message, &prepared.skills, &roles, prepared.history)
        .await
        .map_err(|error| match error {
            AgentError::Unavailable(message) => ApiError::service_unavailable(message),
            other => ApiError::bad_gateway(format!("orchestration failed: {other}")),
        })?;
    let metadata = json!({
        "kind": "orchestration",
        "rounds": outcome.rounds,
        "session_state_version": prepared.state_version,
    });
    persist_assistant_with_metadata(&db, &prepared.session_id, &outcome.synthesis, Some(&metadata))?;
    Ok(Json(json!({
        "synthesis": outcome.synthesis,
        "rounds": outcome.rounds,
        "session_id": prepared.session_id,
    })))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/agent/skills", get(skills))
        .route("/api/v1/agent/strategies", get(strategies).post(create_strategy))
        .route("/api/v1/agent/strategies/{name}", delete(delete_strategy))
        .route("/api/v1/agent/chat", post(chat))
        .route("/api/v1/agent/chat/stream", post(chat_stream))
        .route("/api/v1/agent/chat/send", post(chat_send))
        .route("/api/v1/agent/chat/sessions", get(list_sessions))
        .route(
            "/api/v1/agent/chat/sessions/{session_id}",
            get(get_session).delete(delete_session),
        )
        .route(
            "/api/v1/agent/chat/sessions/{session_id}/export",
            get(export_session),
        )
        .route("/api/v1/agent/runs", get(list_runs).post(create_run))
        .route("/api/v1/agent/runs/{run_id}", get(get_run))
        .route("/api/v1/agent/orchestrate", post(orchestrate))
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

    async fn call_raw(
        state: Arc<ApiState>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, String, String) {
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
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, content_type, String::from_utf8_lossy(&bytes).to_string())
    }

    #[tokio::test]
    async fn custom_strategy_crud_and_validation() {
        let state = state();
        let (status, body) = call(state.clone(), "GET", "/api/v1/agent/strategies", None).await;
        assert_eq!(status, StatusCode::OK);
        let items = body["strategies"].as_array().unwrap();
        assert_eq!(items.len(), 20);
        assert!(items.iter().all(|item| item["source"] == "builtin"));

        let yaml = "name: my_custom\ndescription: Custom momentum\nanalysis_prompt: Focus on volume";
        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/strategies",
            Some(json!({"name": "my_custom", "yaml": yaml})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["id"], "my_custom");
        assert_eq!(created["source"], "custom");

        let (status, body) = call(state.clone(), "GET", "/api/v1/agent/strategies", None).await;
        assert_eq!(status, StatusCode::OK);
        let items = body["strategies"].as_array().unwrap();
        assert_eq!(items.len(), 21);
        let custom = items.iter().find(|item| item["id"] == "my_custom").unwrap();
        assert_eq!(custom["source"], "custom");

        // content alias accepted
        let (status, _) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/strategies",
            Some(json!({"name": "alias_one", "content": "name: alias_one\ndescription: Alias"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, conflict) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/strategies",
            Some(json!({"name": "my_custom", "yaml": yaml})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{conflict}");

        let (status, _) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/strategies",
            Some(json!({"name": "bull_trend", "yaml": "name: bull_trend\ndescription: clash"})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, invalid) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/strategies",
            Some(json!({"name": "bad", "yaml": "name: other\ndescription: mismatch"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
        let (status, invalid) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/strategies",
            Some(json!({"name": "bad", "yaml": "name: bad"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");

        let (status, builtin) = call(
            state.clone(),
            "DELETE",
            "/api/v1/agent/strategies/bull_trend",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{builtin}");

        let (status, missing) = call(
            state.clone(),
            "DELETE",
            "/api/v1/agent/strategies/nope",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");

        let (status, deleted) = call(
            state.clone(),
            "DELETE",
            "/api/v1/agent/strategies/my_custom",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["deleted"], 1);
        let (status, body) = call(state, "GET", "/api/v1/agent/strategies", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["strategies"].as_array().unwrap().len(), 21);
    }

    #[tokio::test]
    async fn session_export_markdown_and_json() {
        let (_, db) = base_state();
        let model = MockCompletionModel::from_turns([MockTurn::text("hello answer")]);
        let state = state_with_model(db, model);
        let (status, _) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/chat",
            Some(json!({"message": "hello", "session_id": "sess-export"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, content_type, markdown) = call_raw(
            state.clone(),
            "GET",
            "/api/v1/agent/chat/sessions/sess-export/export",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(content_type.starts_with("text/markdown"), "{content_type}");
        assert!(markdown.contains("# hello"), "{markdown}");
        assert!(markdown.contains("## user"), "{markdown}");
        assert!(markdown.contains("hello answer"), "{markdown}");

        let (status, body) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/chat/sessions/sess-export/export?format=json",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["session_id"], "sess-export");
        assert_eq!(body["title"], "hello");
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["content"], "hello answer");
        assert!(messages[1]["created_at"].is_string());

        let (status, _) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/chat/sessions/missing/export",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(
            state,
            "GET",
            "/api/v1/agent/chat/sessions/sess-export/export?format=pdf",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn recover_agent_runs_marks_active_rows_interrupted() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES (?1, ?2, ?3, ?2, ?4)",
            params!["queued-run", "sess-recovery", "queued", now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES (?1, ?2, ?3, ?2, ?4)",
            params!["running-run", "sess-recovery", "running", now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at, finished_at, error) VALUES (?1, ?2, ?3, ?2, ?4, ?5, ?6)",
            params!["failed-run", "sess-recovery", "failed", now, now, "already failed"],
        )
        .unwrap();
        drop(conn);

        let recovered = recover_agent_runs(&db).unwrap();
        assert_eq!(recovered, 2);

        let conn = db.connection().unwrap();
        let mut stmt = conn
            .prepare("SELECT status, error, finished_at FROM agent_runs ORDER BY CASE run_id WHEN 'queued-run' THEN 1 WHEN 'running-run' THEN 2 ELSE 3 END")
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(rows[0].0, "failed");
        assert!(rows[0].1.as_deref().unwrap().contains("interrupted"));
        assert!(rows[0].2.is_some());
        assert_eq!(rows[1].0, "failed");
        assert!(rows[1].1.as_deref().unwrap().contains("interrupted"));
        assert!(rows[1].2.is_some());
        assert_eq!(rows[2].0, "failed");
        assert_eq!(rows[2].1.as_deref(), Some("already failed"));
    }

    #[test]
    fn recover_agent_runs_only_once_per_database_owner() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES (?1, ?2, 'running', ?2, ?3)",
            params!["first-run", "sess-once", now],
        )
        .unwrap();
        drop(conn);

        assert_eq!(recover_agent_runs_once(&db).unwrap(), 1);

        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES (?1, ?2, 'running', ?2, ?3)",
            params!["live-run", "sess-once", now],
        )
        .unwrap();
        drop(conn);

        assert_eq!(recover_agent_runs_once(&db).unwrap(), 1);
        let conn = db.connection().unwrap();
        let status: String = conn
            .query_row(
                "SELECT status FROM agent_runs WHERE run_id = 'live-run'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "running");
    }

    #[test]
    fn finalize_agent_run_preserves_terminal_state() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at, finished_at, error) VALUES (?1, ?2, 'failed', ?2, ?3, ?3, ?4)",
            params!["late-run", "sess-late", now, "agent run interrupted by process restart"],
        )
        .unwrap();
        drop(conn);

        let changed = finalize_agent_run(&db, "late-run", "sess-late", "late content", true, None)
            .unwrap();
        assert!(!changed);

        let conn = db.connection().unwrap();
        let row: (String, Option<String>) = conn
            .query_row(
                "SELECT status, content FROM agent_runs WHERE run_id = 'late-run'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row.0, "failed");
        assert!(row.1.is_none());
    }

    #[test]
    fn finalize_agent_run_rejects_missing_terminal_event() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES (?1, ?2, 'running', ?2, ?3)",
            params!["eof-run", "sess-eof", now],
        )
        .unwrap();
        drop(conn);

        let changed = finalize_agent_run(&db, "eof-run", "sess-eof", "partial", false, None)
            .unwrap();
        assert!(changed);

        let conn = db.connection().unwrap();
        let row: (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT status, content, error FROM agent_runs WHERE run_id = 'eof-run'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row.0, "failed");
        assert_eq!(row.1.as_deref(), Some("partial"));
        assert_eq!(row.2.as_deref(), Some("agent stream ended without a terminal event"));

        let assistant_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversation_messages WHERE session_id = 'sess-eof' AND role = 'assistant'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(assistant_count, 0);
    }

    #[test]
    fn finalize_agent_run_rejects_noop_update_for_active_row() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES ('noop-run', 'sess-noop', 'running', 'sess-noop', ?1)",
            [&now],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER ignore_noop_agent_run_update BEFORE UPDATE OF status ON agent_runs
             WHEN OLD.run_id = 'noop-run' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
        drop(conn);

        let error = finalize_agent_run(&db, "noop-run", "sess-noop", "answer", true, None)
            .expect_err("an active row with a no-op UPDATE must not be treated as terminal");
        assert!(error.contains("affected"), "{error}");
    }

    #[test]
    fn recover_agent_runs_rejects_partial_recovery() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES ('blocked-run', 'sess-blocked', 'running', 'sess-blocked', ?1)",
            [&now],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER ignore_blocked_agent_run_update BEFORE UPDATE OF status ON agent_runs
             WHEN OLD.run_id = 'blocked-run' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
        drop(conn);

        let error = recover_agent_runs(&db).expect_err("recovery must verify active rows are gone");
        assert!(error.contains("active"), "{error}");
    }

    #[tokio::test]
    async fn pending_terminal_state_is_reconciled_before_get_run() {
        let (_, db) = base_state();
        let now = Utc::now().to_rfc3339();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(run_id, session_id, status, thread_id, started_at) VALUES ('pending-run', 'sess-pending', 'running', 'sess-pending', ?1)",
            [&now],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER ignore_pending_agent_run_update BEFORE UPDATE OF status ON agent_runs
             WHEN OLD.run_id = 'pending-run' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
        drop(conn);

        let supervisor = agent_run_state(&db);
        queue_pending_agent_run(
            &supervisor,
            "pending-run",
            PendingAgentRun {
                session_id: "sess-pending".into(),
                content: "partial".into(),
                observed_finished: false,
                error: None,
            },
        );
        let state = state();
        state.extensions.insert_arc(db.clone());

        let (status, _) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/runs/pending-run",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

        let conn = db.connection().unwrap();
        conn.execute_batch("DROP TRIGGER ignore_pending_agent_run_update")
            .unwrap();
        drop(conn);
        let (status, run) = call(state, "GET", "/api/v1/agent/runs/pending-run", None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["status"], "failed");
        assert_eq!(run["error"], "agent stream ended without a terminal event");
    }

    #[tokio::test]
    async fn background_run_lifecycle_persists_messages_and_state() {
        let (_, db) = base_state();
        let model = MockCompletionModel::from_stream_turns([[
            MockStreamEvent::text("run "),
            MockStreamEvent::text("done"),
            MockStreamEvent::final_response_with_total_tokens(12),
        ]]);
        let state = state_with_model(db, model);
        let (status, accepted) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/runs",
            Some(json!({"message": "analyze 600519", "session_id": "sess-run", "skills": ["bull_trend"]})),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert_eq!(accepted["status"], "running");
        assert_eq!(accepted["session_id"], "sess-run");
        let run_id = accepted["run_id"].as_str().unwrap().to_owned();

        let mut final_run = Value::Null;
        for _ in 0..100 {
            let (status, run) = call(
                state.clone(),
                "GET",
                &format!("/api/v1/agent/runs/{run_id}"),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            if run["status"] != "running" && run["status"] != "queued" {
                final_run = run;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(final_run["status"], "succeeded", "{final_run}");
        assert_eq!(final_run["content"], "run done");
        assert_eq!(final_run["session_id"], "sess-run");
        assert!(final_run["created_at"].is_string());
        assert!(final_run["finished_at"].is_string());

        let (status, detail) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/chat/sessions/sess-run",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let messages = detail["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["content"], "run done");

        let (status, listed) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/runs?session_id=sess-run",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let runs = listed["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["run_id"], run_id);

        let (status, _) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/runs/missing",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = call(
            state,
            "POST",
            "/api/v1/agent/runs",
            Some(json!({"message": ""})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn orchestrate_runs_roles_and_persists_synthesis() {
        let (_, db) = base_state();
        let model = MockCompletionModel::from_turns([
            MockTurn::text("bull case"),
            MockTurn::text("bear case"),
            MockTurn::text("judge view"),
            MockTurn::text("final synthesis"),
        ]);
        let state = state_with_model(db, model);
        let (status, body) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/orchestrate",
            Some(json!({"message": "analyze 600519", "session_id": "sess-orch"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["synthesis"], "final synthesis");
        assert_eq!(body["session_id"], "sess-orch");
        let rounds = body["rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 3);
        assert_eq!(rounds[0]["role"], "bull");
        assert_eq!(rounds[0]["content"], "bull case");
        assert_eq!(rounds[2]["role"], "judge");
        assert!(rounds.iter().all(|round| round.get("error").is_none()));

        let (status, detail) = call(
            state.clone(),
            "GET",
            "/api/v1/agent/chat/sessions/sess-orch",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let messages = detail["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["content"], "final synthesis");

        let (status, _) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/orchestrate",
            Some(json!({"message": ""})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let state_without_agent = base_state().0;
        let (status, _) = call(
            state_without_agent,
            "POST",
            "/api/v1/agent/orchestrate",
            Some(json!({"message": "hi"})),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn agent_run_records_usage_event_visible_in_usage_routes() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let host = Arc::new(PluginHost::new());
        let usage_core = usage_core::UsageCore::new(db.clone());
        let usage = usage_core.service();
        host.register(Box::new(usage_core)).unwrap();
        let state = ApiState::new(
            host,
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(db.clone());
        state.extensions.insert(usage.clone());
        let model = MockCompletionModel::from_stream_turns([[
            MockStreamEvent::text("usage "),
            MockStreamEvent::text("tracked"),
            MockStreamEvent::final_response_with_total_tokens(42),
        ]]);
        let service = AgentService::with_config(
            db,
            AgentConfig {
                provider: None,
                model: None,
                max_turns: 4,
                token_budget: 10_000,
            },
        )
        .with_test_model(model, "mock", "mock-model")
        .with_usage_sink(Arc::new(usage.clone()));
        state.extensions.insert(service);
        let state = Arc::new(state);
        let app = router_with(state, routes().merge(dsa_service_usage_api::routes()));

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/agent/chat/stream")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"message": "analyze 600519", "session_id": "sess-usage"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let _ = response.into_body().collect().await.unwrap();

        let summary = usage.summary("today");
        assert_eq!(summary.total_calls, 1);
        assert_eq!(summary.total_tokens, 42);
        let call_type = summary
            .by_call_type
            .iter()
            .find(|item| item.call_type == "agent")
            .expect("agent call type recorded");
        assert_eq!(call_type.calls, 1);

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/usage/summary?period=today")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let summary_body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(summary_body["total_calls"], 1);
        assert_eq!(summary_body["total_tokens"], 42);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/usage/dashboard?period=today&limit=10")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let dashboard: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(dashboard["total_calls"], 1);
        assert_eq!(dashboard["recent_calls"][0]["call_type"], "agent");
        assert_eq!(dashboard["recent_calls"][0]["model"], "mock-model");
        assert_eq!(dashboard["recent_calls"][0]["provider"], "mock");
        assert_eq!(dashboard["recent_calls"][0]["status"], "success");
    }

}
