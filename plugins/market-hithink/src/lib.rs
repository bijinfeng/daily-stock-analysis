//! HiThink (同花顺 finskill) historical price adapter. The host API is
//! `https://fuyao.aicubes.cn/api/a-share/prices/historical` with `X-api-key`.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

const BASE: &str = "https://fuyao.aicubes.cn";
const HISTORICAL_PATH: &str = "/api/a-share/prices/historical";

#[derive(Clone)]
pub struct HiThinkProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    api_key: Option<String>,
}

impl HiThinkProvider {
    pub fn new(transport: Arc<dyn HttpClient>, api_key: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.hithink")
                .name("HiThink")
                .description("同花顺 A-share historical prices API")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:fuyao.aicubes.cn")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {"apiKey": {"type": "string", "secret": true}}
                }))
                .build(),
            transport,
            api_key,
        }
    }

    /// Columns exposed by the upstream historical endpoint; the exact set can
    /// vary with account permissions, so selection is by field name.
    pub fn parse_history(symbol: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.hithink".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid HiThink JSON: {error}"),
        })?;
        if value.get("code").and_then(|v| v.as_i64()).unwrap_or(0) != 0 {
            return Err(PluginError::Lifecycle {
                plugin: "market.hithink".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!(
                    "HiThink error: {}",
                    value.get("message").and_then(|v| v.as_str()).unwrap_or("unknown")
                ),
            });
        }
        // Live shape: {code:0, data:{item:[{date_ms, open_price, ...}]}}.
        // Legacy fixture shapes stay accepted.
        let rows = value
            .pointer("/data/item")
            .or_else(|| value.pointer("/data/items"))
            .or_else(|| value.get("data"))
            .and_then(|v| v.as_array())
            .cloned()
            .or_else(|| value.as_array().cloned())
            .unwrap_or_default();
        let mut bars: Vec<DailyBar> = Vec::new();
        for row in rows {
            let Some(object) = row.as_object() else { continue };
            let get = |keys: &[&str]| -> Option<f64> {
                keys.iter().find_map(|key| {
                    let value = object.get(*key)?;
                    value
                        .as_f64()
                        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                })
            };
            let text = |keys: &[&str]| -> String {
                keys.iter()
                    .find_map(|key| object.get(*key).and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_owned()
            };
            let Some(close) = get(&["close_price", "close", "c"]) else { continue };
            let prev_close = bars.last().map(|previous| previous.close);
            let trade_date = text(&["date", "trade_date", "t"]);
            let trade_date = if trade_date.is_empty() {
                get(&["date_ms"]).and_then(ms_to_date).unwrap_or_default()
            } else {
                trade_date
            };
            bars.push(DailyBar {
                symbol: market_core::symbol::normalize(symbol),
                trade_date,
                open: get(&["open_price", "open", "o"]).unwrap_or(close),
                high: get(&["high_price", "high", "h"]).unwrap_or(close),
                low: get(&["low_price", "low", "l"]).unwrap_or(close),
                close,
                volume: get(&["volume", "vol", "v"]).unwrap_or(0.0),
                amount: get(&["turnover", "amount", "a"]),
                source: "market.hithink".into(),
                prev_close,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }
}

fn a_share_code(raw: &str) -> Result<String> {
    let code = market_core::symbol::normalize(raw);
    if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) {
        Ok(code)
    } else {
        Err(PluginError::Lifecycle {
            plugin: "market.hithink".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "HiThink supports 6-digit A-share stocks only".into(),
        })
    }
}

fn ms_to_date(ms: f64) -> Option<String> {
    // Timestamps are milliseconds since the epoch in Asia/Shanghai (UTC+8).
    let millis = ms as i64;
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|utc| (utc + chrono::Duration::hours(8)).format("%Y-%m-%d").to_string())
}

#[async_trait]
impl MarketDataProvider for HiThinkProvider {
    fn id(&self) -> &str {
        "market.hithink"
    }

    async fn quote(&self, _symbol: &str) -> Result<Quote> {
        Err(PluginError::Lifecycle {
            plugin: "market.hithink".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "HiThink exposes historical prices only".into(),
        })
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let code = a_share_code(&symbol)?;
            let key = provider.api_key.as_deref().unwrap_or("");
            if key.is_empty() {
                return Err(PluginError::InvalidConfig {
                    plugin: "market.hithink".into(),
                    message: "apiKey is not configured".into(),
                });
            }
            let suffix = if code.starts_with('6') || code.starts_with('5') { "SH" } else { "SZ" };
            let now_ms = chrono::Utc::now().timestamp_millis();
            let start_ms = now_ms - (days as i64).max(1) * 86_400_000;
            let url = format!(
                "{BASE}{HISTORICAL_PATH}?thscode={code}.{suffix}&interval=1d&start={start_ms}&end={now_ms}&adjust=none"
            );
            let body = provider
                .transport
                .send_with_headers(
                    "GET",
                    &url,
                    &[("X-api-key", key), ("Accept", "application/json")],
                    None,
                )
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.hithink".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message: message.replace(key, "***"),
                })?
                .body;
            Self::parse_history(&symbol, &body)
        })
        .await
    }

    fn supports(&self, symbol: &str, operation: market_core::ProviderOperation) -> bool {
        operation == market_core::ProviderOperation::History && a_share_code(symbol).is_ok()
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
impl Plugin for HiThinkProvider {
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
    fn parses_historical_rows() {
        let body = r#"{"code":0,"message":"ok","data":{"item":[{"date_ms":1798128000000,"open_price":1700.0,"high_price":1735.0,"low_price":1690.0,"close_price":1728.0,"volume":123456,"turnover":213456789.0},{"date_ms":1798214400000,"open_price":1728.0,"high_price":1760.0,"low_price":1720.0,"close_price":1750.0,"volume":130000,"turnover":228000000.0}]}}"#;
        let bars = HiThinkProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].trade_date, "2026-12-25");
        assert_eq!(bars[0].amount, Some(213456789.0));
        assert_eq!(bars[1].prev_close, Some(1728.0));
    }

    #[test]
    fn parses_legacy_fixture_shape() {
        let body = r#"{"code":0,"data":{"items":[{"date":"2026-12-25","open":1700.0,"high":1735.0,"low":1690.0,"close":1728.0,"volume":123456}]}}"#;
        let bars = HiThinkProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].close, 1728.0);
    }

    #[test]
    fn surfaces_business_errors() {
        let body = r#"{"code":401,"message":"invalid api key"}"#;
        let error = HiThinkProvider::parse_history("600519", body).unwrap_err();
        assert!(error.to_string().contains("invalid api key"));
    }

    #[test]
    fn restricts_to_a_share_stocks() {
        assert_eq!(a_share_code("600519").unwrap(), "600519");
        assert!(a_share_code("AAPL").is_err());
    }
}
