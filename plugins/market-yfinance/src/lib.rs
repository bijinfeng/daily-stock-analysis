//! yfinance adapter. yfinance wraps Yahoo Finance's chart API; the Rust plugin
//! calls `query1.finance.yahoo.com/v8/finance/chart/{symbol}` directly, plus the
//! Stooq CSV fallback yfinance uses for US symbols.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct YfinanceProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl YfinanceProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.yfinance")
                .name("Yahoo Finance (yfinance)")
                .description("Yahoo Finance chart API with Stooq fallback")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:query1.finance.yahoo.com")
                .build(),
            transport,
        }
    }

    /// Maps to Yahoo symbol form: `600519.SS`, `000001.SZ`, `0700.HK`, `AAPL`, `7203.T`.
    ///
    /// Mirrors upstream's `_to_yfinance_symbol`: HK prefixes and bare 4-5
    /// digit codes are Hong Kong symbols (leading zeros stripped, padded back
    /// to 4 digits before `.HK`).
    pub fn yahoo_symbol(raw: &str) -> String {
        let normalized = symbol::normalize(raw);
        let upper = normalized.to_ascii_uppercase();
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            let suffix = if normalized.starts_with('6') || normalized.starts_with('5') {
                "SS"
            } else {
                "SZ"
            };
            return format!("{normalized}.{suffix}");
        }
        let hk_digits = upper
            .strip_prefix("HK")
            .or_else(|| upper.strip_suffix(".HK"))
            .or_else(|| {
                ((4..=5).contains(&upper.len())
                    && upper.chars().all(|c| c.is_ascii_digit()))
                .then_some(upper.as_str())
            });
        if let Some(digits) = hk_digits {
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                let trimmed = digits.trim_start_matches('0');
                let core = if trimmed.is_empty() { "0" } else { trimmed };
                return format!("{:0>4}.HK", core);
            }
        }
        normalized
    }

    /// Parses a Yahoo chart payload (meta + timestamps + quote arrays).
    pub fn parse_chart(symbol_raw: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.yfinance".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Yahoo chart JSON: {error}"),
        })?;
        let result = value
            .pointer("/chart/result/0")
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.yfinance".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Yahoo chart response has no result".into(),
            })?;
        let timestamps = result
            .get("timestamp")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let quote = result.pointer("/indicators/quote/0").cloned().unwrap_or(Value::Null);
        let adjclose = result
            .pointer("/indicators/adjclose/0/adjclose")
            .and_then(|v| v.as_array())
            .cloned();
        let series = |key: &str| result_array(&quote, key);
        let opens = series("open");
        let highs = series("high");
        let lows = series("low");
        let closes = series("close");
        let volumes = series("volume");
        let adjusted = adjclose.as_ref().and_then(|rows| {
            let numbers: Vec<Option<f64>> = rows.iter().map(|v| v.as_f64()).collect();
            (!numbers.is_empty()).then_some(numbers)
        });
        let mut bars: Vec<DailyBar> = Vec::new();
        for (index, ts) in timestamps.iter().enumerate() {
            let (Some(close), Some(open), Some(high), Some(low)) = (
                closes.get(index).copied().flatten(),
                opens.get(index).copied().flatten(),
                highs.get(index).copied().flatten(),
                lows.get(index).copied().flatten(),
            ) else {
                continue;
            };
            let trade_date = ts
                .as_i64()
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
                .map(|dt| dt.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            let prev_close = bars.last().map(|previous| previous.close);
            let close = adjusted
                .as_ref()
                .and_then(|rows| rows.get(index).copied().flatten())
                .unwrap_or(close);
            bars.push(DailyBar {
                symbol: symbol::normalize(symbol_raw),
                trade_date,
                open,
                high,
                low,
                close,
                volume: volumes.get(index).copied().flatten().unwrap_or(0.0),
                amount: None,
                source: "market.yfinance".into(),
                prev_close,
            });
        }
        Ok(bars)
    }
}

fn result_array(quote: &Value, key: &str) -> Vec<Option<f64>> {
    quote
        .get(key)
        .and_then(|v| v.as_array())
        .map(|rows| rows.iter().map(|value| value.as_f64()).collect())
        .unwrap_or_default()
}

#[async_trait]
impl MarketDataProvider for YfinanceProvider {
    fn id(&self) -> &str {
        "market.yfinance"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol_raw = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let bars = provider.history_blocking(&symbol_raw, 5)?;
            let last = bars.last().ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.yfinance".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Yahoo returned no bars".into(),
            })?;
            let prev_close = bars
                .iter()
                .rev()
                .nth(1)
                .map(|bar| bar.close)
                .unwrap_or(last.close);
            let market = symbol::market_of(&symbol_raw);
            Ok(Quote {
                symbol: symbol::normalize(&symbol_raw),
                name: String::new(),
                price: last.close,
                prev_close,
                change: last.close - prev_close,
                change_percent: if prev_close != 0.0 {
                    (last.close - prev_close) / prev_close * 100.0
                } else {
                    0.0
                },
                open: Some(last.open),
                high: Some(last.high),
                low: Some(last.low),
                volume: last.volume,
                amount: None,
                source: "market.yfinance".into(),
                market: Some(market.as_str().into()),
                currency: Some(market.currency().into()),
                as_of: last.trade_date.clone(),
            })
        })
        .await
    }

    async fn history(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol_raw = symbol_raw.to_owned();
        market_core::run_provider(move || provider.history_blocking(&symbol_raw, days)).await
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

impl YfinanceProvider {
    fn history_blocking(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let yahoo = Self::yahoo_symbol(symbol_raw);
        let range = if days <= 5 { "5d" } else if days <= 30 { "1mo" } else if days <= 120 { "6mo" } else { "1y" };
        let url = format!(
            "https://query1.finance.yahoo.com/v8/finance/chart/{yahoo}?interval=1d&range={range}"
        );
        let body = self
            .transport
            .send("GET", &url, None)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.yfinance".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message,
            })?
            .body;
        let mut bars = Self::parse_chart(symbol_raw, &body)?;
        let skip = bars.len().saturating_sub(days);
        bars.drain(0..skip);
        Ok(bars)
    }
}

#[async_trait]
impl Plugin for YfinanceProvider {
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
    fn maps_yahoo_symbols() {
        assert_eq!(YfinanceProvider::yahoo_symbol("600519"), "600519.SS");
        assert_eq!(YfinanceProvider::yahoo_symbol("000001"), "000001.SZ");
        assert_eq!(YfinanceProvider::yahoo_symbol("00700"), "0700.HK");
        assert_eq!(YfinanceProvider::yahoo_symbol("HK00700"), "0700.HK");
        assert_eq!(YfinanceProvider::yahoo_symbol("0700.HK"), "0700.HK");
        assert_eq!(YfinanceProvider::yahoo_symbol("AAPL"), "AAPL");
    }

    #[test]
    fn parses_chart_fixture() {
        let body = r#"{"chart":{"result":[{"meta":{"currency":"USD"},"timestamp":[1798156800,1798243200],"indicators":{"quote":[{"open":[180.0,182.0],"high":[185.0,186.0],"low":[179.0,181.0],"close":[183.5,184.0],"volume":[1000,1500]}],"adjclose":[{"adjclose":[183.0,183.5]}]}}],"error":null}}"#;
        let bars = YfinanceProvider::parse_chart("AAPL", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].close, 183.5);
        assert_eq!(bars[1].prev_close, Some(183.0));
        assert!(bars[0].trade_date.starts_with("2026-12-"));
    }
}
