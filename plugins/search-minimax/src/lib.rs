//! MiniMax Coding Plan web search provider plugin for `search-core`.

use std::sync::Arc;
use std::time::Instant;

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, execute_with_keys, field_array, field_text, redact_url, status_error,
    truncate_chars, KeyRotator, SearchError, SearchPlugin, SearchProvider,
    SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::{json, Value};

pub const ID: &str = "minimax";
pub const PRIORITY: i32 = 50;
pub const DEFAULT_ENDPOINT: &str = "https://api.minimaxi.com/v1/coding_plan/search";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_keys: Vec<String>,
    pub endpoint: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_keys: search_core::envcfg::keys(&["MINIMAX_API_KEYS", "MINIMAX_API_KEY"]),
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

    fn time_hint(days: u32, chinese: bool) -> &'static str {
        match (days, chinese) {
            (0..=1, true) => "今天",
            (2..=3, true) => "最近三天",
            (4..=7, true) => "最近一周",
            (_, true) => "最近一个月",
            (0..=1, false) => "today",
            (2..=3, false) => "past 3 days",
            (4..=7, false) => "past week",
            (_, false) => "past month",
        }
    }

    fn payload(request: &SearchRequest) -> Value {
        let chinese = request
            .query
            .chars()
            .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch));
        let hint = Self::time_hint(request.days, chinese);
        json!({
            "q": format!("{} {}", request.query, hint),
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
            ("MM-API-Source", "Minimax-MCP"),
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
        let base_resp = value.get("base_resp").unwrap_or(&Value::Null);
        let status_code = base_resp
            .get("status_code")
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))
            })
            .unwrap_or(0);
        if status_code != 0 {
            let message = field_text(base_resp, &["status_msg", "message"])
                .unwrap_or_else(|| format!("status_code {status_code}"));
            return Err(SearchError::Upstream(format!("{ID}: {message}")));
        }

        let mut results = Vec::new();
        for item in field_array(&value, &["organic"]).iter().take(request.limit) {
            let title = field_text(item, &["title"]).unwrap_or_default();
            let url = field_text(item, &["link", "url"]).unwrap_or_default();
            if title.is_empty() && url.is_empty() {
                continue;
            }
            let snippet = field_text(item, &["snippet", "content"]).unwrap_or_default();
            let source = domain_from_url(&url);
            let published_at = field_text(item, &["date", "published_date"]);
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
            display_name: "MiniMax".into(),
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
        assert_eq!(manifest.id, "search.minimax");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest
            .capabilities
            .contains("network.http:api.minimaxi.com"));
        assert_eq!(SearchProvider::descriptor(&plugin).priority, PRIORITY);
    }

    #[test]
    fn payload_appends_chinese_and_english_time_hints() {
        let chinese = Provider::payload(&SearchRequest::new("A股 新闻", 5).with_days(1));
        assert_eq!(chinese["q"], "A股 新闻 今天");
        let english = Provider::payload(&SearchRequest::new("US market news", 5).with_days(7));
        assert_eq!(english["q"], "US market news past week");
        let month = Provider::payload(&SearchRequest::new("US market news", 5).with_days(20));
        assert_eq!(month["q"], "US market news past month");
    }

    #[test]
    fn search_parses_organic_results_and_rotates_keys() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(401, r#"{"base_resp":{"status_code":1004,"status_msg":"bad key"}}"#),
        );
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(
                200,
                r#"{
                    "base_resp": {"status_code": 0},
                    "organic": [{
                        "title": "MiniMax hit",
                        "link": "https://www.example.com/mm",
                        "snippet": "MiniMax snippet",
                        "date": "2026-12-30"
                    }]
                }"#,
            ),
        );
        let plugin = make_plugin(transport, &["bad", "good"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("market", 5)).unwrap();
        assert_eq!(response.provider, "minimax");
        assert_eq!(response.results.len(), 1);
        assert_eq!(response.results[0].title, "MiniMax hit");
        assert_eq!(response.results[0].source, "example.com");
        assert_eq!(response.results[0].published_at.as_deref(), Some("2026-12-30"));
    }

    #[test]
    fn search_reports_base_resp_errors() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("POST {DEFAULT_ENDPOINT}"),
            fixture(200, r#"{"base_resp":{"status_code":1001,"status_msg":"quota"}}"#),
        );
        let plugin = make_plugin(transport, &["key"]);
        let error = SearchProvider::search(&plugin, &SearchRequest::new("q", 5)).unwrap_err();
        assert!(matches!(error, SearchError::Upstream(message) if message.contains("quota")));
    }
}
