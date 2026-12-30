//! Agent chat API adapter over `llm-core`, the conversation tables and the
//! strategy packs compiled into the workspace.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use dsa_service_api::{ApiError, ApiState};
use dsa_service_storage::Database;
use llm_core::{ChatMessage, ChatRequest as LlmChatRequest, LlmRegistry};
use notify_core::service::{NotifyService, SendOptions};
use notify_core::NotificationMessage;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

const STRATEGY_YAMLS: &[&str] = &[
    include_str!("../../../plugins/agent-strategies/strategies/bollinger_squeeze.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/bottom_volume.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/box_oscillation.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/bull_trend.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/chan_theory.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/dragon_head.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/emotion_cycle.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/event_driven.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/expectation_repricing.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/growth_quality.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/hot_theme.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/ma_golden_cross.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/momentum_quality.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/one_yang_three_yin.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/rsi_mean_reversion.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/shrink_pullback.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/turtle_donchian.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/vcp_breakout.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/volume_breakout.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/wave_theory.yaml"),
];

#[derive(Debug, Clone, Deserialize, Serialize)]
struct StrategyPack {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

fn strategy_packs() -> Vec<StrategyPack> {
    let mut packs: Vec<StrategyPack> = STRATEGY_YAMLS
        .iter()
        .filter_map(|source| serde_yaml::from_str::<StrategyPack>(source).ok())
        .filter(|pack| !pack.name.trim().is_empty())
        .collect();
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    packs
}

fn default_skill_id(packs: &[StrategyPack]) -> String {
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

async fn skills(State(_state): State<Arc<ApiState>>) -> Json<Value> {
    let packs = strategy_packs();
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

async fn strategies(State(_state): State<Arc<ApiState>>) -> Json<Value> {
    let packs = strategy_packs();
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
struct ChatBody {
    message: String,
    session_id: Option<String>,
    session_generation: Option<String>,
    request_id: Option<String>,
    #[serde(alias = "strategies")]
    skills: Option<Vec<String>>,
    context: Option<Value>,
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

fn system_prompt(skills: &[String]) -> String {
    let mut prompt = String::from(
        "You are the DSA strategy research assistant. Answer in the user's language, \
         stay grounded in supplied data, and never invent prices or filings.",
    );
    if !skills.is_empty() {
        prompt.push_str(" Active skills: ");
        prompt.push_str(&skills.join(", "));
        prompt.push('.');
    }
    prompt
}

async fn run_chat(state: Arc<ApiState>, request: ChatBody) -> Result<Value, ApiError> {
    let message = request.message.trim().to_owned();
    if message.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "message is required",
        ));
    }
    let db = database(&state)?;
    let now = Utc::now().to_rfc3339();
    let session_id = request
        .session_id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let title: String = message.chars().take(60).collect();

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
            request.skills.as_deref(),
            &now,
        )?
    };

    let history: Vec<ChatMessage> = {
        let conn = db.connection().map_err(storage_error)?;
        let mut stmt = conn
            .prepare(
                "SELECT role, content FROM conversation_messages \
                 WHERE session_id = ?1 ORDER BY id DESC LIMIT 20",
            )
            .map_err(storage_error)?;
        let mut rows: Vec<(String, String)> = stmt
            .query_map([&session_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(storage_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_error)?;
        rows.reverse();
        rows.into_iter()
            .map(|(role, content)| match role.as_str() {
                "assistant" => ChatMessage::assistant(content),
                _ => ChatMessage::user(content),
            })
            .collect()
    };

    let mut messages = vec![ChatMessage::system(system_prompt(&selected_skills))];
    messages.extend(history);
    let llm_request = LlmChatRequest {
        messages,
        temperature: Some(0.3),
        max_tokens: Some(1200),
        call_type: Some("agent".into()),
        session_id: Some(session_id.clone()),
        ..Default::default()
    };

    let (success, content, error) = match state.extension::<LlmRegistry>() {
        Some(registry) => {
            let registry = (*registry).clone();
            let request_for_llm = llm_request.clone();
            match tokio::task::spawn_blocking(move || registry.chat(None, &request_for_llm)).await
            {
                Ok(Ok(response)) => (true, response.content, None),
                Ok(Err(err)) => (false, String::new(), Some(err.to_string())),
                Err(err) => (false, String::new(), Some(err.to_string())),
            }
        }
        None => (
            false,
            String::new(),
            Some("llm_not_configured: llm registry is not attached".to_owned()),
        ),
    };

    if success {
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
    }

    Ok(json!({
        "success": success,
        "content": content,
        "session_id": session_id,
        "error": error,
        "total_steps": if success { 1 } else { 0 },
        "active_stock_context": null,
        "session_state_version": state_version,
        "session_generation": generation,
        "session_state": { "selected_skill_ids": selected_skills },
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
    let request_id = request
        .request_id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let result = run_chat(state, request).await?;
    let session_id = result["session_id"].as_str().unwrap_or_default().to_owned();
    let accepted = json!({
        "type": "accepted",
        "backend": "llm-core",
        "request_id": request_id,
        "session_id": session_id,
        "active_stock_context": result["active_stock_context"],
        "session_state_version": result["session_state_version"],
        "session_generation": result["session_generation"],
        "session_state": result["session_state"],
    });
    let done = json!({
        "type": "done",
        "success": result["success"],
        "content": result["content"],
        "error": result["error"],
        "error_code": if result["success"].as_bool() == Some(true) { Value::Null } else { json!("llm_error") },
        "total_steps": result["total_steps"],
        "session_id": session_id,
        "backend": "llm-core",
        "request_id": request_id,
    });
    let body = format!(
        "data: {}\n\ndata: {}\n\n",
        serde_json::to_string(&accepted).unwrap_or_default(),
        serde_json::to_string(&done).unwrap_or_default()
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from(body))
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
    let Some(registry) = state.extension::<LlmRegistry>().map(|r| (*r).clone()) else {
        return Err(ApiError::bad_request_code(
            "llm_not_configured",
            "llm registry is not attached",
        ));
    };
    let available = registry
        .descriptors()
        .iter()
        .any(|provider| provider.enabled && provider.configured);
    if !available {
        return Err(ApiError::bad_request_code(
            "llm_not_configured",
            "no enabled and configured LLM provider",
        ));
    }
    let prompt = match request
        .stock_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty())
    {
        Some(code) => format!("[Stock: {code}] {question}"),
        None => question,
    };
    let llm_request = LlmChatRequest {
        messages: vec![
            ChatMessage::system(
                "You are a deep research analyst. Produce a structured report with \
                 thesis, catalysts, risks and invalidation levels.",
            ),
            ChatMessage::user(prompt),
        ],
        temperature: Some(0.2),
        max_tokens: Some(2000),
        call_type: Some("agent".into()),
        ..Default::default()
    };
    let outcome = tokio::task::spawn_blocking(move || registry.chat(None, &llm_request)).await;
    match outcome {
        Ok(Ok(response)) => Ok(Json(json!({
            "success": true,
            "content": response.content,
            "sources": [],
            "token_usage": response.usage.total_tokens,
            "error": null,
        }))),
        Ok(Err(err)) => Ok(Json(json!({
            "success": false,
            "content": "",
            "sources": [],
            "token_usage": 0,
            "error": err.to_string(),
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
    use axum::http::Request;
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{router_with, AuthState, DesktopProof};
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use std::sync::RwLock;
    use tower::ServiceExt;

    fn state() -> Arc<ApiState> {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(db);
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
    async fn chat_persists_session_and_messages_without_llm() {
        let state = state();
        let (status, response) = call(
            state.clone(),
            "POST",
            "/api/v1/agent/chat",
            Some(json!({"message": "hello", "skills": ["bull_trend"]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(response["success"], false);
        let session_id = response["session_id"].as_str().unwrap().to_owned();

        let (status, sessions) =
            call(state.clone(), "GET", "/api/v1/agent/chat/sessions", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(sessions["sessions"][0]["message_count"], 1);

        let (status, detail) = call(
            state.clone(),
            "GET",
            &format!("/api/v1/agent/chat/sessions/{session_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["messages"][0]["role"], "user");
        assert_eq!(detail["session_state"]["selected_skill_ids"][0], "bull_trend");

        let (status, deleted) = call(
            state.clone(),
            "DELETE",
            &format!("/api/v1/agent/chat/sessions/{session_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["deleted"], 1);
        let (status, _) = call(
            state,
            "GET",
            &format!("/api/v1/agent/chat/sessions/{session_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn chat_stream_returns_sse_events() {
        let state = state();
        let response = router_with(state, routes())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/agent/chat/stream")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"message": "hi"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/event-stream"
        );
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.contains("\"type\":\"accepted\""));
        assert!(text.contains("\"type\":\"done\""));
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
