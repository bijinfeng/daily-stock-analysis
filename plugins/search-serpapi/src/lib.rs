//! SerpAPI Google search provider plugin for `search-core`.

use std::sync::Arc;
use std::time::Instant;

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, execute_with_keys, field_array, field_text, redact_url, status_error,
    truncate_chars, url_with_query, value_text, KeyRotator, SearchError, SearchPlugin,
    SearchProvider, SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::Value;

pub const ID: &str = "serpapi";
pub const PRIORITY: i32 = 40;
pub const DEFAULT_ENDPOINT: &str = "https://serpapi.com/search.json";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_keys: Vec<String>,
    pub endpoint: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_keys: search_core::envcfg::keys(&["SERPAPI_API_KEYS"]),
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

    fn request_url(request: &SearchRequest, key: &str) -> String {
        let tbs = match request.days {
            0..=1 => "qdr:d",
            2..=7 => "qdr:w",
            8..=30 => "qdr:m",
            _ => "qdr:y",
        };
        let num = request.limit.to_string();
        let params = [
            ("engine", "google"),
            ("q", request.query.as_str()),
            ("api_key", key),
            ("google_domain", "google.com.hk"),
            ("hl", "zh-cn"),
            ("gl", "cn"),
            ("tbs", tbs),
            ("num", num.as_str()),
        ];
        url_with_query(DEFAULT_ENDPOINT, &params)
    }

    fn search_once(
        &self,
        key: &str,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        let started = Instant::now();
        let url = Self::request_url(request, key);
        let headers = [("Accept", "application/json")];
        let response = self
            .transport
            .send_with_headers("GET", &url, &headers, None)
            .map_err(SearchError::Transport)?;
        if !(200..300).contains(&response.status) {
            return Err(status_error(ID, response.status, &response.body));
        }
        let value: Value = serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))?;
        if !value.is_object() {
            return Err(SearchError::InvalidResponse(format!(
                "{ID}: response must be a JSON object"
            )));
        }
        let metadata = value.get("search_metadata").unwrap_or(&Value::Null);
        let status = metadata.get("status").and_then(Value::as_str);
        let error_text = field_text(&value, &["error"]);
        if !(status.is_none() || status == Some("Success"))
            || (status.is_none() && error_text.is_some())
        {
            return Err(SearchError::Upstream(format!(
                "{ID}: {}",
                error_text.unwrap_or_else(|| "search failed".into())
            )));
        }

        let mut results = Vec::new();
        if let Some(kg) = value
            .get("knowledge_graph")
            .filter(|item| item.as_object().is_some_and(|object| !object.is_empty()))
        {
            let title = field_text(kg, &["title"]).unwrap_or_else(|| "Knowledge Graph".into());
            let description = field_text(kg, &["description"]).unwrap_or_default();
            let mut details = Vec::new();
            for key in ["type", "founded", "headquarters", "employees", "ceo"] {
                if let Some(detail) = field_text(kg, &[key]) {
                    details.push(format!("{key}: {detail}"));
                }
            }
            let detail_text = details.join(" | ");
            let snippet = match (description.is_empty(), detail_text.is_empty()) {
                (false, false) => format!("{description}\n{detail_text}"),
                (false, true) => description,
                (true, false) => detail_text,
                (true, true) => String::new(),
            };
            let url = kg
                .get("source")
                .and_then(|source| field_text(source, &["link"]))
                .unwrap_or_default();
            if !title.is_empty() || !snippet.is_empty() {
                results.push(
                    SearchResult::new(
                        format!("[Knowledge Graph] {title}"),
                        url,
                        truncate_chars(&snippet, 1000),
                        "Google Knowledge Graph",
                    )
                    .with_provider(ID),
                );
            }
        }

        if let Some(answer) = value
            .get("answer_box")
            .filter(|item| item.as_object().is_some_and(|object| !object.is_empty()))
        {
            if let Some(result) = Self::parse_answer_box(answer) {
                results.push(result.with_provider(ID));
            }
        }

        for item in field_array(&value, &["related_questions"]).iter().take(3) {
            let question = field_text(item, &["question"]).unwrap_or_default();
            let snippet = field_text(item, &["snippet"]).unwrap_or_default();
            if question.is_empty() || snippet.is_empty() {
                continue;
            }
            let url = field_text(item, &["link"]).unwrap_or_default();
            results.push(
                SearchResult::new(
                    format!("[Related question] {question}"),
                    url,
                    truncate_chars(&snippet, 1000),
                    "Google Related Questions",
                )
                .with_provider(ID),
            );
        }

        for item in field_array(&value, &["organic_results"])
            .iter()
            .take(request.limit)
        {
            let title = field_text(item, &["title"]).unwrap_or_default();
            let link = field_text(item, &["link", "url"]).unwrap_or_default();
            if title.is_empty() && link.is_empty() {
                continue;
            }
            let mut snippet = field_text(item, &["snippet"]).unwrap_or_default();
            let extensions = Self::rich_snippet_extensions(item);
            if !extensions.is_empty() {
                let rich = extensions.join(" | ");
                if !snippet.contains(&rich) {
                    snippet = if snippet.is_empty() {
                        rich
                    } else {
                        format!("{snippet}\n{rich}")
                    };
                }
            }
            let source = field_text(item, &["source"]).unwrap_or_else(|| domain_from_url(&link));
            let published_at = field_text(item, &["date", "published_date"]);
            results.push(
                SearchResult::new(title, link, truncate_chars(&snippet, 1000), source)
                    .with_published_at(published_at)
                    .with_provider(ID),
            );
        }

        Ok(SearchResponse::ok(&request.query, ID, results).with_latency(started))
    }

    fn parse_answer_box(answer: &Value) -> Option<SearchResult> {
        let box_type = field_text(answer, &["type"]).unwrap_or_default();
        let (title, snippet) = if box_type == "finance_results" {
            let stock = field_text(answer, &["stock"]).unwrap_or_default();
            let price = field_text(answer, &["price"]).unwrap_or_default();
            let currency = field_text(answer, &["currency"]).unwrap_or_default();
            let movement = answer.get("price_movement").unwrap_or(&Value::Null);
            let movement_value = field_text(movement, &["percentage"]).unwrap_or_default();
            let movement_direction = field_text(movement, &["movement"]).unwrap_or_default();
            let mut snippet =
                format!("price: {price} {currency}; movement: {movement_direction} {movement_value}%");
            let mut rows = Vec::new();
            for row in field_array(answer, &["table"]) {
                if let (Some(name), Some(value)) = (
                    field_text(row, &["name"]),
                    field_text(row, &["value"]),
                ) {
                    rows.push(format!("{name}: {value}"));
                }
            }
            if !rows.is_empty() {
                snippet.push_str(&format!("; {}", rows.join("; ")));
            }
            (format!("[Market Card] {stock}"), snippet)
        } else {
            let title = field_text(answer, &["title"]).unwrap_or_else(|| "Featured answer".into());
            let mut snippet = field_text(answer, &["snippet", "answer"]).unwrap_or_default();
            let list = field_array(answer, &["list"]);
            if !list.is_empty() {
                let items: Vec<String> = list
                    .iter()
                    .filter_map(|item| value_text(Some(item)))
                    .map(|item| format!("- {item}"))
                    .collect();
                if !items.is_empty() {
                    if !snippet.is_empty() {
                        snippet.push('\n');
                    }
                    snippet.push_str(&items.join("\n"));
                }
            }
            (format!("[Featured answer] {title}"), snippet)
        };
        if snippet.trim().is_empty() {
            return None;
        }
        let url = field_text(answer, &["link", "displayed_link"]).unwrap_or_default();
        Some(SearchResult::new(
            title,
            url,
            truncate_chars(&snippet, 1000),
            "Google Answer Box",
        ))
    }

    fn rich_snippet_extensions(item: &Value) -> Vec<String> {
        let Some(rich) = item.get("rich_snippet").and_then(Value::as_object) else {
            return Vec::new();
        };
        let mut extensions = Vec::new();
        for section in ["top", "bottom"] {
            let Some(data) = rich.get(section).and_then(Value::as_object) else {
                continue;
            };
            let raw_extensions = data
                .get("extensions")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            for value in raw_extensions {
                if let Some(text) = value_text(Some(value)) {
                    if !extensions.contains(&text) {
                        extensions.push(text);
                    }
                }
            }
            if let Some(detected) = data.get("detected_extensions") {
                Self::flatten_detected(None, detected, &mut extensions);
            }
        }
        extensions
    }

    fn flatten_detected(label: Option<&str>, value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                for (key, nested) in object {
                    let label = key.replace('_', " ");
                    Self::flatten_detected(Some(&label), nested, out);
                }
            }
            Value::Array(items) => {
                for item in items {
                    Self::flatten_detected(label, item, out);
                }
            }
            _ => {
                if let Some(text) = value_text(Some(value)) {
                    let formatted = match label {
                        Some(label) if !label.is_empty() => format!("{label}: {text}"),
                        _ => text,
                    };
                    if !out.contains(&formatted) {
                        out.push(formatted);
                    }
                }
            }
        }
    }
}

impl SearchProvider for Provider {
    fn descriptor(&self) -> SearchProviderDescriptor {
        SearchProviderDescriptor {
            id: ID.into(),
            plugin_id: format!("search.{ID}"),
            display_name: "SerpAPI".into(),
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
        assert_eq!(manifest.id, "search.serpapi");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest.capabilities.contains("network.http:serpapi.com"));
        assert_eq!(SearchProvider::descriptor(&plugin).priority, PRIORITY);
    }

    #[test]
    fn request_url_matches_upstream_parameters() {
        let url = Provider::request_url(&SearchRequest::new("A股 新闻", 5), "unit");
        assert_eq!(
            url,
            "https://serpapi.com/search.json?engine=google&q=A%E8%82%A1%20%E6%96%B0%E9%97%BB&api_key=unit&google_domain=google.com.hk&hl=zh-cn&gl=cn&tbs=qdr%3Aw&num=5"
        );
    }

    #[test]
    fn search_parses_rich_serpapi_response() {
        let transport = Arc::new(FixtureTransport::default());
        let request = SearchRequest::new("market", 5);
        let url = Provider::request_url(&request, "good");
        transport.add(
            format!("GET {url}"),
            fixture(
                200,
                r#"{
                    "search_metadata": {"status": "Success"},
                    "knowledge_graph": {
                        "title": "Example Corp",
                        "description": "A company",
                        "type": "Company",
                        "source": {"link": "https://example.com/kg"}
                    },
                    "related_questions": [
                        {"question": "What happened?", "snippet": "An event", "link": "https://example.com/q"}
                    ],
                    "organic_results": [{
                        "title": "Organic hit",
                        "link": "https://www.example.com/a",
                        "snippet": "Organic snippet",
                        "source": "Example",
                        "date": "2026-12-30",
                        "rich_snippet": {
                            "top": {"extensions": ["NASDAQ: EX"], "detected_extensions": {"price": 12.5}}
                        }
                    }]
                }"#,
            ),
        );
        let plugin = make_plugin(transport, &["good"]);
        let response = SearchProvider::search(&plugin, &request).unwrap();
        assert_eq!(response.provider, "serpapi");
        assert_eq!(response.results.len(), 3);
        assert_eq!(response.results[0].title, "[Knowledge Graph] Example Corp");
        assert_eq!(response.results[1].title, "[Related question] What happened?");
        assert_eq!(response.results[2].title, "Organic hit");
        assert!(response.results[2].snippet.contains("NASDAQ: EX"));
        assert!(response.results[2].snippet.contains("price: 12.5"));
        assert_eq!(response.results[2].published_at.as_deref(), Some("2026-12-30"));
    }

    #[test]
    fn search_rotates_keys_and_reports_metadata_errors() {
        let transport = Arc::new(FixtureTransport::default());
        let request = SearchRequest::new("market", 5);
        let bad_url = Provider::request_url(&request, "bad");
        let good_url = Provider::request_url(&request, "good");
        transport.add(format!("GET {bad_url}"), fixture(401, "bad key"));
        transport.add(
            format!("GET {good_url}"),
            fixture(200, r#"{"search_metadata":{"status":"Error"},"error":"quota"}"#),
        );
        let plugin = make_plugin(transport, &["bad", "good"]);
        let error = SearchProvider::search(&plugin, &request).unwrap_err();
        assert!(matches!(error, SearchError::Upstream(message) if message.contains("quota")));
    }
}
