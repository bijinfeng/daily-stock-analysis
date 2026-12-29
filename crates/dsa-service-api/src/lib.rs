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
use dsa_ui_api::UiRegistry;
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
        Self {
            host,
            ui,
            auth,
            started_at: std::time::Instant::now(),
            desktop,
            extensions: Arc::new(ExtensionRegistry::default()),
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
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self { status: StatusCode::BAD_REQUEST, code: "bad_request", message: message.into() }
    }
    pub fn bad_request_code(code: &'static str, message: impl Into<String>) -> Self {
        Self { status: StatusCode::BAD_REQUEST, code, message: message.into() }
    }
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self { status: StatusCode::UNAUTHORIZED, code: "unauthorized", message: message.into() }
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self { status: StatusCode::NOT_FOUND, code: "not_found", message: message.into() }
    }
    pub fn not_found_code(code: &'static str, message: impl Into<String>) -> Self {
        Self { status: StatusCode::NOT_FOUND, code, message: message.into() }
    }
    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: message.into(),
        }
    }
    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            code: "bad_gateway",
            message: message.into(),
        }
    }
    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "service_unavailable",
            message: message.into(),
        }
    }
    pub fn internal_error(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: message.into(),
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
            }),
        )
            .into_response()
    }
}

pub fn auth_enabled(state: &ApiState) -> bool {
    state.auth.enabled
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|part| {
        let (name, value) = part.trim().split_once('=')?;
        (name == COOKIE_NAME).then_some(value.trim())
    })
}

pub async fn require_auth(
    State(state): State<Arc<ApiState>>,
    request: Request,
    next: Next,
) -> Response {
    if !state.auth.enabled {
        return next.run(request).await;
    }
    let path = request.uri().path();
    let public = matches!(
        path,
        "/api/health"
            | "/api/v1/health"
            | "/api/auth/status"
            | "/api/v1/auth/status"
            | "/api/auth/login"
            | "/api/v1/auth/login"
            | "/api/auth/logout"
            | "/api/v1/auth/logout"
    );
    if public {
        return next.run(request).await;
    }
    let Some(value) = session_cookie(request.headers()) else {
        return ApiError::unauthorized("missing session cookie").into_response();
    };
    if !state.auth.sessions.verify(value) {
        return ApiError::unauthorized("invalid or expired session").into_response();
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
    let logged_in = !state.auth.enabled
        || session_cookie(&headers).is_some_and(|value| state.auth.sessions.verify(value));
    Json(AuthStatus {
        auth_enabled: state.auth.enabled,
        logged_in,
        password_set: state.auth.credential.is_some(),
        password_changeable: state.auth.enabled,
        setup_state: if state.auth.enabled {
            "enabled".into()
        } else if state.auth.credential.is_some() {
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
    if !state.auth.enabled {
        return Ok(Json(serde_json::json!({"ok": true, "authEnabled": false})).into_response());
    }
    let Some(credential) = &state.auth.credential else {
        return Err(ApiError::bad_request("admin password is not configured"));
    };
    if !dsa_service_security::verify_password(credential, &body.password) {
        return Err(ApiError::unauthorized("invalid password"));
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
        .route("/api/health", get(health))
        .route("/api/v1/health", get(health))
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
    async fn auth_settings_and_change_password_are_not_public() {
        let app = router(auth_state("secret1"));
        for uri in ["/api/auth/settings", "/api/auth/change-password"] {
            let response = app
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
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
}

