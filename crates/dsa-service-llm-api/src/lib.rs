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
use llm_core::{ChatMessage, ChatRequest, LlmError, LlmProtocol, LlmRegistry, ProviderConfig};
use serde::Deserialize;
use serde_json::{Value, json};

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
        LlmError::RateLimited(message) => ApiError::bad_gateway(format!("rate limited: {message}")),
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

mod probes;
pub use probes::ShapeCheckedTransport;

/// Probe transport injected by the server composition layer. Reusing the
/// server's `HttpClient` keeps egress policy, fixtures and rate limiting in
/// one place instead of creating a second client inside the API crate.
#[derive(Clone)]
pub struct LlmProbe {
    pub transport: Arc<dyn dsa_service_http::HttpClient>,
}

impl LlmProbe {
    pub fn new(transport: Arc<dyn dsa_service_http::HttpClient>) -> Self {
        Self { transport: transport.without_redirects().unwrap_or(transport) }
    }
}

fn probe_transport(state: &ApiState) -> Result<Arc<dyn dsa_service_http::HttpClient>, ApiError> {
    state
        .extension::<LlmProbe>()
        .map(|probe| probe.transport.clone())
        .ok_or_else(|| ApiError::service_unavailable("llm probe transport is not attached"))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/agent/models", get(models))
        .route("/api/v1/agent/status", get(status))
        .route(
            "/api/v1/system/config/llm/test-channel",
            axum::routing::post(probes::test_channel),
        )
        .route(
            "/api/v1/system/config/llm/discover-models",
            axum::routing::post(probes::discover_models),
        )
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{AuthState, DesktopProof, router_with};
    use dsa_service_http::{FixtureResponse, HttpClient};
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use std::sync::{Mutex, RwLock};
    use tower::ServiceExt;

    struct DiscoveryStub(Mutex<Vec<String>>);
    impl HttpClient for DiscoveryStub {
        fn send(&self, _: &str, _: &str, _: Option<&str>) -> Result<FixtureResponse, String> {
            panic!("headers required")
        }
        fn send_with_headers(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            _: Option<&str>,
        ) -> Result<FixtureResponse, String> {
            assert_eq!(method, "GET");
            assert_eq!(url, "http://localhost/models");
            let authorization = headers
                .iter()
                .find(|(name, _)| *name == "Authorization")
                .unwrap()
                .1
                .to_owned();
            self.0.lock().unwrap().push(authorization.clone());
            let correct_header = headers
                .iter()
                .any(|(name, value)| *name == "X-Fixture" && *value == "header-value");
            Ok(FixtureResponse {
                status: if authorization == "Bearer fixture-good" && correct_header {
                    200
                } else {
                    401
                },
                headers: Default::default(),
                body: if authorization == "Bearer fixture-good" && correct_header {
                    r#"{"data":[{"id":"discovered-model"}]}"#
                } else {
                    r#"{"error":"fixture-bad secret echoed"}"#
                }
                .into(),
            })
        }
    }
    fn state(transport: Arc<dyn HttpClient>) -> Arc<ApiState> {
        let host = Arc::new(PluginHost::new());
        host.register(Box::new(llm_core::LlmCore::new())).unwrap();
        let state = ApiState::new(
            host,
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert(LlmRegistry::default());
        state.extensions.insert(LlmProbe::new(transport));
        Arc::new(state)
    }
    async fn call(state: Arc<ApiState>, uri: &str, body: Value) -> (StatusCode, Value) {
        let response = router_with(state, routes())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        (
            status,
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap(),
        )
    }
    async fn shaped_probe(protocol: &str, discovery: bool, response: Value) -> Value {
        let fixture = Arc::new(dsa_service_http::FixtureTransport::default());
        let (method, path) = match (protocol, discovery) {
            ("ollama", true) => ("GET", "/api/tags"),
            (_, true) => ("GET", "/models"),
            ("anthropic", false) => ("POST", "/messages"),
            ("ollama", false) => ("POST", "/api/chat"),
            (_, false) => ("POST", "/chat/completions"),
        };
        fixture.add(format!("{method} http://localhost{path}"), FixtureResponse { status: 200, headers: Default::default(), body: response.to_string() });
        let (_, output) = call(state(fixture), if discovery { "/api/v1/system/config/llm/discover-models" } else { "/api/v1/system/config/llm/test-channel" },
            json!({"protocol":protocol,"base_url":"http://localhost","api_key":"fixture-key","model":"fixture-model"})).await;
        output
    }
    #[tokio::test]
    async fn correctness_anthropic_probe_rejects_unrelated_json() {
        for response in [json!({"error":"not a provider response"}), json!({"content":"wrong type"}), json!({"content":[{}]})] {
            let output = shaped_probe("anthropic", false, response).await;
            assert_eq!(output["success"], false, "{output}");
            assert_eq!(output["error_code"], "invalid_response", "{output}");
            assert_ne!(output["capability_results"]["chat"]["status"], "passed");
        }
    }
    #[tokio::test]
    async fn correctness_ollama_probe_rejects_unrelated_json() {
        for response in [json!({"error":"not a provider response"}), json!({"message":{}}), json!({"message":{"content":7}})] {
            let output = shaped_probe("ollama", false, response).await;
            assert_eq!(output["success"], false, "{output}");
            assert_eq!(output["error_code"], "invalid_response", "{output}");
            assert_ne!(output["capability_results"]["chat"]["status"], "passed");
        }
    }
    #[tokio::test]
    async fn correctness_model_discovery_requires_protocol_list_shape() {
        for protocol in ["openai", "anthropic", "ollama"] {
            for response in [json!({"error":"not a provider response"}), json!({"data":{},"models":{}}), json!({"data":[{}],"models":[{}]})] {
                let output = shaped_probe(protocol, true, response).await;
                assert_eq!(output["success"], false, "{protocol}: {output}");
                assert_eq!(output["error_code"], "invalid_response", "{output}");
            }
        }
    }
    #[tokio::test]
    async fn correctness_protocol_shaped_probe_responses_still_pass() {
        for (protocol, response) in [
            ("openai", json!({"choices":[{"message":{"role":"assistant","content":"pong"},"finish_reason":"stop"}]})),
            ("anthropic", json!({"type":"message","role":"assistant","content":[{"type":"text","text":"pong"}],"stop_reason":"end_turn"})),
            ("ollama", json!({"message":{"role":"assistant","content":"pong"},"done":true})),
        ] {
            let output = shaped_probe(protocol, false, response).await;
            assert_eq!(output["success"], true, "{protocol}: {output}");
            assert_eq!(output["capability_results"]["chat"]["status"], "passed");
        }
        for (protocol, response, expected) in [
            ("openai", json!({"data":[{"id":"remote-model"}]}), json!(["remote-model"])),
            ("anthropic", json!({"data":[]}), json!([])),
            ("ollama", json!({"models":[{"name":"remote-model"}]}), json!(["remote-model"])),
        ] {
            let output = shaped_probe(protocol, true, response).await;
            assert_eq!(output["success"], true, "{protocol}: {output}");
            assert_eq!(output["models"], expected);
        }
    }

    #[tokio::test]
    async fn discovery_without_a_model_uses_headers_and_retries_keys() {
        let stub = Arc::new(DiscoveryStub(Mutex::new(Vec::new())));
        let (_,output)=call(state(stub.clone()),"/api/v1/system/config/llm/discover-models", json!({"protocol":"openai","base_url":"http://localhost","api_keys":["fixture-bad","fixture-good"],"extra_headers":{"X-Fixture":"header-value"}})).await;
        assert_eq!(output["success"], true, "{output}");
        assert_eq!(output["models"], json!(["discovered-model"]));
        assert_eq!(
            *stub.0.lock().unwrap(),
            vec!["Bearer fixture-bad", "Bearer fixture-good"]
        );
    }
    #[tokio::test]
    async fn unknown_protocol_and_unsupported_probe_options_do_not_make_requests() {
        let stub = Arc::new(DiscoveryStub(Mutex::new(Vec::new())));
        let state = state(stub.clone());
        let (status, _) = call(
            state.clone(),
            "/api/v1/system/config/llm/test-channel",
            json!({"protocol":"typo"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        for options in [
            json!({"timeout_seconds":0.01}),
            json!({"surface":"responses"}),
            json!({"capabilities":["vision"]}),
        ] {
            let mut body = json!({"protocol":"openai","base_url":"http://localhost","api_key":"fixture-key","model":"fixture-model"});
            body.as_object_mut()
                .unwrap()
                .extend(options.as_object().unwrap().clone());
            let (_, output) = call(
                state.clone(),
                "/api/v1/system/config/llm/test-channel",
                body,
            )
            .await;
            assert_eq!(output["success"], false, "{output}");
            assert_eq!(output["error_code"], "unsupported", "{output}");
        }
        assert!(stub.0.lock().unwrap().is_empty());
    }
}

#[allow(dead_code)]
fn _map_error_is_used(error: LlmError) -> ApiError {
    map_error(&error)
}
