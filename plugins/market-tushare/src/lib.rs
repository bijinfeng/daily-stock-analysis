//! Tushare Pro HTTP adapter: POST `https://api.tushare.pro` with `api_name=quotation`.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::{FixtureResponse, HttpClient};
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct TushareProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    token: Option<String>,
    endpoint: String,
}

impl TushareProvider {
    pub fn new(transport: Arc<dyn HttpClient>, token: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.tushare")
                .name("Tushare Pro")
                .description("Tushare Pro quotation API")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:api.tushare.pro")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {"token": {"type": "string", "secret": true}}
                }))
                .build(),
            transport,
            token,
            endpoint: "https://api.tushare.pro".into(),
        }
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    /// Tushare uses `600519.SH`, `000001.SZ`, `920748.BJ`.
    pub fn ts_code(raw: &str) -> String {
        let normalized = market_core::symbol::normalize(raw);
        if market_core::symbol::market_of(raw) == market_core::symbol::Market::Hk {
            let digits = normalized.trim_start_matches("HK");
            return format!("{digits:0>5}.HK");
        }
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            let suffix = if normalized.starts_with('6') || normalized.starts_with('5') {
                "SH"
            } else if normalized.starts_with('9') {
                "BJ"
            } else {
                "SZ"
            };
            return format!("{normalized}.{suffix}");
        }
        normalized
    }

    pub fn parse_quote(symbol: &str, body: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.tushare".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Tushare JSON: {error}"),
        })?;
        if value.get("code").and_then(|v| v.as_i64()).unwrap_or(-1) != 0 {
            return Err(PluginError::Lifecycle {
                plugin: "market.tushare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!(
                    "Tushare error: {}",
                    value
                        .get("msg")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                ),
            });
        }
        let fields: Vec<String> = value
            .pointer("/data/fields")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let row = value
            .pointer("/data/items/0")
            .and_then(|v| v.as_array())
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.tushare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Tushare response has no data rows".into(),
            })?;
        let get = |key: &str| -> Option<f64> {
            let index = fields.iter().position(|field| field == key)?;
            let value = row.get(index)?;
            value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        };
        let price = get("price")
            .filter(|v| *v > 0.0)
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.tushare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Tushare response has no price".into(),
            })?;
        let prev_close = get("pre_close").unwrap_or(0.0);
        let change = get("change").unwrap_or(price - prev_close);
        let change_percent = get("pct_chg").unwrap_or_else(|| {
            if prev_close != 0.0 {
                change / prev_close * 100.0
            } else {
                0.0
            }
        });
        let text = |key: &str| -> String {
            fields
                .iter()
                .position(|field| field == key)
                .and_then(|index| row.get(index))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_owned()
        };
        let market = market_core::symbol::market_of(symbol);
        Ok(Quote {
            symbol: market_core::symbol::normalize(symbol),
            name: text("name"),
            price,
            prev_close,
            change,
            change_percent,
            open: get("open"),
            high: get("high"),
            low: get("low"),
            volume: get("vol").unwrap_or(0.0),
            amount: get("amount"),
            source: "market.tushare".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: text("trade_time"),
        })
    }

    pub fn parse_history(symbol: &str, body: &str) -> Result<Vec<DailyBar>> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.tushare".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Tushare JSON: {error}"),
        })?;
        if value.get("code").and_then(|v| v.as_i64()).unwrap_or(-1) != 0 {
            return Err(PluginError::Lifecycle {
                plugin: "market.tushare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!(
                    "Tushare error: {}",
                    value
                        .get("msg")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                ),
            });
        }
        let fields: Vec<String> = value
            .pointer("/data/fields")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| i.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let rows = value
            .pointer("/data/items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        // Upstream daily/fund_daily use lots and thousands of currency units.
        // hk_daily is already in shares/currency. Do not extend CN scaling to
        // unrelated markets or to the separate quotation endpoint.
        let (volume_scale, amount_scale) = match market_core::symbol::market_of(symbol) {
            market_core::symbol::Market::Cn => (100.0, 1000.0),
            _ => (1.0, 1.0),
        };
        let mut bars: Vec<DailyBar> = Vec::new();
        for row in rows {
            let Some(row) = row.as_array() else { continue };
            let get = |key: &str| -> Option<f64> {
                let index = fields.iter().position(|field| field == key)?;
                let value = row.get(index)?;
                value
                    .as_f64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            };
            let text = |key: &str| -> String {
                fields
                    .iter()
                    .position(|field| field == key)
                    .and_then(|index| row.get(index))
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_owned()
            };
            let Some(close) = get("close") else { continue };
            bars.push(DailyBar {
                symbol: market_core::symbol::normalize(symbol),
                trade_date: text("trade_date"),
                open: get("open").unwrap_or(close),
                high: get("high").unwrap_or(close),
                low: get("low").unwrap_or(close),
                close,
                volume: get("vol").unwrap_or(0.0) * volume_scale,
                amount: get("amount").map(|amount| amount * amount_scale),
                source: "market.tushare".into(),
                prev_close: None,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        for index in 1..bars.len() {
            bars[index].prev_close = Some(bars[index - 1].close);
        }
        Ok(bars)
    }

    fn call(&self, api_name: &str, params: Value, fields: &str) -> Result<String> {
        let token = self.token.as_deref().unwrap_or("");
        if token.is_empty() {
            return Err(PluginError::InvalidConfig {
                plugin: "market.tushare".into(),
                message: "token is not configured".into(),
            });
        }
        let payload = serde_json::json!({
            "api_name": api_name,
            "token": token,
            "params": params,
            "fields": fields,
        });
        self.transport
            .send("POST", &self.endpoint, Some(&payload.to_string()))
            .map(|FixtureResponse { body, .. }| body)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.tushare".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message,
            })
    }
}

#[async_trait]
impl MarketDataProvider for TushareProvider {
    fn id(&self) -> &str {
        "market.tushare"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let body = provider.call(
                "quotation",
                serde_json::json!({"ts_code": Self::ts_code(&symbol)}),
                "ts_code,name,price,pct_chg,change,vol,amount,high,low,open,pre_close,trade_time",
            )?;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let normalized = market_core::symbol::normalize(&symbol);
            let api = if market_core::symbol::market_of(&symbol) == market_core::symbol::Market::Hk
            {
                "hk_daily"
            } else if normalized.len() == 6
                && ["51", "52", "56", "58", "15", "16", "18"]
                    .iter()
                    .any(|prefix| normalized.starts_with(prefix))
            {
                "fund_daily"
            } else {
                "daily"
            };
            let body = provider.call(
                api,
                serde_json::json!({"ts_code": Self::ts_code(&symbol), "limit": days}),
                "ts_code,trade_date,open,high,low,close,vol,amount",
            )?;
            Self::parse_history(&symbol, &body)
        })
        .await
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: self
                .token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty()),
            latency_ms: None,
            last_error: None,
        }
    }
}

#[async_trait]
impl Plugin for TushareProvider {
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
    fn ts_codes_follow_exchange_suffix() {
        assert_eq!(TushareProvider::ts_code("600519"), "600519.SH");
        assert_eq!(TushareProvider::ts_code("000001"), "000001.SZ");
        assert_eq!(TushareProvider::ts_code("920748"), "920748.BJ");
    }

    #[test]
    fn parses_tushare_quote_fixture() {
        let body = r#"{"code":0,"msg":"","data":{"fields":["ts_code","name","price","pct_chg","change","vol","amount","high","low","open","pre_close","trade_time"],"items":[["600519.SH","贵州茅台",1728.0,1.71,29.0,123456,213456789.0,1735.0,1690.0,1700.0,1699.0,"2026-12-26 15:00:00"]]}}"#;
        let quote = TushareProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.name, "贵州茅台");
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.high, Some(1735.0));
    }

    #[test]
    fn parses_tushare_daily_fixture() {
        let body = r#"{"code":0,"msg":"","data":{"fields":["ts_code","trade_date","open","high","low","close","vol","amount"],"items":[["600519.SH","20261225",1700.0,1735.0,1690.0,1728.0,123456,213456789.0],["600519.SH","20261226",1728.0,1760.0,1720.0,1750.0,130000,228000000.0]]}}"#;
        let bars = TushareProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].prev_close, Some(1728.0));
    }

    struct RecordingTransport(std::sync::Mutex<Vec<Value>>);

    impl HttpClient for RecordingTransport {
        fn send(
            &self,
            method: &str,
            url: &str,
            body: Option<&str>,
        ) -> std::result::Result<FixtureResponse, String> {
            assert_eq!(method, "POST");
            assert_eq!(url, "https://api.tushare.pro");
            self.0
                .lock()
                .unwrap()
                .push(serde_json::from_str(body.unwrap()).unwrap());
            Ok(FixtureResponse {
                status: 200, headers: Default::default(),
                body: r#"{"code":0,"data":{"fields":["trade_date","close","vol","amount"],"items":[["20261225",11,2,3]]}}"#.into(),
            })
        }
    }

    #[tokio::test]
    async fn history_uses_market_specific_endpoint_and_units() {
        let transport = Arc::new(RecordingTransport(Default::default()));
        let provider = TushareProvider::new(transport.clone(), Some("fixture-token".into()));
        for (symbol, api, code, volume, amount) in [
            ("00700", "hk_daily", "00700.HK", 2.0, 3.0),
            ("600519", "daily", "600519.SH", 200.0, 3000.0),
            ("510300", "fund_daily", "510300.SH", 200.0, 3000.0),
            ("159915", "fund_daily", "159915.SZ", 200.0, 3000.0),
            ("HK00700", "hk_daily", "00700.HK", 2.0, 3.0),
            ("0700.HK", "hk_daily", "00700.HK", 2.0, 3.0),
        ] {
            let bars = provider.history(symbol, 10).await.unwrap();
            let calls = transport.0.lock().unwrap();
            let payload = calls.last().unwrap();
            assert_eq!(payload["api_name"], api, "{symbol}");
            assert_eq!(payload["params"]["ts_code"], code, "{symbol}");
            assert_eq!(bars[0].volume, volume, "{symbol}");
            assert_eq!(bars[0].amount, Some(amount), "{symbol}");
        }
    }

    #[test]
    fn cn_daily_and_fund_units_are_shares_and_currency() {
        let body = r#"{"code":0,"data":{"fields":["trade_date","open","high","low","close","vol","amount"],"items":[["20261225",10,12,9,11,2,3]]}}"#;
        for symbol in ["600519", "510300", "000001", "920748"] {
            let bars = TushareProvider::parse_history(symbol, body).unwrap();
            assert_eq!(bars[0].volume, 200.0, "{symbol}");
            assert_eq!(bars[0].amount, Some(3000.0), "{symbol}");
        }
    }

    #[test]
    fn hk_daily_units_are_not_scaled() {
        let body = r#"{"code":0,"data":{"fields":["trade_date","close","vol","amount"],"items":[["20261225",11,2,3]]}}"#;
        for symbol in ["00700", "HK00700", "0700.HK"] {
            let bars = TushareProvider::parse_history(symbol, body).unwrap();
            assert_eq!(bars[0].volume, 2.0);
            assert_eq!(bars[0].amount, Some(3.0));
        }
    }

    #[test]
    fn descending_history_derives_previous_close_in_date_order() {
        let body = r#"{"code":0,"data":{"fields":["trade_date","close","vol","amount"],"items":[["20261226",12,2,3],["20261225",11,2,3]]}}"#;
        let bars = TushareProvider::parse_history("600519", body).unwrap();
        assert_eq!(bars[0].trade_date, "20261225");
        assert_eq!(bars[0].prev_close, None);
        assert_eq!(bars[1].prev_close, Some(11.0));
        assert_eq!(bars[1].change_percent(), Some(100.0 / 11.0));
    }

    #[test]
    fn surfaces_tushare_business_error() {
        let body = r#"{"code":40203,"msg":"抱歉，您没有访问该接口的权限","data":null}"#;
        let error = TushareProvider::parse_quote("600519", body).unwrap_err();
        assert!(error.to_string().contains("没有访问该接口的权限"));
    }
}
