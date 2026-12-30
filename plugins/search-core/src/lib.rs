//! Search domain kernel: provider contract, result evidence types, multi-key
//! rotation helpers and fallback routing across enabled providers.
//!
//! Core knows no vendor API. Each `search-<provider>` plugin builds one
//! [`SearchProvider`] with its manifest, credentials and wire format; the host
//! keeps the plugins toggleable and the registry routes searches across the
//! enabled providers in priority order.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Search contract
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

impl SearchResult {
    pub fn new(
        title: impl Into<String>,
        url: impl Into<String>,
        snippet: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            url: url.into(),
            snippet: snippet.into(),
            source: source.into(),
            published_at: None,
            provider: None,
        }
    }

    pub fn with_published_at(mut self, value: Option<String>) -> Self {
        self.published_at = value
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        self
    }

    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }
}

fn default_limit() -> usize {
    5
}

fn default_days() -> u32 {
    7
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default = "default_days")]
    pub days: u32,
    #[serde(default)]
    pub topic: Option<String>,
}

impl SearchRequest {
    pub fn new(query: impl Into<String>, limit: usize) -> Self {
        Self {
            query: query.into(),
            limit: limit.clamp(1, 50),
            days: default_days(),
            topic: None,
        }
    }

    pub fn with_days(mut self, days: u32) -> Self {
        self.days = days.max(1);
        self
    }

    pub fn with_topic(mut self, topic: Option<String>) -> Self {
        self.topic = topic
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self
    }

    pub fn normalized(&self) -> Self {
        Self {
            query: self.query.trim().to_owned(),
            limit: self.limit.clamp(1, 50),
            days: self.days.max(1),
            topic: self
                .topic
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub query: String,
    pub provider: String,
    #[serde(default)]
    pub results: Vec<SearchResult>,
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub latency_ms: u64,
}

impl SearchResponse {
    pub fn ok(query: impl Into<String>, provider: impl Into<String>, results: Vec<SearchResult>) -> Self {
        Self {
            query: query.into(),
            provider: provider.into(),
            results,
            success: true,
            error: None,
            latency_ms: 0,
        }
    }

    pub fn failed(query: impl Into<String>, provider: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            provider: provider.into(),
            results: Vec::new(),
            success: false,
            error: Some(error.into()),
            latency_ms: 0,
        }
    }

    pub fn with_latency(mut self, started: Instant) -> Self {
        self.latency_ms = started.elapsed().as_millis() as u64;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchProviderDescriptor {
    pub id: String,
    pub plugin_id: String,
    pub display_name: String,
    pub configured: bool,
    pub enabled: bool,
    pub requires_key: bool,
    pub priority: i32,
    /// Host-only endpoint label; credentials embedded in URLs are stripped.
    pub endpoint: String,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum SearchError {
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
    #[error("no enabled and configured search provider")]
    NoProvider,
}

impl SearchError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotConfigured(_) => "not_configured",
            Self::Unauthorized(_) => "unauthorized",
            Self::RateLimited(_) => "rate_limited",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Upstream(_) => "upstream_error",
            Self::Transport(_) => "transport_error",
            Self::InvalidResponse(_) => "invalid_response",
            Self::NoProvider => "no_provider",
        }
    }

    /// Whether trying the next API key or the next provider may succeed.
    pub fn retryable(&self) -> bool {
        !matches!(self, Self::InvalidRequest(_))
    }
}

pub fn status_error(provider: &str, status: u16, body: &str) -> SearchError {
    let snippet = truncate_chars(body.trim(), 200);
    let message = if snippet.is_empty() {
        format!("{provider}: HTTP {status}")
    } else {
        format!("{provider}: HTTP {status}: {snippet}")
    };
    match status {
        401 | 403 => SearchError::Unauthorized(message),
        429 => SearchError::RateLimited(message),
        400 | 422 => SearchError::InvalidRequest(message),
        _ => SearchError::Upstream(message),
    }
}

// ---------------------------------------------------------------------------
// Provider trait
// ---------------------------------------------------------------------------

pub trait SearchProvider: Send + Sync {
    fn descriptor(&self) -> SearchProviderDescriptor;
    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError>;

    fn capabilities(&self) -> Vec<String> {
        let descriptor = self.descriptor();
        let host = domain_from_url(&descriptor.endpoint);
        if descriptor.endpoint.starts_with("http") && host != "unknown" {
            vec![format!("network.http:{host}")]
        } else {
            vec!["network.http".to_owned()]
        }
    }
}

/// Wraps a provider as a compiled-in plugin with the standard search manifest.
/// Provider crates only implement [`SearchProvider`].
#[derive(Clone)]
pub struct SearchPlugin<P> {
    manifest: PluginManifest,
    provider: P,
}

impl<P: SearchProvider> SearchPlugin<P> {
    pub fn new(provider: P) -> Self {
        let descriptor = provider.descriptor();
        let mut builder = PluginManifest::builder(format!("search.{}", descriptor.id))
            .name(descriptor.display_name)
            .description("Search provider for search-core")
            .requires("search-core@^0.1")
            .provides("search.provider")
            .default_enabled(descriptor.enabled);
        for capability in provider.capabilities() {
            builder = builder.capability(capability);
        }
        Self {
            manifest: builder.build(),
            provider,
        }
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }
}

#[async_trait]
impl<P: SearchProvider + 'static> Plugin for SearchPlugin<P> {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

impl<P: SearchProvider> SearchProvider for SearchPlugin<P> {
    fn descriptor(&self) -> SearchProviderDescriptor {
        self.provider.descriptor()
    }

    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        self.provider.search(request)
    }
}

// ---------------------------------------------------------------------------
// Registry and fallback routing
// ---------------------------------------------------------------------------

struct RegistryEntry {
    provider: Arc<dyn SearchProvider>,
    enabled: bool,
}

#[derive(Default)]
struct RegistryState {
    entries: Vec<RegistryEntry>,
    priority: Vec<String>,
}

#[derive(Clone, Default)]
pub struct SearchRegistry {
    state: Arc<RwLock<RegistryState>>,
}

impl SearchRegistry {
    pub fn register(&self, provider: Arc<dyn SearchProvider>) {
        let mut state = self.state.write().expect("search registry poisoned");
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
        let mut state = self.state.write().expect("search registry poisoned");
        state.priority = ids.into_iter().map(Into::into).collect();
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) {
        let normalized = id.strip_prefix("search.").unwrap_or(id);
        let mut state = self.state.write().expect("search registry poisoned");
        for entry in &mut state.entries {
            let provider_id = entry.provider.descriptor().id;
            if provider_id == normalized || provider_id == id {
                entry.enabled = enabled;
            }
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        let normalized = id.strip_prefix("search.").unwrap_or(id);
        let state = self.state.read().expect("search registry poisoned");
        state
            .entries
            .iter()
            .find(|entry| entry.provider.descriptor().id == normalized)
            .map(|entry| entry.enabled)
            .unwrap_or(false)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn SearchProvider>> {
        let normalized = id.strip_prefix("search.").unwrap_or(id);
        let state = self.state.read().expect("search registry poisoned");
        state
            .entries
            .iter()
            .find(|entry| entry.provider.descriptor().id == normalized)
            .map(|entry| entry.provider.clone())
    }

    pub fn descriptors(&self) -> Vec<SearchProviderDescriptor> {
        let state = self.state.read().expect("search registry poisoned");
        let mut out: Vec<SearchProviderDescriptor> = state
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
            rank(&a.id)
                .cmp(&rank(&b.id))
                .then_with(|| a.priority.cmp(&b.priority))
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn ids(&self) -> Vec<String> {
        self.descriptors().into_iter().map(|item| item.id).collect()
    }

    pub fn candidates(&self, preferred: Option<&str>) -> Vec<Arc<dyn SearchProvider>> {
        let state = self.state.read().expect("search registry poisoned");
        let preferred = preferred
            .map(|id| id.strip_prefix("search.").unwrap_or(id).to_owned());
        let mut entries: Vec<&RegistryEntry> = state
            .entries
            .iter()
            .filter(|entry| entry.enabled && entry.provider.descriptor().configured)
            .collect();
        entries.sort_by_key(|entry| {
            let descriptor = entry.provider.descriptor();
            let priority_rank = state
                .priority
                .iter()
                .position(|candidate| candidate == &descriptor.id)
                .unwrap_or(usize::MAX);
            let preferred_rank = if preferred.as_deref() == Some(descriptor.id.as_str()) {
                0
            } else {
                1
            };
            (preferred_rank, priority_rank, descriptor.priority, descriptor.id)
        });
        entries
            .into_iter()
            .map(|entry| entry.provider.clone())
            .collect()
    }

    pub fn route(&self, preferred: Option<&str>) -> Vec<SearchProviderDescriptor> {
        self.candidates(preferred)
            .into_iter()
            .map(|provider| provider.descriptor())
            .collect()
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<SearchResponse, SearchError> {
        self.search_with(None, &SearchRequest::new(query, limit))
    }

    pub fn search_with(
        &self,
        preferred: Option<&str>,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        let request = request.normalized();
        if request.query.is_empty() {
            return Err(SearchError::InvalidRequest("search query must not be empty".into()));
        }
        let candidates = self.candidates(preferred);
        if candidates.is_empty() {
            return Err(SearchError::NoProvider);
        }
        let mut last_error = None;
        for provider in candidates {
            match provider.search(&request) {
                Ok(response) if response.success => return Ok(response),
                Ok(response) => {
                    last_error = Some(SearchError::Upstream(
                        response
                            .error
                            .unwrap_or_else(|| "search provider reported failure".into()),
                    ));
                }
                Err(error) => {
                    let retry = error.retryable();
                    last_error = Some(error);
                    if !retry {
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or(SearchError::NoProvider))
    }
}

// ---------------------------------------------------------------------------
// Kernel plugin
// ---------------------------------------------------------------------------

pub struct SearchCore {
    manifest: PluginManifest,
    pub registry: SearchRegistry,
}

impl Default for SearchCore {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchCore {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builder("search-core")
                .name("Search Core")
                .description("Search providers, evidence results, multi-key routing and fallback")
                .provides("search.registry")
                .capability("network.http")
                .build(),
            registry: SearchRegistry::default(),
        }
    }

    pub fn registry(&self) -> SearchRegistry {
        self.registry.clone()
    }
}

#[async_trait]
impl Plugin for SearchCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Shared provider helpers
// ---------------------------------------------------------------------------

/// Rotating cursor for multi-key providers.
#[derive(Default)]
pub struct KeyRotator {
    cursor: AtomicUsize,
}

impl KeyRotator {
    pub fn order(&self, keys: &[String]) -> Vec<String> {
        if keys.is_empty() {
            return Vec::new();
        }
        let start = self.cursor.fetch_add(1, Ordering::Relaxed) % keys.len();
        keys[start..]
            .iter()
            .chain(keys[..start].iter())
            .cloned()
            .collect()
    }
}

/// Runs a keyed provider call with rotation and fallback across all configured
/// keys. Invalid requests are not retried; auth, rate-limit and upstream
/// failures move on to the next key.
pub fn execute_with_keys<F>(
    provider: &str,
    keys: &[String],
    rotator: &KeyRotator,
    mut call: F,
) -> Result<SearchResponse, SearchError>
where
    F: FnMut(&str) -> Result<SearchResponse, SearchError>,
{
    if keys.is_empty() {
        return Err(SearchError::NotConfigured(provider.to_owned()));
    }
    let mut last_error = None;
    for key in rotator.order(keys) {
        match call(&key) {
            Ok(response) if response.success => return Ok(response),
            Ok(response) => {
                last_error = Some(SearchError::Upstream(
                    response
                        .error
                        .unwrap_or_else(|| "search provider reported failure".into()),
                ));
            }
            Err(error) => {
                let retry = error.retryable();
                last_error = Some(error);
                if !retry {
                    break;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| SearchError::NotConfigured(provider.to_owned())))
}

pub fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

pub fn query_string(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn url_with_query(base: &str, params: &[(&str, &str)]) -> String {
    let separator = if base.contains('?') { '&' } else { '?' };
    format!("{base}{separator}{}", query_string(params))
}

pub fn value_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

pub fn field_text(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| value_text(value.get(*key)))
}

pub fn field_array<'a>(value: &'a Value, keys: &[&str]) -> &'a [Value] {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_array))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub fn normalize_date(raw: Option<String>) -> Option<String> {
    let raw = raw?.trim().to_owned();
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes.len() > 10
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
    {
        return Some(raw.chars().take(10).collect());
    }
    Some(raw)
}

pub fn domain_from_url(url: &str) -> String {
    let rest = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    let host = host.rsplit_once('@').map(|(_, host)| host).unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        "unknown".to_owned()
    } else {
        host.to_owned()
    }
}

pub fn redact_url(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => match rest.split_once('@') {
            Some((_, host)) => format!("{scheme}://{host}"),
            None => url.to_owned(),
        },
        None => url.to_owned(),
    }
}

pub fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    value.chars().take(max).collect()
}

/// Environment-variable helpers shared by every `search-<provider>` plugin.
/// Variable names mirror the original Python application's `.env`.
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

    pub fn list(name: &str) -> Vec<String> {
        env(name).map(|raw| comma_list(&raw)).unwrap_or_default()
    }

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

    pub fn parse_bool(raw: Option<String>) -> bool {
        raw.map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stub {
        id: &'static str,
        priority: i32,
        configured: bool,
        result: Result<SearchResponse, SearchError>,
    }

    impl SearchProvider for Stub {
        fn descriptor(&self) -> SearchProviderDescriptor {
            SearchProviderDescriptor {
                id: self.id.into(),
                plugin_id: format!("search.{}", self.id),
                display_name: self.id.into(),
                configured: self.configured,
                enabled: true,
                requires_key: true,
                priority: self.priority,
                endpoint: "https://example.test".into(),
            }
        }

        fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
            match &self.result {
                Ok(response) => Ok(SearchResponse::ok(
                    request.query.clone(),
                    self.id,
                    response.results.clone(),
                )),
                Err(error) => Err(error.clone()),
            }
        }
    }

    #[test]
    fn registry_routes_in_priority_order_and_falls_back() {
        let registry = SearchRegistry::default();
        registry.register(Arc::new(Stub {
            id: "failing",
            priority: 1,
            configured: true,
            result: Err(SearchError::Upstream("boom".into())),
        }));
        registry.register(Arc::new(Stub {
            id: "working",
            priority: 2,
            configured: true,
            result: Ok(SearchResponse::ok(
                "q",
                "working",
                vec![SearchResult::new("t", "https://example.test", "s", "example.test")],
            )),
        }));
        registry.register(Arc::new(Stub {
            id: "disabled",
            priority: 0,
            configured: true,
            result: Ok(SearchResponse::ok("q", "disabled", vec![])),
        }));
        registry.set_enabled("search.disabled", false);
        assert_eq!(registry.ids().len(), 3);
        let response = registry.search("hello", 3).unwrap();
        assert_eq!(response.provider, "working");
        assert_eq!(response.results.len(), 1);
        assert_eq!(registry.descriptors()[0].id, "disabled");
        assert!(!registry.descriptors()[0].enabled);
    }

    #[test]
    fn registry_reports_no_provider_when_unconfigured() {
        let registry = SearchRegistry::default();
        registry.register(Arc::new(Stub {
            id: "empty",
            priority: 1,
            configured: false,
            result: Ok(SearchResponse::ok("q", "empty", vec![])),
        }));
        assert_eq!(registry.search("q", 5).unwrap_err(), SearchError::NoProvider);
    }

    #[test]
    fn helpers_extract_domain_and_rotate_keys() {
        assert_eq!(domain_from_url("https://www.example.com/a/b?x=1"), "example.com");
        assert_eq!(domain_from_url("https://user:pw@api.test:8443/x"), "api.test");
        let rotator = KeyRotator::default();
        let keys = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(rotator.order(&keys), vec!["a", "b"]);
        assert_eq!(rotator.order(&keys), vec!["b", "a"]);
        assert_eq!(truncate_chars("abcdef", 3), "abc");
        assert_eq!(encode_component("A股 news"), "A%E8%82%A1%20news");
        assert_eq!(
            url_with_query("https://example.test/search", &[("q", "a b"), ("format", "json")]),
            "https://example.test/search?q=a%20b&format=json"
        );
        assert_eq!(normalize_date(Some("2026-12-30T08:00:00Z".into())), Some("2026-12-30".into()));
        assert_eq!(normalize_date(Some("2 hours ago".into())), Some("2 hours ago".into()));
    }

    #[test]
    fn key_execution_falls_back_to_next_key() {
        let rotator = KeyRotator::default();
        let keys = vec!["first".to_owned(), "second".to_owned()];
        let mut seen = Vec::new();
        let response = execute_with_keys("test", &keys, &rotator, |key| {
            seen.push(key.to_owned());
            if key == "first" {
                Err(SearchError::Unauthorized("bad key".into()))
            } else {
                Ok(SearchResponse::ok("q", "test", vec![]))
            }
        })
        .unwrap();
        assert_eq!(seen, vec!["first", "second"]);
        assert!(response.success);
    }

    #[test]
    fn request_normalization_clamps_limits() {
        let request = SearchRequest {
            query: "  hello  ".into(),
            limit: 0,
            days: 0,
            topic: Some(" news ".into()),
        }
        .normalized();
        assert_eq!(request.query, "hello");
        assert_eq!(request.limit, 1);
        assert_eq!(request.days, 1);
        assert_eq!(request.topic.as_deref(), Some("news"));
    }
}
