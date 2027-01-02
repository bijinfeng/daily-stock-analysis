//! Axum API composition. This layer is deliberately thin: plugin host state, auth and errors.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dsa_plugin_host::PluginHost;
use dsa_service_security::{LoginRateLimit, SessionCodec, COOKIE_NAME};
use dsa_service_storage::Database;
use dsa_ui_api::UiRegistry;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub struct ApiState {
    pub host: Arc<PluginHost>,
    pub ui: Arc<std::sync::RwLock<UiRegistry>>,
    pub auth: Arc<AuthState>,
    pub started_at: std::time::Instant,
    pub desktop: Arc<DesktopProof>,
    pub extensions: Arc<ExtensionRegistry>,
}

impl ApiState {
    pub fn new(
        host: Arc<PluginHost>,
        ui: Arc<std::sync::RwLock<UiRegistry>>,
        auth: Arc<AuthState>,
        desktop: Arc<DesktopProof>,
    ) -> Self {
        let extensions = Arc::new(ExtensionRegistry::default());
        extensions.insert(AuthMutationLock(std::sync::Mutex::new(())));
        Self {
            host,
            ui,
            auth,
            started_at: std::time::Instant::now(),
            desktop,
            extensions,
        }
    }

    pub fn with_extension<T: std::any::Any + Send + Sync + 'static>(self, value: T) -> Self {
        self.extensions.insert(value);
        self
    }

    pub fn extension<T: std::any::Any + Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.extensions.get::<T>()
    }
}

/// Type-keyed handles to domain services (for example a market/provider
/// registry). Keeping this generic lets the API core stay free of finance
/// concepts while composition layers share their typed state.
#[derive(Default)]
pub struct ExtensionRegistry {
    values: std::sync::RwLock<
        std::collections::HashMap<std::any::TypeId, Arc<dyn std::any::Any + Send + Sync>>,
    >,
}

impl ExtensionRegistry {
    pub fn insert<T: std::any::Any + Send + Sync + 'static>(&self, value: T) {
        self.values
            .write()
            .expect("extension registry poisoned")
            .insert(std::any::TypeId::of::<T>(), Arc::new(value));
    }

    pub fn insert_arc<T: std::any::Any + Send + Sync + 'static>(&self, value: Arc<T>) {
        self.values
            .write()
            .expect("extension registry poisoned")
            .insert(std::any::TypeId::of::<T>(), value);
    }

    pub fn get<T: std::any::Any + Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.values
            .read()
            .expect("extension registry poisoned")
            .get(&std::any::TypeId::of::<T>())
            .and_then(|value| value.clone().downcast::<T>().ok())
    }
}

pub struct AuthState {
    pub enabled: bool,
    pub credential: Option<String>,
    pub sessions: SessionCodec,
    pub rate_limit: LoginRateLimit,
}

/// Desktop mode binds to loopback and proves liveness to the packaged shell with
/// an HMAC over the per-request challenge. The token never appears in responses.
pub struct DesktopProof {
    token: Option<String>,
}

impl DesktopProof {
    pub fn disabled() -> Self {
        Self { token: None }
    }

    pub fn new(token: impl Into<String>) -> Self {
        let token = token.into();
        Self {
            token: (!token.trim().is_empty()).then_some(token),
        }
    }

    pub fn proof(&self, challenge: &str) -> Option<String> {
        use hmac::{Hmac, KeyInit, Mac};
        use sha2::Sha256;
        let token = self.token.as_deref()?;
        if challenge.trim().is_empty() {
            return None;
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).ok()?;
        mac.update(challenge.trim().as_bytes());
        Some(
            mac.finalize()
                .into_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }

    pub fn authorize_local(&self, candidate: &str) -> bool {
        self.token.as_deref().is_some_and(|token| {
            constant_time_eq(token.as_bytes(), candidate.as_bytes())
        })
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub const DESKTOP_HEALTH_CHALLENGE_HEADER: &str = "x-dsa-health-challenge";
pub const DESKTOP_HEALTH_PROOF_HEADER: &str = "x-dsa-health-proof";
pub const DESKTOP_SESSION_COOKIE_NAME: &str = "dsa_desktop_session";

impl AuthState {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            credential: None,
            sessions: SessionCodec::random_secret(),
            rate_limit: LoginRateLimit::default(),
        }
    }
}

const AUTH_STATE_META_KEY: &str = "auth_state";
const SYSTEM_CONFIG_META_KEY: &str = "system_config";

#[derive(Debug, Serialize, Deserialize)]
struct PersistedAuthState {
    enabled: bool,
    credential: Option<String>,
}

fn persisted_auth_state(db: &Database) -> Result<Option<PersistedAuthState>, &'static str> {
    let connection = db
        .connection()
        .map_err(|_| "failed to read persisted authentication state")?;
    let raw = connection
        .query_row(
            "SELECT value FROM dsa_runtime_meta WHERE key = ?1",
            [AUTH_STATE_META_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|_| "failed to read persisted authentication state")?;
    raw.map(|value| {
        serde_json::from_str(&value)
            .map(Some)
            .map_err(|_| "invalid persisted authentication state")
    })
    .unwrap_or(Ok(None))
}

fn persist_auth_state_tx(
    tx: &rusqlite::Transaction<'_>,
    enabled: bool,
    credential: Option<&str>,
) -> Result<(), ApiError> {
    let raw = serde_json::to_string(&PersistedAuthState {
        enabled,
        credential: credential.map(str::to_owned),
    })
    .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    tx.execute(
        "INSERT INTO dsa_runtime_meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (AUTH_STATE_META_KEY, raw),
    )
    .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    Ok(())
}

fn sync_system_auth_enabled_tx(
    tx: &rusqlite::Transaction<'_>,
    enabled: bool,
) -> Result<(), ApiError> {
    let config_raw = tx
        .query_row(
            "SELECT value FROM dsa_runtime_meta WHERE key = ?1",
            [SYSTEM_CONFIG_META_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    let mut config = match config_raw {
        Some(value) => serde_json::from_str::<std::collections::BTreeMap<String, Value>>(&value)
            .map_err(|_| ApiError::internal_error("invalid persisted system configuration"))?,
        None => std::collections::BTreeMap::new(),
    };
    if config.get("admin_auth_enabled").and_then(Value::as_bool) == Some(enabled) {
        return Ok(());
    }
    config.insert("admin_auth_enabled".into(), Value::Bool(enabled));
    let config_raw = serde_json::to_string(&config)
        .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    tx.execute(
        "INSERT INTO dsa_runtime_meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (SYSTEM_CONFIG_META_KEY, config_raw),
    )
    .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    Ok(())
}

fn persist_auth_state(
    state: &ApiState,
    enabled: bool,
    credential: Option<&str>,
) -> Result<(), ApiError> {
    let Some(db) = state.extension::<Database>() else {
        return Err(ApiError::service_unavailable("database is not attached"));
    };
    let mut connection = db
        .connection()
        .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    let tx = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    persist_auth_state_tx(&tx, enabled, credential)?;
    sync_system_auth_enabled_tx(&tx, enabled)?;
    tx.commit()
        .map_err(|_| ApiError::internal_error("failed to persist authentication settings"))?;
    Ok(())
}

/// Applies persisted authentication state after the database is attached to a new API state.
/// Invalid or absent records leave the startup-provided environment state unchanged.
pub fn load_persisted_auth(state: &ApiState, db: &Database) -> Result<(), &'static str> {
    if let Some(persisted) = persisted_auth_state(db)? {
        if let Some(credential) = persisted.credential.as_deref() {
            dsa_service_security::parse_credential(credential)
                .map_err(|_| "invalid persisted authentication credential")?;
        }
        set_runtime_auth_enabled(state, persisted.enabled);
        set_runtime_credential(state, persisted.credential);
    }
    Ok(())
}

/// Ensures an auth toggle has a durable credential and the current credential.
pub fn validate_system_auth_config(
    state: &ApiState,
    values: &std::collections::BTreeMap<String, Value>,
    current_password: Option<&str>,
) -> Result<(), ApiError> {
    let Some(credential) = effective_credential(state) else {
        if values
            .get("admin_auth_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(ApiError::bad_request_code(
                "credential_required",
                "set an administrator password before enabling authentication",
            ));
        }
        return Ok(());
    };
    let current = current_password.unwrap_or("").trim();
    if !dsa_service_security::verify_password(&credential, current) {
        return Err(ApiError::bad_request_code(
            "invalid_password",
            "current administrator password is required to change authentication settings",
        ));
    }
    Ok(())
}

/// Persists the effective credential in the caller's already-open transaction.
pub fn persist_system_auth_config_tx(
    state: &ApiState,
    tx: &rusqlite::Transaction<'_>,
    enabled: bool,
) -> Result<(), ApiError> {
    let credential = match tx
        .query_row(
            "SELECT value FROM dsa_runtime_meta WHERE key = ?1",
            [AUTH_STATE_META_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|_| ApiError::internal_error("failed to read persisted authentication state"))?
    {
        Some(raw) => serde_json::from_str::<PersistedAuthState>(&raw)
            .map(|auth| auth.credential)
            .map_err(|_| ApiError::internal_error("invalid persisted authentication state"))?,
        None => effective_credential(state),
    };
    if enabled && credential.is_none() {
        return Err(ApiError::bad_request_code(
            "credential_required",
            "set an administrator password before enabling authentication",
        ));
    }
    persist_auth_state_tx(tx, enabled, credential.as_deref())
}

/// Forces authentication on with no credential when persisted auth is invalid, so
/// startup cannot accidentally expose protected routes without a usable login.
pub fn fail_closed_auth(state: &ApiState) {
    set_runtime_credential(state, None);
    set_runtime_auth_enabled(state, true);
}

/// Applies selected configuration values that affect the in-process API middleware.
pub fn apply_system_config_keys(
    state: &ApiState,
    values: &std::collections::BTreeMap<String, Value>,
    keys: &[String],
) {
    if keys
        .iter()
        .any(|key| key.trim() == "admin_auth_enabled")
    {
        if let Some(enabled) = values.get("admin_auth_enabled").and_then(Value::as_bool) {
            set_runtime_auth_enabled(state, enabled);
        }
    }
}

/// Applies all persisted configuration values during startup.
pub fn apply_system_config(state: &ApiState, values: &std::collections::BTreeMap<String, Value>) {
    if let Some(enabled) = values.get("admin_auth_enabled").and_then(Value::as_bool) {
        set_runtime_auth_enabled(state, enabled);
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthResponse {
    status: &'static str,
    timestamp: String,
    version: &'static str,
    uptime_seconds: u64,
}

#[derive(Debug, Serialize)]
struct ApiErrorBody {
    error: String,
    message: String,
    #[serde(flatten)]
    details: serde_json::Map<String, Value>,
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    details: serde_json::Map<String, Value>,
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "bad_request",
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn bad_request_code(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code,
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "unauthorized",
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code: "conflict",
            message: message.into(),
            details: Default::default(),
        }
    }
    /// A 409 response with a stable error code and additional structured
    /// top-level fields (for example `conflicts`) alongside `error`/`message`.
    pub fn conflict_code_with_details(
        code: &'static str,
        message: impl Into<String>,
        details: Value,
    ) -> Self {
        let details = match details {
            Value::Object(map) => map,
            other => {
                let mut map = serde_json::Map::new();
                map.insert("details".into(), other);
                map
            }
        };
        Self {
            status: StatusCode::CONFLICT,
            code,
            message: message.into(),
            details,
        }
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code: "not_found",
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn not_found_code(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code,
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            code: "bad_gateway",
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "service_unavailable",
            message: message.into(),
            details: Default::default(),
        }
    }
    pub fn internal_error(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: message.into(),
            details: Default::default(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.code.into(),
                message: self.message,
                details: self.details,
            }),
        )
            .into_response()
    }
}

pub struct AuthMutationLock(pub std::sync::Mutex<()>);

#[derive(Clone, Copy)]
struct RuntimeAuthEnabled(bool);

#[derive(Clone)]
struct RuntimeCredential(Option<String>);

fn effective_auth_enabled(state: &ApiState) -> bool {
    state
        .extension::<RuntimeAuthEnabled>()
        .map(|value| value.0)
        .unwrap_or(state.auth.enabled)
}

fn effective_credential(state: &ApiState) -> Option<String> {
    if let Some(value) = state.extension::<RuntimeCredential>() {
        return value.0.clone();
    }
    state.auth.credential.clone()
}

fn set_runtime_auth_enabled(state: &ApiState, enabled: bool) {
    state.extensions.insert(RuntimeAuthEnabled(enabled));
}

fn set_runtime_credential(state: &ApiState, credential: Option<String>) {
    state.extensions.insert(RuntimeCredential(credential));
}

pub fn auth_enabled(state: &ApiState) -> bool {
    effective_auth_enabled(state)
}

fn named_cookie<'a>(headers: &'a HeaderMap, cookie_name: &str) -> Option<&'a str> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|part| {
        let (name, value) = part.trim().split_once('=')?;
        (name == cookie_name).then_some(value.trim())
    })
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    named_cookie(headers, COOKIE_NAME)
}

/// Desktop shell session cookie: its value must match the launch token
/// configured through `DesktopProof` (constant-time comparison).
fn desktop_authorized(state: &ApiState, headers: &HeaderMap) -> bool {
    named_cookie(headers, DESKTOP_SESSION_COOKIE_NAME)
        .is_some_and(|value| state.desktop.authorize_local(value))
}

pub async fn require_auth(
    State(state): State<Arc<ApiState>>,
    request: Request,
    next: Next,
) -> Response {
    if !effective_auth_enabled(&state) {
        return next.run(request).await;
    }
    let path = request.uri().path();
    let public = matches!(
        path,
        "/health"
            | "/stocks.index.json"
            | "/api/health"
            | "/api/v1/health"
            | "/api/auth/status"
            | "/api/v1/auth/status"
            | "/api/auth/login"
            | "/api/v1/auth/login"
            | "/api/auth/logout"
            | "/api/v1/auth/logout"
            | "/api/auth/settings"
            | "/api/v1/auth/settings"
    );
    if public {
        return next.run(request).await;
    }
    if desktop_authorized(&state, request.headers()) {
        return next.run(request).await;
    }
    let Some(value) = session_cookie(request.headers()) else {
        return ApiError::unauthorized("缺少登录会话 cookie").into_response();
    };
    if !state.auth.sessions.verify(value) {
        return ApiError::unauthorized("登录会话无效或已过期").into_response();
    }
    next.run(request).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub auth_enabled: bool,
    pub logged_in: bool,
    pub password_set: bool,
    pub password_changeable: bool,
    pub setup_state: String,
}

async fn auth_status(State(state): State<Arc<ApiState>>, headers: HeaderMap) -> Json<AuthStatus> {
    let auth_enabled = effective_auth_enabled(&state);
    let credential = effective_credential(&state);
    let logged_in = !auth_enabled
        || session_cookie(&headers).is_some_and(|value| state.auth.sessions.verify(value))
        || desktop_authorized(&state, &headers);
    Json(AuthStatus {
        auth_enabled,
        logged_in,
        password_set: credential.is_some(),
        password_changeable: auth_enabled && credential.is_some(),
        setup_state: if auth_enabled {
            "enabled".into()
        } else if credential.is_some() {
            "password_retained".into()
        } else {
            "no_password".into()
        },
    })
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    password: String,
}

async fn login(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    if !effective_auth_enabled(&state) {
        return Ok(Json(serde_json::json!({"ok": true, "authEnabled": false})).into_response());
    }
    let Some(credential) = effective_credential(&state) else {
        return Err(ApiError::bad_request("尚未设置管理员密码"));
    };
    if !dsa_service_security::verify_password(&credential, &body.password) {
        return Err(ApiError::unauthorized("密码错误"));
    }
    let token = state.auth.sessions.create();
    let mut response = Json(serde_json::json!({"ok": true, "authEnabled": true})).into_response();
    let cookie = format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400");
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|e| ApiError::bad_request(e.to_string()))?,
    );
    Ok(response)
}

async fn logout() -> Response {
    let mut response = Json(serde_json::json!({"ok": true})).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static("dsa_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );
    response
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct AuthSettingsRequest {
    #[serde(alias = "authEnabled")]
    auth_enabled: Option<bool>,
    password: String,
    #[serde(alias = "passwordConfirm")]
    password_confirm: Option<String>,
    #[serde(alias = "currentPassword")]
    current_password: String,
}

fn auth_status_payload(state: &ApiState, logged_in_override: Option<bool>) -> AuthStatus {
    let auth_enabled = effective_auth_enabled(state);
    let credential = effective_credential(state);
    AuthStatus {
        auth_enabled,
        logged_in: logged_in_override.unwrap_or(!auth_enabled),
        password_set: credential.is_some(),
        password_changeable: auth_enabled && credential.is_some(),
        setup_state: if auth_enabled {
            "enabled".into()
        } else if credential.is_some() {
            "password_retained".into()
        } else {
            "no_password".into()
        },
    }
}

async fn auth_settings(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<AuthSettingsRequest>,
) -> Result<Response, ApiError> {
    let auth_lock = state.extension::<AuthMutationLock>();
    let _auth_guard = auth_lock
        .as_ref()
        .map(|lock| lock.0.lock().unwrap_or_else(|error| error.into_inner()));
    let current_enabled = effective_auth_enabled(&state);
    let current_credential = effective_credential(&state);
    let mut next_credential = current_credential.clone();
    let target_enabled = body.auth_enabled.unwrap_or(current_enabled);
    let password = body.password.trim().to_owned();
    let confirm = body
        .password_confirm
        .unwrap_or_default()
        .trim()
        .to_owned();
    let current = body.current_password.trim().to_owned();

    if target_enabled {
        if let Some(existing) = current_credential.as_deref() {
            if current.is_empty() {
                return Err(ApiError::bad_request_code(
                    "current_required",
                    "请输入当前密码",
                ));
            }
            if !dsa_service_security::verify_password(existing, &current) {
                return Err(ApiError::bad_request_code(
                    "invalid_password",
                    "当前密码错误",
                ));
            }
            if !password.is_empty() || !confirm.is_empty() {
                return Err(ApiError::bad_request_code(
                    "password_already_set",
                    "已存在管理员密码，请通过修改密码功能更新",
                ));
            }
        } else {
            if password.is_empty() {
                return Err(ApiError::bad_request_code(
                    "password_required",
                    "请输入要设置的管理员密码",
                ));
            }
            if password != confirm {
                return Err(ApiError::bad_request_code(
                    "password_mismatch",
                    "两次输入的密码不一致",
                ));
            }
            let credential = dsa_service_security::create_credential(&password).map_err(|error| {
                ApiError::bad_request_code("invalid_password", error.to_string())
            })?;
            next_credential = Some(credential);
        }
    } else if current_enabled {
        if current.is_empty() {
            return Err(ApiError::bad_request_code(
                "current_required",
                "关闭认证前请输入当前密码",
            ));
        }
        if !dsa_service_security::verify_password(
            current_credential.as_deref().unwrap_or(""),
            &current,
        ) {
            return Err(ApiError::bad_request_code(
                "invalid_password",
                "当前密码错误",
            ));
        }
    }

    persist_auth_state(&state, target_enabled, next_credential.as_deref())?;
    set_runtime_auth_enabled(&state, target_enabled);
    set_runtime_credential(&state, next_credential);
    if target_enabled {
        let token = state.auth.sessions.create();
        let mut response = Json(auth_status_payload(&state, Some(true))).into_response();
        let cookie = format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400");
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_str(&cookie).map_err(|error| ApiError::bad_request(error.to_string()))?,
        );
        Ok(response)
    } else {
        let mut response = Json(auth_status_payload(&state, Some(false))).into_response();
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_static("dsa_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
        );
        Ok(response)
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ChangePasswordRequest {
    #[serde(alias = "currentPassword")]
    current_password: String,
    #[serde(alias = "newPassword")]
    new_password: String,
    #[serde(alias = "newPasswordConfirm")]
    new_password_confirm: String,
}

async fn auth_change_password(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<ChangePasswordRequest>,
) -> Result<Response, ApiError> {
    let auth_lock = state.extension::<AuthMutationLock>();
    let _auth_guard = auth_lock
        .as_ref()
        .map(|lock| lock.0.lock().unwrap_or_else(|error| error.into_inner()));
    let Some(credential) = effective_credential(&state) else {
        return Err(ApiError::bad_request_code(
            "not_changeable",
            "当前无法通过网页修改密码",
        ));
    };
    let current = body.current_password.trim();
    let new_password = body.new_password.trim();
    let confirm = body.new_password_confirm.trim();
    if current.is_empty() {
        return Err(ApiError::bad_request_code(
            "current_required",
            "请输入当前密码",
        ));
    }
    if !dsa_service_security::verify_password(&credential, current) {
        return Err(ApiError::bad_request_code(
            "invalid_password",
            "当前密码错误",
        ));
    }
    if new_password != confirm {
        return Err(ApiError::bad_request_code(
            "password_mismatch",
            "两次输入的新密码不一致",
        ));
    }
    let credential = dsa_service_security::create_credential(new_password).map_err(|error| {
        ApiError::bad_request_code("invalid_password", error.to_string())
    })?;
    persist_auth_state(&state, effective_auth_enabled(&state), Some(&credential))?;
    set_runtime_credential(&state, Some(credential));
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn health(State(state): State<Arc<ApiState>>, headers: HeaderMap) -> Response {
    let body = Json(HealthResponse {
        status: "ok",
        timestamp: chrono::Utc::now().to_rfc3339(),
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: state.started_at.elapsed().as_secs(),
    });
    let challenge = headers
        .get(DESKTOP_HEALTH_CHALLENGE_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let mut response = body.into_response();
    if let Some(proof) = state.desktop.proof(challenge) {
        if let Ok(value) = HeaderValue::from_str(&proof) {
            response.headers_mut().insert(DESKTOP_HEALTH_PROOF_HEADER, value);
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
    }
    response
}

async fn stock_index(State(state): State<Arc<ApiState>>) -> Response {
    let mut codes = Vec::new();
    if let Some(db) = state.extension::<Database>() {
        if let Ok(connection) = db.connection() {
            if let Ok(mut statement) = connection.prepare("SELECT DISTINCT code FROM stock_daily ORDER BY code") {
                if let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(0)) {
                    codes = rows.filter_map(Result::ok).collect();
                }
            }
        }
    }
    let rows: Vec<Value> = codes
        .into_iter()
        .map(|code| {
            let upper = code.to_ascii_uppercase();
            let (suffix, market) = if upper.len() == 6 && upper.chars().all(|ch| ch.is_ascii_digit()) {
                if upper.starts_with('6') || upper.starts_with('5') {
                    ("SH", "CN")
                } else {
                    ("SZ", "CN")
                }
            } else if upper.len() == 5 && upper.chars().all(|ch| ch.is_ascii_digit()) {
                ("HK", "HK")
            } else {
                ("US", "US")
            };
            serde_json::json!([
                format!("{upper}.{suffix}"),
                upper,
                "",
                "",
                "",
                [],
                market,
                "stock",
                true,
                100
            ])
        })
        .collect();
    let mut response = Json(Value::Array(rows)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

async fn plugins(State(state): State<Arc<ApiState>>) -> Json<Value> {
    Json(serde_json::to_value(state.host.report()).unwrap_or(Value::Null))
}

async fn ui_manifest(State(state): State<Arc<ApiState>>) -> Json<Value> {
    let ui = state.ui.read().expect("ui registry poisoned");
    Json(serde_json::json!({
        "navigation": ui.navigation(),
        "pages": ui.pages(),
    }))
}

async fn not_found() -> ApiError {
    ApiError::not_found("API endpoint not found")
}

pub fn router(state: Arc<ApiState>) -> Router {
    router_with(state, Router::new())
}

/// Builds the API with extra domain router fragments merged into the
/// authenticated surface before the auth middleware is applied.
pub fn router_with(state: Arc<ApiState>, extra: Router<Arc<ApiState>>) -> Router {
    let public = Router::new()
        .route("/health", get(health))
        .route("/api/health", get(health))
        .route("/api/v1/health", get(health))
        .route("/stocks.index.json", get(stock_index))
        .route("/api/auth/status", get(auth_status))
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/auth/login", post(login))
        .route("/api/v1/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/v1/auth/logout", post(logout));
    let protected = Router::new()
        .route("/api/plugins", get(plugins))
        .route("/api/v1/plugins", get(plugins))
        .route("/api/ui/manifest", get(ui_manifest))
        .route("/api/v1/ui/manifest", get(ui_manifest))
        .route(
            "/api/auth/settings",
            post(auth_settings),
        )
        .route(
            "/api/v1/auth/settings",
            post(auth_settings),
        )
        .route(
            "/api/auth/change-password",
            post(auth_change_password),
        )
        .route(
            "/api/v1/auth/change-password",
            post(auth_change_password),
        )
        .merge(extra)
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));
    public.merge(protected).with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use dsa_service_storage::Database;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state() -> Arc<ApiState> {
        Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        ))
    }

    fn auth_state(password: &str) -> Arc<ApiState> {
        Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState {
                enabled: true,
                credential: Some(dsa_service_security::create_credential(password).unwrap()),
                sessions: SessionCodec::random_secret(),
                rate_limit: LoginRateLimit::default(),
            }),
            Arc::new(DesktopProof::disabled()),
        ))
    }

    async fn body_json(response: Response) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn health_endpoint_is_public_and_structured() {
        let app = router(test_state());
        let response = app
            .oneshot(HttpRequest::builder().uri("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_json(response).await["status"], "ok");
    }

    #[tokio::test]
    async fn protected_route_requires_session_when_auth_enabled() {
        let app = router(auth_state("secret1"));
        let response = app
            .oneshot(HttpRequest::builder().uri("/api/plugins").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = body_json(response).await;
        assert_eq!(body["error"], "unauthorized");
    }

    #[tokio::test]
    async fn login_sets_cookie_and_cookie_authorizes() {
        let state = auth_state("secret1");
        let app = router(state.clone());
        let response = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"password":"secret1"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/plugins")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn auth_change_password_is_not_public() {
        let app = router(auth_state("secret1"));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/auth/change-password")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn auth_settings_public_bootstrap_sets_password_when_missing() {
        let state = Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState {
                enabled: true,
                credential: None,
                sessions: SessionCodec::random_secret(),
                rate_limit: LoginRateLimit::default(),
            }),
            Arc::new(DesktopProof::disabled()),
        ));
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        state.extensions.insert_arc(db);
        let app = router(state);
        let status = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/auth/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let status_body = body_json(status).await;
        assert_eq!(status_body["authEnabled"], true);
        assert_eq!(status_body["passwordSet"], false);

        let response = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/auth/settings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"password":"secret1","passwordConfirm":"secret1"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let body = body_json(response).await;
        assert_eq!(body["authEnabled"], true);
        assert_eq!(body["passwordSet"], true);
        assert_eq!(body["loggedIn"], true);

        let protected = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/plugins")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(protected.status(), StatusCode::OK);

        let login = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"password":"secret1"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);

        // Public settings must not mint a session without the current password.
        let empty = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/auth/settings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(empty).await["error"], "current_required");
    }

    #[tokio::test]
    async fn auth_settings_persist_across_a_reloaded_state() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("auth.sqlite");
        {
            let db = Arc::new(Database::open(&db_path).unwrap());
            db.migrate().unwrap();
            let state = Arc::new(ApiState::new(
                Arc::new(PluginHost::new()),
                Arc::new(std::sync::RwLock::new(UiRegistry::default())),
                Arc::new(AuthState::disabled()),
                Arc::new(DesktopProof::disabled()),
            ));
            state.extensions.insert_arc(db);
            let response = router(state)
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri("/api/v1/auth/settings")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            r#"{"authEnabled":true,"password":"secret1","passwordConfirm":"secret1"}"#,
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(status, StatusCode::OK, "status={status}, body={}", String::from_utf8_lossy(&bytes));
        }

        let db = Arc::new(Database::open(&db_path).unwrap());
        db.migrate().unwrap();
        let restarted = Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        ));
        restarted.extensions.insert_arc(db.clone());
        load_persisted_auth(&restarted, &db).unwrap();
        let app = router(restarted);

        let status = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/auth/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let status_body = body_json(status).await;
        assert_eq!(status_body["authEnabled"], true);
        assert_eq!(status_body["passwordSet"], true);

        let login = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"secret1"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);
    }

    #[test]
    fn system_auth_config_preserves_persisted_credential() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let state = test_state();
        state.extensions.insert_arc(db.clone());
        persist_auth_state(&state, false, Some("persisted-credential")).unwrap();
        set_runtime_credential(&state, Some("stale-runtime-credential".into()));

        let mut connection = db.connection().unwrap();
        let tx = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        persist_system_auth_config_tx(&state, &tx, true).unwrap();
        tx.commit().unwrap();
        drop(connection);

        let raw: String = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT value FROM dsa_runtime_meta WHERE key = 'auth_state'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let persisted: PersistedAuthState = serde_json::from_str(&raw).unwrap();
        assert_eq!(persisted.credential.as_deref(), Some("persisted-credential"));
        assert!(persisted.enabled);
    }

    #[test]
    fn malformed_persisted_auth_state_is_rejected_at_startup() {
        let db = Database::in_memory().unwrap();
        db.migrate().unwrap();
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO dsa_runtime_meta(key, value) VALUES ('auth_state', '{bad json')",
                [],
            )
            .unwrap();
        let state = test_state();
        assert!(load_persisted_auth(&state, &db).is_err());
    }

    #[test]
    fn malformed_persisted_auth_state_can_fail_closed_without_a_credential() {
        let state = test_state();
        fail_closed_auth(&state);
        assert!(auth_enabled(&state));
        assert!(effective_credential(&state).is_none());
    }

    #[test]
    fn malformed_persisted_auth_credential_is_rejected_at_startup() {
        let db = Database::in_memory().unwrap();
        db.migrate().unwrap();
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO dsa_runtime_meta(key, value) VALUES ('auth_state', ?1)",
                [r#"{"enabled":true,"credential":"malformed"}"#],
            )
            .unwrap();
        let state = test_state();
        assert!(load_persisted_auth(&state, &db).is_err());
    }

    #[tokio::test]
    async fn password_change_persists_and_replaces_login_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("password-change.sqlite");
        {
            let db = Arc::new(Database::open(&db_path).unwrap());
            db.migrate().unwrap();
            let state = auth_state("secret1");
            state.extensions.insert_arc(db);
            let app = router(state);
            let login = app
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri("/api/v1/auth/login")
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"password":"secret1"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(login.status(), StatusCode::OK);
            let cookie = login
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_owned();

            let changed = app
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri("/api/v1/auth/change-password")
                        .header("content-type", "application/json")
                        .header(header::COOKIE, cookie)
                        .body(Body::from(
                            r#"{"currentPassword":"secret1","newPassword":"secret2","newPasswordConfirm":"secret2"}"#,
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(changed.status(), StatusCode::NO_CONTENT);
        }

        let db = Arc::new(Database::open(&db_path).unwrap());
        db.migrate().unwrap();
        let restarted = Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        ));
        restarted.extensions.insert_arc(db.clone());
        load_persisted_auth(&restarted, &db).unwrap();
        let app = router(restarted);

        let new_login = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"secret2"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(new_login.status(), StatusCode::OK);

        let old_login = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"secret1"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(old_login.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn health_returns_hmac_proof_for_desktop_challenge() {
        let state = Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::new("launch-secret")),
        ));
        let app = router(state.clone());
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/health")
                    .header(DESKTOP_HEALTH_CHALLENGE_HEADER, "nonce-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let proof = response
            .headers()
            .get(DESKTOP_HEALTH_PROOF_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(proof, state.desktop.proof("nonce-1").unwrap());
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
    }

    #[tokio::test]
    async fn desktop_session_cookie_authorizes_protected_routes() {
        let state = Arc::new(ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(std::sync::RwLock::new(UiRegistry::default())),
            Arc::new(AuthState {
                enabled: true,
                credential: Some(dsa_service_security::create_credential("secret1").unwrap()),
                sessions: SessionCodec::random_secret(),
                rate_limit: LoginRateLimit::default(),
            }),
            Arc::new(DesktopProof::new("desktop-launch-token")),
        ));
        let app = router(state);
        let ok = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/plugins")
                    .header(
                        header::COOKIE,
                        format!("{DESKTOP_SESSION_COOKIE_NAME}=desktop-launch-token"),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);

        let wrong = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/plugins")
                    .header(
                        header::COOKIE,
                        format!("{DESKTOP_SESSION_COOKIE_NAME}=wrong-token"),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

        let missing = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/plugins")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    }
}
