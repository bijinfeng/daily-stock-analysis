//! Alpha Vantage GLOBAL_QUOTE adapter.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct AlphaVantageProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    api_key: Option<String>,
}

impl AlphaVantageProvider {
    pub fn new(transport: Arc<dyn HttpClient>, api_key: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.alphavantage")
                .name("Alpha Vantage")
                .description("Alpha Vantage global quote API")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:www.alphavantage.co")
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
            plugin: "market.alphavantage".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid AlphaVantage JSON: {error}"),
        })?;
        if let Some(note) = value.get("Note").or_else(|| value.get("Information")) {
            return Err(PluginError::Lifecycle {
                plugin: "market.alphavantage".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!("AlphaVantage rejected request: {note}"),
            });
        }
        let quote = value.get("Global Quote").ok_or_else(|| PluginError::Lifecycle {
            plugin: "market.alphavantage".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "AlphaVantage response has no Global Quote".into(),
        })?;
        let text = |key: &str| quote.get(key).and_then(|v| v.as_str()).unwrap_or("");
        let price: f64 = text("05. price").parse().unwrap_or(0.0);
        if price <= 0.0 {
            return Err(PluginError::Lifecycle {
                plugin: "market.alphavantage".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "AlphaVantage returned no price".into(),
            });
        }
        let prev_close: f64 = text("08. previous close").parse().unwrap_or(0.0);
        let change_percent: f64 = text("10. change percent")
            .trim_end_matches('%')
            .parse()
            .unwrap_or(0.0);
        let market = market_core::symbol::market_of(symbol);
        Ok(Quote {
            symbol: symbol.trim().to_ascii_uppercase(),
            name: String::new(),
            price,
            prev_close,
            change: text("09. change").parse().unwrap_or(price - prev_close),
            change_percent,
            open: text("02. open").parse().ok(),
            high: text("03. high").parse().ok(),
            low: text("04. low").parse().ok(),
            volume: text("06. volume").parse().unwrap_or(0.0),
            amount: None,
            source: "market.alphavantage".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: text("07. latest trading day").to_owned(),
        })
    }
}

#[async_trait]
impl MarketDataProvider for AlphaVantageProvider {
    fn id(&self) -> &str {
        "market.alphavantage"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let key = provider.api_key.as_deref().unwrap_or("");
            if key.is_empty() {
                return Err(PluginError::InvalidConfig {
                    plugin: "market.alphavantage".into(),
                    message: "apiKey is not configured".into(),
                });
            }
            let url = format!(
                "https://www.alphavantage.co/query?function=GLOBAL_QUOTE&symbol={}&apikey={key}",
                symbol.trim().to_ascii_uppercase()
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.alphavantage".into(),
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
            plugin: "market.alphavantage".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "AlphaVantage history is not implemented".into(),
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
impl Plugin for AlphaVantageProvider {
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
    fn parses_global_quote_fixture() {
        let body = r#"{"Global Quote":{"01. symbol":"AAPL","02. open":"180.0","03. high":"185.0","04. low":"179.0","05. price":"183.5","06. volume":"1234567","07. latest trading day":"2026-12-26","08. previous close":"180.0","09. change":"3.5","10. change percent":"1.9444%"}}"#;
        let quote = AlphaVantageProvider::parse_quote("AAPL", body).unwrap();
        assert_eq!(quote.price, 183.5);
        assert_eq!(quote.prev_close, 180.0);
        assert!((quote.change_percent - 1.9444).abs() < 1e-6);
        assert_eq!(quote.as_of, "2026-12-26");
    }

    #[test]
    fn surfaces_rate_limit_note() {
        let body = r#"{"Note":"Thank you for using Alpha Vantage! Our standard API rate limit is 25 requests per day."}"#;
        let error = AlphaVantageProvider::parse_quote("AAPL", body).unwrap_err();
        assert!(error.to_string().contains("rate limit"));
    }
}
