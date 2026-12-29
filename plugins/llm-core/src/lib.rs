//! LLM domain kernel: provider contract, protocol adapters, multi-key routing,
//! provider fallback, token usage events and conformance tests.
//!
//! Core knows no vendor SDK. Each `llm-<provider>` plugin builds one
//! [`GenericProvider`] with its manifest, credentials and protocol; the host
//! keeps the plugins toggleable and the registry routes requests across the
//! enabled providers.

pub mod protocols;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_http::HttpClient;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::protocols::{
    build_chat_call, build_models_call, parse_chat_response, parse_models_response,
    StreamAccumulator,
};

// ---------------------------------------------------------------------------
// Chat contract
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::System,
            content: content.into(),
            name: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            name: None,
            tool_call_id: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            name: None,
            tool_call_id: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChatRequest {
    #[serde(default)]
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub stream: bool,
    /// Usage bucket: `analysis` | `agent` | `market_review` | `screening` | `vision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatResponse {
    pub content: String,
    pub model: String,
    pub provider: String,
    #[serde(default)]
    pub usage: TokenUsage,
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(default)]
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelDescriptor {
    pub id: String,
    pub provider: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub context_window: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderDescriptor {
    pub id: String,
    pub plugin_id: String,
    pub display_name: String,
    pub protocol: String,
    pub configured: bool,
    pub enabled: bool,
    pub models: Vec<ModelDescriptor>,
    pub default_model: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionCheck {
    pub ok: bool,
    pub provider: String,
    pub model: String,
    pub latency_ms: u64,
    pub message: String,
    pub usage: TokenUsage,
}

// ---------------------------------------------------------------------------
// Errors and usage events
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum LlmError {
    #[error("provider is not configured: {0}")]
    NotConfigured(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("rate limited: {0}")]
    RateLimited(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("upstream error: {0}")]
    Upstream(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("budget exceeded: {0}")]
    BudgetExceeded(String),
}

impl LlmError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotConfigured(_) => "not_configured",
            Self::Unauthorized(_) => "unauthorized",
            Self::RateLimited(_) => "rate_limited",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Upstream(_) => "upstream_error",
            Self::Transport(_) => "transport_error",
            Self::InvalidResponse(_) => "invalid_response",
            Self::Unsupported(_) => "unsupported",
            Self::BudgetExceeded(_) => "budget_exceeded",
        }
    }

    /// Whether a different API key (or a different provider) may succeed.
    pub fn key_retryable(&self) -> bool {
        matches!(
            self,
            Self::Unauthorized(_) | Self::RateLimited(_) | Self::Upstream(_) | Self::Transport(_)
        )
    }

    /// Whether another provider may succeed.
    pub fn provider_retryable(&self) -> bool {
        !matches!(self, Self::InvalidRequest(_) | Self::BudgetExceeded(_))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageEvent {
    pub provider: String,
    pub model: String,
    pub call_type: String,
    pub stock_code: Option<String>,
    pub session_id: Option<String>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub latency_ms: u64,
    pub status: String,
    pub error_code: Option<String>,
}

/// Token usage sink implemented by `usage-core` and injected by the server.
pub trait UsageSink: Send + Sync {
    fn record(&self, event: &UsageEvent);
}

// ---------------------------------------------------------------------------
// Provider trait
// ---------------------------------------------------------------------------

pub trait LlmProvider: Send + Sync {
    fn descriptor(&self) -> ProviderDescriptor;
    fn chat(&self, request: &ChatRequest) -> Result<ChatResponse, LlmError>;
    fn stream_chat(
        &self,
        request: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, LlmError> {
        let response = self.chat(request)?;
        if !response.content.is_empty() {
            on_delta(&response.content);
        }
        Ok(response)
    }
    fn discover_models(&self) -> Result<Vec<ModelDescriptor>, LlmError> {
        Ok(self.descriptor().models)
    }
    fn test_connection(&self) -> Result<ConnectionCheck, LlmError> {
        let descriptor = self.descriptor();
        if !descriptor.configured {
            return Err(LlmError::NotConfigured(descriptor.id));
        }
        let model = descriptor.default_model.clone();
        if model.is_empty() {
            return Err(LlmError::NotConfigured(format!(
                "{}: no model configured",
                descriptor.id
            )));
        }
        let response = self.chat(&ChatRequest {
            model,
            messages: vec![ChatMessage::user("ping")],
            temperature: Some(0.0),
            max_tokens: Some(8),
            stream: false,
            call_type: Some("probe".into()),
            ..Default::default()
        })?;
        Ok(ConnectionCheck {
            ok: true,
            provider: descriptor.id,
            model: response.model,
            latency_ms: response.latency_ms,
            message: "connected".into(),
            usage: response.usage,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmProtocol {
    OpenAi,
    Azure,
    Anthropic,
    Gemini,
    Vertex,
    Bedrock,
    Ollama,
    LocalCli,
}

impl LlmProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Azure => "azure",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Vertex => "vertex",
            Self::Bedrock => "bedrock",
            Self::Ollama => "ollama",
            Self::LocalCli => "local_cli",
        }
    }

    pub fn requires_key(&self) -> bool {
        !matches!(self, Self::Ollama | Self::LocalCli)
    }
}

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    /// Provider id without the `llm.` prefix, e.g. `deepseek`.
    pub id: String,
    pub display_name: String,
    pub protocol: LlmProtocol,
    pub base_url: String,
    pub models: Vec<String>,
    pub default_model: String,
    pub api_keys: Vec<String>,
    pub api_version: Option<String>,
    pub model_prefix: Option<String>,
    pub extra_headers: Vec<(String, String)>,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub local_command: Option<String>,
    pub azure_ad_token: bool,
    pub default_enabled: bool,
}

impl ProviderConfig {
    pub fn new(id: impl Into<String>, display_name: impl Into<String>, protocol: LlmProtocol) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            protocol,
            base_url: String::new(),
            models: Vec::new(),
            default_model: String::new(),
            api_keys: Vec::new(),
            api_version: None,
            model_prefix: None,
            extra_headers: Vec::new(),
            temperature: None,
            max_tokens: None,
            local_command: None,
            azure_ad_token: false,
            default_enabled: true,
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_models(
        mut self,
        models: impl IntoIterator<Item = impl Into<String>>,
        default_model: impl Into<String>,
    ) -> Self {
        self.models = models.into_iter().map(Into::into).collect();
        let default = default_model.into();
        self.default_model = if default.is_empty() {
            self.models.first().cloned().unwrap_or_default()
        } else {
            default
        };
        self
    }

    pub fn with_keys(mut self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.api_keys = keys
            .into_iter()
            .map(Into::into)
            .map(|key: String| key.trim().to_owned())
            .filter(|key| !key.is_empty())
            .collect();
        self
    }

    pub fn with_api_version(mut self, version: impl Into<String>) -> Self {
        self.api_version = Some(version.into());
        self
    }

    pub fn with_model_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.model_prefix = Some(prefix.into());
        self
    }

    pub fn with_extra_headers(mut self, headers: impl IntoIterator<Item = (String, String)>) -> Self {
        self.extra_headers = headers.into_iter().collect();
        self
    }

    pub fn with_local_command(mut self, command: impl Into<String>) -> Self {
        self.local_command = Some(command.into());
        self
    }

    pub fn with_azure_ad_token(mut self, enabled: bool) -> Self {
        self.azure_ad_token = enabled;
        self
    }

    pub fn with_default_enabled(mut self, enabled: bool) -> Self {
        self.default_enabled = enabled;
        self
    }

    fn effective_model(&self) -> String {
        if !self.default_model.trim().is_empty() {
            self.default_model.trim().to_owned()
        } else {
            self.models.first().cloned().unwrap_or_default()
        }
    }

    fn keys(&self) -> Vec<String> {
        if !self.api_keys.is_empty() {
            self.api_keys.clone()
        } else if !self.protocol.requires_key() {
            vec![String::new()]
        } else {
            Vec::new()
        }
    }

    pub fn is_configured(&self) -> bool {
        match self.protocol {
            LlmProtocol::LocalCli => self
                .local_command
                .as_deref()
                .map(|command| !command.trim().is_empty())
                .unwrap_or(false)
                && !self.effective_model().is_empty(),
            _ => {
                !self.base_url.trim().is_empty()
                    && !self.effective_model().is_empty()
                    && (!self.protocol.requires_key() || !self.keys().is_empty())
            }
        }
    }

    pub fn descriptor(&self, plugin_id: &str, enabled: bool) -> ProviderDescriptor {
        let mut models: Vec<ModelDescriptor> = self
            .models
            .iter()
            .map(|id| ModelDescriptor {
                id: id.clone(),
                provider: self.id.clone(),
                display_name: id.clone(),
                context_window: None,
            })
            .collect();
        let effective = self.effective_model();
        if !effective.is_empty() && !models.iter().any(|m| m.id == effective) {
            models.insert(
                0,
                ModelDescriptor {
                    id: effective.clone(),
                    provider: self.id.clone(),
                    display_name: effective.clone(),
                    context_window: None,
                },
            );
        }
        ProviderDescriptor {
            id: self.id.clone(),
            plugin_id: plugin_id.to_owned(),
            display_name: self.display_name.clone(),
            protocol: self.protocol.as_str().to_owned(),
            configured: self.is_configured(),
            enabled,
            models,
            default_model: effective,
            base_url: redact_url(&self.base_url),
        }
    }
}

fn redact_url(url: &str) -> String {
    // Never leak credentials that someone may have embedded in a base URL.
    match url.split_once("://") {
        Some((scheme, rest)) => match rest.split_once('@') {
            Some((_, host)) => format!("{scheme}://{host}"),
            None => url.to_owned(),
        },
        None => url.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Multi-key router
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct KeyRouter {
    cursor: usize,
    cooldowns: BTreeMap<usize, Instant>,
}

impl KeyRouter {
    fn order(&mut self, key_count: usize) -> Vec<usize> {
        if key_count == 0 {
            return Vec::new();
        }
        let now = Instant::now();
        self.cooldowns.retain(|_, until| *until > now);
        let start = self.cursor % key_count;
        let mut ready = Vec::with_capacity(key_count);
        let mut cooling = Vec::new();
        for offset in 0..key_count {
            let index = (start + offset) % key_count;
            if self.cooldowns.contains_key(&index) {
                cooling.push(index);
            } else {
                ready.push(index);
            }
        }
        // If every key is cooling down, still try them in rotation rather than
        // failing without a request.
        ready.extend(cooling);
        ready
    }

    fn on_success(&mut self, index: usize, key_count: usize) {
        self.cooldowns.remove(&index);
        if key_count > 0 {
            self.cursor = (index + 1) % key_count;
        }
    }

    fn on_failure(&mut self, index: usize, key_count: usize, retryable: bool) {
        if key_count > 0 {
            self.cursor = (index + 1) % key_count;
        }
        if retryable {
            self.cooldowns
                .insert(index, Instant::now() + Duration::from_secs(30));
        }
    }
}

// ---------------------------------------------------------------------------
// Generic provider plugin
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct GenericProvider {
    manifest: PluginManifest,
    config: ProviderConfig,
    transport: Arc<dyn HttpClient>,
    usage: Option<Arc<dyn UsageSink>>,
    keys: Arc<Mutex<KeyRouter>>,
}

impl GenericProvider {
    pub fn new(
        config: ProviderConfig,
        transport: Arc<dyn HttpClient>,
        usage: Option<Arc<dyn UsageSink>>,
    ) -> Self {
        let mut builder = PluginManifest::builder(format!("llm.{}", config.id))
            .name(config.display_name.clone())
            .description(format!(
                "{} LLM provider ({})",
                config.display_name,
                config.protocol.as_str()
            ))
            .requires("llm-core@^0.1")
            .provides("llm.provider")
            .default_enabled(config.default_enabled);
        match config.protocol {
            LlmProtocol::LocalCli => {
                builder = builder.capability("process.local_cli");
            }
            _ => {
                if let Some(host) = host_from_url(&config.base_url) {
                    builder = builder.capability(format!("network.http:{host}"));
                } else {
                    builder = builder.capability("network.http");
                }
            }
        }
        Self {
            manifest: builder.build(),
            config,
            transport,
            usage,
            keys: Arc::new(Mutex::new(KeyRouter::default())),
        }
    }

    pub fn config(&self) -> &ProviderConfig {
        &self.config
    }

    fn record(&self, request: &ChatRequest, response: &Result<ChatResponse, LlmError>) {
        let Some(sink) = &self.usage else {
            return;
        };
        let event = match response {
            Ok(response) => UsageEvent {
                provider: self.config.id.clone(),
                model: response.model.clone(),
                call_type: request
                    .call_type
                    .clone()
                    .unwrap_or_else(|| "analysis".into()),
                stock_code: request.stock_code.clone(),
                session_id: request.session_id.clone(),
                prompt_tokens: response.usage.prompt_tokens,
                completion_tokens: response.usage.completion_tokens,
                total_tokens: response.usage.total_tokens,
                latency_ms: response.latency_ms,
                status: "ok".into(),
                error_code: None,
            },
            Err(error) => UsageEvent {
                provider: self.config.id.clone(),
                model: if request.model.trim().is_empty() {
                    self.config.effective_model()
                } else {
                    request.model.clone()
                },
                call_type: request
                    .call_type
                    .clone()
                    .unwrap_or_else(|| "analysis".into()),
                stock_code: request.stock_code.clone(),
                session_id: request.session_id.clone(),
                prompt_tokens: 0,
                completion_tokens: 0,
                total_tokens: 0,
                latency_ms: 0,
                status: "error".into(),
                error_code: Some(error.code().to_owned()),
            },
        };
        sink.record(&event);
    }

    fn chat_local(&self, request: &ChatRequest, streaming: bool, on_delta: &mut dyn FnMut(&str)) -> Result<ChatResponse, LlmError> {
        let command = self
            .config
            .local_command
            .as_deref()
            .ok_or_else(|| LlmError::NotConfigured(self.config.id.clone()))?;
        let prompt = render_prompt(request);
        let started = Instant::now();
        let output = run_cli(command, &prompt).map_err(LlmError::Transport)?;
        let latency_ms = started.elapsed().as_millis() as u64;
        let content = output.trim().to_owned();
        if streaming && !content.is_empty() {
            on_delta(&content);
        }
        let prompt_tokens = estimate_tokens(&prompt);
        let completion_tokens = estimate_tokens(&content);
        let model = if request.model.trim().is_empty() {
            self.config.effective_model()
        } else {
            request.model.clone()
        };
        Ok(ChatResponse {
            content,
            model,
            provider: self.config.id.clone(),
            usage: TokenUsage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens + completion_tokens,
            },
            finish_reason: Some("stop".into()),
            latency_ms,
        })
    }

    fn call_with_keys(
        &self,
        request: &ChatRequest,
        streaming: bool,
        on_delta: &mut dyn FnMut(&str),
        emitted: &mut bool,
    ) -> Result<ChatResponse, LlmError> {
        if !self.config.is_configured() {
            return Err(LlmError::NotConfigured(self.config.id.clone()));
        }
        let keys = self.config.keys();
        if keys.is_empty() {
            return Err(LlmError::NotConfigured(format!(
                "{}: no API key",
                self.config.id
            )));
        }
        let order = {
            let mut router = self.keys.lock().expect("llm key router poisoned");
            router.order(keys.len())
        };
        let mut last_error: Option<LlmError> = None;
        for index in order {
            let key = &keys[index];
            let call = match build_chat_call(&self.config, key, request, streaming) {
                Ok(call) => call,
                Err(error) => return Err(error),
            };
            let header_refs: Vec<(&str, &str)> = call
                .headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            let started = Instant::now();
            let outcome: Result<ChatResponse, LlmError> = if streaming {
                let mut accumulator = StreamAccumulator::new(self.config.protocol);
                let transport_result = self.transport.send_streaming(
                    call.method,
                    &call.url,
                    &header_refs,
                    Some(&call.body),
                    &mut |chunk| {
                        let before = accumulator.content_len();
                        accumulator.push(chunk, on_delta);
                        if accumulator.content_len() > before {
                            *emitted = true;
                        }
                    },
                );
                match transport_result {
                    Err(message) => Err(LlmError::Transport(message)),
                    Ok(response) if !(200..300).contains(&response.status) => {
                        Err(parse_chat_response(
                            &self.config,
                            request,
                            response.status,
                            &response.body,
                            started.elapsed().as_millis() as u64,
                        )
                        .expect_err("non-success status always maps to error"))
                    }
                    Ok(_) => {
                        accumulator.finish(on_delta);
                        if accumulator.content_len() > 0 {
                            *emitted = true;
                        }
                        Ok(accumulator.into_response(
                            &self.config,
                            request,
                            started.elapsed().as_millis() as u64,
                        ))
                    }
                }
            } else {
                match self
                    .transport
                    .send_with_headers(call.method, &call.url, &header_refs, Some(&call.body))
                {
                    Err(message) => Err(LlmError::Transport(message)),
                    Ok(response) => parse_chat_response(
                        &self.config,
                        request,
                        response.status,
                        &response.body,
                        started.elapsed().as_millis() as u64,
                    ),
                }
            };
            match outcome {
                Ok(response) => {
                    let mut router = self.keys.lock().expect("llm key router poisoned");
                    router.on_success(index, keys.len());
                    return Ok(response);
                }
                Err(error) => {
                    let retryable = error.key_retryable();
                    {
                        let mut router = self.keys.lock().expect("llm key router poisoned");
                        router.on_failure(index, keys.len(), retryable);
                    }
                    last_error = Some(error);
                    if !retryable || *emitted {
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| LlmError::NotConfigured(self.config.id.clone())))
    }
}

fn host_from_url(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, rest)| rest)?;
    let host = rest.split('/').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_owned())
    }
}

fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    (text.chars().count() as u64).div_ceil(4).max(1)
}

fn render_prompt(request: &ChatRequest) -> String {
    let mut out = String::new();
    for message in &request.messages {
        let role = match message.role {
            ChatRole::System => "system",
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
            ChatRole::Tool => "tool",
        };
        out.push_str(role);
        out.push_str(":\n");
        out.push_str(&message.content);
        out.push_str("\n\n");
    }
    out
}

fn run_cli(command: &str, input: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(windows)]
    let mut child = Command::new("cmd")
        .arg("/C")
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("failed to start local CLI: {error}"))?;
    #[cfg(not(windows))]
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("failed to start local CLI: {error}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|error| format!("failed to write local CLI prompt: {error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("local CLI failed: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet: String = stderr.trim().chars().take(300).collect();
        return Err(format!(
            "local CLI exited with {}: {snippet}",
            output.status.code().unwrap_or(-1)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[async_trait]
impl Plugin for GenericProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

impl LlmProvider for GenericProvider {
    fn descriptor(&self) -> ProviderDescriptor {
        self.config
            .descriptor(&self.manifest.id, self.manifest.default_enabled)
    }

    fn chat(&self, request: &ChatRequest) -> Result<ChatResponse, LlmError> {
        let outcome = if self.config.protocol == LlmProtocol::LocalCli {
            if !self.config.is_configured() {
                Err(LlmError::NotConfigured(self.config.id.clone()))
            } else {
                self.chat_local(request, false, &mut |_| {})
            }
        } else {
            if request.model.trim().is_empty()
                && self.config.effective_model().is_empty()
            {
                Err(LlmError::NotConfigured(format!(
                    "{}: no model configured",
                    self.config.id
                )))
            } else {
                let mut emitted = false;
                self.call_with_keys(request, false, &mut |_| {}, &mut emitted)
            }
        };
        self.record(request, &outcome);
        outcome
    }

    fn stream_chat(
        &self,
        request: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, LlmError> {
        let outcome = if self.config.protocol == LlmProtocol::LocalCli {
            if !self.config.is_configured() {
                Err(LlmError::NotConfigured(self.config.id.clone()))
            } else {
                self.chat_local(request, true, on_delta)
            }
        } else {
            let mut emitted = false;
            self.call_with_keys(request, true, on_delta, &mut emitted)
        };
        self.record(request, &outcome);
        outcome
    }

    fn discover_models(&self) -> Result<Vec<ModelDescriptor>, LlmError> {
        if !self.config.is_configured() {
            return Err(LlmError::NotConfigured(self.config.id.clone()));
        }
        let configured = self.descriptor().models;
        if matches!(
            self.config.protocol,
            LlmProtocol::LocalCli | LlmProtocol::Azure
        ) {
            return Ok(configured);
        }
        let keys = self.config.keys();
        let key = keys.first().map(String::as_str).unwrap_or("");
        let call = build_models_call(&self.config, key)?;
        let header_refs: Vec<(&str, &str)> = call
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let response = self
            .transport
            .send_with_headers(call.method, &call.url, &header_refs, None)
            .map_err(LlmError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(parse_chat_response(
                &self.config,
                &ChatRequest::default(),
                response.status,
                &response.body,
                0,
            )
            .expect_err("non-success status always maps to error"));
        }
        let ids = parse_models_response(self.config.protocol, &response.body)?;
        if ids.is_empty() {
            return Ok(configured);
        }
        Ok(ids
            .into_iter()
            .map(|id| ModelDescriptor {
                display_name: id.clone(),
                id,
                provider: self.config.id.clone(),
                context_window: None,
            })
            .collect())
    }

}

// ---------------------------------------------------------------------------
// Registry and routing
// ---------------------------------------------------------------------------

struct RegistryEntry {
    provider: Arc<dyn LlmProvider>,
    enabled: bool,
}

#[derive(Default)]
struct RegistryState {
    entries: Vec<RegistryEntry>,
    priority: Vec<String>,
}

#[derive(Clone, Default)]
pub struct LlmRegistry {
    state: Arc<RwLock<RegistryState>>,
}

impl LlmRegistry {
    pub fn register(&self, provider: Arc<dyn LlmProvider>) {
        let mut state = self.state.write().expect("llm registry poisoned");
        let id = provider.descriptor().id;
        if let Some(existing) = state
            .entries
            .iter_mut()
            .find(|entry| entry.provider.descriptor().id == id)
        {
            existing.provider = provider;
            return;
        }
        state.entries.push(RegistryEntry {
            provider,
            enabled: true,
        });
    }

    pub fn set_priority(&self, ids: impl IntoIterator<Item = impl Into<String>>) {
        let mut state = self.state.write().expect("llm registry poisoned");
        state.priority = ids.into_iter().map(Into::into).collect();
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) {
        let normalized = id.strip_prefix("llm.").unwrap_or(id);
        let mut state = self.state.write().expect("llm registry poisoned");
        for entry in &mut state.entries {
            let provider_id = entry.provider.descriptor().id;
            if provider_id == normalized || provider_id == id {
                entry.enabled = enabled;
            }
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        let normalized = id.strip_prefix("llm.").unwrap_or(id);
        let state = self.state.read().expect("llm registry poisoned");
        state
            .entries
            .iter()
            .find(|entry| entry.provider.descriptor().id == normalized)
            .map(|entry| entry.enabled)
            .unwrap_or(false)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn LlmProvider>> {
        let normalized = id.strip_prefix("llm.").unwrap_or(id);
        let state = self.state.read().expect("llm registry poisoned");
        state
            .entries
            .iter()
            .find(|entry| entry.provider.descriptor().id == normalized)
            .map(|entry| entry.provider.clone())
    }

    pub fn descriptors(&self) -> Vec<ProviderDescriptor> {
        let state = self.state.read().expect("llm registry poisoned");
        let mut out: Vec<ProviderDescriptor> = state
            .entries
            .iter()
            .map(|entry| {
                let mut descriptor = entry.provider.descriptor();
                descriptor.enabled = entry.enabled;
                if !descriptor.enabled {
                    descriptor.configured = false;
                }
                descriptor
            })
            .collect();
        out.sort_by(|a, b| {
            let rank = |id: &str| {
                state
                    .priority
                    .iter()
                    .position(|candidate| candidate == id)
                    .unwrap_or(usize::MAX)
            };
            rank(&a.id).cmp(&rank(&b.id)).then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn ids(&self) -> Vec<String> {
        self.descriptors().into_iter().map(|item| item.id).collect()
    }

    fn candidates(&self, preferred: Option<&str>, request: &ChatRequest) -> Vec<Arc<dyn LlmProvider>> {
        let state = self.state.read().expect("llm registry poisoned");
        let preferred = preferred
            .map(|id| id.strip_prefix("llm.").unwrap_or(id).to_owned())
            .or_else(|| provider_from_model(&request.model, &state.entries));
        let mut entries: Vec<&RegistryEntry> = state
            .entries
            .iter()
            .filter(|entry| entry.enabled && entry.provider.descriptor().configured)
            .collect();
        entries.sort_by_key(|entry| {
            let id = entry.provider.descriptor().id;
            let priority_rank = state
                .priority
                .iter()
                .position(|candidate| candidate == &id)
                .unwrap_or(usize::MAX);
            let preferred_rank = if preferred.as_deref() == Some(id.as_str()) {
                0
            } else {
                1
            };
            (preferred_rank, priority_rank)
        });
        entries
            .into_iter()
            .map(|entry| entry.provider.clone())
            .collect()
    }

    pub fn route(&self, preferred: Option<&str>, request: &ChatRequest) -> Vec<ProviderDescriptor> {
        self.candidates(preferred, request)
            .into_iter()
            .map(|provider| provider.descriptor())
            .collect()
    }

    pub fn chat(
        &self,
        preferred: Option<&str>,
        request: &ChatRequest,
    ) -> Result<ChatResponse, LlmError> {
        let candidates = self.candidates(preferred, request);
        if candidates.is_empty() {
            return Err(LlmError::NotConfigured(
                "no enabled and configured LLM provider".into(),
            ));
        }
        let mut last_error = None;
        for provider in candidates {
            match provider.chat(request) {
                Ok(response) => return Ok(response),
                Err(error) => {
                    let retry = error.provider_retryable();
                    last_error = Some(error);
                    if !retry {
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| LlmError::NotConfigured("no provider".into())))
    }

    pub fn stream_chat(
        &self,
        preferred: Option<&str>,
        request: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, LlmError> {
        let candidates = self.candidates(preferred, request);
        if candidates.is_empty() {
            return Err(LlmError::NotConfigured(
                "no enabled and configured LLM provider".into(),
            ));
        }
        let mut last_error = None;
        for provider in candidates {
            let mut emitted = false;
            let outcome = provider.stream_chat(request, &mut |delta| {
                if !delta.is_empty() {
                    emitted = true;
                    on_delta(delta);
                }
            });
            match outcome {
                Ok(response) => return Ok(response),
                Err(error) => {
                    let retry = error.provider_retryable() && !emitted;
                    last_error = Some(error);
                    if !retry {
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| LlmError::NotConfigured("no provider".into())))
    }
}

fn provider_from_model(model: &str, entries: &[RegistryEntry]) -> Option<String> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((prefix, _)) = trimmed.split_once('/') {
        if entries
            .iter()
            .any(|entry| entry.provider.descriptor().id == prefix)
        {
            return Some(prefix.to_owned());
        }
    }
    for entry in entries {
        let descriptor = entry.provider.descriptor();
        if descriptor.models.iter().any(|item| item.id == trimmed) {
            return Some(descriptor.id);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Kernel plugin
// ---------------------------------------------------------------------------

pub struct LlmCore {
    manifest: PluginManifest,
    pub registry: LlmRegistry,
}

impl Default for LlmCore {
    fn default() -> Self {
        Self::new()
    }
}

impl LlmCore {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builder("llm-core")
                .name("LLM Kernel")
                .description("Provider-neutral LLM registry, routing, streaming and usage events")
                .provides("llm.registry")
                .build(),
            registry: LlmRegistry::default(),
        }
    }
}

#[async_trait]
impl Plugin for LlmCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

/// Standard config JSON schema fragment shared by provider plugins.
pub fn provider_config_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "api_key": {"type": "string", "secret": true},
            "api_keys": {"type": "string", "secret": true},
            "base_url": {"type": "string"},
            "model": {"type": "string"}
        }
    })
}

/// Environment-variable helpers shared by every `llm-<provider>` plugin.
///
/// Variable names mirror the original Python application's `.env` so an
/// operator can migrate an existing configuration without renaming anything.
pub mod envcfg {
    pub fn env(name: &str) -> Option<String> {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    pub fn first_env(names: &[&str]) -> Option<String> {
        names.iter().find_map(|name| env(name))
    }

    pub fn comma_list(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Reads a comma separated list variable, returning an empty vector when unset.
    pub fn list(name: &str) -> Vec<String> {
        env(name).map(|raw| comma_list(&raw)).unwrap_or_default()
    }

    /// Collects every API key declared under the given variable names, in order.
    pub fn keys(names: &[&str]) -> Vec<String> {
        let mut keys = Vec::new();
        for name in names {
            for key in list(name) {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    /// Resolves the model list and default from `<channel>` variables, falling
    /// back to a single default model when nothing is configured.
    pub fn models(names: &[&str], default_model: &str) -> (Vec<String>, String) {
        for name in names {
            let configured = list(name);
            if !configured.is_empty() {
                let default = configured.first().cloned().unwrap_or_default();
                return (configured, default);
            }
        }
        (vec![default_model.to_owned()], default_model.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_service_http::FixtureTransport;

    fn fixture(status: u16, body: &str) -> dsa_service_http::FixtureResponse {
        dsa_service_http::FixtureResponse {
            status,
            headers: Default::default(),
            body: body.to_owned(),
        }
    }

    fn openai_config(keys: &[&str]) -> ProviderConfig {
        ProviderConfig::new("test", "Test Provider", LlmProtocol::OpenAi)
            .with_base_url("https://api.example.test/v1")
            .with_models(["test-model"], "test-model")
            .with_keys(keys.iter().copied())
    }

    fn openai_body(content: &str, prompt: u64, completion: u64) -> String {
        json!({
            "choices": [{"message": {"content": content}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion}
        })
        .to_string()
    }

    #[derive(Default)]
    struct MemorySink {
        events: Mutex<Vec<UsageEvent>>,
    }

    impl UsageSink for MemorySink {
        fn record(&self, event: &UsageEvent) {
            self.events.lock().unwrap().push(event.clone());
        }
    }

    #[test]
    fn openai_chat_parses_content_and_usage() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://api.example.test/v1/chat/completions",
            fixture(200, &openai_body("hello", 12, 3)),
        );
        let sink = Arc::new(MemorySink::default());
        let provider = GenericProvider::new(
            openai_config(&["k1"]),
            transport,
            Some(sink.clone() as Arc<dyn UsageSink>),
        );
        let response = provider
            .chat(&ChatRequest {
                messages: vec![ChatMessage::user("hi")],
                call_type: Some("agent".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(response.content, "hello");
        assert_eq!(response.usage.total_tokens, 15);
        assert_eq!(response.provider, "test");
        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].call_type, "agent");
        assert_eq!(events[0].status, "ok");
    }

    #[test]
    fn multi_key_rotation_fails_over_on_unauthorized() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://api.example.test/v1/chat/completions",
            fixture(401, r#"{"error":{"message":"bad key"}}"#),
        );
        transport.add(
            "POST https://api.example.test/v1/chat/completions",
            fixture(200, &openai_body("second", 1, 1)),
        );
        let provider = GenericProvider::new(openai_config(&["bad", "good"]), transport, None);
        let response = provider
            .chat(&ChatRequest {
                messages: vec![ChatMessage::user("hi")],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(response.content, "second");
    }

    #[test]
    fn stream_chat_parses_openai_sse() {
        let transport = Arc::new(FixtureTransport::default());
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"你\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"好\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        transport.add(
            "POST https://api.example.test/v1/chat/completions",
            fixture(200, stream),
        );
        let provider = GenericProvider::new(openai_config(&["k"]), transport, None);
        let mut deltas = Vec::new();
        let response = provider
            .stream_chat(
                &ChatRequest {
                    messages: vec![ChatMessage::user("hi")],
                    stream: true,
                    ..Default::default()
                },
                &mut |delta| deltas.push(delta.to_owned()),
            )
            .unwrap();
        assert_eq!(deltas, vec!["你", "好"]);
        assert_eq!(response.content, "你好");
    }

    #[test]
    fn anthropic_request_and_response_shapes() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://api.anthropic.test/v1/messages",
            fixture(
                200,
                r#"{"content":[{"type":"text","text":"answer"}],"usage":{"input_tokens":10,"output_tokens":4},"stop_reason":"end_turn"}"#,
            ),
        );
        let config = ProviderConfig::new("anthropic", "Anthropic", LlmProtocol::Anthropic)
            .with_base_url("https://api.anthropic.test/v1")
            .with_models(["claude-test"], "claude-test")
            .with_keys(["k"]);
        let provider = GenericProvider::new(config, transport, None);
        let response = provider
            .chat(&ChatRequest {
                messages: vec![ChatMessage::system("be brief"), ChatMessage::user("hi")],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(response.content, "answer");
        assert_eq!(response.usage.prompt_tokens, 10);
        assert_eq!(response.finish_reason.as_deref(), Some("end_turn"));
    }

    #[test]
    fn gemini_and_ollama_shapes() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://gemini.example.test/v1beta/models/gemini-test:generateContent",
            fixture(
                200,
                r#"{"candidates":[{"content":{"parts":[{"text":"gemini ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":2,"totalTokenCount":7}}"#,
            ),
        );
        transport.add(
            "POST http://localhost:11434/api/chat",
            fixture(
                200,
                r#"{"message":{"content":"ollama ok"},"done":true,"prompt_eval_count":6,"eval_count":2}"#,
            ),
        );
        let gemini = GenericProvider::new(
            ProviderConfig::new("gemini", "Gemini", LlmProtocol::Gemini)
                .with_base_url("https://gemini.example.test/v1beta")
                .with_models(["gemini-test"], "gemini-test")
                .with_keys(["k"]),
            transport.clone(),
            None,
        );
        let answer = gemini
            .chat(&ChatRequest {
                messages: vec![ChatMessage::user("hi")],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(answer.content, "gemini ok");
        assert_eq!(answer.usage.total_tokens, 7);

        let ollama = GenericProvider::new(
            ProviderConfig::new("ollama", "Ollama", LlmProtocol::Ollama)
                .with_base_url("http://localhost:11434")
                .with_models(["qwen3:8b"], "qwen3:8b"),
            transport,
            None,
        );
        let answer = ollama
            .chat(&ChatRequest {
                messages: vec![ChatMessage::user("hi")],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(answer.content, "ollama ok");
        assert_eq!(answer.usage.completion_tokens, 2);
    }

    #[test]
    fn registry_prefers_requested_provider_and_falls_back() {
        let registry = LlmRegistry::default();
        let failing_transport = Arc::new(FixtureTransport::default());
        failing_transport.add(
            "POST https://api.example.test/v1/chat/completions",
            fixture(503, r#"{"error":"overloaded"}"#),
        );
        let working_transport = Arc::new(FixtureTransport::default());
        working_transport.add(
            "POST https://backup.example.test/v1/chat/completions",
            fixture(200, &openai_body("fallback", 1, 1)),
        );
        registry.register(Arc::new(GenericProvider::new(
            ProviderConfig::new("primary", "Primary", LlmProtocol::OpenAi)
                .with_base_url("https://api.example.test/v1")
                .with_models(["m"], "m")
                .with_keys(["k"]),
            failing_transport,
            None,
        )));
        registry.register(Arc::new(GenericProvider::new(
            ProviderConfig::new("backup", "Backup", LlmProtocol::OpenAi)
                .with_base_url("https://backup.example.test/v1")
                .with_models(["m"], "m")
                .with_keys(["k"]),
            working_transport,
            None,
        )));
        registry.set_priority(["primary", "backup"]);
        let response = registry
            .chat(
                Some("primary"),
                &ChatRequest {
                    messages: vec![ChatMessage::user("hi")],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(response.provider, "backup");
    }

    #[test]
    fn disabled_provider_is_skipped() {
        let registry = LlmRegistry::default();
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://api.example.test/v1/chat/completions",
            fixture(200, &openai_body("hello", 1, 1)),
        );
        registry.register(Arc::new(GenericProvider::new(
            openai_config(&["k"]),
            transport,
            None,
        )));
        registry.set_enabled("llm.test", false);
        let error = registry
            .chat(
                None,
                &ChatRequest {
                    messages: vec![ChatMessage::user("hi")],
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(error, LlmError::NotConfigured(_)));
    }

    #[test]
    fn local_cli_provider_runs_command() {
        let config = ProviderConfig::new("local", "Local CLI", LlmProtocol::LocalCli)
            .with_models(["local-cli"], "local-cli")
            .with_local_command("cat")
            .with_default_enabled(false);
        let transport = Arc::new(FixtureTransport::default());
        let provider = GenericProvider::new(config, transport, None);
        let response = provider
            .chat(&ChatRequest {
                messages: vec![ChatMessage::user("hello local")],
                ..Default::default()
            })
            .unwrap();
        assert!(response.content.contains("hello local"));
    }
}
