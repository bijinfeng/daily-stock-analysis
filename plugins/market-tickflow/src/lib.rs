//! TickFlow REST adapter.
//!
//! Endpoints and payloads follow the official `tickflow` Python SDK 0.1.27:
//! `GET /v1/quotes?symbols=...` returns `{data: [Quote]}`, `GET /v1/klines`
//! returns columnar `CompactKlineData`, and authentication is the lowercase
//! `x-api-key` header against `https://api.tickflow.org`.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

const DEFAULT_BASE: &str = "https://api.tickflow.org";

#[derive(Clone)]
pub struct TickflowProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    api_key: Option<String>,
    base_url: String,
}

fn error(message: impl Into<String>) -> PluginError {
    PluginError::Lifecycle {
        plugin: "market.tickflow".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: message.into(),
    }
}

impl TickflowProvider {
    pub fn new(transport: Arc<dyn HttpClient>, api_key: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.tickflow")
                .name("TickFlow")
                .description("TickFlow A-share quote and kline API")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:api.tickflow.org")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "apiKey": {"type": "string", "secret": true},
                        "baseUrl": {"type": "string"}
                    }
                }))
                .build(),
            transport,
            api_key,
            base_url: DEFAULT_BASE.into(),
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// `600519` -> `600519.SH`, `000001` -> `000001.SZ`, `920748` -> `920748.BJ`.
    pub fn tickflow_symbol(raw: &str) -> Option<String> {
        let code = symbol::normalize(raw);
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let suffix = if code.starts_with('6') || code.starts_with('5') {
            "SH"
        } else if code.starts_with('9') {
            "BJ"
        } else {
            "SZ"
        };
        Some(format!("{code}.{suffix}"))
    }

    fn key(&self) -> Result<&str> {
        self.api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| PluginError::InvalidConfig {
                plugin: "market.tickflow".into(),
                message: "apiKey is not configured".into(),
            })
    }

    /// Parses `GET /v1/quotes` response (`Quote` in the SDK's generated model):
    /// `{symbol, last_price, prev_close, open, high, low, volume, amount,
    /// timestamp, ...}`.
    pub fn parse_quote(raw: &str, body: &str) -> Result<Quote> {
        let value: Value =
            serde_json::from_str(body).map_err(|e| error(format!("invalid TickFlow JSON: {e}")))?;
        let row = value
            .get("data")
            .and_then(|data| data.as_array())
            .and_then(|rows| rows.first())
            .or_else(|| value.get("data").filter(|data| data.is_object()))
            .or_else(|| value.as_array().and_then(|rows| rows.first()))
            .or_else(|| value.is_object().then_some(&value))
            .ok_or_else(|| error("TickFlow returned no quote rows"))?;
        let num = |keys: &[&str]| -> Option<f64> {
            keys.iter()
                .find_map(|key| row.get(*key).and_then(|v| v.as_f64()))
        };
        let price = num(&["last_price", "last", "price", "close"])
            .filter(|value| *value > 0.0)
            .ok_or_else(|| error("TickFlow returned no price"))?;
        let prev_close = num(&["prev_close", "pre_close"]).unwrap_or(0.0);
        let change = price - prev_close;
        let change_percent = if prev_close != 0.0 {
            change / prev_close * 100.0
        } else {
            0.0
        };
        let market = symbol::market_of(raw);
        Ok(Quote {
            symbol: symbol::normalize(raw),
            name: row
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
            price,
            prev_close,
            change,
            change_percent,
            open: num(&["open"]),
            high: num(&["high"]),
            low: num(&["low"]),
            volume: num(&["volume", "vol"]).unwrap_or(0.0),
            amount: num(&["amount", "turnover"]),
            source: "market.tickflow".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: row
                .get("timestamp")
                .map(|value| value.to_string().trim_matches('"').to_owned())
                .unwrap_or_default(),
        })
    }

    /// Parses the columnar `CompactKlineData` returned by `GET /v1/klines`:
    /// `{data: {timestamp: [...], open: [...], high: [...], low: [...],
    /// close: [...], volume: [...], amount: [...]}}`.
    pub fn parse_history(raw: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value =
            serde_json::from_str(body).map_err(|e| error(format!("invalid TickFlow JSON: {e}")))?;
        let data = value.get("data").unwrap_or(&value);
        let Some(columns) = data.as_object() else {
            return Err(error("TickFlow kline response is not an object"));
        };
        let column = |name: &str| -> Vec<Value> {
            columns
                .get(name)
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
        };
        let timestamps = column("timestamp");
        let opens = column("open");
        let highs = column("high");
        let lows = column("low");
        let closes = column("close");
        let volumes = column("volume");
        let amounts = column("amount");
        let len = timestamps.len().min(closes.len());
        let mut bars: Vec<DailyBar> = Vec::with_capacity(len);
        for index in 0..len {
            let Some(close) = closes[index].as_f64() else { continue };
            let date = timestamp_to_date(timestamps[index].as_i64());
            let prev_close = bars.last().map(|previous: &DailyBar| previous.close);
            bars.push(DailyBar {
                symbol: symbol::normalize(raw),
                trade_date: date,
                open: opens.get(index).and_then(Value::as_f64).unwrap_or(close),
                high: highs.get(index).and_then(Value::as_f64).unwrap_or(close),
                low: lows.get(index).and_then(Value::as_f64).unwrap_or(close),
                close,
                volume: volumes.get(index).and_then(Value::as_f64).unwrap_or(0.0),
                amount: amounts.get(index).and_then(Value::as_f64),
                source: "market.tickflow".into(),
                prev_close,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }
}

/// TickFlow timestamps are milliseconds since the epoch in Asia/Shanghai.
fn timestamp_to_date(timestamp: Option<i64>) -> String {
    timestamp
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|utc| (utc + chrono::Duration::hours(8)).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

#[async_trait]
impl MarketDataProvider for TickflowProvider {
    fn id(&self) -> &str {
        "market.tickflow"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let key = provider.key()?;
            let code = Self::tickflow_symbol(&symbol)
                .ok_or_else(|| error("TickFlow supports A-share/ETF symbols only"))?;
            let url = format!(
                "{}/v1/quotes?symbols={code}",
                provider.base_url.trim_end_matches('/')
            );
            let body = provider
                .transport
                .send_with_headers("GET", &url, &[("x-api-key", key)], None)
                .map_err(|message| error(message.replace(key, "***")))?
                .body;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let key = provider.key()?;
            let code = Self::tickflow_symbol(&symbol)
                .ok_or_else(|| error("TickFlow supports A-share/ETF symbols only"))?;
            let count = days.clamp(1, 10_000);
            let url = format!(
                "{}/v1/klines?symbol={code}&period=1d&count={count}&adjust=forward",
                provider.base_url.trim_end_matches('/')
            );
            let body = provider
                .transport
                .send_with_headers("GET", &url, &[("x-api-key", key)], None)
                .map_err(|message| error(message.replace(key, "***")))?
                .body;
            Self::parse_history(&symbol, &body)
        })
        .await
    }

    fn supports(&self, symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        Self::tickflow_symbol(symbol).is_some()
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
impl Plugin for TickflowProvider {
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
    fn maps_a_share_symbols() {
        assert_eq!(TickflowProvider::tickflow_symbol("600519").unwrap(), "600519.SH");
        assert_eq!(TickflowProvider::tickflow_symbol("000001").unwrap(), "000001.SZ");
        assert_eq!(TickflowProvider::tickflow_symbol("920748").unwrap(), "920748.BJ");
        assert!(TickflowProvider::tickflow_symbol("AAPL").is_none());
    }

    #[test]
    fn parses_sdk_quote_shape() {
        let body = r#"{"data":[{"symbol":"600519.SH","last_price":1728.0,"prev_close":1699.0,"open":1700.0,"high":1735.0,"low":1690.0,"volume":123456,"amount":213456789.0,"timestamp":1798128000000,"region":"CN","ext":{"change_pct":1.71}}]}"#;
        let quote = TickflowProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.prev_close, 1699.0);
        assert!((quote.change_percent - 1.706_886).abs() < 1e-3);
        assert_eq!(quote.volume, 123456.0);
        assert_eq!(quote.source, "market.tickflow");
    }

    #[test]
    fn parses_columnar_kline_shape() {
        let body = r#"{"data":{"timestamp":[1798128000000,1798214400000],"open":[1700.0,1728.0],"high":[1735.0,1760.0],"low":[1690.0,1720.0],"close":[1728.0,1750.0],"volume":[123456,130000],"amount":[213456789.0,228000000.0]}}"#;
        let bars = TickflowProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].trade_date, "2026-12-25");
        assert_eq!(bars[1].trade_date, "2026-12-26");
        assert_eq!(bars[1].open, 1728.0);
        assert_eq!(bars[1].close, 1750.0);
        assert_eq!(bars[1].volume, 130000.0);
        assert_eq!(bars[1].prev_close, Some(1728.0));
    }
}
