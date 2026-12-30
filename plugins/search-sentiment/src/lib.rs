//! Stock social sentiment provider plugin for `search-core`.
//!
//! Mirrors the upstream `SocialSentimentService` contract for api.adanos.org:
//! per-ticker Reddit sentiment plus X and Polymarket trending endpoints.

use std::sync::Arc;
use std::time::Instant;

use dsa_service_http::HttpClient;
use search_core::{
    domain_from_url, execute_with_keys, field_array, field_text, redact_url, status_error,
    truncate_chars, KeyRotator, SearchError, SearchPlugin, SearchProvider,
    SearchProviderDescriptor, SearchRequest, SearchResponse, SearchResult,
};
use serde_json::Value;

pub const ID: &str = "sentiment";
pub const PRIORITY: i32 = 70;
pub const DEFAULT_API_URL: &str = "https://api.adanos.org";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_keys: Vec<String>,
    pub api_url: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            api_keys: search_core::envcfg::keys(&[
                "SOCIAL_SENTIMENT_API_KEY",
                "SOCIAL_SENTIMENT_API_KEYS",
            ]),
            api_url: search_core::envcfg::env("SOCIAL_SENTIMENT_API_URL")
                .unwrap_or_else(|| DEFAULT_API_URL.to_owned())
                .trim_end_matches('/')
                .to_owned(),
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

    fn reddit_url(&self, ticker: &str) -> String {
        format!("{}/reddit/stocks/v1/stock/{ticker}", self.config.api_url)
    }

    fn x_url(&self) -> String {
        format!("{}/x/stocks/v1/trending", self.config.api_url)
    }

    fn polymarket_url(&self) -> String {
        format!("{}/polymarket/stocks/v1/trending", self.config.api_url)
    }

    fn fetch_json(&self, url: &str, key: &str) -> Result<Value, SearchError> {
        let headers = [("X-API-Key", key), ("Accept", "application/json")];
        let response = self
            .transport
            .send_with_headers("GET", url, &headers, None)
            .map_err(SearchError::Transport)?;
        if response.status != 200 {
            return Err(status_error(ID, response.status, &response.body));
        }
        serde_json::from_str(&response.body)
            .map_err(|error| SearchError::InvalidResponse(format!("{ID}: {error}")))
    }

    fn search_with_key(
        &self,
        key: &str,
        ticker: &str,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        let started = Instant::now();
        let reddit_url = self.reddit_url(ticker);
        let x_url = self.x_url();
        let polymarket_url = self.polymarket_url();
        let mut results = Vec::new();
        let mut responded = false;
        let mut last_error = None;
        let source_suffix = domain_from_url(&self.config.api_url);

        match self.fetch_json(&reddit_url, key) {
            Ok(payload) => {
                responded = true;
                if let Some(result) = Self::parse_reddit(&payload, ticker, &reddit_url, &source_suffix) {
                    results.push(result);
                }
            }
            Err(error) if Self::is_key_error(&error) => return Err(error),
            Err(error) => last_error = Some(error),
        }

        match self.fetch_json(&x_url, key) {
            Ok(payload) => {
                responded = true;
                if let Some(entry) = Self::find_ticker_in_trending(&payload, ticker) {
                    results.push(
                        SearchResult::new(
                            format!("X sentiment: {ticker}"),
                            x_url.clone(),
                            truncate_chars(&Self::format_trending(&entry, ticker, "X"), 1000),
                            format!("X / {source_suffix}"),
                        )
                        .with_published_at(field_text(&entry, &["date", "updated_at"]))
                        .with_provider(ID),
                    );
                }
            }
            Err(error) if Self::is_key_error(&error) => return Err(error),
            Err(error) => last_error = Some(error),
        }

        match self.fetch_json(&polymarket_url, key) {
            Ok(payload) => {
                responded = true;
                if let Some(entry) = Self::find_ticker_in_trending(&payload, ticker) {
                    results.push(
                        SearchResult::new(
                            format!("Polymarket sentiment: {ticker}"),
                            polymarket_url.clone(),
                            truncate_chars(
                                &Self::format_trending(&entry, ticker, "Polymarket"),
                                1000,
                            ),
                            format!("Polymarket / {source_suffix}"),
                        )
                        .with_published_at(field_text(&entry, &["date", "updated_at"]))
                        .with_provider(ID),
                    );
                }
            }
            Err(error) if Self::is_key_error(&error) => return Err(error),
            Err(error) => last_error = Some(error),
        }

        if !responded {
            return Err(last_error.unwrap_or_else(|| {
                SearchError::Upstream(format!("{ID}: no sentiment endpoint responded"))
            }));
        }
        results.truncate(request.limit);
        Ok(SearchResponse::ok(&request.query, ID, results).with_latency(started))
    }

    fn is_key_error(error: &SearchError) -> bool {
        matches!(error, SearchError::Unauthorized(_) | SearchError::RateLimited(_))
    }

    fn parse_reddit(
        payload: &Value,
        ticker: &str,
        url: &str,
        source_suffix: &str,
    ) -> Option<SearchResult> {
        if payload.get("found").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        let report = payload.get("report").unwrap_or(payload);
        if !report.as_object().is_some_and(|object| !object.is_empty()) {
            return None;
        }
        let mut parts = Vec::new();
        if let Some(buzz) = field_text(report, &["buzz_score", "buzz"]) {
            let trend = field_text(report, &["trend"]).unwrap_or_default();
            if trend.is_empty() {
                parts.push(format!("Buzz: {buzz}/100"));
            } else {
                parts.push(format!("Buzz: {buzz}/100 ({trend})"));
            }
        }
        if let Some(sentiment) = field_text(report, &["sentiment_score", "sentiment"]) {
            parts.push(format!("Sentiment: {sentiment}"));
        }
        if let Some(mentions) = field_text(report, &["total_mentions", "mentions"]) {
            if let Some(subreddits) = field_text(report, &["subreddit_count", "subreddits"]) {
                parts.push(format!("Mentions: {mentions} across {subreddits} subreddits"));
            } else {
                parts.push(format!("Mentions: {mentions}"));
            }
        }
        let mut snippet = parts.join("; ");
        for mention in field_array(report, &["top_mentions"]).iter().take(2) {
            let text = field_text(mention, &["text_snippet", "text", "title"]).unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            let mut meta = Vec::new();
            if let Some(score) = field_text(mention, &["sentiment_score", "sentiment"]) {
                meta.push(format!("sentiment: {score}"));
            }
            if let Some(subreddit) = field_text(mention, &["subreddit"]) {
                meta.push(format!("r/{subreddit}"));
            }
            if let Some(upvotes) = field_text(mention, &["upvotes"]) {
                meta.push(format!("{upvotes} upvotes"));
            }
            let meta = if meta.is_empty() {
                String::new()
            } else {
                format!(" ({})", meta.join(", "))
            };
            snippet.push_str(&format!(
                "\nTop mention: \"{}\"{}",
                truncate_chars(&text, 120),
                meta
            ));
        }
        if snippet.trim().is_empty() {
            snippet = format!("Reddit sentiment data available for {ticker}");
        }
        let published_at = field_array(report, &["daily_stats", "daily_trend"])
            .first()
            .and_then(|day| field_text(day, &["date"]));
        Some(
            SearchResult::new(
                format!("Reddit sentiment: {ticker}"),
                url.to_owned(),
                truncate_chars(&snippet, 1000),
                format!("Reddit / {source_suffix}"),
            )
            .with_published_at(published_at)
            .with_provider(ID),
        )
    }

    fn find_ticker_in_trending(payload: &Value, ticker: &str) -> Option<Value> {
        let items = if let Some(items) = payload.as_array() {
            items.as_slice()
        } else {
            field_array(payload, &["trending", "data"])
        };
        items.iter().find_map(|entry| {
            let matches = ["ticker", "symbol", "code"].iter().any(|key| {
                field_text(entry, &[key]).is_some_and(|code| code.eq_ignore_ascii_case(ticker))
            });
            matches.then(|| entry.clone())
        })
    }

    fn format_trending(entry: &Value, ticker: &str, platform: &str) -> String {
        let mut parts = Vec::new();
        if let Some(buzz) = field_text(entry, &["buzz_score", "buzz"]) {
            let trend = field_text(entry, &["trend"]).unwrap_or_default();
            if trend.is_empty() {
                parts.push(format!("Buzz: {buzz}/100"));
            } else {
                parts.push(format!("Buzz: {buzz}/100 ({trend})"));
            }
        }
        if let Some(sentiment) = field_text(entry, &["sentiment_score", "sentiment"]) {
            parts.push(format!("Sentiment: {sentiment}"));
        }
        if let Some(mentions) = field_text(entry, &["total_mentions", "mentions"]) {
            parts.push(format!("Mentions: {mentions}"));
        }
        if let Some(trades) = field_text(entry, &["trade_count", "trades"]) {
            parts.push(format!("Trades: {trades}"));
        }
        if parts.is_empty() {
            format!("{platform} trending data available for {ticker}")
        } else {
            parts.join("; ")
        }
    }

    fn extract_ticker(query: &str) -> Option<String> {
        let trimmed = query.trim();
        if is_ticker_shape(trimmed) {
            return Some(trimmed.to_ascii_uppercase());
        }
        for raw in trimmed.split_whitespace() {
            let token = raw.trim_matches(|ch: char| {
                !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '$')
            });
            let explicit = token.starts_with('$');
            let token = token.trim_start_matches('$');
            if !is_ticker_shape(token) || is_common_word(token) {
                continue;
            }
            if explicit || token.chars().all(|ch| ch.is_ascii_uppercase()) {
                return Some(token.to_ascii_uppercase());
            }
        }
        None
    }
}

fn is_ticker_shape(value: &str) -> bool {
    let mut parts = value.split('.');
    let Some(base) = parts.next() else {
        return false;
    };
    let suffix = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let base_ok = (1..=5).contains(&base.len()) && base.chars().all(|ch| ch.is_ascii_alphabetic());
    let suffix_ok = suffix.is_none_or(|part| {
        part.len() == 1 && part.chars().all(|ch| ch.is_ascii_alphabetic())
    });
    base_ok && suffix_ok
}

fn is_common_word(value: &str) -> bool {
    matches!(
        value.to_ascii_uppercase().as_str(),
        "US" | "USA" | "AI" | "IPO" | "ETF" | "GDP" | "CPI" | "PPI" | "FED" | "SEC"
            | "PE" | "PB" | "ROE" | "CEO" | "CFO" | "NEWS" | "STOCK" | "STOCKS"
    )
}

impl SearchProvider for Provider {
    fn descriptor(&self) -> SearchProviderDescriptor {
        SearchProviderDescriptor {
            id: ID.into(),
            plugin_id: format!("search.{ID}"),
            display_name: "Stock Sentiment".into(),
            configured: !self.config.api_keys.is_empty() && !self.config.api_url.is_empty(),
            enabled: true,
            requires_key: true,
            priority: PRIORITY,
            endpoint: redact_url(&self.config.api_url),
        }
    }

    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        let request = request.normalized();
        if request.query.is_empty() {
            return Err(SearchError::InvalidRequest(
                "search query must not be empty".into(),
            ));
        }
        let Some(ticker) = Self::extract_ticker(&request.query) else {
            return Err(SearchError::InvalidRequest(format!(
                "{ID}: query must contain a US ticker symbol such as TSLA or $TSLA"
            )));
        };
        execute_with_keys(ID, &self.config.api_keys, &self.keys, |key| {
            self.search_with_key(key, &ticker, &request)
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
                api_url: DEFAULT_API_URL.to_owned(),
            },
            transport,
        )
    }

    #[test]
    fn manifest_is_scoped_to_search_core() {
        let plugin = make_plugin(Arc::new(FixtureTransport::default()), &["key"]);
        let manifest = dsa_plugin_api::Plugin::manifest(&plugin);
        assert_eq!(manifest.id, "search.sentiment");
        assert!(manifest.requires.iter().any(|item| item == "search-core@^0.1"));
        assert!(manifest.provides.iter().any(|item| item == "search.provider"));
        assert!(manifest.capabilities.contains("network.http:api.adanos.org"));
        let descriptor = SearchProvider::descriptor(&plugin);
        assert_eq!(descriptor.id, "sentiment");
        assert_eq!(descriptor.priority, PRIORITY);
        assert!(descriptor.requires_key);
    }

    #[test]
    fn ticker_extraction_accepts_symbols_and_rejects_generic_queries() {
        assert_eq!(Provider::extract_ticker("TSLA"), Some("TSLA".into()));
        assert_eq!(Provider::extract_ticker("$tsla news"), Some("TSLA".into()));
        assert_eq!(Provider::extract_ticker("TSLA stock"), Some("TSLA".into()));
        assert_eq!(Provider::extract_ticker("BRK.B"), Some("BRK.B".into()));
        assert_eq!(Provider::extract_ticker("market news"), None);
        assert_eq!(Provider::extract_ticker("US market news"), None);
    }

    #[test]
    fn search_collects_reddit_x_and_polymarket_evidence() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("GET {DEFAULT_API_URL}/reddit/stocks/v1/stock/TSLA"),
            fixture(
                200,
                r#"{
                    "ticker": "TSLA",
                    "found": true,
                    "report": {
                        "buzz_score": 82,
                        "trend": "rising",
                        "sentiment_score": 0.4,
                        "total_mentions": 120,
                        "subreddit_count": 8,
                        "top_mentions": [
                            {"text_snippet": "Great earnings", "subreddit": "stocks", "sentiment_score": 0.7, "upvotes": 42}
                        ],
                        "daily_trend": [{"date": "2026-12-30", "mentions": 20, "sentiment_score": 0.5}]
                    }
                }"#,
            ),
        );
        transport.add(
            format!("GET {DEFAULT_API_URL}/x/stocks/v1/trending"),
            fixture(
                200,
                r#"{"trending":[{"ticker":"TSLA","buzz_score":70,"sentiment_score":0.3,"total_mentions":55,"trend":"flat"}]}"#,
            ),
        );
        transport.add(
            format!("GET {DEFAULT_API_URL}/polymarket/stocks/v1/trending"),
            fixture(
                200,
                r#"{"data":[{"symbol":"TSLA","buzz_score":60,"sentiment_score":0.65,"trade_count":12}]}"#,
            ),
        );
        let plugin = make_plugin(transport, &["key"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("TSLA stock news", 5)).unwrap();
        assert_eq!(response.provider, "sentiment");
        assert_eq!(response.results.len(), 3);
        assert_eq!(response.results[0].title, "Reddit sentiment: TSLA");
        assert!(response.results[0].snippet.contains("Buzz: 82/100"));
        assert!(response.results[0].snippet.contains("Mentions: 120 across 8 subreddits"));
        assert!(response.results[0].snippet.contains("Great earnings"));
        assert_eq!(response.results[0].published_at.as_deref(), Some("2026-12-30"));
        assert_eq!(response.results[1].title, "X sentiment: TSLA");
        assert_eq!(response.results[2].title, "Polymarket sentiment: TSLA");
        assert!(response.results[2].snippet.contains("Trades: 12"));
    }

    #[test]
    fn search_rotates_keys_on_unauthorized() {
        let transport = Arc::new(FixtureTransport::default());
        let reddit = format!("GET {DEFAULT_API_URL}/reddit/stocks/v1/stock/TSLA");
        transport.add(reddit.clone(), fixture(401, r#"{"error":"bad key"}"#));
        transport.add(
            reddit,
            fixture(200, r#"{"ticker":"TSLA","found":true,"report":{"buzz_score":50}}"#),
        );
        transport.add(
            format!("GET {DEFAULT_API_URL}/x/stocks/v1/trending"),
            fixture(200, r#"[]"#),
        );
        transport.add(
            format!("GET {DEFAULT_API_URL}/polymarket/stocks/v1/trending"),
            fixture(200, r#"[]"#),
        );
        let plugin = make_plugin(transport, &["bad", "good"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("TSLA", 5)).unwrap();
        assert_eq!(response.results.len(), 1);
        assert!(response.results[0].snippet.contains("Buzz: 50/100"));
    }

    #[test]
    fn search_returns_empty_when_api_reports_no_data() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            format!("GET {DEFAULT_API_URL}/reddit/stocks/v1/stock/TSLA"),
            fixture(200, r#"{"ticker":"TSLA","found":false}"#),
        );
        transport.add(
            format!("GET {DEFAULT_API_URL}/x/stocks/v1/trending"),
            fixture(200, r#"[]"#),
        );
        transport.add(
            format!("GET {DEFAULT_API_URL}/polymarket/stocks/v1/trending"),
            fixture(200, r#"[]"#),
        );
        let plugin = make_plugin(transport, &["key"]);
        let response = SearchProvider::search(&plugin, &SearchRequest::new("TSLA", 5)).unwrap();
        assert!(response.results.is_empty());
    }
}
