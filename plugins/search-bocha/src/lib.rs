//! Bocha web search provider plugin for `search-core`.

use std::sync::Arc;
use std::time::Instant;

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, execute_with_keys, field_array, field_text, redact_url, status_error,
    truncate_chars, KeyRotator, SearchError, SearchPlugin, SearchProvider,
    SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::{json, Value};

pub const ID: &str = "bocha";
pub const PRIORITY: i32 = 10;
pub const DEFAULT_ENDPOINT: &str = "https://api.bocha.cn/v1/web-search";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_keys: Vec<String>,
    pub endpoint: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_keys: search_core::envcfg::keys(&["BOCHA_API_KEYS"]),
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
        let freshness = match request.days {
            0..=1 => "oneDay",
            2..=7 => "oneWeek",
            8..=30 => "oneMonth",
            _ => "oneYear",
        };
        json!({
            "query": request.query,
            "freshness": freshness,
            "summary": true,
            "count": request.limit.min(50),
        })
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
        if response.status != 200 {
            return Err(status_error(ID, response.status, &response.body));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))?;
        let code = value.get("code").and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))
        });
        if code != Some(200) {
            let message = field_text(&value, &["msg", "message"])
                .unwrap_or_else(|| format!("unexpected API code {code:?}"));
            return Err(SearchError::Upstream(format!("{ID}: {message}")));
        }

        let web_pages = value
            .get("data")
            .and_then(|data| data.get("webPages"))
            .unwrap_or(&Value::Null);
        let mut results = Vec::new();
        for item in field_array(web_pages, &["value"]).iter().take(request.limit) {
            let title = field_text(item, &["name", "title"]).unwrap_or_default();
            let url = field_text(item, &["url", "link"]).unwrap_or_default();
            if title.is_empty() && url.is_empty() {
                continue;
            }
            let snippet = field_text(item, &["summary", "snippet"]).unwrap_or_default();
            let source = field_text(item, &["siteName"]).unwrap_or_else(|| domain_from_url(&url));
            let published_at = field_text(item, &["datePublished", "dateLastCrawled"]);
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
            display_name: "Bocha".into(),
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
        assert_eq!(manifest.id, "search.bocha");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest.capabilities.contains("network.http:api.bocha.cn"));
        let descriptor = SearchProvider::descriptor(&plugin);
        assert_eq!(descriptor.id, "bocha");
        assert_eq!(descriptor.priority, PRIORITY);
        assert!(descriptor.configured);
    }

    #[test]
    fn payload_uses_requested_freshness_and_limit() {
        let request = SearchRequest::new("A股 新闻", 8).with_days(1);
        let payload = Provider::payload(&request);
        assert_eq!(payload["query"], "A股 新闻");
        assert_eq!(payload["freshness"], "oneDay");
        assert_eq!(payload["count"], 8);
        assert_eq!(payload["summary"], true);
    }

    #[test]
    fn search_parses_results_and_rotates_failed_keys() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(401, r#"{"message":"bad key"}"#),
        );
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(
                200,
                r#"{
                    "code": 200,
                    "data": {
                        "webPages": {
                            "value": [{
                                "name": "市场新闻",
                                "url": "https://news.example.com/a",
                                "summary": "摘要内容",
                                "siteName": "Example News",
                                "datePublished": "2026-12-30T08:00:00+08:00"
                            }]
                        }
                    }
                }"#,
            ),
        );
        let plugin = make_plugin(transport, &["bad", "good"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("市场", 5)).unwrap();
        assert_eq!(response.provider, "bocha");
        assert_eq!(response.results.len(), 1);
        assert_eq!(response.results[0].title, "市场新闻");
        assert_eq!(response.results[0].snippet, "摘要内容");
        assert_eq!(response.results[0].source, "Example News");
        assert_eq!(response.results[0].url, "https://news.example.com/a");
        assert_eq!(
            response.results[0].published_at.as_deref(),
            Some("2026-12-30T08:00:00+08:00")
        );
    }

    #[test]
    fn search_reports_api_code_errors_and_missing_keys() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(200, r#"{"code":400,"msg":"invalid query"}"#),
        );
        let plugin = make_plugin(transport, &["key"]);
        let error = SearchProvider::search(&plugin, &SearchRequest::new("q", 5)).unwrap_err();
        assert!(matches!(error, SearchError::Upstream(message) if message.contains("invalid query")));

        let unconfigured = make_plugin(Arc::new(FixtureTransport::default()), &[]);
        let error = SearchProvider::search(&unconfigured, &SearchRequest::new("q", 5)).unwrap_err();
        assert!(matches!(error, SearchError::NotConfigured(_)));
    }
}
