//! 妙想 (Miaoxiang/DFCF) natural-language query API. The upstream client posts
//! `{"toolQuery": "..."}` to `https://mkapi2.dfcfs.com/finskillshub/api/claw/query`
//! with an `apikey` header and reads `dataTableDTOList`.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

const BASE: &str = "https://mkapi2.dfcfs.com/finskillshub/api/claw/query";

#[derive(Clone)]
pub struct MiaoxiangProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    api_key: Option<String>,
}

impl MiaoxiangProvider {
    pub fn new(transport: Arc<dyn HttpClient>, api_key: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.miaoxiang")
                .name("Miaoxiang")
                .description("妙想 natural-language market data API (supplement only)")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:mkapi2.dfcfs.com")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {"apiKey": {"type": "string", "secret": true}}
                }))
                .build(),
            transport,
            api_key,
        }
    }

    pub fn query_body(symbol: &str) -> String {
        let code = market_core::symbol::normalize(symbol);
        serde_json::json!({"toolQuery": format!("{code} 最新行情 收盘价 涨跌幅")}).to_string()
    }

    /// Reads the two response shapes the upstream client accepts:
    /// `data.data.searchDataResultDTO.dataTableDTOList` and `data.dataTableDTOList`.
    pub fn parse_quote(symbol: &str, body: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.miaoxiang".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid Miaoxiang JSON: {error}"),
        })?;
        if value.get("status").and_then(|v| v.as_i64()).unwrap_or(0) != 0 {
            return Err(PluginError::Lifecycle {
                plugin: "market.miaoxiang".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!(
                    "Miaoxiang error: {}",
                    value.get("message").and_then(|v| v.as_str()).unwrap_or("unknown")
                ),
            });
        }
        let tables = value
            .pointer("/data/data/searchDataResultDTO/dataTableDTOList")
            .or_else(|| value.pointer("/data/dataTableDTOList"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let table = tables.first().ok_or_else(|| PluginError::Lifecycle {
            plugin: "market.miaoxiang".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Miaoxiang returned no data tables".into(),
        })?;
        let name_map = table.get("nameMap").cloned().unwrap_or(Value::Null);
        let header_lookup = |index: usize| -> String {
            match &name_map {
                Value::Object(map) => map.get(&index.to_string()).and_then(|v| v.as_str()).unwrap_or("").to_owned(),
                Value::Array(items) => items.get(index).and_then(|v| v.as_str()).unwrap_or("").to_owned(),
                _ => String::new(),
            }
        };
        let row = table
            .get("dataList")
            .or_else(|| table.get("rows"))
            .and_then(|v| v.as_array())
            .and_then(|rows| rows.first())
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.miaoxiang".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Miaoxiang data table has no rows".into(),
            })?;
        let values = row
            .as_object()
            .map(|object| {
                let mut indexed: Vec<(usize, f64)> = Vec::new();
                for (key, value) in object {
                    if let Ok(index) = key.parse::<usize>() {
                        if let Some(number) = value.as_f64().or_else(|| value.as_str().and_then(|t| t.parse().ok())) {
                            indexed.push((index, number));
                        }
                    }
                }
                indexed.sort_by_key(|(index, _)| *index);
                indexed
            })
            .unwrap_or_default();
        let find = |needle: &str| -> Option<f64> {
            values.iter().find_map(|(index, number)| {
                header_lookup(*index).contains(needle).then_some(*number)
            })
        };
        let find_text = |needle: &str| -> Option<String> {
            let width = match &name_map {
                Value::Object(map) => map.len(),
                Value::Array(items) => items.len(),
                _ => 0,
            };
            (0..width).find_map(|index| {
                if !header_lookup(index).contains(needle) {
                    return None;
                }
                row.get(index.to_string())
                    .and_then(|value| value.as_str())
                    .map(str::to_owned)
            })
        };
        let price = find("最新价")
            .or_else(|| find("收盘价"))
            .filter(|v| *v > 0.0)
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.miaoxiang".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "Miaoxiang table has no price column".into(),
            })?;
        let prev_close = find("昨收").unwrap_or(0.0);
        let change_percent = find("涨跌幅").unwrap_or(0.0);
        let change = find("涨跌额").unwrap_or(price - prev_close);
        let market = market_core::symbol::market_of(symbol);
        Ok(Quote {
            symbol: market_core::symbol::normalize(symbol),
            name: find_text("名称").unwrap_or_default(),
            price,
            prev_close,
            change,
            change_percent,
            open: find("开盘"),
            high: find("最高"),
            low: find("最低"),
            volume: find("成交量").unwrap_or(0.0),
            amount: find("成交额"),
            source: "market.miaoxiang".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: String::new(),
        })
    }
}

#[async_trait]
impl MarketDataProvider for MiaoxiangProvider {
    fn id(&self) -> &str {
        "market.miaoxiang"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let key = provider.api_key.as_deref().unwrap_or("");
            if key.is_empty() {
                return Err(PluginError::InvalidConfig {
                    plugin: "market.miaoxiang".into(),
                    message: "apiKey is not configured".into(),
                });
            }
            let body = provider
                .transport
                .send_with_headers(
                    "POST",
                    BASE,
                    &[("apikey", key), ("Content-Type", "application/json")],
                    Some(&Self::query_body(&symbol)),
                )
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.miaoxiang".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message: message.replace(key, "***"),
                })?
                .body;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
        Err(PluginError::Lifecycle {
            plugin: "market.miaoxiang".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Miaoxiang is a quote supplement only".into(),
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
impl Plugin for MiaoxiangProvider {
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
    fn parses_data_table_fixture() {
        let body = r#"{"status":0,"data":{"dataTableDTOList":[{"nameMap":{"0":"股票名称","1":"最新价","2":"涨跌幅","3":"昨收"},"dataList":[{"0":"贵州茅台","1":1728.0,"2":1.71,"3":1699.0}]}]}}"#;
        let quote = MiaoxiangProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.change_percent, 1.71);
        assert_eq!(quote.prev_close, 1699.0);
        assert_eq!(quote.name, "贵州茅台");
    }

    #[test]
    fn handles_nested_response_shape() {
        let body = r#"{"status":0,"data":{"data":{"searchDataResultDTO":{"dataTableDTOList":[{"nameMap":["名称","收盘价"],"dataList":[{"0":"贵州茅台","1":1728.0}]}]}}}}"#;
        let quote = MiaoxiangProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.price, 1728.0);
    }

    #[test]
    fn query_mentions_normalized_symbol_and_price_columns() {
        let body = MiaoxiangProvider::query_body("sh600519");
        assert!(body.contains("600519"));
        assert!(body.contains("最新行情"));
    }
}
