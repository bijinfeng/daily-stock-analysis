//! SearXNG search provider plugin for `search-core`.

use std::cmp::Ordering;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, field_array, field_text, normalize_date, redact_url, status_error,
    truncate_chars, url_with_query, SearchError, SearchPlugin, SearchProvider,
    SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::Value;

pub const ID: &str = "searxng";
pub const PRIORITY: i32 = 60;
pub const PUBLIC_INSTANCES_URL: &str = "https://searx.space/data/instances.json";
const PUBLIC_INSTANCE_TTL: Duration = Duration::from_secs(3600);
const PUBLIC_INSTANCE_POOL_LIMIT: usize = 20;
const PUBLIC_INSTANCE_MAX_ATTEMPTS: usize = 3;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/91.0.4472.124 Safari/537.36";

#[derive(Debug, Clone)]
pub struct Config {
    pub base_urls: Vec<String>,
    pub public_instances_enabled: bool,
    pub public_instances_url: String,
}

impl Config {
    pub fn from_env() -> Self {
        let base_urls = search_core::envcfg::list("SEARXNG_BASE_URLS")
            .into_iter()
            .filter(|url| valid_base_url(url))
            .map(|url| url.trim_end_matches('/').to_owned())
            .collect();
        let public_instances_enabled = search_core::envcfg::parse_bool(
            search_core::envcfg::env("SEARXNG_PUBLIC_INSTANCES_ENABLED"),
        );
        Self {
            base_urls,
            public_instances_enabled,
            public_instances_url: PUBLIC_INSTANCES_URL.to_owned(),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.base_urls.is_empty() || self.public_instances_enabled
    }
}

fn valid_base_url(url: &str) -> bool {
    let lowered = url.trim().to_ascii_lowercase();
    (lowered.starts_with("http://") || lowered.starts_with("https://"))
        && domain_from_url(url.trim()) != "unknown"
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
    cursor: Arc<AtomicUsize>,
    public_cache: Arc<Mutex<Option<(Instant, Vec<String>)>>>,
}

impl Provider {
    pub fn new(config: Config, transport: Arc<dyn HttpClient>) -> Self {
        Self {
            config,
            transport,
            cursor: Arc::new(AtomicUsize::new(0)),
            public_cache: Arc::new(Mutex::new(None)),
        }
    }

    fn request_url(base_url: &str, request: &SearchRequest) -> String {
        let base = base_url.trim_end_matches('/');
        let search_url = if base.ends_with("/search") {
            base.to_owned()
        } else {
            format!("{base}/search")
        };
        let time_range = match request.days {
            0..=1 => "day",
            2..=7 => "week",
            8..=30 => "month",
            _ => "year",
        };
        let params = [
            ("q", request.query.as_str()),
            ("format", "json"),
            ("time_range", time_range),
            ("pageno", "1"),
        ];
        url_with_query(&search_url, &params)
    }

    fn rotate_candidates(&self, pool: &[String], max_attempts: usize) -> Vec<String> {
        if pool.is_empty() || max_attempts == 0 {
            return Vec::new();
        }
        let start = self
            .cursor
            .fetch_add(1, AtomicOrdering::Relaxed)
            % pool.len();
        let mut ordered = Vec::with_capacity(pool.len());
        ordered.extend_from_slice(&pool[start..]);
        ordered.extend_from_slice(&pool[..start]);
        ordered.truncate(max_attempts.min(pool.len()));
        ordered
    }

    fn extract_public_instances(payload: &Value) -> Vec<String> {
        let Some(instances) = payload.get("instances").and_then(Value::as_object) else {
            return Vec::new();
        };
        let mut ranked: Vec<(f64, f64, String)> = Vec::new();
        for (raw_url, item) in instances {
            if item.get("network_type").and_then(Value::as_str) != Some("normal") {
                continue;
            }
            let status = item
                .get("http")
                .and_then(|http| http.get("status_code"))
                .and_then(Value::as_i64);
            if status != Some(200) {
                continue;
            }
            let timing = item.get("timing").and_then(|timing| timing.get("search"));
            let uptime = timing
                .and_then(|search| search.get("success_percentage"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if uptime <= 0.0 {
                continue;
            }
            let latency = timing
                .and_then(|search| search.get("all"))
                .and_then(|all| all.get("mean").or_else(|| all.get("median")))
                .and_then(Value::as_f64)
                .unwrap_or(f64::INFINITY);
            ranked.push((uptime, latency, raw_url.trim_end_matches('/').to_owned()));
        }
        ranked.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(Ordering::Equal))
                .then_with(|| a.2.cmp(&b.2))
        });
        ranked
            .into_iter()
            .take(PUBLIC_INSTANCE_POOL_LIMIT)
            .map(|(_, _, url)| url)
            .collect()
    }

    fn public_instances(&self) -> Result<Vec<String>, SearchError> {
        {
            let cache = self.public_cache.lock().expect("searxng cache poisoned");
            if let Some((fetched_at, urls)) = cache.as_ref() {
                if fetched_at.elapsed() < PUBLIC_INSTANCE_TTL && !urls.is_empty() {
                    return Ok(urls.clone());
                }
            }
        }
        let headers = [("Accept", "application/json")];
        let response = self
            .transport
            .send_with_headers("GET", &self.config.public_instances_url, &headers, None)
            .map_err(SearchError::Transport)?;
        if response.status != 200 {
            return Err(status_error(
                ID,
                response.status,
                &response.body,
            ));
        }
        let payload: Value = serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))?;
        let urls = Self::extract_public_instances(&payload);
        if urls.is_empty() {
            return Err(SearchError::Upstream(format!(
                "{ID}: no available public instances"
            )));
        }
        *self.public_cache.lock().expect("searxng cache poisoned") =
            Some((Instant::now(), urls.clone()));
        Ok(urls)
    }

    fn search_instance(
        &self,
        base_url: &str,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        let started = Instant::now();
        let url = Self::request_url(base_url, request);
        let headers = [("User-Agent", USER_AGENT), ("Accept", "application/json")];
        let response = self
            .transport
            .send_with_headers("GET", &url, &headers, None)
            .map_err(SearchError::Transport)?;
        if response.status != 200 {
            let error = status_error(ID, response.status, &response.body);
            if response.status == 403 {
                return Err(match error {
                    SearchError::Unauthorized(message) => SearchError::Unauthorized(format!(
                        "{message}; SearXNG JSON output may be disabled"
                    )),
                    other => other,
                });
            }
            return Err(error);
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))?;
        if !value.is_object() {
            return Err(SearchError::InvalidResponse(format!(
                "{ID}: response must be a JSON object"
            )));
        }
        let has_error = match value.get("error") {
            Some(Value::Bool(flag)) => *flag,
            Some(Value::String(text)) => !text.trim().is_empty(),
            Some(Value::Null) | None => false,
            Some(_) => true,
        };
        if has_error {
            let message = field_text(&value, &["error"]).unwrap_or_else(|| "search error".into());
            return Err(SearchError::Upstream(format!("{ID}: {message}")));
        }
        let raw = value
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| SearchError::InvalidResponse(format!("{ID}: missing results list")))?;
        let mut results = Vec::new();
        for item in raw.iter().take(request.limit) {
            let url = field_text(item, &["url", "link"]).unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let title = field_text(item, &["title"]).unwrap_or_default();
            let snippet = field_text(item, &["content", "description"]).unwrap_or_default();
            let source = domain_from_url(&url);
            let published_at = normalize_date(field_text(
                item,
                &["publishedDate", "published_date", "published_at"],
            ));
            results.push(
                SearchResult::new(title, url, truncate_chars(&snippet, 500), source)
                    .with_published_at(published_at)
                    .with_provider(ID),
            );
        }
        let unresponsive = value.get("unresponsive_engines").is_some_and(|value| match value {
            Value::Array(items) => !items.is_empty(),
            Value::Object(items) => !items.is_empty(),
            Value::String(text) => !text.trim().is_empty(),
            Value::Bool(flag) => *flag,
            _ => false,
        });
        if results.is_empty() && (!raw.is_empty() || unresponsive) {
            return Err(SearchError::Upstream(format!(
                "{ID}: incomplete results from instance"
            )));
        }
        Ok(SearchResponse::ok(&request.query, ID, results).with_latency(started))
    }
}

impl SearchProvider for Provider {
    fn descriptor(&self) -> SearchProviderDescriptor {
        let endpoint = self
            .config
            .base_urls
            .first()
            .map(|url| redact_url(url))
            .unwrap_or_else(|| {
                if self.config.public_instances_enabled {
                    PUBLIC_INSTANCES_URL.to_owned()
                } else {
                    String::new()
                }
            });
        SearchProviderDescriptor {
            id: ID.into(),
            plugin_id: format!("search.{ID}"),
            display_name: "SearXNG".into(),
            configured: self.config.is_configured(),
            enabled: true,
            requires_key: false,
            priority: PRIORITY,
            endpoint,
        }
    }

    fn capabilities(&self) -> Vec<String> {
        vec!["network.http".to_owned()]
    }

    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        let request = request.normalized();
        if request.query.is_empty() {
            return Err(SearchError::InvalidRequest(
                "search query must not be empty".into(),
            ));
        }
        if !self.config.is_configured() {
            return Err(SearchError::NotConfigured(ID.into()));
        }
        let candidates = if !self.config.base_urls.is_empty() {
            self.rotate_candidates(&self.config.base_urls, self.config.base_urls.len())
        } else {
            let pool = self.public_instances()?;
            self.rotate_candidates(&pool, PUBLIC_INSTANCE_MAX_ATTEMPTS)
        };
        if candidates.is_empty() {
            return Err(SearchError::Upstream(format!(
                "{ID}: no available instances"
            )));
        }
        let mut errors = Vec::new();
        let mut last_error = None;
        for base_url in &candidates {
            match self.search_instance(base_url, &request) {
                Ok(response) => return Ok(response),
                Err(error) => {
                    errors.push(format!("{base_url}: {error}"));
                    last_error = Some(error);
                }
            }
        }
        if candidates.len() == 1 {
            return Err(last_error.unwrap_or_else(|| SearchError::Upstream(format!("{ID}: failed"))));
        }
        Err(SearchError::Upstream(format!(
            "{ID}: {}",
            errors.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
        )))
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

    fn config(base_urls: &[&str], public: bool) -> Config {
        Config {
            base_urls: base_urls.iter().map(|url| (*url).to_owned()).collect(),
            public_instances_enabled: public,
            public_instances_url: PUBLIC_INSTANCES_URL.to_owned(),
        }
    }

    fn make_plugin(transport: Arc<FixtureTransport>, config: Config) -> SearchPlugin<Provider> {
        build_with_config(config, transport)
    }

    #[test]
    fn manifest_is_scoped_to_search_core() {
        let plugin = make_plugin(
            Arc::new(FixtureTransport::default()),
            config(&["https://search.example.test"], false),
        );
        let manifest = dsa_plugin_api::Plugin::manifest(&plugin);
        assert_eq!(manifest.id, "search.searxng");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest.capabilities.contains("network.http"));
        let descriptor = SearchProvider::descriptor(&plugin);
        assert_eq!(descriptor.id, "searxng");
        assert!(!descriptor.requires_key);
        assert!(descriptor.configured);
    }

    #[test]
    fn request_url_handles_base_paths_and_time_ranges() {
        let request = SearchRequest::new("A股 新闻", 5);
        assert_eq!(
            Provider::request_url("https://search.example.test/", &request),
            "https://search.example.test/search?q=A%E8%82%A1%20%E6%96%B0%E9%97%BB&format=json&time_range=week&pageno=1"
        );
        assert_eq!(
            Provider::request_url("https://search.example.test/search/", &request),
            "https://search.example.test/search?q=A%E8%82%A1%20%E6%96%B0%E9%97%BB&format=json&time_range=week&pageno=1"
        );
    }

    #[test]
    fn search_parses_instance_results() {
        let transport = Arc::new(FixtureTransport::default());
        let request = SearchRequest::new("market", 5);
        let url = Provider::request_url("https://search.example.test", &request);
        transport.add(
            format!("GET {url}"),
            fixture(
                200,
                r#"{
                    "results": [{
                        "title": "SearXNG hit",
                        "url": "https://www.example.com/s",
                        "content": "SearXNG snippet",
                        "publishedDate": "2026-12-30T10:00:00Z"
                    }]
                }"#,
            ),
        );
        let plugin = make_plugin(transport, config(&["https://search.example.test"], false));
        let response = SearchProvider::search(&plugin, &request).unwrap();
        assert_eq!(response.provider, "searxng");
        assert_eq!(response.results.len(), 1);
        assert_eq!(response.results[0].title, "SearXNG hit");
        assert_eq!(response.results[0].source, "example.com");
        assert_eq!(response.results[0].published_at.as_deref(), Some("2026-12-30"));
    }

    #[test]
    fn search_fails_over_between_configured_instances() {
        let transport = Arc::new(FixtureTransport::default());
        let request = SearchRequest::new("market", 5);
        let first = Provider::request_url("https://first.example.test", &request);
        let second = Provider::request_url("https://second.example.test", &request);
        transport.add(format!("GET {first}"), fixture(500, "down"));
        transport.add(
            format!("GET {second}"),
            fixture(
                200,
                r#"{"results":[{"title":"Backup","url":"https://example.com/b","content":"ok"}]}"#,
            ),
        );
        let plugin = make_plugin(
            transport,
            config(&["https://first.example.test", "https://second.example.test"], false),
        );
        let response = SearchProvider::search(&plugin, &request).unwrap();
        assert_eq!(response.results[0].title, "Backup");
    }

    #[test]
    fn public_instance_discovery_uses_searx_space() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("GET {PUBLIC_INSTANCES_URL}"),
            fixture(
                200,
                r#"{
                    "instances": {
                        "https://bad.example.test": {
                            "network_type": "normal",
                            "http": {"status_code": 500},
                            "timing": {"search": {"success_percentage": 50.0}}
                        },
                        "https://public.example.test": {
                            "network_type": "normal",
                            "http": {"status_code": 200},
                            "timing": {"search": {"success_percentage": 99.0, "all": {"mean": 0.4}}}
                        }
                    }
                }"#,
            ),
        );
        let request = SearchRequest::new("market", 5);
        let url = Provider::request_url("https://public.example.test", &request);
        transport.add(
            format!("GET {url}"),
            fixture(
                200,
                r#"{"results":[{"title":"Public hit","url":"https://example.com/p","content":"ok"}]}"#,
            ),
        );
        let plugin = make_plugin(transport, config(&[], true));
        let response = SearchProvider::search(&plugin, &request).unwrap();
        assert_eq!(response.results[0].title, "Public hit");
    }

    #[test]
    fn unconfigured_provider_reports_not_configured() {
        let plugin = make_plugin(
            Arc::new(FixtureTransport::default()),
            config(&[], false),
        );
        let error = SearchProvider::search(&plugin, &SearchRequest::new("q", 5)).unwrap_err();
        assert!(matches!(error, SearchError::NotConfigured(_)));
    }
}
