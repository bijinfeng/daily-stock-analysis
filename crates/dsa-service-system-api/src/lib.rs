//! System configuration, diagnostics and scheduler routes.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use dsa_service_api::{
    apply_system_config_keys, persist_system_auth_config_tx, validate_system_auth_config, ApiError,
    ApiState, AuthMutationLock,
};
use dsa_service_config::{
    common_schema, config_version, load_system_config, load_watchlist, now_utc,
};
use dsa_service_storage::Database;
use llm_core::{ChatMessage, ChatRequest, LlmRegistry};
use notify_core::service::{NotifyService, SendOptions};
use notify_core::NotificationMessage;
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{json, Value};

static SCHEDULER_RUNNING: AtomicBool = AtomicBool::new(false);
static SCHEDULER_LAST_RUN: Mutex<Option<String>> = Mutex::new(None);

/// System-config view of the in-process scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerSettings {
    pub enabled: bool,
    pub interval_minutes: i64,
}

/// Reads `scheduler_enabled` (default false) and `scheduler_interval_minutes`
/// (default 60, clamped to at least 1) from the persisted system config.
pub fn scheduler_settings(db: &Database) -> SchedulerSettings {
    let values = load_system_config(db);
    let enabled = values
        .get("scheduler_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let interval_minutes = values
        .get("scheduler_interval_minutes")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0)
        .unwrap_or(60);
    SchedulerSettings {
        enabled,
        interval_minutes,
    }
}

/// One scheduled job: runs a full cycle and returns its JSON stats report.
pub type SchedulerJob = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send>> + Send + Sync,
>;

pub struct SchedulerBusy;

pub struct SchedulerRunReport {
    pub task_id: String,
    pub started_at: String,
    pub finished_at: String,
    pub stats: Value,
    pub error: Option<String>,
}

/// Shared handle for the real in-process scheduler, inserted into `ApiState`
/// extensions by the server composition. Tracks run state, last stats and the
/// next scheduled tick, and exposes a wake channel so config updates take
/// effect without restarting the server.
pub struct Scheduler {
    job: SchedulerJob,
    running: AtomicBool,
    last_run_at: Mutex<Option<String>>,
    last_finished_at: Mutex<Option<String>>,
    last_stats: Mutex<Option<Value>>,
    last_error: Mutex<Option<String>>,
    next_run_at: Mutex<Option<String>>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    wake_tx: tokio::sync::watch::Sender<u64>,
}

impl Scheduler {
    pub fn new(job: SchedulerJob) -> Arc<Self> {
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        let (wake_tx, _) = tokio::sync::watch::channel(0u64);
        Arc::new(Self {
            job,
            running: AtomicBool::new(false),
            last_run_at: Mutex::new(None),
            last_finished_at: Mutex::new(None),
            last_stats: Mutex::new(None),
            last_error: Mutex::new(None),
            next_run_at: Mutex::new(None),
            shutdown_tx,
            wake_tx,
        })
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn is_shutdown(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub fn subscribe_shutdown(&self) -> tokio::sync::watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Wakes the scheduler loop so a config change takes effect immediately.
    pub fn wake(&self) {
        let next = self.wake_tx.borrow().wrapping_add(1);
        let _ = self.wake_tx.send(next);
    }

    pub fn subscribe_wake(&self) -> tokio::sync::watch::Receiver<u64> {
        self.wake_tx.subscribe()
    }

    pub fn set_next_run_at(&self, value: Option<String>) {
        if let Ok(mut guard) = self.next_run_at.lock() {
            *guard = value;
        }
    }

    pub fn status(&self, enabled: bool, interval_minutes: i64) -> Value {
        let interval = interval_minutes.max(1);
        let last_run_at = self.last_run_at.lock().ok().and_then(|guard| guard.clone());
        let last_finished_at = self
            .last_finished_at
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        let last_stats = self.last_stats.lock().ok().and_then(|guard| guard.clone());
        let last_error = self.last_error.lock().ok().and_then(|guard| guard.clone());
        let next_run_at = if enabled {
            self.next_run_at
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
                .or_else(|| {
                    let last = last_run_at.as_deref()?;
                    chrono::DateTime::parse_from_rfc3339(last).ok().map(|stamp| {
                        (stamp + chrono::Duration::minutes(interval)).to_rfc3339()
                    })
                })
        } else {
            None
        };
        json!({
            "running": self.is_running(),
            "enabled": enabled,
            "scheduler": "in-process",
            "interval_minutes": interval,
            "last_run_at": last_run_at,
            "last_finished_at": last_finished_at,
            "next_run_at": next_run_at,
            "stats": last_stats,
            "last_error": last_error,
        })
    }

    /// Runs one full cycle, rejecting concurrent runs with `SchedulerBusy`.
    pub async fn run_now(&self) -> Result<SchedulerRunReport, SchedulerBusy> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(SchedulerBusy);
        }
        let started_at = now_utc();
        if let Ok(mut guard) = self.last_run_at.lock() {
            *guard = Some(started_at.clone());
        }
        let (stats, error) = match (self.job)().await {
            Ok(stats) => (stats, None),
            Err(err) => (Value::Null, Some(err)),
        };
        let finished_at = now_utc();
        if let Ok(mut guard) = self.last_finished_at.lock() {
            *guard = Some(finished_at.clone());
        }
        if let Ok(mut guard) = self.last_stats.lock() {
            *guard = Some(stats.clone());
        }
        if let Ok(mut guard) = self.last_error.lock() {
            *guard = error.clone();
        }
        self.running.store(false, Ordering::SeqCst);
        Ok(SchedulerRunReport {
            task_id: uuid::Uuid::new_v4().to_string(),
            started_at,
            finished_at,
            stats,
            error,
        })
    }
}

fn database(state: &ApiState) -> Result<Arc<Database>, ApiError> {
    state
        .extension::<Database>()
        .ok_or_else(|| ApiError::service_unavailable("database is not attached"))
}

fn storage_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal_error(format!("storage: {error}"))
}

fn load_system_config_tx(
    tx: &rusqlite::Transaction<'_>,
) -> Result<BTreeMap<String, Value>, ApiError> {
    let raw = tx
        .query_row(
            "SELECT value FROM dsa_runtime_meta WHERE key = ?1",
            [dsa_service_config::SYSTEM_CONFIG_META_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage_error)?;
    Ok(raw
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default())
}

fn save_system_config_tx(
    tx: &rusqlite::Transaction<'_>,
    values: &BTreeMap<String, Value>,
) -> Result<(), ApiError> {
    let raw = serde_json::to_string(values).map_err(storage_error)?;
    tx.execute(
        "INSERT INTO dsa_runtime_meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (dsa_service_config::SYSTEM_CONFIG_META_KEY, raw),
    )
    .map_err(storage_error)?;
    Ok(())
}

fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("password")
        || lower.contains("secret")
        || lower.ends_with("_key")
        || lower == "api_key"
}

fn redact_value(key: &str, value: &Value) -> (Value, bool) {
    if is_secret_key(key) {
        let exists = match value {
            Value::Null => false,
            Value::String(text) => !text.is_empty(),
            _ => true,
        };
        if exists {
            return (Value::String("***".into()), true);
        }
    }
    (value.clone(), false)
}

fn config_items(values: &BTreeMap<String, Value>) -> Vec<Value> {
    values
        .iter()
        .map(|(key, value)| {
            let (display, masked) = redact_value(key, value);
            json!({
                "key": key,
                "value": display,
                "is_masked": masked,
                "raw_value_exists": match value {
                    Value::Null => false,
                    Value::String(text) => !text.is_empty(),
                    _ => true,
                },
            })
        })
        .collect()
}

fn extra_schema_fields() -> Vec<Value> {
    vec![
        json!({
            "key": "llm_provider", "type": "string", "required": false, "secret": false,
            "default": null, "description": "Preferred LLM provider id"
        }),
        json!({
            "key": "llm_model", "type": "string", "required": false, "secret": false,
            "default": null, "description": "Default generation model"
        }),
        json!({
            "key": "llm_base_url", "type": "string", "required": false, "secret": false,
            "default": null, "description": "OpenAI-compatible base URL"
        }),
        json!({
            "key": "llm_api_key", "type": "secret", "required": false, "secret": true,
            "default": null, "description": "API key for the default LLM provider"
        }),
        json!({
            "key": "agent_backend", "type": "string", "required": false, "secret": false,
            "default": "llm-core", "description": "Agent chat backend id"
        }),
        json!({
            "key": "scheduler_enabled", "type": "boolean", "required": false, "secret": false,
            "default": false, "description": "Enable the in-process scheduler"
        }),
        json!({
            "key": "scheduler_interval_minutes", "type": "number", "required": false,
            "secret": false, "default": 60,
            "description": "Scheduled analysis interval in minutes"
        }),
        json!({
            "key": "screening_enabled", "type": "boolean", "required": false, "secret": false,
            "default": true, "description": "Enable screening endpoints"
        }),
        json!({
            "key": "portfolio_fx_refresh_enabled", "type": "boolean", "required": false,
            "secret": false, "default": false,
            "description": "Allow online FX rate refresh for portfolio snapshots"
        }),
        json!({
            "key": "news_intel_retention_days", "type": "number", "required": false,
            "secret": false, "default": 30,
            "description": "Days of intelligence items kept before retention cleanup"
        }),
    ]
}

fn schema_fields() -> Vec<Value> {
    let mut fields: Vec<Value> = common_schema()
        .fields
        .into_iter()
        .map(|field| {
            json!({
                "key": field.key,
                "type": field.type_name,
                "required": field.required,
                "secret": field.secret,
                "default": field.default,
                "description": field.description,
            })
        })
        .collect();
    fields.extend(extra_schema_fields());
    fields
}

fn schema_type(key: &str) -> Option<&'static str> {
    match key {
        "admin_auth_enabled" | "scheduler_enabled" | "screening_enabled"
        | "portfolio_fx_refresh_enabled" => Some("boolean"),
        "scheduler_interval_minutes" | "news_intel_retention_days" => Some("number"),
        "listen_addr" | "log_level" | "llm_provider" | "llm_model" | "llm_base_url"
        | "agent_backend" => Some("string"),
        "llm_api_key" => Some("secret"),
        _ => None,
    }
}

fn validate_values(values: &BTreeMap<String, Value>) -> Vec<Value> {
    let mut issues = Vec::new();
    for (key, value) in values {
        if key.trim().is_empty() {
            issues.push(json!({"key": key, "message": "key must not be empty"}));
            continue;
        }
        let Some(expected) = schema_type(key) else {
            continue;
        };
        let matches = match expected {
            "boolean" => value.is_boolean(),
            "number" => value.is_number(),
            "string" | "secret" => value.is_string(),
            _ => true,
        };
        if !matches {
            issues.push(json!({
                "key": key,
                "message": format!("field {key} must be {expected}"),
            }));
        }
    }
    issues
}

fn coerce_import_value(key: &str, raw: &str) -> Value {
    match schema_type(key) {
        Some("boolean") => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Value::Bool(true),
            "false" | "0" | "no" | "off" => Value::Bool(false),
            _ => Value::String(raw.to_owned()),
        },
        Some("number") => raw
            .trim()
            .parse::<i64>()
            .map(|value| json!(value))
            .or_else(|_| raw.trim().parse::<f64>().map(|value| json!(value)))
            .unwrap_or_else(|_| Value::String(raw.to_owned())),
        _ => Value::String(raw.to_owned()),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ConfigQuery {
    include_schema: Option<bool>,
}

async fn get_config(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<ConfigQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let values = load_system_config(&db);
    let version = config_version(&values);
    let mut payload = json!({
        "config_version": version,
        "items": config_items(&values),
        "values": values.iter().map(|(key, value)| {
            (key.clone(), redact_value(key, value).0)
        }).collect::<BTreeMap<_, _>>(),
    });
    if query.include_schema.unwrap_or(true) {
        payload["schema"] = json!({ "fields": schema_fields() });
    }
    Ok(Json(payload))
}

#[derive(Debug, Deserialize)]
struct ConfigItemInput {
    key: String,
    #[serde(default)]
    value: Value,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct UpdateConfigRequest {
    config_version: Option<String>,
    items: Vec<ConfigItemInput>,
    mask_token: Option<String>,
    reload_now: Option<bool>,
    #[serde(alias = "currentPassword")]
    current_password: Option<String>,
}

fn parse_optional_json<T: Default + for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, ApiError> {
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body)
        .map_err(|error| ApiError::bad_request_code("validation_error", format!("invalid JSON body: {error}")))
}

fn is_runtime_config_key(key: &str) -> bool {
    matches!(
        key.trim(),
        "admin_auth_enabled" | "scheduler_enabled" | "scheduler_interval_minutes"
    )
}

fn apply_items(
    values: &mut BTreeMap<String, Value>,
    items: &[ConfigItemInput],
    mask_token: Option<&str>,
) -> (usize, Vec<String>) {
    let mask = mask_token.unwrap_or("***");
    let mut updated = 0;
    let mut applied_keys = Vec::new();
    for item in items {
        let key = item.key.trim();
        if key.is_empty() {
            continue;
        }
        let is_mask = item
            .value
            .as_str()
            .is_some_and(|text| text == mask || (is_secret_key(key) && text == "***"));
        if is_mask {
            continue;
        }
        values.insert(key.to_owned(), item.value.clone());
        applied_keys.push(key.to_owned());
        updated += 1;
    }
    (updated, applied_keys)
}

fn conflict_response(current: &str) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": "config_version_conflict",
            "message": "Configuration has changed, please reload and retry",
            "current_config_version": current,
        })),
    )
        .into_response()
}

async fn update_config(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<UpdateConfigRequest>,
) -> Result<Response, ApiError> {
    let auth_lock = state.extension::<AuthMutationLock>();
    let _auth_guard = auth_lock
        .as_ref()
        .map(|lock| lock.0.lock().unwrap_or_else(|error| error.into_inner()));
    let db = database(&state)?;
    let mut connection = db.connection().map_err(storage_error)?;
    let tx = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(storage_error)?;
    let mut values = load_system_config_tx(&tx)?;
    let current = config_version(&values);
    if let Some(expected) = request.config_version.as_deref() {
        if !expected.is_empty() && expected != current {
            return Ok(conflict_response(&current));
        }
    }
    let previous_auth_enabled = values.get("admin_auth_enabled").cloned();
    let (updated, applied_keys) = apply_items(&mut values, &request.items, request.mask_token.as_deref());
    let issues = validate_values(&values);
    if !issues.is_empty() {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "validation_failed",
                "message": "System configuration validation failed",
                "issues": issues,
            })),
        )
            .into_response());
    }
    let auth_toggle_updated = applied_keys.iter().any(|key| key == "admin_auth_enabled")
        && previous_auth_enabled != values.get("admin_auth_enabled").cloned();
    if auth_toggle_updated {
        validate_system_auth_config(&state, &values, request.current_password.as_deref())?;
    }
    save_system_config_tx(&tx, &values)?;
    if auth_toggle_updated {
        if let Some(enabled) = values.get("admin_auth_enabled").and_then(Value::as_bool) {
            persist_system_auth_config_tx(&state, &tx, enabled)?;
        }
    }
    tx.commit().map_err(storage_error)?;
    drop(connection);
    let reload_requested = request.reload_now.unwrap_or(true);
    let runtime_updated = applied_keys.iter().any(|key| is_runtime_config_key(key));
    let restart_required = applied_keys.iter().any(|key| !is_runtime_config_key(key))
        || (runtime_updated && !reload_requested);
    let reloaded = reload_requested && runtime_updated;
    if reloaded {
        apply_system_config_keys(&state, &values, &applied_keys);
        if applied_keys
            .iter()
            .any(|key| matches!(key.trim(), "scheduler_enabled" | "scheduler_interval_minutes"))
        {
            if let Some(scheduler) = state.extension::<Scheduler>() {
                scheduler.wake();
            }
        }
    }
    let next = config_version(&values);
    Ok(Json(json!({
        "config_version": next,
        "updated_count": updated,
        "reloaded": reloaded,
        "restart_required": restart_required,
        "config": {
            "config_version": next,
            "items": config_items(&values),
        },
    }))
    .into_response())
}

async fn get_schema() -> Json<Value> {
    Json(json!({
        "version": "v1",
        "fields": schema_fields(),
    }))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ValidateRequest {
    items: Vec<ConfigItemInput>,
    mask_token: Option<String>,
}

async fn validate_config(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ValidateRequest>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let mut values = load_system_config(&db);
    apply_items(&mut values, &request.items, request.mask_token.as_deref());
    let issues = validate_values(&values);
    Ok(Json(json!({
        "valid": issues.is_empty(),
        "issues": issues,
    })))
}

fn render_env(values: &BTreeMap<String, Value>) -> String {
    let mut lines = Vec::new();
    for (key, value) in values {
        let key = key.to_ascii_uppercase();
        let rendered = if is_secret_key(&key) {
            match value {
                Value::Null => String::new(),
                Value::String(text) if text.is_empty() => String::new(),
                _ => "***".to_owned(),
            }
        } else {
            match value {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            }
        };
        lines.push(format!("{key}={rendered}"));
    }
    lines.join("\n")
}

async fn export_config(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let values = load_system_config(&db);
    Ok(Json(json!({
        "config_version": config_version(&values),
        "content": render_env(&values),
        "exported_at": now_utc(),
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ImportRequest {
    config_version: Option<String>,
    content: String,
    reload_now: Option<bool>,
    #[serde(alias = "currentPassword")]
    current_password: Option<String>,
}

fn parse_env(content: &str) -> BTreeMap<String, Value> {
    let mut parsed = BTreeMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        let mut value = raw.trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = &value[1..value.len() - 1];
        }
        parsed.insert(key.clone(), coerce_import_value(&key, value));
    }
    parsed
}

async fn import_config(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ImportRequest>,
) -> Result<Response, ApiError> {
    let auth_lock = state.extension::<AuthMutationLock>();
    let _auth_guard = auth_lock
        .as_ref()
        .map(|lock| lock.0.lock().unwrap_or_else(|error| error.into_inner()));
    let db = database(&state)?;
    let mut connection = db.connection().map_err(storage_error)?;
    let tx = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(storage_error)?;
    let mut values = load_system_config_tx(&tx)?;
    let current = config_version(&values);
    if let Some(expected) = request.config_version.as_deref() {
        if !expected.is_empty() && expected != current {
            return Ok(conflict_response(&current));
        }
    }
    let imported = parse_env(&request.content);
    let previous_auth_enabled = values.get("admin_auth_enabled").cloned();
    let mut restart_required = false;
    let mut runtime_updated = false;
    let mut imported_keys = Vec::new();
    let mut imported_count = 0;
    for (key, value) in imported {
        if is_secret_key(&key) && value.as_str() == Some("***") {
            continue;
        }
        runtime_updated |= is_runtime_config_key(&key);
        restart_required |= !is_runtime_config_key(&key);
        imported_keys.push(key.clone());
        values.insert(key, value);
        imported_count += 1;
    }
    let auth_toggle_updated = imported_keys
        .iter()
        .any(|key| key.trim() == "admin_auth_enabled")
        && previous_auth_enabled != values.get("admin_auth_enabled").cloned();
    let issues = validate_values(&values);
    if !issues.is_empty() {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "validation_failed",
                "message": "System configuration validation failed",
                "issues": issues,
            })),
        )
            .into_response());
    }
    if auth_toggle_updated {
        validate_system_auth_config(&state, &values, request.current_password.as_deref())?;
    }
    save_system_config_tx(&tx, &values)?;
    if auth_toggle_updated {
        if let Some(enabled) = values.get("admin_auth_enabled").and_then(Value::as_bool) {
            persist_system_auth_config_tx(&state, &tx, enabled)?;
        }
    }
    tx.commit().map_err(storage_error)?;
    drop(connection);
    let reload_requested = request.reload_now.unwrap_or(true);
    restart_required |= runtime_updated && !reload_requested;
    let reloaded = reload_requested && runtime_updated;
    if reloaded {
        apply_system_config_keys(&state, &values, &imported_keys);
        if imported_keys
            .iter()
            .any(|key| matches!(key.trim(), "scheduler_enabled" | "scheduler_interval_minutes"))
        {
            if let Some(scheduler) = state.extension::<Scheduler>() {
                scheduler.wake();
            }
        }
    }
    Ok(Json(json!({
        "config_version": config_version(&values),
        "imported_count": imported_count,
        "reloaded": reloaded,
        "restart_required": restart_required,
    }))
    .into_response())
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct LegacyScanQuery {
    path: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct LegacyValidateRequest {
    path: Option<String>,
    kinds: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct LegacyApplyRequest {
    path: Option<String>,
    kinds: Option<Vec<String>>,
    confirm: bool,
}

fn legacy_import_error(error: import_core::ImportError) -> ApiError {
    match error {
        import_core::ImportError::PathNotFound(_) => ApiError::not_found_code(
            "legacy_import_path_not_found",
            error.to_string(),
        ),
        import_core::ImportError::InvalidPath(_) => ApiError::bad_request_code(
            "invalid_legacy_import_path",
            error.to_string(),
        ),
        import_core::ImportError::InvalidKind(_) => {
            ApiError::bad_request_code("invalid_import_kind", error.to_string())
        }
        import_core::ImportError::ConfirmRequired => {
            ApiError::unprocessable("应用旧数据导入需要 confirm=true")
        }
        import_core::ImportError::Validation(_) => {
            ApiError::unprocessable(error.to_string())
        }
        import_core::ImportError::IdentityConflict(ref conflicts) => {
            let message = error.to_string();
            ApiError::conflict_code_with_details(
                "legacy_import_identity_conflict",
                message,
                json!({"conflicts": conflicts}),
            )
        }
        other => ApiError::internal_error(format!("legacy import: {other}")),
    }
}

async fn legacy_import_scan(
    Query(query): Query<LegacyScanQuery>,
) -> Result<Json<import_core::ScanResult>, ApiError> {
    let path = import_core::resolve_source_path(query.path.as_deref());
    let result = import_core::scan(&path).map_err(legacy_import_error)?;
    Ok(Json(result))
}

async fn legacy_import_validate(
    Json(request): Json<LegacyValidateRequest>,
) -> Result<Json<import_core::ValidateResult>, ApiError> {
    let path = import_core::resolve_source_path(request.path.as_deref());
    let result = import_core::validate(&path, request.kinds.as_deref())
        .map_err(legacy_import_error)?;
    Ok(Json(result))
}

async fn legacy_import_apply(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<LegacyApplyRequest>,
) -> Result<Json<import_core::ApplyResult>, ApiError> {
    if !request.confirm {
        return Err(legacy_import_error(import_core::ImportError::ConfirmRequired));
    }
    let db = database(&state)?;
    let path = import_core::resolve_source_path(request.path.as_deref());
    let result = import_core::apply(
        &db,
        &path,
        request.kinds.as_deref(),
        request.confirm,
    )
    .map_err(legacy_import_error)?;
    if let Some(scheduler) = state.extension::<Scheduler>() {
        scheduler.wake();
    }
    Ok(Json(result))
}

fn llm_status(registry: Option<&LlmRegistry>) -> Value {
    let descriptors = registry.map(|registry| registry.descriptors()).unwrap_or_default();
    let configured: Vec<&llm_core::ProviderDescriptor> = descriptors
        .iter()
        .filter(|provider| provider.enabled && provider.configured)
        .collect();
    let available = !configured.is_empty();
    json!({
        "backend": "llm-core",
        "available": available,
        "experimental": false,
        "version": env!("CARGO_PKG_VERSION"),
        "error_code": if available { Value::Null } else { json!("llm_not_configured") },
        "message": if available {
            format!("{} provider(s) ready", configured.len())
        } else {
            "no enabled and configured LLM provider".to_owned()
        },
        "configured_providers": configured.iter().map(|provider| provider.id.clone()).collect::<Vec<_>>(),
        "total_providers": descriptors.len(),
    })
}

async fn agent_backend_status(State(state): State<Arc<ApiState>>) -> Json<Value> {
    let registry = state.extension::<LlmRegistry>();
    Json(llm_status(registry.as_deref()))
}

async fn generation_backend_status(State(state): State<Arc<ApiState>>) -> Json<Value> {
    let registry = state.extension::<LlmRegistry>();
    Json(llm_status(registry.as_deref()))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct PreviewRequest {
    items: Vec<ConfigItemInput>,
    mask_token: Option<String>,
}

fn draft_llm_status(state: &ApiState, body: &Bytes) -> Result<Value, ApiError> {
    let request: PreviewRequest = parse_optional_json(body)?;
    let registry = state.extension::<LlmRegistry>();
    let mut status = llm_status(registry.as_deref());
    let db = state.extension::<Database>();
    let mut values = db
        .as_deref()
        .map(load_system_config)
        .unwrap_or_default();
    apply_items(&mut values, &request.items, request.mask_token.as_deref());
    let draft_key = values
        .get("llm_api_key")
        .and_then(Value::as_str)
        .map(|value| !value.trim().is_empty() && value != "***")
        .unwrap_or(false);
    let draft_url = values
        .get("llm_base_url")
        .and_then(Value::as_str)
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if !status["available"].as_bool().unwrap_or(false) && (draft_key || draft_url) {
        status["available"] = json!(true);
        status["error_code"] = Value::Null;
        status["message"] = json!("draft configuration looks ready");
    }
    Ok(status)
}

async fn agent_backend_preview(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(draft_llm_status(&state, &body)?))
}

async fn generation_backend_preview(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(draft_llm_status(&state, &body)?))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SmokeTestRequest {
    backend_id: Option<String>,
    mode: Option<String>,
    model: Option<String>,
    items: Vec<ConfigItemInput>,
    mask_token: Option<String>,
    timeout_seconds: Option<u64>,
}

async fn smoke_test_generation(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: SmokeTestRequest = parse_optional_json(&body)?;
    let Some(registry) = state.extension::<LlmRegistry>().map(|r| (*r).clone()) else {
        return Ok(Json(json!({
            "success": false,
            "message": "llm registry is not attached",
            "error": "llm registry is not attached",
            "error_code": "not_configured",
            "stage": "validate",
            "retryable": false,
            "resolved_model": null,
            "latency_ms": null,
        })));
    };
    let available = registry
        .descriptors()
        .iter()
        .any(|provider| provider.enabled && provider.configured);
    if !available {
        return Ok(Json(json!({
            "success": false,
            "message": "no enabled and configured LLM provider",
            "error": "no enabled and configured LLM provider",
            "error_code": "not_configured",
            "stage": "validate",
            "retryable": false,
            "resolved_model": request.model,
            "latency_ms": null,
        })));
    }
    let model = request.model.clone().unwrap_or_default();
    let started = std::time::Instant::now();
    let chat_request = ChatRequest {
        model,
        messages: vec![ChatMessage::user("ping")],
        temperature: Some(0.0),
        max_tokens: Some(8),
        call_type: Some("probe".into()),
        ..Default::default()
    };
    let outcome = tokio::task::spawn_blocking(move || {
        registry.chat(request.backend_id.as_deref(), &chat_request)
    })
    .await;
    match outcome {
        Ok(Ok(response)) => Ok(Json(json!({
            "success": true,
            "message": "connected",
            "error": null,
            "error_code": null,
            "stage": "request",
            "retryable": false,
            "resolved_model": response.model,
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
        Ok(Err(error)) => Ok(Json(json!({
            "success": false,
            "message": error.to_string(),
            "error": error.to_string(),
            "error_code": error.code(),
            "stage": "request",
            "retryable": error.provider_retryable(),
            "resolved_model": request.model,
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
        Err(error) => Ok(Json(json!({
            "success": false,
            "message": error.to_string(),
            "error": error.to_string(),
            "error_code": "internal_error",
            "stage": "request",
            "retryable": false,
            "resolved_model": request.model,
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct NotificationTestRequest {
    channel: Option<String>,
    items: Vec<ConfigItemInput>,
    mask_token: Option<String>,
    title: Option<String>,
    content: Option<String>,
    timeout_seconds: Option<u64>,
}

async fn test_notification_channel(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: NotificationTestRequest = parse_optional_json(&body)?;
    let channel = request
        .channel
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".to_owned());
    let Some(service) = state.extension::<NotifyService>().map(|s| (*s).clone()) else {
        return Ok(Json(json!({
            "success": false,
            "channel": channel,
            "error_code": "not_configured",
            "message": "notify service is not attached",
        })));
    };
    let available = service.available_channels();
    if available.is_empty() {
        return Ok(Json(json!({
            "success": false,
            "channel": channel,
            "error_code": "no_channels",
            "message": "no notification channel is configured",
        })));
    }
    let targets = if channel == "default" || !available.iter().any(|id| id == &channel) {
        Vec::new()
    } else {
        vec![channel.clone()]
    };
    let title = request
        .title
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "DSA 通知测试".to_owned());
    let content = request
        .content
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "这是一条来自 DSA 系统设置的通知测试消息。".to_owned());
    let message = NotificationMessage::new(title, content);
    let options = SendOptions {
        channels: targets,
        dedupe: false,
        ..Default::default()
    };
    let result = service
        .dispatch(&message, &options, Utc::now().naive_utc())
        .await;
    Ok(Json(json!({
        "success": result.delivered,
        "channel": channel,
        "attempts": result.attempts.len(),
        "error_code": if result.delivered { Value::Null } else { json!("all_failed") },
        "message": if result.delivered {
            "test notification delivered".to_owned()
        } else {
            "test notification failed; check channel configuration".to_owned()
        },
    })))
}

async fn setup_status(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let values = load_system_config(&db);
    let registry = state.extension::<LlmRegistry>();
    let llm = llm_status(registry.as_deref());
    let llm_ready = llm["available"].as_bool().unwrap_or(false);
    let notify_ready = state
        .extension::<NotifyService>()
        .map(|service| !service.available_channels().is_empty())
        .unwrap_or(false);
    let watchlist_count = load_watchlist(&db).len();
    let auth_enabled = values
        .get("admin_auth_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Ok(Json(json!({
        "configured": llm_ready,
        "llm_ready": llm_ready,
        "notify_ready": notify_ready,
        "auth_enabled": auth_enabled,
        "watchlist_count": watchlist_count,
        "steps": [
            { "id": "llm", "title": "LLM provider", "completed": llm_ready },
            { "id": "notify", "title": "Notification channel", "completed": notify_ready },
            { "id": "watchlist", "title": "Watchlist", "completed": watchlist_count > 0 },
        ],
    })))
}

async fn doctor(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let values = load_system_config(&db);
    let registry = state.extension::<LlmRegistry>();
    let llm = llm_status(registry.as_deref());
    let llm_ready = llm["available"].as_bool().unwrap_or(false);
    let channels = state
        .extension::<NotifyService>()
        .map(|service| service.available_channels())
        .unwrap_or_default();
    let migrations = db
        .applied_migrations()
        .map(|items| items.len())
        .unwrap_or(0);
    let integrity_ok = db.integrity_check().is_ok();
    let watchlist = load_watchlist(&db);
    let secret_count = values.keys().filter(|key| is_secret_key(key)).count();
    let mut checks = Vec::new();
    checks.push(json!({
        "id": "storage",
        "status": if integrity_ok { "ok" } else { "error" },
        "message": if integrity_ok { "SQLite integrity check passed" } else { "SQLite integrity check failed" },
    }));
    checks.push(json!({
        "id": "llm",
        "status": if llm_ready { "ok" } else { "warn" },
        "message": llm["message"],
    }));
    checks.push(json!({
        "id": "notifications",
        "status": if channels.is_empty() { "warn" } else { "ok" },
        "message": if channels.is_empty() {
            "no notification channel configured".to_owned()
        } else {
            format!("{} notification channel(s) available", channels.len())
        },
    }));
    checks.push(json!({
        "id": "watchlist",
        "status": if watchlist.is_empty() { "warn" } else { "ok" },
        "message": format!("{} watchlist symbol(s)", watchlist.len()),
    }));
    Ok(Json(json!({
        "generated_at": now_utc(),
        "ok": integrity_ok,
        "config": {
            "config_version": config_version(&values),
            "item_count": values.len(),
            "secret_count": secret_count,
        },
        "llm": llm,
        "notifications": { "channels": channels },
        "storage": {
            "path": db.path().display().to_string(),
            "migrations_applied": migrations,
            "integrity_ok": integrity_ok,
        },
        "watchlist": { "count": watchlist.len(), "symbols": watchlist },
        "checks": checks,
    })))
}

async fn scheduler_status(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let settings = scheduler_settings(&db);
    if let Some(scheduler) = state.extension::<Scheduler>() {
        return Ok(Json(scheduler.status(settings.enabled, settings.interval_minutes)));
    }
    let last_run = SCHEDULER_LAST_RUN
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    Ok(Json(json!({
        "running": SCHEDULER_RUNNING.load(Ordering::SeqCst),
        "enabled": settings.enabled,
        "scheduler": "in-process",
        "interval_minutes": settings.interval_minutes,
        "last_run_at": last_run,
        "last_finished_at": null,
        "next_run_at": null,
        "stats": null,
        "last_error": null,
    })))
}

fn scheduler_busy_response() -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": "scheduler_busy",
            "message": "A scheduled analysis is already running",
            "reason": "analysis_already_running",
        })),
    )
        .into_response()
}

async fn scheduler_run_now(State(state): State<Arc<ApiState>>) -> Response {
    if let Some(scheduler) = state.extension::<Scheduler>() {
        return match scheduler.run_now().await {
            Err(_) => scheduler_busy_response(),
            Ok(report) => Json(json!({
                "accepted": true,
                "task_id": report.task_id,
                "started_at": report.started_at,
                "finished_at": report.finished_at,
                "message": if report.error.is_some() {
                    "scheduled run failed"
                } else {
                    "scheduled run completed"
                },
                "stats": report.stats,
                "error": report.error,
                "running": scheduler.is_running(),
            }))
            .into_response(),
        };
    }
    if SCHEDULER_RUNNING.swap(true, Ordering::SeqCst) {
        return scheduler_busy_response();
    }
    let started_at = now_utc();
    if let Ok(mut last) = SCHEDULER_LAST_RUN.lock() {
        *last = Some(started_at.clone());
    }
    let task_id = uuid::Uuid::new_v4().to_string();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        SCHEDULER_RUNNING.store(false, Ordering::SeqCst);
    });
    Json(json!({
        "accepted": true,
        "task_id": task_id,
        "started_at": started_at,
        "message": "scheduled analysis accepted",
    }))
    .into_response()
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/system/config", get(get_config).put(update_config))
        .route("/api/v1/system/config/schema", get(get_schema))
        .route("/api/v1/system/config/validate", post(validate_config))
        .route("/api/v1/system/config/export", get(export_config))
        .route("/api/v1/system/config/import", post(import_config))
        .route(
            "/api/v1/system/config/legacy-import/scan",
            get(legacy_import_scan),
        )
        .route(
            "/api/v1/system/config/legacy-import/validate",
            post(legacy_import_validate),
        )
        .route(
            "/api/v1/system/config/legacy-import/apply",
            post(legacy_import_apply),
        )
        .route("/api/v1/system/config/setup/status", get(setup_status))
        .route(
            "/api/v1/system/config/agent-backends/status",
            get(agent_backend_status),
        )
        .route(
            "/api/v1/system/config/agent-backends/status/preview",
            post(agent_backend_preview),
        )
        .route(
            "/api/v1/system/config/generation-backends/status",
            get(generation_backend_status),
        )
        .route(
            "/api/v1/system/config/generation-backends/status/preview",
            post(generation_backend_preview),
        )
        .route(
            "/api/v1/system/config/generation-backends/smoke-test",
            post(smoke_test_generation),
        )
        .route(
            "/api/v1/system/config/notification/test-channel",
            post(test_notification_channel),
        )
        .route("/api/v1/system/doctor", get(doctor))
        .route("/api/v1/system/scheduler/status", get(scheduler_status))
        .route("/api/v1/system/scheduler/run-now", post(scheduler_run_now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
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

    fn state_with_auth_credential() -> Arc<ApiState> {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let mut auth = AuthState::disabled();
        auth.credential = Some(dsa_service_security::create_credential("fixture-credential").unwrap());
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(auth),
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
    async fn config_roundtrip_redacts_secrets_and_detects_conflicts() {
        let state = state();
        let (status, initial) = call(state.clone(), "GET", "/api/v1/system/config", None).await;
        assert_eq!(status, StatusCode::OK);
        let version = initial["config_version"].as_str().unwrap().to_owned();

        let (status, updated) = call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            Some(json!({
                "config_version": version,
                "items": [
                    {"key": "llm_api_key", "value": "sk-secret"},
                    {"key": "log_level", "value": "debug"}
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["reloaded"], false);
        assert_eq!(updated["restart_required"], true);
        let next = updated["config_version"].as_str().unwrap().to_owned();
        assert_ne!(next, version);

        let (status, after) = call(state.clone(), "GET", "/api/v1/system/config", None).await;
        assert_eq!(status, StatusCode::OK);
        let key_item = after["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["key"] == "llm_api_key")
            .unwrap();
        assert_eq!(key_item["value"], "***");
        assert_eq!(key_item["is_masked"], true);

        let (status, conflict) = call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            Some(json!({"config_version": version, "items": []})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(conflict["error"], "config_version_conflict");

        let (status, exported) = call(state.clone(), "GET", "/api/v1/system/config/export", None).await;
        assert_eq!(status, StatusCode::OK);
        let exported_content = exported["content"].as_str().unwrap();
        assert!(exported_content.contains("LLM_API_KEY=***"));
        assert!(!exported_content.contains("sk-secret"));

        let (status, imported) = call(
            state,
            "POST",
            "/api/v1/system/config/import",
            Some(json!({"content": "LOG_LEVEL=warn\nSCHEDULER_ENABLED=true"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{imported}");
        assert_eq!(imported["imported_count"], 2);
    }

    #[tokio::test]
    async fn masked_items_do_not_block_runtime_config_application() {
        let state = state();
        let (status, updated) = call(
            state,
            "PUT",
            "/api/v1/system/config",
            Some(json!({
                "items": [
                    {"key": "llm_api_key", "value": "***"},
                    {"key": "scheduler_enabled", "value": true}
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["updated_count"], 1);
        assert_eq!(updated["reloaded"], true);
        assert_eq!(updated["restart_required"], false);
    }

    #[tokio::test]
    async fn deferred_runtime_config_reports_not_active_yet() {
        let state = state();
        let (status, updated) = call(
            state,
            "PUT",
            "/api/v1/system/config",
            Some(json!({
                "reload_now": false,
                "items": [{"key": "scheduler_enabled", "value": true}]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["reloaded"], false);
        assert_eq!(updated["restart_required"], true);
    }

    #[tokio::test]
    async fn updating_admin_auth_config_applies_to_auth_middleware() {
        let state = state_with_auth_credential();
        let (status, rejected) = call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            Some(json!({"items": [{"key": "admin_auth_enabled", "value": true}]})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
        assert_eq!(rejected["error"], "invalid_password");

        let current_value = "fixture-credential";
        let (status, updated) = call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            Some(json!({
                "items": [{"key": "admin_auth_enabled", "value": true}],
                "currentPassword": current_value
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");

        let response = router_with(state, routes())
            .oneshot(
                Request::builder()
                    .uri("/api/plugins")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn schema_validate_doctor_and_scheduler_respond() {
        let state = state();
        let (status, schema) = call(state.clone(), "GET", "/api/v1/system/config/schema", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!schema["fields"].as_array().unwrap().is_empty());

        let (status, validation) = call(
            state.clone(),
            "POST",
            "/api/v1/system/config/validate",
            Some(json!({"items": [{"key": "scheduler_enabled", "value": "not-a-bool"}]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(validation["valid"], false);

        let (status, doctor) = call(state.clone(), "GET", "/api/v1/system/doctor", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(doctor["storage"]["integrity_ok"], true);

        let (status, scheduler) = call(
            state.clone(),
            "GET",
            "/api/v1/system/scheduler/status",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(scheduler["running"], false);

        let (status, accepted) = call(
            state,
            "POST",
            "/api/v1/system/scheduler/run-now",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(accepted["accepted"], true);
    }

    #[tokio::test]
    async fn scheduler_extension_runs_job_and_reports_state() {
        let state = state();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_for_job = calls.clone();
        let job: SchedulerJob = Arc::new(move || {
            let calls = calls_for_job.clone();
            Box::pin(async move {
                let count = calls.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"loaded": count}))
            })
        });
        let scheduler = Scheduler::new(job);
        state.extensions.insert_arc(scheduler.clone());

        let (status, initial) = call(
            state.clone(),
            "GET",
            "/api/v1/system/scheduler/status",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(initial["enabled"], false);
        assert_eq!(initial["running"], false);
        assert!(initial["last_run_at"].is_null());
        assert!(initial["next_run_at"].is_null());

        let (status, accepted) = call(
            state.clone(),
            "POST",
            "/api/v1/system/scheduler/run-now",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["accepted"], true);
        assert_eq!(accepted["stats"]["loaded"], 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let (status, after) = call(
            state.clone(),
            "GET",
            "/api/v1/system/scheduler/status",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(after["running"], false);
        assert_eq!(after["stats"]["loaded"], 1);
        assert!(after["last_run_at"].is_string());
        assert!(after["last_finished_at"].is_string());

        let wake = scheduler.subscribe_wake();
        let (status, _) = call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            Some(json!({
                "items": [
                    {"key": "scheduler_enabled", "value": true},
                    {"key": "scheduler_interval_minutes", "value": 5}
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(wake.has_changed().unwrap());

        let (status, enabled) = call(
            state.clone(),
            "GET",
            "/api/v1/system/scheduler/status",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(enabled["enabled"], true);
        assert_eq!(enabled["interval_minutes"], 5);
        assert!(enabled["next_run_at"].is_string());

        // A slow job makes a concurrent run-now report 409 busy.
        let release = Arc::new(tokio::sync::Notify::new());
        let release_for_job = release.clone();
        let slow_job: SchedulerJob = Arc::new(move || {
            let release = release_for_job.clone();
            Box::pin(async move {
                release.notified().await;
                Ok(json!({"slow": true}))
            })
        });
        state.extensions.insert_arc(Scheduler::new(slow_job));
        let busy_state = state.clone();
        let first = tokio::spawn(async move {
            call(
                busy_state,
                "POST",
                "/api/v1/system/scheduler/run-now",
                None,
            )
            .await
        });
        tokio::task::yield_now().await;
        let (status, busy) = call(
            state.clone(),
            "POST",
            "/api/v1/system/scheduler/run-now",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(busy["error"], "scheduler_busy");
        release.notify_waiters();
        let (status, _) = first.await.unwrap();
        assert_eq!(status, StatusCode::OK);
    }

    fn state_with_db(db: Arc<Database>) -> Arc<ApiState> {
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(db);
        Arc::new(state)
    }

    fn legacy_fixture() -> (tempfile::TempDir, tempfile::TempDir, Arc<Database>) {
        let legacy = tempfile::tempdir().unwrap();
        let root = legacy.path();
        std::fs::write(
            root.join(".env"),
            "DSA_LLM_API_KEY=sk-legacy\nDSA_LOG_LEVEL=debug\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("strategies")).unwrap();
        std::fs::write(
            root.join("strategies").join("momentum.yaml"),
            "name: momentum\ndisplay_name: Momentum\ndescription: 动量策略\n",
        )
        .unwrap();
        std::fs::write(
            root.join("token.json"),
            r#"{"access_token":"abc"}"#,
        )
        .unwrap();
        let conn = rusqlite::Connection::open(root.join("stock_analysis.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE analysis_history (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, name TEXT, created_at TEXT);\n\
             INSERT INTO analysis_history (code, name, created_at) VALUES ('600519', '贵州茅台', '2026-01-02T00:00:00Z');",
        )
        .unwrap();
        drop(conn);
        let db_dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(db_dir.path().join("current.db")).unwrap());
        db.migrate().unwrap();
        (legacy, db_dir, db)
    }

    #[tokio::test]
    async fn legacy_import_scan_validate_apply_roundtrip() {
        let (legacy, db_dir, db) = legacy_fixture();
        let state = state_with_db(db);
        let path = legacy.path().to_string_lossy().into_owned();
        let encoded = path.replace('/', "%2F");

        let (status, scan) = call(
            state.clone(),
            "GET",
            &format!("/api/v1/system/config/legacy-import/scan?path={encoded}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{scan}");
        assert_eq!(scan["exists"], true);
        assert_eq!(scan["items"].as_array().unwrap().len(), 4);
        assert!(scan["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["found"] == true));

        let (status, missing_scan) = call(
            state.clone(),
            "GET",
            "/api/v1/system/config/legacy-import/scan?path=%2Fno%2Fsuch%2Flegacy%2Fdir",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(missing_scan["exists"], false);

        let (status, validated) = call(
            state.clone(),
            "POST",
            "/api/v1/system/config/legacy-import/validate",
            Some(json!({"path": path})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{validated}");
        assert_eq!(validated["valid"], true, "{validated}");
        assert_eq!(validated["will_import"]["env_keys"], 2);
        assert_eq!(validated["will_import"]["database_tables"], 1);
        assert_eq!(validated["will_import"]["strategies"], 1);
        assert_eq!(validated["will_import"]["oauth"], 1);

        let (status, unconfirmed) = call(
            state.clone(),
            "POST",
            "/api/v1/system/config/legacy-import/apply",
            Some(json!({"path": path})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(unconfirmed["error"], "unprocessable");
        assert!(!db_dir.path().join("backups").exists());

        let (status, applied) = call(
            state.clone(),
            "POST",
            "/api/v1/system/config/legacy-import/apply",
            Some(json!({"path": path, "confirm": true})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{applied}");
        assert_eq!(applied["imported"]["env_keys"], json!(["llm_api_key", "log_level"]));
        assert_eq!(applied["imported"]["database"]["rows_total"], 1);
        assert_eq!(applied["imported"]["oauth_tokens"], json!(["token.json"]));
        assert_eq!(applied["imported"]["strategies"], json!(["momentum"]));
        assert_eq!(applied["skipped"].as_array().unwrap().len(), 0);
        let backup = std::path::PathBuf::from(applied["backup_path"].as_str().unwrap());
        assert!(backup.join("database.sqlite").is_file());
        assert!(backup.join("system_config.json").is_file());

        let (status, config) = call(state.clone(), "GET", "/api/v1/system/config", None).await;
        assert_eq!(status, StatusCode::OK);
        let items = config["items"].as_array().unwrap();
        let api_key = items
            .iter()
            .find(|item| item["key"] == "llm_api_key")
            .unwrap();
        assert_eq!(api_key["value"], "***");
        assert_eq!(api_key["is_masked"], true);
        let log_level = items
            .iter()
            .find(|item| item["key"] == "log_level")
            .unwrap();
        assert_eq!(log_level["value"], "debug");

        let (status, not_found) = call(
            state.clone(),
            "POST",
            "/api/v1/system/config/legacy-import/validate",
            Some(json!({"path": "/no/such/legacy/dir"})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(not_found["error"], "legacy_import_path_not_found");

        let file_path = legacy.path().join(".env");
        let (status, invalid_path) = call(
            state.clone(),
            "GET",
            &format!(
                "/api/v1/system/config/legacy-import/scan?path={}",
                file_path.to_string_lossy().replace('/', "%2F")
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(invalid_path["error"], "invalid_legacy_import_path");

        let (status, invalid_kind) = call(
            state.clone(),
            "POST",
            "/api/v1/system/config/legacy-import/validate",
            Some(json!({"path": path, "kinds": ["bogus"]})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(invalid_kind["error"], "invalid_import_kind");
    }

    #[tokio::test]
    async fn legacy_import_identity_conflict_returns_structured_409_without_writes() {
        let legacy = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(legacy.path().join("stock_analysis.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE portfolio_accounts (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT, owner_id TEXT, name TEXT NOT NULL, broker TEXT, \
                 market TEXT NOT NULL DEFAULT 'cn', base_currency TEXT NOT NULL DEFAULT 'CNY', \
                 is_active INTEGER NOT NULL DEFAULT 1, created_at TEXT, updated_at TEXT);\
             CREATE TABLE portfolio_trades (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT, \
                 account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE, \
                 trade_uid TEXT, symbol TEXT NOT NULL, market TEXT NOT NULL DEFAULT 'cn', \
                 currency TEXT NOT NULL DEFAULT 'CNY', trade_date TEXT NOT NULL, side TEXT NOT NULL, \
                 quantity REAL NOT NULL, price REAL NOT NULL, fee REAL NOT NULL DEFAULT 0, \
                 tax REAL NOT NULL DEFAULT 0, note TEXT, dedup_hash TEXT, created_at TEXT);\
             INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency) \
                 VALUES (1, 'owner', '源账户 B', 'source-broker', 'cn', 'CNY');\
             INSERT INTO portfolio_trades(id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash) \
                 VALUES (77, 1, 'source-trade-1', '600519', '2026-01-02', 'buy', 100.0, 1500.0, 'source-hash-1');",
        )
        .unwrap();
        drop(conn);

        let db_dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(db_dir.path().join("current.db")).unwrap());
        db.migrate().unwrap();
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency) \
                 VALUES (1, 'owner', '目标账户 A', 'target-broker', 'cn', 'CNY')",
                [],
            )
            .unwrap();
        let state = state_with_db(db.clone());
        let path = legacy.path().to_string_lossy().into_owned();

        let (status, conflict) = call(
            state,
            "POST",
            "/api/v1/system/config/legacy-import/apply",
            Some(json!({"path": path, "kinds": ["database"], "confirm": true})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["error"], "legacy_import_identity_conflict");
        assert!(conflict["message"]
            .as_str()
            .unwrap()
            .contains("身份冲突"));
        let conflicts = conflict["conflicts"].as_array().unwrap();
        assert_eq!(conflicts.len(), 1, "{conflict}");
        assert_eq!(conflicts[0]["table"], "portfolio_accounts");
        assert_eq!(conflicts[0]["kind"], "same_primary_key_different_identity");
        assert_eq!(conflicts[0]["key"]["id"], 1);
        assert_eq!(conflicts[0]["fields"], json!(["name", "broker"]));
        assert!(conflicts[0].get("referenced_table").is_none());

        let conn = db.connection().unwrap();
        let (name, trade_count): (String, i64) = conn
            .query_row(
                "SELECT name, (SELECT COUNT(*) FROM portfolio_trades) FROM portfolio_accounts WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(name, "目标账户 A");
        assert_eq!(trade_count, 0);
        drop(conn);
        assert!(dsa_service_config::load_system_config(&db).is_empty());
        assert!(!db_dir.path().join("backups").exists());
    }
}
