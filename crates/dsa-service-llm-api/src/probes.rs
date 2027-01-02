//! Isolated explicit-credential probes. Never resolve credentials from saved
//! settings or the environment; masks are rejected rather than sent on the wire.
use super::*;
use dsa_service_http::{FixtureResponse, HttpClient};
use llm_core::{GenericProvider, LlmProvider};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// The legacy core tolerates missing protocol fields. Explicit probes must not
/// certify an unrelated HTTP-200 JSON body as a provider completion or catalogue.
pub struct ShapeCheckedTransport {
    inner: Arc<dyn HttpClient>,
    protocol: LlmProtocol,
    discovery: bool,
    invalid: AtomicBool,
}
impl ShapeCheckedTransport {
    pub fn new(inner: Arc<dyn HttpClient>, protocol: LlmProtocol, discovery: bool) -> Self {
        Self {
            inner,
            protocol,
            discovery,
            invalid: AtomicBool::new(false),
        }
    }
    fn finish<T>(&self, outcome: Result<T, LlmError>) -> Result<T, LlmError> {
        if self.invalid.load(Ordering::Relaxed) {
            Err(LlmError::InvalidResponse(
                "Missing provider response fields".into(),
            ))
        } else {
            outcome
        }
    }
    fn check(&self, response: FixtureResponse) -> Result<FixtureResponse, String> {
        if (200..300).contains(&response.status)
            && !serde_json::from_str::<Value>(&response.body)
                .ok()
                .is_some_and(|value| response_shape(&value, self.protocol, self.discovery))
        {
            self.invalid.store(true, Ordering::Relaxed);
            // Let protocol parsers classify this as invalid_response rather than a retryable transport failure.
            return Ok(FixtureResponse {
                status: 200,
                headers: Default::default(),
                body: "{".into(),
            });
        }
        Ok(response)
    }
}
impl HttpClient for ShapeCheckedTransport {
    fn send(&self, method: &str, url: &str, body: Option<&str>) -> Result<FixtureResponse, String> {
        self.check(self.inner.send(method, url, body)?)
    }
    fn send_with_headers(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        self.check(self.inner.send_with_headers(method, url, headers, body)?)
    }
}
fn response_shape(value: &Value, protocol: LlmProtocol, discovery: bool) -> bool {
    if discovery {
        let (list, field) = match protocol {
            LlmProtocol::Ollama | LlmProtocol::Gemini => ("models", "name"),
            _ => ("data", "id"),
        };
        return value
            .get(list)
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().all(|item| {
                    item.get(field)
                        .and_then(Value::as_str)
                        .is_some_and(|id| !id.trim().is_empty())
                })
            });
    }
    match protocol {
        LlmProtocol::OpenAi | LlmProtocol::Azure => {
            value.pointer("/choices/0/message").is_some_and(|message| {
                message.get("content").is_some_and(|content| {
                    content.is_string()
                        || content.as_array().is_some_and(|parts| {
                            !parts.is_empty()
                                && parts
                                    .iter()
                                    .all(|part| part.get("text").is_some_and(Value::is_string))
                        })
                }) || message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .is_some_and(|calls| {
                        !calls.is_empty()
                            && calls.iter().all(|call| {
                                call.pointer("/function/name").is_some_and(Value::is_string)
                            })
                    })
            })
        }
        LlmProtocol::Anthropic => {
            value
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(|blocks| {
                    !blocks.is_empty()
                        && blocks.iter().all(|block| {
                            match block.get("type").and_then(Value::as_str) {
                                Some("text") => block.get("text").is_some_and(Value::is_string),
                                Some("tool_use") => {
                                    block.get("name").is_some_and(Value::is_string)
                                        && block.get("input").is_some_and(Value::is_object)
                                }
                                _ => false,
                            }
                        })
                })
        }
        LlmProtocol::Ollama => value
            .pointer("/message/content")
            .is_some_and(Value::is_string),
        LlmProtocol::Gemini => value
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
            .is_some_and(|parts| {
                !parts.is_empty()
                    && parts
                        .iter()
                        .all(|part| part.get("text").is_some_and(Value::is_string))
            }),
        _ => false,
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct ProbeRequest {
    name: String,
    protocol: String,
    base_url: String,
    api_key: String,
    api_keys: Vec<String>,
    models: Vec<String>,
    model: Option<String>,
    extra_headers: BTreeMap<String, String>,
    timeout_seconds: Option<f64>,
    surface: Option<String>,
    capabilities: Vec<String>,
}

fn config(request: &ProbeRequest) -> Result<ProviderConfig, ApiError> {
    let protocol = match request.protocol.trim().to_ascii_lowercase().as_str() {
        "" | "openai" => LlmProtocol::OpenAi,
        "anthropic" => LlmProtocol::Anthropic,
        "gemini" | "google" => LlmProtocol::Gemini,
        "ollama" => LlmProtocol::Ollama,
        "azure" | "azure_ai" => LlmProtocol::Azure,
        "vertex" | "vertex_ai" => LlmProtocol::Vertex,
        "bedrock" => LlmProtocol::Bedrock,
        "local_cli" | "local-cli" => LlmProtocol::LocalCli,
        _ => {
            return Err(ApiError::bad_request_code(
                "invalid_protocol",
                "Unknown LLM protocol",
            ));
        }
    };
    let base = request.base_url.trim();
    if !base.is_empty()
        && (!(base.starts_with("https://") || base.starts_with("http://"))
            || base.chars().any(|ch| {
                ch.is_control() || ch.is_whitespace() || matches!(ch, '@' | '?' | '#' | '\\')
            }))
    {
        return Err(ApiError::bad_request_code(
            "invalid_base_url",
            "Use an HTTP base URL without embedded credentials, query or fragment",
        ));
    }
    let mut keys = Vec::new();
    for key in std::iter::once(&request.api_key).chain(request.api_keys.iter()) {
        let key = key.trim();
        if key == "***" || key.chars().any(char::is_control) {
            return Err(ApiError::bad_request_code(
                "explicit_credentials_required",
                "Probe requests require explicit draft credentials, not saved-key masks",
            ));
        }
        if !key.is_empty() && !keys.iter().any(|existing| existing == key) {
            keys.push(key.to_owned());
        }
    }
    let mut headers = Vec::new();
    for (name, value) in &request.extra_headers {
        let lower = name.to_ascii_lowercase();
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value == "***"
            || value.chars().any(char::is_control)
            || [
                "host",
                "content-length",
                "connection",
                "authorization",
                "api-key",
                "x-api-key",
                "x-goog-api-key",
            ]
            .contains(&lower.as_str())
        {
            return Err(ApiError::bad_request_code(
                "invalid_headers",
                "Invalid, masked or reserved request header",
            ));
        }
        headers.push((name.clone(), value.clone()));
    }
    let models = request
        .models
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let model = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| models.first().cloned())
        .unwrap_or_default();
    let name = if request.name.trim().is_empty() {
        "probe"
    } else {
        request.name.trim()
    };
    Ok(ProviderConfig::new(name, name, protocol)
        .with_base_url(base)
        .with_keys(keys)
        .with_models(models, model)
        .with_extra_headers(headers))
}

fn unsupported(
    request: &ProbeRequest,
    config: &ProviderConfig,
    discovery: bool,
) -> Option<&'static str> {
    if request.timeout_seconds.is_some() {
        return Some(
            "Custom per-probe timeout is unsupported by the injected transport; the host timeout still applies",
        );
    }
    if !request.capabilities.is_empty() {
        return Some(
            "Vision, tools and other capability checks are not implemented; a chat probe cannot establish them",
        );
    }
    if matches!(
        config.protocol,
        LlmProtocol::Bedrock | LlmProtocol::Vertex | LlmProtocol::LocalCli
    ) {
        return Some(
            "This protocol requires a specialized signing or process surface not supported by draft probes",
        );
    }
    if discovery && config.protocol == LlmProtocol::Azure {
        return Some(
            "Remote Azure model discovery is not implemented; configured deployments are not discovery results",
        );
    }
    if let Some(surface) = request.surface.as_deref() {
        let expected = match config.protocol {
            LlmProtocol::OpenAi | LlmProtocol::Azure => "chat_completions",
            LlmProtocol::Anthropic => "messages",
            LlmProtocol::Gemini => "generate_content",
            LlmProtocol::Ollama => "chat",
            _ => "unsupported",
        };
        if surface != expected && !(discovery && surface == "models") {
            return Some("Requested API surface is unsupported for this protocol");
        }
    }
    None
}

fn failure(
    code: &str,
    message: &str,
    stage: &str,
    config: &ProviderConfig,
    retryable: bool,
) -> Value {
    json!({"success":false,"message":message,"error":code,"error_code":code,"stage":stage,"retryable":retryable,
        "resolved_protocol":config.protocol.as_str(),"resolved_model":config.default_model,"models":[],"latency_ms":null,
        "capability_results":{"chat":{"supported":true,"status":"not_tested"},"vision":{"supported":false,"status":"unsupported"},"tools":{"supported":false,"status":"unsupported"},"custom_timeout":{"supported":false,"status":"unsupported"}}})
}

pub(super) async fn test_channel(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ProbeRequest>,
) -> Result<Json<Value>, ApiError> {
    let _ = registry(&state)?;
    let config = config(&request)?;
    if let Some(reason) = unsupported(&request, &config, false) {
        return Ok(Json(failure(
            "unsupported",
            reason,
            "validate",
            &config,
            false,
        )));
    }
    if !config.is_configured() {
        return Ok(Json(failure(
            "not_configured",
            "Missing base URL, model or API key",
            "validate",
            &config,
            false,
        )));
    }
    let transport = probe_transport(&state)?;
    let config_for_call = config.clone();
    let started = std::time::Instant::now();
    let outcome = tokio::task::spawn_blocking(move || {
        let checked = Arc::new(ShapeCheckedTransport::new(
            transport,
            config_for_call.protocol,
            false,
        ));
        checked.finish(
            GenericProvider::new(config_for_call.clone(), checked.clone(), None).chat(
                &ChatRequest {
                    model: config_for_call.default_model,
                    messages: vec![ChatMessage::user("ping")],
                    max_tokens: Some(8),
                    call_type: Some("probe".into()),
                    ..Default::default()
                },
            ),
        )
    })
    .await;
    match outcome {
        Ok(Ok(response)) => Ok(Json(
            json!({"success":true,"message":"connected","error":null,"error_code":null,"stage":"request","retryable":false,
            "resolved_protocol":config.protocol.as_str(),"resolved_model":response.model,"latency_ms":started.elapsed().as_millis() as u64,
            "capability_results":{"chat":{"supported":true,"status":"passed"},"vision":{"supported":false,"status":"unsupported"},"tools":{"supported":false,"status":"unsupported"},"custom_timeout":{"supported":false,"status":"unsupported"}}}),
        )),
        Ok(Err(error)) => Ok(Json(failure(
            error.code(),
            "Provider request failed; upstream diagnostics are withheld to protect credentials",
            "request",
            &config,
            error.provider_retryable(),
        ))),
        Err(_) => Ok(Json(failure(
            "internal_error",
            "Probe task failed",
            "request",
            &config,
            false,
        ))),
    }
}

pub(super) async fn discover_models(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ProbeRequest>,
) -> Result<Json<Value>, ApiError> {
    let _ = registry(&state)?;
    let mut config = config(&request)?;
    if let Some(reason) = unsupported(&request, &config, true) {
        return Ok(Json(failure(
            "unsupported",
            reason,
            "validate",
            &config,
            false,
        )));
    }
    // The legacy core uses its generation readiness check for discovery. Supply
    // an internal sentinel only to that check; never expose it as a found model.
    const SENTINEL: &str = "__settings_discovery_only__";
    if config.default_model.is_empty() {
        config.default_model = SENTINEL.into();
    }
    if !config.is_configured() {
        return Ok(Json(failure(
            "not_configured",
            "Missing base URL or API key",
            "validate",
            &config,
            false,
        )));
    }
    let transport = probe_transport(&state)?;
    let config_for_call = config.clone();
    let started = std::time::Instant::now();
    let outcome = tokio::task::spawn_blocking(move || {
        let keys = if config_for_call.api_keys.is_empty() {
            vec![String::new()]
        } else {
            config_for_call.api_keys.clone()
        };
        let checked = Arc::new(ShapeCheckedTransport::new(
            transport,
            config_for_call.protocol,
            true,
        ));
        let mut last = LlmError::NotConfigured("No discovery key".into());
        for key in keys {
            let mut single = config_for_call.clone();
            single.api_keys = vec![key];
            single.models.clear();
            single.default_model = SENTINEL.into();
            match checked
                .finish(GenericProvider::new(single, checked.clone(), None).discover_models())
            {
                Ok(models) => {
                    return Ok(models
                        .into_iter()
                        .map(|m| m.id)
                        .filter(|id| id != SENTINEL)
                        .collect::<Vec<_>>());
                }
                Err(error) => {
                    let retry = error.key_retryable();
                    last = error;
                    if !retry {
                        break;
                    }
                }
            }
        }
        Err(last)
    })
    .await;
    match outcome {
        Ok(Ok(models)) => Ok(Json(
            json!({"success":true,"message":"ok","error":null,"error_code":null,"stage":"discover","retryable":false,
            "resolved_protocol":config.protocol.as_str(),"models":models,"latency_ms":started.elapsed().as_millis() as u64,"source":"remote","custom_timeout_supported":false}),
        )),
        Ok(Err(error)) => Ok(Json(failure(
            error.code(),
            "Model discovery failed; upstream diagnostics are withheld to protect credentials",
            "discover",
            &config,
            error.provider_retryable(),
        ))),
        Err(_) => Ok(Json(failure(
            "internal_error",
            "Discovery task failed",
            "discover",
            &config,
            false,
        ))),
    }
}
