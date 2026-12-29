//! Eastmoney push2 quote adapter — the HTTP endpoint behind `efinance`/`akshare`
//! and Eastmoney-based A-share quotes. One secid lookup, no SDK required.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct EastmoneyProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl EastmoneyProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.eastmoney")
                .name("Eastmoney Push2")
                .description("Eastmoney quote endpoint (eFinance/AkShare underlying)")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:push2.eastmoney.com")
                .build(),
            transport,
        }
    }

    /// `600519` -> `1.600519` (SH), `000001` -> `0.000001` (SZ), `920748` -> `0.920748` (BJ).
    pub fn secid(raw: &str) -> String {
        let normalized = symbol::normalize(raw);
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            let market = if normalized.starts_with('6') || normalized.starts_with('5') || normalized.starts_with('9') {
                "1"
            } else {
                "0"
            };
            format!("{market}.{normalized}")
        } else {
            format!("116.{}", normalized.trim_start_matches("HK").trim_start_matches('0'))
        }
    }

    pub fn parse_quote(raw: &str, body: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.eastmoney".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Eastmoney JSON: {error}"),
        })?;
        let data = value.get("data").filter(|value| value.is_object()).ok_or_else(|| {
            PluginError::Lifecycle {
                plugin: "market.eastmoney".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Eastmoney response has no data object".into(),
            }
        })?;
        let num = |key: &str| data.get(key).and_then(|value| value.as_f64());
        let price = num("f43").filter(|value| *value > 0.0).ok_or_else(|| {
            PluginError::Lifecycle {
                plugin: "market.eastmoney".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Eastmoney response has no current price".into(),
            }
        })?;
        let prev_close = num("f60").unwrap_or(0.0);
        let change = num("f169").unwrap_or(price - prev_close);
        let change_percent = num("f170").unwrap_or_else(|| {
            if prev_close != 0.0 { change / prev_close * 100.0 } else { 0.0 }
        });
        let market = symbol::market_of(raw);
        Ok(Quote {
            symbol: symbol::normalize(raw),
            name: data
                .get("f58")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_owned(),
            price,
            prev_close,
            change,
            change_percent,
            open: num("f46"),
            high: num("f44"),
            low: num("f45"),
            volume: num("f47").unwrap_or(0.0),
            amount: num("f48"),
            source: "market.eastmoney".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: data
                .get("f86")
                .and_then(|value| value.as_i64())
                .map(|ts| ts.to_string())
                .unwrap_or_default(),
        })
    }
}

#[async_trait]
impl MarketDataProvider for EastmoneyProvider {
    fn id(&self) -> &str {
        "market.eastmoney"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let url = format!(
                "https://push2.eastmoney.com/api/qt/stock/get?secid={}&fltt=2&fields=f43,f44,f45,f46,f47,f48,f57,f58,f60,f86,f169,f170",
                Self::secid(&symbol)
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.eastmoney".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let url = format!(
                "https://push2his.eastmoney.com/api/qt/stock/kline/get?secid={}&klt=101&fqt=1&lmt={days}&end=20500101&fields1=f1,f2,f3&fields2=f51,f52,f53,f54,f55,f56,f57",
                Self::secid(&symbol)
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.eastmoney".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_history(&symbol, &body)
        })
        .await
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }
}

impl EastmoneyProvider {
    pub fn parse_history(raw: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.eastmoney".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Eastmoney kline JSON: {error}"),
        })?;
        let rows = value
            .pointer("/data/klines")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        let mut bars: Vec<DailyBar> = Vec::new();
        for row in rows {
            let Some(line) = row.as_str() else { continue };
            let fields: Vec<&str> = line.split(',').collect();
            if fields.len() < 7 {
                continue;
            }
            let parse = |i: usize| fields[i].parse::<f64>().unwrap_or(0.0);
            let bar = DailyBar {
                symbol: symbol::normalize(raw),
                trade_date: fields[0].into(),
                open: parse(1),
                close: parse(2),
                high: parse(3),
                low: parse(4),
                volume: parse(5),
                amount: fields.get(6).and_then(|value| value.parse().ok()),
                source: "market.eastmoney".into(),
                prev_close: bars.last().map(|previous| previous.close),
            };
            bars.push(bar);
        }
        Ok(bars)
    }
}

#[async_trait]
impl Plugin for EastmoneyProvider {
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
    fn secid_mapping_follows_exchange() {
        assert_eq!(EastmoneyProvider::secid("600519"), "1.600519");
        assert_eq!(EastmoneyProvider::secid("000001"), "0.000001");
        assert_eq!(EastmoneyProvider::secid("920748"), "1.920748");
    }

    #[test]
    fn parses_eastmoney_quote_fixture() {
        let body = r#"{"data":{"f43":1728.0,"f44":1735.0,"f45":1690.0,"f46":1700.0,"f47":123456.0,"f48":213456789.0,"f58":"贵州茅台","f60":1699.0,"f86":1798450800,"f169":29.0,"f170":1.71}}"#;
        let quote = EastmoneyProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.name, "贵州茅台");
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.open, Some(1700.0));
        assert_eq!(quote.volume, 123456.0);
    }

    #[test]
    fn parses_eastmoney_kline_fixture() {
        let body = r#"{"data":{"klines":["2026-12-25,1700.00,1728.00,1735.00,1690.00,123456,213456789.00","2026-12-26,1728.00,1750.00,1760.00,1720.00,130000,228000000.00"]}}"#;
        let bars = EastmoneyProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].prev_close, Some(1728.0));
        assert!(bars[1].change_percent().unwrap() > 1.2);
    }
}
