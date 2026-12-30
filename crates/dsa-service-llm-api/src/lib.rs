//! LLM API adapter over `llm-core`.
//!
//! Exposes the provider/model catalogue the "策略问股" page needs plus the
//! connectivity and model-discovery probes used by system settings. All
//! routing and failover happens inside `llm-core`; this layer only validates
//! input and maps `LlmError` onto the shared JSON error shape.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use dsa_service_api::{ApiError, ApiState};
use llm_core::{ChatMessage, ChatRequest, LlmError, LlmRegistry, LlmProtocol, ProviderConfig};
use serde::Deserialize;
use serde_json::{json, Value};

fn registry(state: &ApiState) -> Result<LlmRegistry, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "llm-core");
    if !registered || !state.host.is_enabled("llm-core") {
        return Err(ApiError::service_unavailable(
            "llm-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<LlmRegistry>()
        .map(|registry| (*registry).clone())
        .ok_or_else(|| ApiError::service_unavailable("llm registry is not attached"))
}

fn map_error(error: &LlmError) -> ApiError {
    match error {
        LlmError::NotConfigured(message) => {
            ApiError::bad_request_code("llm_not_configured", message.clone())
        }
        LlmError::Unauthorized(message) => {
            ApiError::bad_request_code("llm_unauthorized", message.clone())
        }
        LlmError::RateLimited(message) => {
            ApiError::bad_gateway(format!("rate limited: {message}"))
        }
        LlmError::InvalidRequest(message) => {
            ApiError::bad_request_code("llm_invalid_request", message.clone())
        }
        LlmError::InvalidResponse(message) => {
            ApiError::bad_gateway(format!("invalid provider response: {message}"))
        }
        LlmError::Transport(message) => ApiError::bad_gateway(format!("transport: {message}")),
        LlmError::Unsupported(message) => {
            ApiError::bad_request_code("llm_unsupported", message.clone())
        }
        LlmError::BudgetExceeded(message) => {
            ApiError::bad_request_code("llm_budget_exceeded", message.clone())
        }
        LlmError::Upstream(message) => ApiError::bad_gateway(format!("upstream: {message}")),
    }
}

async fn models(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let registry = registry(&state)?;
    let deployments: Vec<Value> = registry
        .descriptors()
        .into_iter()
        .flat_map(|provider| {
            let priority = provider.enabled && provider.configured;
            provider
                .models
                .into_iter()
                .enumerate()
                .map(move |(index, model)| {
                    json!({
                        "deployment_id": format!("{}:{}", provider.id, model.id),
                        "model": model.id,
                        "provider": provider.id,
                        "source": provider.protocol,
                        "api_base": provider.base_url,
                        "deployment_name": model.id,
                        "is_primary": priority && index == 0 && model.id == provider.default_model,
                        "is_fallback": priority && !(index == 0 && model.id == provider.default_model),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    Ok(Json(json!({ "models": deployments })))
}

async fn status(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    if let Some(service) = state.extension::<agent_core::AgentService>() {
        let status = service.status();
        return Ok(Json(json!({
            "backend": "agent-core",
            "available": status.available,
            "experimental": false,
            "version": env!("CARGO_PKG_VERSION"),
            "error_code": status.error_code,
            "message": status.message,
            "provider": status.provider,
            "model": status.model,
        })));
    }
    let registry = registry(&state)?;
    let descriptors = registry.descriptors();
    let configured: Vec<&llm_core::ProviderDescriptor> = descriptors
        .iter()
        .filter(|item| item.enabled && item.configured)
        .collect();
    let available = !configured.is_empty();
    Ok(Json(json!({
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
    })))
}

fn protocol_from_str(raw: &str) -> LlmProtocol {
    match raw.trim().to_ascii_lowercase().as_str() {
        "anthropic" => LlmProtocol::Anthropic,
        "gemini" | "google" => LlmProtocol::Gemini,
        "vertex" | "vertex_ai" => LlmProtocol::Vertex,
        "azure" | "azure_ai" => LlmProtocol::Azure,
        "bedrock" => LlmProtocol::Bedrock,
        "ollama" => LlmProtocol::Ollama,
        "local_cli" | "local-cli" => LlmProtocol::LocalCli,
        _ => LlmProtocol::OpenAi,
    }
}

#[derive(Debug, Deserialize)]
struct TestChannelRequest {
    #[serde(default)]
    name: String,
    #[serde(default = "default_protocol")]
    protocol: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_keys: Vec<String>,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    timeout_seconds: Option<f64>,
}

fn default_protocol() -> String {
    "openai".into()
}

fn probe_config(request: &TestChannelRequest) -> ProviderConfig {
    let protocol = protocol_from_str(&request.protocol);
    let mut keys: Vec<String> = Vec::new();
    if !request.api_key.trim().is_empty() {
        keys.push(request.api_key.trim().to_owned());
    }
    for key in &request.api_keys {
        let key = key.trim();
        if !key.is_empty() && !keys.iter().any(|existing| existing == key) {
            keys.push(key.to_owned());
        }
    }
    let models: Vec<String> = request
        .models
        .iter()
        .map(|model| model.trim().to_owned())
        .filter(|model| !model.is_empty())
        .collect();
    let default_model = request
        .model
        .clone()
        .or_else(|| models.first().cloned())
        .unwrap_or_default();
    let label = if request.name.trim().is_empty() {
        "probe".to_owned()
    } else {
        request.name.trim().to_owned()
    };
    let _ = request.timeout_seconds;
    ProviderConfig::new(label.clone(), label, protocol)
        .with_base_url(request.base_url.trim())
        .with_keys(keys)
        .with_models(models, default_model)
}

async fn test_channel(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<TestChannelRequest>,
) -> Result<Json<Value>, ApiError> {
    let _ = registry(&state)?;
    let config = probe_config(&request);
    if !config.is_configured() {
        return Ok(Json(json!({
            "success": false,
            "message": "channel is not fully configured",
            "error": "missing base_url, model or api key",
            "error_code": "not_configured",
            "stage": "validate",
            "retryable": false,
            "details": {},
            "resolved_protocol": config.protocol.as_str(),
            "resolved_model": config.default_model,
            "latency_ms": null,
            "capability_results": {},
        })));
    }
    let provider = llm_core::GenericProvider::new(config.clone(), probe_transport(&state)?, None);
    use llm_core::LlmProvider;
    let started = std::time::Instant::now();
    match provider.chat(&ChatRequest {
        model: config.default_model.clone(),
        messages: vec![ChatMessage::user("ping")],
        temperature: Some(0.0),
        max_tokens: Some(8),
        call_type: Some("probe".into()),
        ..Default::default()
    }) {
        Ok(response) => Ok(Json(json!({
            "success": true,
            "message": "connected",
            "error": null,
            "error_code": null,
            "stage": "request",
            "retryable": false,
            "details": {},
            "resolved_protocol": config.protocol.as_str(),
            "resolved_model": response.model,
            "latency_ms": started.elapsed().as_millis() as u64,
            "capability_results": {},
        }))),
        Err(error) => Ok(Json(json!({
            "success": false,
            "message": error.to_string(),
            "error": error.to_string(),
            "error_code": error.code(),
            "stage": "request",
            "retryable": error.provider_retryable(),
            "details": {},
            "resolved_protocol": config.protocol.as_str(),
            "resolved_model": config.default_model,
            "latency_ms": started.elapsed().as_millis() as u64,
            "capability_results": {},
        }))),
    }
}

/// Probe transport injected by the server composition layer. Reusing the
/// server's `HttpClient` keeps egress policy, fixtures and rate limiting in
/// one place instead of creating a second client inside the API crate.
#[derive(Clone)]
pub struct LlmProbe {
    pub transport: Arc<dyn dsa_service_http::HttpClient>,
}

impl LlmProbe {
    pub fn new(transport: Arc<dyn dsa_service_http::HttpClient>) -> Self {
        Self { transport }
    }
}

fn probe_transport(state: &ApiState) -> Result<Arc<dyn dsa_service_http::HttpClient>, ApiError> {
    state
        .extension::<LlmProbe>()
        .map(|probe| probe.transport.clone())
        .ok_or_else(|| ApiError::service_unavailable("llm probe transport is not attached"))
}

#[derive(Debug, Deserialize)]
struct DiscoverModelsRequest {
    #[serde(default)]
    name: String,
    #[serde(default = "default_protocol")]
    protocol: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_keys: Vec<String>,
    #[serde(default)]
    models: Vec<String>,
}

async fn discover_models(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<DiscoverModelsRequest>,
) -> Result<Json<Value>, ApiError> {
    let _ = registry(&state)?;
    let config = probe_config(&TestChannelRequest {
        name: request.name,
        protocol: request.protocol,
        base_url: request.base_url,
        api_key: request.api_key,
        api_keys: request.api_keys,
        models: request.models,
        model: None,
        timeout_seconds: None,
    });
    if !config.is_configured() {
        return Ok(Json(json!({
            "success": false,
            "message": "channel is not fully configured",
            "error": "missing base_url or api key",
            "error_code": "not_configured",
            "stage": "validate",
            "retryable": false,
            "details": {},
            "resolved_protocol": config.protocol.as_str(),
            "models": [],
            "latency_ms": null,
        })));
    }
    let provider = llm_core::GenericProvider::new(config.clone(), probe_transport(&state)?, None);
    use llm_core::LlmProvider;
    let started = std::time::Instant::now();
    match provider.discover_models() {
        Ok(models) => Ok(Json(json!({
            "success": true,
            "message": "ok",
            "error": null,
            "error_code": null,
            "stage": "discover",
            "retryable": false,
            "details": {},
            "resolved_protocol": config.protocol.as_str(),
            "models": models.into_iter().map(|model| model.id).collect::<Vec<_>>(),
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
        Err(error) => Ok(Json(json!({
            "success": false,
            "message": error.to_string(),
            "error": error.to_string(),
            "error_code": error.code(),
            "stage": "discover",
            "retryable": error.provider_retryable(),
            "details": {},
            "resolved_protocol": config.protocol.as_str(),
            "models": config.models,
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
    }
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/agent/models", get(models))
        .route("/api/v1/agent/status", get(status))
        .route(
            "/api/v1/system/config/llm/test-channel",
            axum::routing::post(test_channel),
        )
        .route(
            "/api/v1/system/config/llm/discover-models",
            axum::routing::post(discover_models),
        )
}

#[allow(dead_code)]
fn _map_error_is_used(error: LlmError) -> ApiError {
    map_error(&error)
}
