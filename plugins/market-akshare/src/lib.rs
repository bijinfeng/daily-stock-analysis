//! AkShare adapter without the Python runtime.
//!
//! AkShare itself is a Python aggregation layer. The upstream `AkshareFetcher`
//! calls `ak.stock_zh_a_hist` (Eastmoney `push2his`, forward adjusted) first
//! and falls back to Sina; realtime quotes read Sina (`hq.sinajs.cn`). This
//! plugin speaks those underlying HTTP endpoints directly.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use std::sync::Arc;

#[derive(Clone)]
pub struct AkshareProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl AkshareProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.akshare")
                .name("AkShare (direct endpoints)")
                .description("AkShare A-share quote via its Sina upstream endpoint")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:hq.sinajs.cn")
                .capability("network.http:finance.sina.com.cn")
                .capability("network.http:push2his.eastmoney.com")
                .build(),
            transport,
        }
    }

    pub fn parse_quote(symbol_raw: &str, body: &str) -> Result<Quote> {
        crate::sina::parse_quote("market.akshare", symbol_raw, body)
    }

    pub fn parse_history(symbol_raw: &str, body: &str) -> Result<Vec<DailyBar>> {
        // Sina daily kline JSON: [{"day":"2026-12-25","open":"...","high":"...",...}]
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
                plugin: "market.akshare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!("invalid Sina kline JSON: {error}"),
            })?;
        let mut bars: Vec<DailyBar> = Vec::new();
        for row in rows {
            let num = |key: &str| {
                row.get(key)
                    .and_then(|value| value.as_str())
                    .and_then(|text| text.parse::<f64>().ok())
                    .or_else(|| row.get(key).and_then(|value| value.as_f64()))
            };
            let Some(close) = num("close") else { continue };
            let prev_close = bars.last().map(|previous| previous.close);
            bars.push(DailyBar {
                symbol: symbol::normalize(symbol_raw),
                trade_date: row.get("day").and_then(|value| value.as_str()).unwrap_or("").to_owned(),
                open: num("open").unwrap_or(close),
                high: num("high").unwrap_or(close),
                low: num("low").unwrap_or(close),
                close,
                volume: num("volume").unwrap_or(0.0),
                amount: None,
                source: "market.akshare".into(),
                prev_close,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }

    /// Eastmoney `push2his` kline parser (AkShare's `stock_zh_a_hist` shape).
    pub fn parse_eastmoney_history(symbol_raw: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: serde_json::Value =
            serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
                plugin: "market.akshare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!("invalid Eastmoney kline JSON: {error}"),
            })?;
        let rows = value
            .pointer("/data/klines")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut bars: Vec<DailyBar> = Vec::new();
        for row in rows {
            let Some(cells) = row.as_str() else { continue };
            let fields: Vec<&str> = cells.split(',').collect();
            if fields.len() < 7 {
                continue;
            }
            let num = |index: usize| fields.get(index).and_then(|v| v.parse::<f64>().ok());
            let (Some(open), Some(close), Some(high), Some(low)) = (num(1), num(2), num(3), num(4))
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
                source: "market.akshare".into(),
                prev_close,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }
}

/// Shared Sina payload parsing so the AkShare plugin does not duplicate the format.
mod sina {
    use super::*;

    pub fn parse_quote(source: &str, symbol_raw: &str, body: &str) -> Result<Quote> {
        let payload = body
            .split_once('=')
            .map(|(_, value)| value.trim().trim_end_matches(';').trim_matches('"'))
            .unwrap_or(body.trim());
        let fields: Vec<&str> = payload.split(',').collect();
        if fields.len() < 32 {
            return Err(PluginError::Lifecycle {
                plugin: source.into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "malformed Sina quote payload".into(),
            });
        }
        let parse = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let price = parse(3);
        let prev_close = parse(2);
        let change = price - prev_close;
        let market = symbol::market_of(symbol_raw);
        Ok(Quote {
            symbol: symbol::normalize(symbol_raw),
            name: fields.first().copied().unwrap_or("").to_owned(),
            price,
            prev_close,
            change,
            change_percent: if prev_close != 0.0 { change / prev_close * 100.0 } else { 0.0 },
            open: Some(parse(1)),
            high: Some(parse(4)),
            low: Some(parse(5)),
            volume: parse(8),
            amount: fields.get(9).and_then(|v| v.parse().ok()),
            source: source.into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: format!("{} {}", fields.get(30).unwrap_or(&""), fields.get(31).unwrap_or(&"")),
        })
    }
}

#[async_trait]
impl MarketDataProvider for AkshareProvider {
    fn id(&self) -> &str {
        "market.akshare"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let code = symbol::cn_prefixed(&symbol);
            let url = format!("https://hq.sinajs.cn/list={code}");
            let body = provider
                .transport
                .send_with_headers("GET", &url, &[("Referer", "https://finance.sina.com.cn")], None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.akshare".into(),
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
            if let Ok(bars) = provider.eastmoney_history_blocking(&symbol, days) {
                if !bars.is_empty() {
                    return Ok(bars);
                }
            }
            provider.sina_history_blocking(&symbol, days)
        })
        .await
    }

    fn supports(&self, symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        let code = symbol::normalize(symbol);
        code.len() == 6 && code.chars().all(|c| c.is_ascii_digit())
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

impl AkshareProvider {
    /// Upstream's first choice: `ak.stock_zh_a_hist` (`klt=101`, `fqt=1`).
    fn eastmoney_history_blocking(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let code = symbol::normalize(symbol_raw);
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err(PluginError::Lifecycle {
                plugin: "market.akshare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Eastmoney kline supports 6-digit A-share codes only".into(),
            });
        }
        let market = if code.starts_with('6') || code.starts_with('5') || code.starts_with('9') {
            "1"
        } else {
            "0"
        };
        let count = days.clamp(1, 10_000);
        let url = format!(
            "https://push2his.eastmoney.com/api/qt/stock/kline/get?secid={market}.{code}&fields1=f1,f2,f3,f4,f5,f6&fields2=f51,f52,f53,f54,f55,f56,f57,f58,f59,f60,f61&klt=101&fqt=1&lmt={count}"
        );
        let body = self
            .transport
            .send("GET", &url, None)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.akshare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message,
            })?
            .body;
        Self::parse_eastmoney_history(symbol_raw, &body)
    }

    /// Fallback path: Sina daily kline.
    fn sina_history_blocking(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let code = symbol::cn_prefixed(symbol_raw);
        let url = format!(
            "https://quotes.sina.cn/cn/api/json_v2.php/CN_MarketDataService.getKLineData?symbol={code}&scale=240&ma=no&datalen={days}"
        );
        let body = self
            .transport
            .send("GET", &url, None)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.akshare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message,
            })?
            .body;
        Self::parse_history(symbol_raw, &body)
    }
}

#[async_trait]
impl Plugin for AkshareProvider {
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
    fn parses_sina_quote_fixture() {
        let body = "var hq_str_sh600519=\"贵州茅台,1700.00,1699.00,1728.00,1735.00,1690.00,1727.90,1728.00,123456,213456789.00,100,1727.90,200,1727.80,300,1727.70,400,1727.60,500,1727.50,600,1728.10,700,1728.20,800,1728.30,900,1728.40,1000,1728.50,2026-12-28,15:00:00,00\";";
        let quote = AkshareProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.source, "market.akshare");
    }

    #[test]
    fn parses_sina_kline_fixture() {
        let body = r#"[{"day":"2026-12-25","open":"1700.000","high":"1735.000","low":"1690.000","close":"1728.000","volume":"123456"},{"day":"2026-12-26","open":"1728.000","high":"1760.000","low":"1720.000","close":"1750.000","volume":"130000"}]"#;
        let bars = AkshareProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].prev_close, Some(1728.0));
        assert_eq!(bars[1].source, "market.akshare");
    }

    #[test]
    fn parses_eastmoney_history_fixture() {
        let body = r#"{"data":{"klines":["2026-12-25,1700.0,1728.0,1735.0,1690.0,123456,213456789.0,2.65,1.71,29.0,0.10"]}}"#;
        let bars = AkshareProvider::parse_eastmoney_history("600519", body).unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].close, 1728.0);
        assert_eq!(bars[0].amount, Some(213456789.0));
    }
}
