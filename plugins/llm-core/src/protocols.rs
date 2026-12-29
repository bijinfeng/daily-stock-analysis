//! Wire protocol adapters shared by every compiled-in LLM provider plugin.
//!
//! Each protocol builds a request, parses a complete response, and parses a
//! streamed response (SSE or NDJSON) into the same [`ChatResponse`] shape.

use serde_json::{json, Map, Value};

use crate::{
    ChatMessage, ChatRequest, ChatResponse, LlmError, LlmProtocol, ProviderConfig, TokenUsage,
};

pub(crate) struct HttpCall {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub streaming: bool,
}

fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let chars = text.chars().count() as u64;
    chars.div_ceil(4).max(1)
}

fn fill_usage(
    mut usage: TokenUsage,
    messages: &[ChatMessage],
    completion: &str,
) -> TokenUsage {
    if usage.prompt_tokens == 0 && !messages.is_empty() {
        let chars: usize = messages.iter().map(|m| m.content.chars().count()).sum();
        usage.prompt_tokens = ((chars as u64).div_ceil(4)).max(1);
    }
    if usage.completion_tokens == 0 && !completion.is_empty() {
        usage.completion_tokens = estimate_tokens(completion);
    }
    if usage.total_tokens == 0 {
        usage.total_tokens = usage.prompt_tokens + usage.completion_tokens;
    }
    usage
}

fn map_status(status: u16, body: &str) -> LlmError {
    let snippet: String = body.chars().take(300).collect();
    let detail = extract_error_message(body).unwrap_or(snippet);
    match status {
        401 | 403 => LlmError::Unauthorized(format!("HTTP {status}: {detail}")),
        429 => LlmError::RateLimited(format!("HTTP {status}: {detail}")),
        400 | 404 | 405 | 422 => LlmError::InvalidRequest(format!("HTTP {status}: {detail}")),
        _ => LlmError::Upstream(format!("HTTP {status}: {detail}")),
    }
}

fn extract_error_message(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let candidate = value
        .pointer("/error/message")
        .or_else(|| value.get("message"))
        .or_else(|| value.get("detail"))
        .or_else(|| value.get("error"));
    match candidate {
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
        None => None,
    }
}

fn base_trimmed(config: &ProviderConfig) -> &str {
    config.base_url.trim().trim_end_matches('/')
}

fn chat_messages_openai(messages: &[ChatMessage]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            let role = match message.role {
                crate::ChatRole::System => "system",
                crate::ChatRole::User => "user",
                crate::ChatRole::Assistant => "assistant",
                crate::ChatRole::Tool => "tool",
            };
            let mut entry = Map::new();
            entry.insert("role".into(), Value::String(role.into()));
            entry.insert("content".into(), Value::String(message.content.clone()));
            if let Some(name) = &message.name {
                entry.insert("name".into(), Value::String(name.clone()));
            }
            if let Some(id) = &message.tool_call_id {
                entry.insert("tool_call_id".into(), Value::String(id.clone()));
            }
            Value::Object(entry)
        })
        .collect()
}

fn openai_url(config: &ProviderConfig) -> String {
    let base = base_trimmed(config);
    if base.ends_with("/chat/completions") {
        base.to_owned()
    } else {
        format!("{base}/chat/completions")
    }
}

fn azure_url(config: &ProviderConfig, model: &str) -> String {
    let base = base_trimmed(config);
    let version = config
        .api_version
        .as_deref()
        .unwrap_or("2024-10-21");
    format!(
        "{base}/openai/deployments/{model}/chat/completions?api-version={version}"
    )
}

fn gemini_model_path(config: &ProviderConfig, model: &str) -> String {
    let prefix = config
        .model_prefix
        .as_deref()
        .unwrap_or("models")
        .trim_matches('/');
    format!("{prefix}/{model}")
}

fn build_openai_body(config: &ProviderConfig, request: &ChatRequest, streaming: bool) -> Value {
    let mut body = Map::new();
    body.insert(
        "model".into(),
        Value::String(effective_model(config, request)),
    );
    body.insert(
        "messages".into(),
        Value::Array(chat_messages_openai(&request.messages)),
    );
    body.insert("stream".into(), Value::Bool(streaming));
    if let Some(temperature) = request.temperature.or(config.temperature) {
        body.insert("temperature".into(), json!(temperature));
    }
    if let Some(max_tokens) = request.max_tokens.or(config.max_tokens) {
        body.insert("max_tokens".into(), json!(max_tokens));
    }
    Value::Object(body)
}

fn build_anthropic_body(config: &ProviderConfig, request: &ChatRequest, streaming: bool) -> Value {
    let mut system_parts = Vec::new();
    let mut messages = Vec::new();
    for message in &request.messages {
        match message.role {
            crate::ChatRole::System => system_parts.push(message.content.clone()),
            crate::ChatRole::User => messages.push(json!({"role": "user", "content": message.content})),
            crate::ChatRole::Assistant => {
                messages.push(json!({"role": "assistant", "content": message.content}))
            }
            crate::ChatRole::Tool => messages.push(json!({
                "role": "user",
                "content": format!("[tool:{}]\n{}", message.name.clone().unwrap_or_default(), message.content),
            })),
        }
    }
    if messages.is_empty() {
        messages.push(json!({"role": "user", "content": ""}));
    }
    let mut body = Map::new();
    body.insert(
        "model".into(),
        Value::String(effective_model(config, request)),
    );
    body.insert(
        "max_tokens".into(),
        json!(request.max_tokens.or(config.max_tokens).unwrap_or(1024)),
    );
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), Value::Bool(streaming));
    if let Some(temperature) = request.temperature.or(config.temperature) {
        body.insert("temperature".into(), json!(temperature));
    }
    if !system_parts.is_empty() {
        body.insert("system".into(), Value::String(system_parts.join("\n\n")));
    }
    Value::Object(body)
}

fn build_gemini_body(config: &ProviderConfig, request: &ChatRequest) -> Value {
    let mut system_parts = Vec::new();
    let mut contents = Vec::new();
    for message in &request.messages {
        match message.role {
            crate::ChatRole::System => system_parts.push(json!({"text": message.content})),
            crate::ChatRole::User | crate::ChatRole::Tool => {
                let text = match message.role {
                    crate::ChatRole::Tool => format!(
                        "[tool:{}]\n{}",
                        message.name.clone().unwrap_or_default(),
                        message.content
                    ),
                    _ => message.content.clone(),
                };
                contents.push(json!({"role": "user", "parts": [{"text": text}]}));
            }
            crate::ChatRole::Assistant => {
                contents.push(json!({"role": "model", "parts": [{"text": message.content}]}));
            }
        }
    }
    if contents.is_empty() {
        contents.push(json!({"role": "user", "parts": [{"text": ""}]}));
    }
    let mut generation = Map::new();
    let temperature = request.temperature.or(config.temperature);
    if let Some(value) = temperature {
        generation.insert("temperature".into(), json!(value));
    }
    if let Some(max_tokens) = request.max_tokens.or(config.max_tokens) {
        generation.insert("maxOutputTokens".into(), json!(max_tokens));
    }
    let mut body = Map::new();
    body.insert("contents".into(), Value::Array(contents));
    if !system_parts.is_empty() {
        body.insert("systemInstruction".into(), json!({"parts": system_parts}));
    }
    if !generation.is_empty() {
        body.insert("generationConfig".into(), Value::Object(generation));
    }
    let _ = effective_model(config, request);
    Value::Object(body)
}

fn build_ollama_body(config: &ProviderConfig, request: &ChatRequest, streaming: bool) -> Value {
    let messages: Vec<Value> = request
        .messages
        .iter()
        .map(|message| {
            let role = match message.role {
                crate::ChatRole::System => "system",
                crate::ChatRole::User => "user",
                crate::ChatRole::Assistant => "assistant",
                crate::ChatRole::Tool => "tool",
            };
            json!({"role": role, "content": message.content})
        })
        .collect();
    let mut options = Map::new();
    if let Some(temperature) = request.temperature.or(config.temperature) {
        options.insert("temperature".into(), json!(temperature));
    }
    if let Some(max_tokens) = request.max_tokens.or(config.max_tokens) {
        options.insert("num_predict".into(), json!(max_tokens));
    }
    let mut body = Map::new();
    body.insert(
        "model".into(),
        Value::String(effective_model(config, request)),
    );
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), Value::Bool(streaming));
    if !options.is_empty() {
        body.insert("options".into(), Value::Object(options));
    }
    Value::Object(body)
}

fn effective_model(config: &ProviderConfig, request: &ChatRequest) -> String {
    let requested = request.model.trim();
    if requested.is_empty() {
        config.default_model.clone()
    } else {
        requested.to_owned()
    }
}

fn push_extra_headers(headers: &mut Vec<(String, String)>, config: &ProviderConfig) {
    for (name, value) in &config.extra_headers {
        headers.push((name.clone(), value.clone()));
    }
}

/// Build the HTTP call for a chat request with a specific API key.
pub(crate) fn build_chat_call(
    config: &ProviderConfig,
    key: &str,
    request: &ChatRequest,
    streaming: bool,
) -> Result<HttpCall, LlmError> {
    let model = effective_model(config, request);
    let mut headers: Vec<(String, String)> = vec![
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), if streaming { "text/event-stream".into() } else { "application/json".into() }),
    ];
    push_extra_headers(&mut headers, config);
    let (url, body) = match config.protocol {
        LlmProtocol::OpenAi | LlmProtocol::Bedrock => {
            if !key.is_empty() {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            (openai_url(config), build_openai_body(config, request, streaming))
        }
        LlmProtocol::Azure => {
            if config.azure_ad_token {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            } else {
                headers.push(("api-key".into(), key.to_owned()));
            }
            (azure_url(config, &model), build_openai_body(config, request, streaming))
        }
        LlmProtocol::Anthropic => {
            headers.push(("x-api-key".into(), key.to_owned()));
            headers.push(("anthropic-version".into(), "2023-06-01".into()));
            (
                format!("{}/messages", base_trimmed(config)),
                build_anthropic_body(config, request, streaming),
            )
        }
        LlmProtocol::Gemini | LlmProtocol::Vertex => {
            if !key.is_empty() {
                headers.push(("x-goog-api-key".into(), key.to_owned()));
            }
            let action = if streaming {
                "streamGenerateContent?alt=sse"
            } else {
                "generateContent"
            };
            (
                format!(
                    "{}/{}:{}",
                    base_trimmed(config),
                    gemini_model_path(config, &model),
                    action
                ),
                build_gemini_body(config, request),
            )
        }
        LlmProtocol::Ollama => {
            if !key.is_empty() {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            (
                format!("{}/api/chat", base_trimmed(config)),
                build_ollama_body(config, request, streaming),
            )
        }
        LlmProtocol::LocalCli => {
            return Err(LlmError::Unsupported(
                "local CLI provider does not use HTTP transport".into(),
            ));
        }
    };
    Ok(HttpCall {
        method: "POST",
        url,
        headers,
        body: body.to_string(),
        streaming,
    })
}

/// Parse a full (non-streamed) chat response.
pub(crate) fn parse_chat_response(
    config: &ProviderConfig,
    request: &ChatRequest,
    status: u16,
    body: &str,
    latency_ms: u64,
) -> Result<ChatResponse, LlmError> {
    if !(200..300).contains(&status) {
        return Err(map_status(status, body));
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|error| LlmError::InvalidResponse(format!("invalid JSON: {error}")))?;
    let model = effective_model(config, request);
    let parsed = match config.protocol {
        LlmProtocol::OpenAi | LlmProtocol::Azure | LlmProtocol::Bedrock => {
            parse_openai_complete(&value)?
        }
        LlmProtocol::Anthropic => parse_anthropic_complete(&value)?,
        LlmProtocol::Gemini | LlmProtocol::Vertex => parse_gemini_complete(&value)?,
        LlmProtocol::Ollama => parse_ollama_complete(&value)?,
        LlmProtocol::LocalCli => return Err(LlmError::Unsupported("local CLI uses stdout".into())),
    };
    Ok(ChatResponse {
        content: parsed.content.clone(),
        model,
        provider: config.id.clone(),
        usage: fill_usage(parsed.usage, &request.messages, &parsed.content),
        finish_reason: parsed.finish_reason,
        latency_ms,
    })
}

struct ParsedComplete {
    content: String,
    usage: TokenUsage,
    finish_reason: Option<String>,
}

fn content_from_parts(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| part.as_str().map(str::to_owned))
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn parse_openai_complete(value: &Value) -> Result<ParsedComplete, LlmError> {
    let choice = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .ok_or_else(|| LlmError::InvalidResponse("missing choices[0]".into()))?;
    let content = content_from_parts(
        choice
            .get("message")
            .and_then(|message| message.get("content")),
    );
    let usage = value
        .get("usage")
        .map(parse_openai_usage)
        .unwrap_or_default();
    Ok(ParsedComplete {
        content,
        usage,
        finish_reason: choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn parse_openai_usage(value: &Value) -> TokenUsage {
    TokenUsage {
        prompt_tokens: value
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        completion_tokens: value
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: value
            .get("total_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn parse_anthropic_complete(value: &Value) -> Result<ParsedComplete, LlmError> {
    let content = value
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let usage = TokenUsage {
        prompt_tokens: value
            .pointer("/usage/input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        completion_tokens: value
            .pointer("/usage/output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: 0,
    };
    Ok(ParsedComplete {
        content,
        usage,
        finish_reason: value
            .get("stop_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn parse_gemini_complete(value: &Value) -> Result<ParsedComplete, LlmError> {
    let candidate = value
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .ok_or_else(|| LlmError::InvalidResponse("missing candidates[0]".into()))?;
    let content = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let usage = parse_gemini_usage(value);
    Ok(ParsedComplete {
        content,
        usage,
        finish_reason: candidate
            .get("finishReason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn parse_gemini_usage(value: &Value) -> TokenUsage {
    let usage = value.get("usageMetadata");
    TokenUsage {
        prompt_tokens: usage
            .and_then(|u| u.get("promptTokenCount"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        completion_tokens: usage
            .and_then(|u| u.get("candidatesTokenCount"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: usage
            .and_then(|u| u.get("totalTokenCount"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn parse_ollama_complete(value: &Value) -> Result<ParsedComplete, LlmError> {
    let content = value
        .pointer("/message/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let usage = TokenUsage {
        prompt_tokens: value
            .get("prompt_eval_count")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        completion_tokens: value
            .get("eval_count")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: 0,
    };
    Ok(ParsedComplete {
        content,
        usage,
        finish_reason: value
            .get("done_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// Incremental parser for streamed responses (OpenAI/Anthropic/Gemini SSE and
/// Ollama NDJSON). Deltas are forwarded through `on_delta`.
pub(crate) struct StreamAccumulator {
    protocol: LlmProtocol,
    pending: String,
    content: String,
    usage: TokenUsage,
    finish_reason: Option<String>,
}

impl StreamAccumulator {
    pub(crate) fn new(protocol: LlmProtocol) -> Self {
        Self {
            protocol,
            pending: String::new(),
            content: String::new(),
            usage: TokenUsage::default(),
            finish_reason: None,
        }
    }

    pub(crate) fn content_len(&self) -> usize {
        self.content.len()
    }

    pub(crate) fn push(&mut self, chunk: &str, on_delta: &mut dyn FnMut(&str)) {
        self.pending.push_str(chunk);
        if self.protocol == LlmProtocol::Ollama {
            while let Some(position) = self.pending.find('\n') {
                let line: String = self.pending.drain(..=position).collect();
                self.consume_line(line.trim(), on_delta);
            }
        } else {
            while let Some(position) = self.pending.find('\n') {
                let line: String = self.pending.drain(..=position).collect();
                self.consume_sse_line(line.trim_end_matches(['\r', '\n']), on_delta);
            }
        }
    }

    pub(crate) fn finish(&mut self, on_delta: &mut dyn FnMut(&str)) {
        let rest = std::mem::take(&mut self.pending);
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.protocol == LlmProtocol::Ollama {
            self.consume_line(trimmed, on_delta);
        } else {
            self.consume_sse_line(trimmed, on_delta);
        }
    }

    fn consume_sse_line(&mut self, line: &str, on_delta: &mut dyn FnMut(&str)) {
        let Some(data) = line.strip_prefix("data:") else {
            return;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            return;
        };
        match self.protocol {
            LlmProtocol::OpenAi | LlmProtocol::Azure | LlmProtocol::Bedrock => {
                if let Some(choice) = value
                    .get("choices")
                    .and_then(Value::as_array)
                    .and_then(|items| items.first())
                {
                    let delta = content_from_parts(choice.pointer("/delta/content"));
                    if !delta.is_empty() {
                        self.content.push_str(&delta);
                        on_delta(&delta);
                    }
                    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                        self.finish_reason = Some(reason.to_owned());
                    }
                }
                if let Some(usage) = value.get("usage").filter(|u| u.is_object()) {
                    let parsed = parse_openai_usage(usage);
                    if parsed.total_tokens > 0 || parsed.prompt_tokens > 0 {
                        self.usage = parsed;
                    }
                }
            }
            LlmProtocol::Anthropic => {
                let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "content_block_delta" => {
                        if let Some(text) = value.pointer("/delta/text").and_then(Value::as_str) {
                            if !text.is_empty() {
                                self.content.push_str(text);
                                on_delta(text);
                            }
                        }
                    }
                    "message_start" => {
                        if let Some(input) = value
                            .pointer("/message/usage/input_tokens")
                            .and_then(Value::as_u64)
                        {
                            self.usage.prompt_tokens = input;
                        }
                    }
                    "message_delta" => {
                        if let Some(output) = value
                            .pointer("/usage/output_tokens")
                            .and_then(Value::as_u64)
                        {
                            self.usage.completion_tokens = output;
                        }
                        if let Some(reason) = value.pointer("/delta/stop_reason").and_then(Value::as_str)
                        {
                            self.finish_reason = Some(reason.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            LlmProtocol::Gemini | LlmProtocol::Vertex => {
                if let Some(candidate) = value
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|items| items.first())
                {
                    let parts = candidate
                        .pointer("/content/parts")
                        .and_then(Value::as_array);
                    if let Some(parts) = parts {
                        let text: String = parts
                            .iter()
                            .filter_map(|part| part.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("");
                        if !text.is_empty() {
                            self.content.push_str(&text);
                            on_delta(&text);
                        }
                    }
                    if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
                        self.finish_reason = Some(reason.to_owned());
                    }
                }
                let usage = parse_gemini_usage(&value);
                if usage.total_tokens > 0 || usage.prompt_tokens > 0 {
                    self.usage = usage;
                }
            }
            LlmProtocol::Ollama | LlmProtocol::LocalCli => {}
        }
    }

    fn consume_line(&mut self, line: &str, on_delta: &mut dyn FnMut(&str)) {
        if line.is_empty() {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if let Some(text) = value.pointer("/message/content").and_then(Value::as_str) {
            if !text.is_empty() {
                self.content.push_str(text);
                on_delta(text);
            }
        }
        if let Some(prompt) = value.get("prompt_eval_count").and_then(Value::as_u64) {
            self.usage.prompt_tokens = prompt;
        }
        if let Some(eval) = value.get("eval_count").and_then(Value::as_u64) {
            self.usage.completion_tokens = eval;
        }
        if let Some(reason) = value.get("done_reason").and_then(Value::as_str) {
            self.finish_reason = Some(reason.to_owned());
        }
    }

    pub(crate) fn into_response(
        self,
        config: &ProviderConfig,
        request: &ChatRequest,
        latency_ms: u64,
    ) -> ChatResponse {
        let usage = fill_usage(self.usage, &request.messages, &self.content);
        ChatResponse {
            content: self.content,
            model: effective_model(config, request),
            provider: config.id.clone(),
            usage,
            finish_reason: self.finish_reason,
            latency_ms,
        }
    }
}

/// Request description for provider model discovery.
pub(crate) fn build_models_call(
    config: &ProviderConfig,
    key: &str,
) -> Result<HttpCall, LlmError> {
    let base = base_trimmed(config);
    let mut headers: Vec<(String, String)> =
        vec![("Accept".into(), "application/json".into())];
    push_extra_headers(&mut headers, config);
    let url = match config.protocol {
        LlmProtocol::OpenAi | LlmProtocol::Bedrock => {
            if !key.is_empty() {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            format!("{base}/models")
        }
        LlmProtocol::Azure => {
            if config.azure_ad_token {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            } else {
                headers.push(("api-key".into(), key.to_owned()));
            }
            let version = config.api_version.as_deref().unwrap_or("2024-10-21");
            format!("{base}/openai/models?api-version={version}")
        }
        LlmProtocol::Anthropic => {
            headers.push(("x-api-key".into(), key.to_owned()));
            headers.push(("anthropic-version".into(), "2023-06-01".into()));
            format!("{base}/models")
        }
        LlmProtocol::Gemini | LlmProtocol::Vertex => {
            if !key.is_empty() {
                headers.push(("x-goog-api-key".into(), key.to_owned()));
            }
            format!("{base}/models")
        }
        LlmProtocol::Ollama => format!("{base}/api/tags"),
        LlmProtocol::LocalCli => {
            return Err(LlmError::Unsupported(
                "local CLI provider model list comes from configuration".into(),
            ));
        }
    };
    Ok(HttpCall {
        method: "GET",
        url,
        headers,
        body: String::new(),
        streaming: false,
    })
}

pub(crate) fn parse_models_response(
    protocol: LlmProtocol,
    body: &str,
) -> Result<Vec<String>, LlmError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|error| LlmError::InvalidResponse(format!("invalid JSON: {error}")))?;
    let mut models = Vec::new();
    match protocol {
        LlmProtocol::Ollama => {
            for entry in value.get("models").and_then(Value::as_array).into_iter().flatten() {
                if let Some(name) = entry.get("name").and_then(Value::as_str) {
                    models.push(name.to_owned());
                }
            }
        }
        LlmProtocol::Gemini | LlmProtocol::Vertex => {
            for entry in value.get("models").and_then(Value::as_array).into_iter().flatten() {
                if let Some(name) = entry.get("name").and_then(Value::as_str) {
                    models.push(name.trim_start_matches("models/").to_owned());
                }
            }
        }
        _ => {
            for entry in value.get("data").and_then(Value::as_array).into_iter().flatten() {
                if let Some(id) = entry.get("id").and_then(Value::as_str) {
                    models.push(id.to_owned());
                } else if let Some(id) = entry.as_str() {
                    models.push(id.to_owned());
                }
            }
        }
    }
    models.sort();
    models.dedup();
    Ok(models)
}

/// Map provider protocol ids for diagnostics.
pub(crate) fn protocol_name(protocol: LlmProtocol) -> &'static str {
    match protocol {
        LlmProtocol::OpenAi => "openai",
        LlmProtocol::Azure => "azure",
        LlmProtocol::Anthropic => "anthropic",
        LlmProtocol::Gemini => "gemini",
        LlmProtocol::Vertex => "vertex",
        LlmProtocol::Bedrock => "bedrock",
        LlmProtocol::Ollama => "ollama",
        LlmProtocol::LocalCli => "local_cli",
    }
}

