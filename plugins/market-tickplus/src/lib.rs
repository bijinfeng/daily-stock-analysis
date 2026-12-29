//! TickPlus Basic A-share adapter. The upstream Python SDK becomes two direct
//! HTTP endpoints: `daykline` and `fullquotes`.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

const BASE: &str = "http://api.tickplus.org/plus/basic";

#[derive(Clone)]
pub struct TickPlusProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    token: Option<String>,
}

impl TickPlusProvider {
    pub fn new(transport: Arc<dyn HttpClient>, token: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.tickplus")
                .name("TickPlus")
                .description("TickPlus Basic A-share quote and kline API")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:api.tickplus.org")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {"token": {"type": "string", "secret": true}}
                }))
                .build(),
            transport,
            token,
        }
    }

    pub fn parse_quote(symbol: &str, body: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.tickplus".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid TickPlus JSON: {error}"),
        })?;
        let row = value
            .as_array()
            .and_then(|rows| rows.first())
            .or_else(|| value.is_object().then_some(&value))
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.tickplus".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "TickPlus returned no rows".into(),
            })?;
        let num = |key: &str| row.get(key).and_then(|v| v.as_f64());
        let text = |key: &str| row.get(key).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        // fullquotes keys: c(close), pc(prev close), o, h, l, v, a, t(time), n(name).
        let price = num("c").or_else(|| num("close")).filter(|v| *v > 0.0).ok_or_else(|| {
            PluginError::Lifecycle {
                plugin: "market.tickplus".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "TickPlus returned no close price".into(),
            }
        })?;
        let prev_close = num("pc").or_else(|| num("preClose")).unwrap_or(0.0);
        let change = num("chg").unwrap_or(price - prev_close);
        let change_percent = num("pct").unwrap_or_else(|| {
            if prev_close != 0.0 { change / prev_close * 100.0 } else { 0.0 }
        });
        let market = market_core::symbol::market_of(symbol);
        Ok(Quote {
            symbol: market_core::symbol::normalize(symbol),
            name: text("n"),
            price,
            prev_close,
            change,
            change_percent,
            open: num("o"),
            high: num("h"),
            low: num("l"),
            volume: num("v").unwrap_or(0.0),
            amount: num("a"),
            source: "market.tickplus".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: text("t"),
        })
    }

    pub fn parse_history(symbol: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.tickplus".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid TickPlus JSON: {error}"),
        })?;
        let rows = value.as_array().cloned().unwrap_or_default();
        let mut bars = Vec::new();
        for row in rows {
            let num = |key: &str| row.get(key).and_then(|v| v.as_f64());
            let Some(close) = num("c") else { continue };
            let prev_close = bars.last().map(|previous: &DailyBar| previous.close);
            bars.push(DailyBar {
                symbol: market_core::symbol::normalize(symbol),
                trade_date: row.get("t").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
                open: num("o").unwrap_or(close),
                high: num("h").unwrap_or(close),
                low: num("l").unwrap_or(close),
                close,
                volume: num("v").unwrap_or(0.0),
                amount: num("a"),
                source: "market.tickplus".into(),
                prev_close,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }

    fn call(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<String> {
        let token = self.token.as_deref().unwrap_or("");
        if token.is_empty() {
            return Err(PluginError::InvalidConfig {
                plugin: "market.tickplus".into(),
                message: "token is not configured".into(),
            });
        }
        let query = params
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .chain(std::iter::once(format!("token={token}")))
            .collect::<Vec<_>>()
            .join("&");
        let url = format!("{BASE}/{endpoint}?{query}");
        self.transport
            .send("GET", &url, None)
            .map(|response| response.body)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.tickplus".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                // Never echo the URL: it carries the token.
                message: message.replace(token, "***"),
            })
    }
}

fn a_share(raw: &str) -> Result<String> {
    // The upstream Python fetcher accepts SH/SZ/BJ A-shares and ETFs and only
    // rejects indices. Bare six-digit codes cover all three exchanges here.
    let code = market_core::symbol::normalize(raw);
    if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) {
        Ok(code)
    } else {
        Err(PluginError::Lifecycle {
            plugin: "market.tickplus".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "TickPlus supports mainland A-shares and ETFs only".into(),
        })
    }
}

#[async_trait]
impl MarketDataProvider for TickPlusProvider {
    fn id(&self) -> &str {
        "market.tickplus"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let code = a_share(&symbol)?;
            let kind = if code.starts_with("51") || code.starts_with("15") || code.starts_with("56") || code.starts_with("58") {
                "etf"
            } else {
                "stock"
            };
            let body = provider.call("fullquotes", &[("symbol", kind), ("code", code.as_str())])?;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let code = a_share(&symbol)?;
            let kind = if code.starts_with("51") || code.starts_with("15") { "etf" } else { "stock" };
            let limit = days.to_string();
            let body = provider.call(
                "daykline",
                &[
                    ("symbol", kind),
                    ("code", code.as_str()),
                    ("period", "1d"),
                    ("limit", limit.as_str()),
                ],
            )?;
            Self::parse_history(&symbol, &body)
        })
        .await
    }

    fn supports(&self, symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        a_share(symbol).is_ok()
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: self.token.as_deref().is_some_and(|token| !token.trim().is_empty()),
            latency_ms: None,
            last_error: None,
        }
    }
}

#[async_trait]
impl Plugin for TickPlusProvider {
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
    fn parses_fullquotes_fixture() {
        let body = r#"[{"c":1728.0,"pc":1699.0,"o":1700.0,"h":1735.0,"l":1690.0,"v":123456,"a":213456789.0,"t":"2026-12-26 15:00:00","n":"贵州茅台"}]"#;
        let quote = TickPlusProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.high, Some(1735.0));
        assert!(quote.change_percent > 1.7);
    }

    #[test]
    fn parses_daykline_fixture() {
        let body = r#"[{"t":"2026-12-25","o":1700.0,"h":1735.0,"l":1690.0,"c":1728.0,"v":123456,"a":213456789.0},{"t":"2026-12-26","o":1728.0,"h":1760.0,"l":1720.0,"c":1750.0,"v":130000,"a":228000000.0}]"#;
        let bars = TickPlusProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].prev_close, Some(1728.0));
    }

    #[test]
    fn rejects_non_a_share_symbols() {
        assert!(a_share("AAPL").is_err());
        assert!(a_share("HK00700").is_err());
        assert_eq!(a_share("sh600519").unwrap(), "600519");
        assert_eq!(a_share("920748.BJ").unwrap(), "920748");
    }
}
