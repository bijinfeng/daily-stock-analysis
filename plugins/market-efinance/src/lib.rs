//! eFinance adapter. eFinance wraps Eastmoney's push2 endpoints; the Rust
//! plugin uses the same `/api/qt/stock/get` endpoint with its own parser.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct EfinanceProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl EfinanceProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.efinance")
                .name("eFinance (direct endpoint)")
                .description("eFinance A-share quote via Eastmoney push2")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:push2.eastmoney.com")
                .build(),
            transport,
        }
    }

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
            plugin: "market.efinance".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid eFinance JSON: {error}"),
        })?;
        let data = value.get("data").filter(|value| value.is_object()).ok_or_else(|| {
            PluginError::Lifecycle {
                plugin: "market.efinance".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "eFinance response has no data object".into(),
            }
        })?;
        let num = |key: &str| data.get(key).and_then(|value| value.as_f64());
        let price = num("f43").filter(|value| *value > 0.0).ok_or_else(|| {
            PluginError::Lifecycle {
                plugin: "market.efinance".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "eFinance response has no current price".into(),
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
            name: data.get("f58").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            price,
            prev_close,
            change,
            change_percent,
            open: num("f46"),
            high: num("f44"),
            low: num("f45"),
            volume: num("f47").unwrap_or(0.0),
            amount: num("f48"),
            source: "market.efinance".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: String::new(),
        })
    }

    /// Parses an Eastmoney `push2his` kline payload.
    ///
    /// Rows are `f51..f61`: date, open, close, high, low, volume, amount,
    /// amplitude, change_pct, change, turnover. Upstream requests
    /// `klt=101` (daily) and `fqt=1` (forward adjusted).
    pub fn parse_history(symbol_raw: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.efinance".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid eFinance kline JSON: {error}"),
        })?;
        let rows = value
            .pointer("/data/klines")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut bars: Vec<DailyBar> = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(cells) = row.as_str() else { continue };
            let fields: Vec<&str> = cells.split(',').collect();
            if fields.len() < 7 {
                continue;
            }
            let num = |index: usize| fields.get(index).and_then(|v| v.parse::<f64>().ok());
            let (Some(open), Some(close), Some(high), Some(low)) =
                (num(1), num(2), num(3), num(4))
            else {
                continue;
            };
            let prev_close = bars.last().map(|previous: &DailyBar| previous.close);
            bars.push(DailyBar {
                symbol: symbol::normalize(symbol_raw),
                trade_date: fields[0].to_owned(),
                open,
                high,
                low,
                close,
                volume: num(5).unwrap_or(0.0),
                amount: num(6),
                source: "market.efinance".into(),
                prev_close,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }
}

#[async_trait]
impl MarketDataProvider for EfinanceProvider {
    fn id(&self) -> &str {
        "market.efinance"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let url = format!(
                "https://push2.eastmoney.com/api/qt/stock/get?secid={}&fltt=2&fields=f43,f44,f45,f46,f47,f48,f57,f58,f60,f169,f170",
                Self::secid(&symbol)
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.efinance".into(),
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
            let count = days.clamp(1, 10_000);
            let end = chrono::Local::now().date_naive();
            let start = end - chrono::Duration::days(count as i64 + 20);
            let url = format!(
                "https://push2his.eastmoney.com/api/qt/stock/kline/get?secid={}&fields1=f1,f2,f3,f4,f5,f6&fields2=f51,f52,f53,f54,f55,f56,f57,f58,f59,f60,f61&klt=101&fqt=1&beg={}&end={}&lmt={}",
                Self::secid(&symbol),
                start.format("%Y%m%d"),
                end.format("%Y%m%d"),
                count
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.efinance".into(),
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

#[async_trait]
impl Plugin for EfinanceProvider {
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
    fn parses_efinance_fixture() {
        let body = r#"{"data":{"f43":1728.0,"f44":1735.0,"f45":1690.0,"f46":1700.0,"f47":123456.0,"f48":213456789.0,"f58":"贵州茅台","f60":1699.0,"f169":29.0,"f170":1.71}}"#;
        let quote = EfinanceProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.change_percent, 1.71);
    }

    #[test]
    fn secid_maps_markets() {
        assert_eq!(EfinanceProvider::secid("600519"), "1.600519");
        assert_eq!(EfinanceProvider::secid("000001"), "0.000001");
    }

    #[test]
    fn parses_eastmoney_kline_rows() {
        let body = r#"{"data":{"code":"600519","klines":["2026-12-25,1700.0,1728.0,1735.0,1690.0,123456,213456789.0,2.65,1.71,29.0,0.10","2026-12-26,1728.0,1750.0,1760.0,1720.0,130000,228000000.0,2.31,1.27,22.0,0.11"]}}"#;
        let bars = EfinanceProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].trade_date, "2026-12-25");
        assert_eq!(bars[0].open, 1700.0);
        assert_eq!(bars[0].close, 1728.0);
        assert_eq!(bars[0].high, 1735.0);
        assert_eq!(bars[0].low, 1690.0);
        assert_eq!(bars[0].volume, 123456.0);
        assert_eq!(bars[1].prev_close, Some(1728.0));
    }
}
