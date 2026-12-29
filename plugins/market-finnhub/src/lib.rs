//! Finnhub quote adapter: `https://finnhub.io/api/v1/quote?symbol=AAPL&token=...`

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct FinnhubProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    api_key: Option<String>,
}

impl FinnhubProvider {
    pub fn new(transport: Arc<dyn HttpClient>, api_key: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.finnhub")
                .name("Finnhub")
                .description("Finnhub US realtime quote API")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:finnhub.io")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {"apiKey": {"type": "string", "secret": true}}
                }))
                .build(),
            transport,
            api_key,
        }
    }

    pub fn parse_quote(symbol: &str, body: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.finnhub".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Finnhub JSON: {error}"),
        })?;
        let number = |key: &str| value.get(key).and_then(|v| v.as_f64());
        let price = number("c").filter(|v| *v > 0.0).ok_or_else(|| PluginError::Lifecycle {
            plugin: "market.finnhub".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Finnhub returned no price".into(),
        })?;
        let prev_close = number("pc").unwrap_or(0.0);
        let timestamp = number("t").map(|ts| ts as i64).unwrap_or(0);
        let market = market_core::symbol::market_of(symbol);
        Ok(Quote {
            symbol: symbol.trim().to_ascii_uppercase(),
            name: String::new(),
            price,
            prev_close,
            change: number("d").unwrap_or(price - prev_close),
            change_percent: number("dp").unwrap_or_else(|| {
                if prev_close != 0.0 { (price - prev_close) / prev_close * 100.0 } else { 0.0 }
            }),
            open: number("o"),
            high: number("h"),
            low: number("l"),
            volume: number("v").unwrap_or(0.0),
            amount: None,
            source: "market.finnhub".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: if timestamp > 0 { timestamp.to_string() } else { String::new() },
        })
    }
}

#[async_trait]
impl MarketDataProvider for FinnhubProvider {
    fn id(&self) -> &str {
        "market.finnhub"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let token = provider.api_key.as_deref().unwrap_or("");
            if token.is_empty() {
                return Err(PluginError::InvalidConfig {
                    plugin: "market.finnhub".into(),
                    message: "apiKey is not configured".into(),
                });
            }
            let url = format!(
                "https://finnhub.io/api/v1/quote?symbol={}&token={token}",
                symbol.trim().to_ascii_uppercase()
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.finnhub".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
        Err(PluginError::Lifecycle {
            plugin: "market.finnhub".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Finnhub history is not implemented".into(),
        })
    }

    fn supports(&self, _symbol: &str, operation: market_core::ProviderOperation) -> bool {
        operation == market_core::ProviderOperation::Quote
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: self.api_key.as_deref().is_some_and(|key| !key.trim().is_empty()),
            latency_ms: None,
            last_error: None,
        }
    }
}

#[async_trait]
impl Plugin for FinnhubProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_finnhub_quote_fixture() {
        let body = r#"{"c":183.5,"d":3.5,"dp":1.94,"h":185.0,"l":179.0,"o":180.0,"pc":180.0,"t":1798450800,"v":1234567}"#;
        let quote = FinnhubProvider::parse_quote("AAPL", body).unwrap();
        assert_eq!(quote.price, 183.5);
        assert_eq!(quote.prev_close, 180.0);
        assert_eq!(quote.change_percent, 1.94);
        assert_eq!(quote.volume, 1234567.0);
    }

    #[test]
    fn rejects_empty_quote() {
        assert!(FinnhubProvider::parse_quote("AAPL", r#"{"c":0}"#).is_err());
    }
}
