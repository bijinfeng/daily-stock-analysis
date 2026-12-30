//! Brave web search provider plugin for `search-core`.

use std::sync::Arc;
use std::time::Instant;

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, execute_with_keys, field_array, field_text, normalize_date, redact_url,
    status_error, truncate_chars, url_with_query, KeyRotator, SearchError, SearchPlugin,
    SearchProvider, SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::Value;

pub const ID: &str = "brave";
pub const PRIORITY: i32 = 30;
pub const DEFAULT_ENDPOINT: &str = "https://api.search.brave.com/res/v1/web/search";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_keys: Vec<String>,
    pub endpoint: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_keys: search_core::envcfg::keys(&["BRAVE_API_KEYS"]),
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

    fn request_url(request: &SearchRequest) -> String {
        let freshness = match request.days {
            0..=1 => "pd",
            2..=7 => "pw",
            8..=30 => "pm",
            _ => "py",
        };
        let count = request.limit.min(20).to_string();
        let params = [
            ("q", request.query.as_str()),
            ("count", count.as_str()),
            ("freshness", freshness),
            ("safesearch", "moderate"),
        ];
        url_with_query(&DEFAULT_ENDPOINT, &params)
    }

    fn search_once(
        &self,
        key: &str,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        let started = Instant::now();
        let url = Self::request_url(request);
        let headers = [
            ("X-Subscription-Token", key),
            ("Accept", "application/json"),
        ];
        let response = self
            .transport
            .send_with_headers("GET", &url, &headers, None)
            .map_err(SearchError::Transport)?;
        if response.status != 200 {
            return Err(status_error(ID, response.status, &response.body));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))?;
        let web = value.get("web").unwrap_or(&Value::Null);
        let mut results = Vec::new();
        for item in field_array(web, &["results"]).iter().take(request.limit) {
            let title = field_text(item, &["title"]).unwrap_or_default();
            let url = field_text(item, &["url"]).unwrap_or_default();
            if title.is_empty() && url.is_empty() {
                continue;
            }
            let snippet = field_text(item, &["description", "snippet"]).unwrap_or_default();
            let source = domain_from_url(&url);
            let published_at =
                normalize_date(field_text(item, &["age", "page_age", "published_date"]));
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
            display_name: "Brave".into(),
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
        assert_eq!(manifest.id, "search.brave");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest.capabilities.contains("network.http:api.search.brave.com"));
        assert_eq!(SearchProvider::descriptor(&plugin).priority, PRIORITY);
    }

    #[test]
    fn request_url_encodes_query_and_freshness() {
        let url = Provider::request_url(&SearchRequest::new("A股 新闻", 8).with_days(1));
        assert_eq!(
            url,
            "https://api.search.brave.com/res/v1/web/search?q=A%E8%82%A1%20%E6%96%B0%E9%97%BB&count=8&freshness=pd&safesearch=moderate"
        );
    }

    #[test]
    fn search_parses_results_and_rotates_failed_keys() {
        let transport = Arc::new(FixtureTransport::default());
        let url = Provider::request_url(&SearchRequest::new("market", 5));
        transport.add(format!("GET {url}"), fixture(401, r#"{"error":"bad key"}"#));
        transport.add(
            format!("GET {url}"),
            fixture(
                200,
                r#"{
                    "web": {
                        "results": [{
                            "title": "Brave hit",
                            "url": "https://www.example.com/news",
                            "description": "Brave snippet",
                            "page_age": "2026-12-30T09:00:00Z"
                        }]
                    }
                }"#,
            ),
        );
        let plugin = make_plugin(transport, &["bad", "good"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("market", 5)).unwrap();
        assert_eq!(response.provider, "brave");
        assert_eq!(response.results.len(), 1);
        assert_eq!(response.results[0].title, "Brave hit");
        assert_eq!(response.results[0].source, "example.com");
        assert_eq!(response.results[0].published_at.as_deref(), Some("2026-12-30"));
    }

    #[test]
    fn search_reports_http_errors() {
        let transport = Arc::new(FixtureTransport::default());
        let url = Provider::request_url(&SearchRequest::new("market", 5));
        transport.add(format!("GET {url}"), fixture(429, "rate limited"));
        let plugin = make_plugin(transport, &["key"]);
        let error = SearchProvider::search(&plugin, &SearchRequest::new("market", 5)).unwrap_err();
        assert!(matches!(error, SearchError::RateLimited(_)));
    }
}
