//! Tavily AI search provider plugin for `search-core`.

use std::sync::Arc;
use std::time::Instant;

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, execute_with_keys, field_array, field_text, redact_url, status_error,
    truncate_chars, KeyRotator, SearchError, SearchPlugin, SearchProvider,
    SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::{json, Value};

pub const ID: &str = "tavily";
pub const PRIORITY: i32 = 20;
pub const DEFAULT_ENDPOINT: &str = "https://api.tavily.com/search";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_keys: Vec<String>,
    pub endpoint: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_keys: search_core::envcfg::keys(&["TAVILY_API_KEYS"]),
            endpoint: DEFAULT_ENDPOINT.to_owned(),
        }
    }
}

pub fn config() -> Config {
    Config::from_env()
}

pub fn build(transport: Arc<dyn HttpClient>) -> SearchPlugin<Provider> {
    build_with_config(config(), transport)
}

pub fn build_with_config(
    config: Config,
    transport: Arc<dyn HttpClient>,
) -> SearchPlugin<Provider> {
    SearchPlugin::new(Provider::new(config, transport))
}

#[derive(Clone)]
pub struct Provider {
    config: Config,
    transport: Arc<dyn HttpClient>,
    keys: Arc<KeyRotator>,
}

impl Provider {
    pub fn new(config: Config, transport: Arc<dyn HttpClient>) -> Self {
        Self {
            config,
            transport,
            keys: Arc::new(KeyRotator::default()),
        }
    }

    fn payload(request: &SearchRequest) -> Value {
        let mut payload = json!({
            "query": request.query,
            "search_depth": "basic",
            "max_results": request.limit,
            "include_answer": false,
            "include_raw_content": false,
            "days": request.days,
        });
        if let Some(topic) = &request.topic {
            payload["topic"] = json!(topic);
        }
        payload
    }

    fn search_once(
        &self,
        key: &str,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        let started = Instant::now();
        let body = Self::payload(request).to_string();
        let authorization = format!("Bearer {key}");
        let headers = [
            ("Authorization", authorization.as_str()),
            ("Content-Type", "application/json"),
        ];
        let response = self
            .transport
            .send_with_headers("POST", &self.config.endpoint, &headers, Some(&body))
            .map_err(SearchError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(status_error(ID, response.status, &response.body));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))?;
        if value.get("results").and_then(Value::as_array).is_none() {
            if let Some(error) = field_text(&value, &["error", "detail", "message"]) {
                return Err(SearchError::Upstream(format!("{ID}: {error}")));
            }
        }
        let mut results = Vec::new();
        for item in field_array(&value, &["results"]).iter().take(request.limit) {
            let title = field_text(item, &["title"]).unwrap_or_default();
            let url = field_text(item, &["url", "link"]).unwrap_or_default();
            if title.is_empty() && url.is_empty() {
                continue;
            }
            let snippet = field_text(item, &["content", "snippet"]).unwrap_or_default();
            let source = domain_from_url(&url);
            let published_at = field_text(item, &["published_date", "publishedDate", "date"]);
            results.push(
                SearchResult::new(title, url, truncate_chars(&snippet, 500), source)
                    .with_published_at(published_at)
                    .with_provider(ID),
            );
        }
        Ok(SearchResponse::ok(&request.query, ID, results).with_latency(started))
    }
}

impl SearchProvider for Provider {
    fn descriptor(&self) -> SearchProviderDescriptor {
        SearchProviderDescriptor {
            id: ID.into(),
            plugin_id: format!("search.{ID}"),
            display_name: "Tavily".into(),
            configured: !self.config.api_keys.is_empty(),
            enabled: true,
            requires_key: true,
            priority: PRIORITY,
            endpoint: redact_url(&self.config.endpoint),
        }
    }

    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        let request = request.normalized();
        if request.query.is_empty() {
            return Err(SearchError::InvalidRequest(
                "search query must not be empty".into(),
            ));
        }
        execute_with_keys(ID, &self.config.api_keys, &self.keys, |key| {
            self.search_once(key, &request)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use std::collections::HashMap;

    fn fixture(status: u16, body: &str) -> FixtureResponse {
        FixtureResponse {
            status,
            headers: HashMap::new(),
            body: body.to_owned(),
        }
    }

    fn make_plugin(transport: Arc<FixtureTransport>, keys: &[&str]) -> SearchPlugin<Provider> {
        build_with_config(
            Config {
                api_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
                endpoint: DEFAULT_ENDPOINT.to_owned(),
            },
            transport,
        )
    }

    #[test]
    fn manifest_is_scoped_to_search_core() {
        let plugin = make_plugin(Arc::new(FixtureTransport::default()), &["key"]);
        let manifest = dsa_plugin_api::Plugin::manifest(&plugin);
        assert_eq!(manifest.id, "search.tavily");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest.capabilities.contains("network.http:api.tavily.com"));
        let descriptor = SearchProvider::descriptor(&plugin);
        assert_eq!(descriptor.id, "tavily");
        assert_eq!(descriptor.priority, PRIORITY);
    }

    #[test]
    fn payload_includes_days_and_optional_topic() {
        let request = SearchRequest::new("market news", 3)
            .with_days(14)
            .with_topic(Some("news".into()));
        let payload = Provider::payload(&request);
        assert_eq!(payload["query"], "market news");
        assert_eq!(payload["search_depth"], "basic");
        assert_eq!(payload["max_results"], 3);
        assert_eq!(payload["days"], 14);
        assert_eq!(payload["topic"], "news");
        assert_eq!(payload["include_answer"], false);
        assert_eq!(payload["include_raw_content"], false);
    }

    #[test]
    fn search_parses_results_and_rotates_failed_keys() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(429, r#"{"detail":"rate limited"}"#),
        );
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(
                200,
                r#"{
                    "results": [{
                        "title": "Tavily hit",
                        "url": "https://www.example.com/story",
                        "content": "A useful snippet",
                        "published_date": "2026-12-30"
                    }]
                }"#,
            ),
        );
        let plugin = make_plugin(transport, &["limited", "good"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("story", 5)).unwrap();
        assert_eq!(response.provider, "tavily");
        assert_eq!(response.results.len(), 1);
        assert_eq!(response.results[0].title, "Tavily hit");
        assert_eq!(response.results[0].source, "example.com");
        assert_eq!(response.results[0].published_at.as_deref(), Some("2026-12-30"));
    }

    #[test]
    fn search_reports_upstream_error_payload() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(200, r#"{"error":"invalid api key"}"#),
        );
        let plugin = make_plugin(transport, &["key"]);
        let error = SearchProvider::search(&plugin, &SearchRequest::new("q", 5)).unwrap_err();
        assert!(matches!(error, SearchError::Upstream(message) if message.contains("invalid api key")));
    }
}
