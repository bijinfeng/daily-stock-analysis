//! Taiwan institutional-investor net buy/sell adapter. TWSE T86 for listed
//! (`.TW`) and TPEx OpenAPI for OTC (`.TWO`), matching the upstream fetcher.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub struct TwInstitutionalProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl TwInstitutionalProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.tw_institutional")
                .name("Taiwan Institutional Investors")
                .description("TWSE T86 / TPEx institutional net buy-sell (Taiwan only)")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:www.twse.com.tw")
                .capability("network.http:www.tpex.org.tw")
                .build(),
            transport,
        }
    }

    /// Parses TWSE T86 JSON rows. Columns are positional:
    /// 0 證券代號, 1 證券名稱, 4 外陸資買賣超, 7 投信買賣超, 10 自營商買賣超, 11 三大法人買賣超.
    pub fn parse_twse(symbol: &str, body: &str, trade_date: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.tw_institutional".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid TWSE JSON: {error}"),
        })?;
        let target = market_core::symbol::normalize(symbol);
        let target = target.trim_end_matches(".TW").trim_end_matches(".TWO");
        let rows = value.get("data").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let row = rows
            .iter()
            .find_map(|row| {
                let cells = row.as_array()?;
                let code = cells.first()?.as_str()?.trim();
                (code == target).then_some(cells)
            })
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.tw_institutional".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!("TWSE has no row for {target}"),
            })?;
        let net = parse_tw_number(row.get(11).and_then(|v| v.as_str()).unwrap_or("0"));
        Ok(Quote {
            symbol: target.to_owned(),
            name: row.get(1).and_then(|v| v.as_str()).unwrap_or("").trim().to_owned(),
            price: net,
            prev_close: 0.0,
            change: net,
            change_percent: 0.0,
            open: None,
            high: None,
            low: None,
            volume: net.abs(),
            amount: None,
            source: "market.tw_institutional".into(),
            market: Some("tw".into()),
            currency: Some("TWD".into()),
            as_of: trade_date.to_owned(),
        })
    }

    pub fn parse_tpex(symbol: &str, body: &str) -> Result<Quote> {
        let value: Value = serde_json::from_str(body).map_err(|error| PluginError::Lifecycle {
            plugin: "market.tw_institutional".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("invalid TPEx JSON: {error}"),
        })?;
        let target = market_core::symbol::normalize(symbol);
        let target = target.trim_end_matches(".TWO").trim_end_matches(".TW");
        let rows = value.as_array().cloned().unwrap_or_default();
        let row = rows
            .iter()
            .find(|row| {
                row.get("SecuritiesCompanyCode")
                    .or_else(|| row.get("Code"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|code| code.trim() == target)
            })
            .ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.tw_institutional".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: format!("TPEx has no row for {target}"),
            })?;
        let num = |key: &str| -> f64 {
            row.get(key)
                .and_then(|v| v.as_str())
                .map(parse_tw_number)
                .unwrap_or(0.0)
        };
        let net = num("TotalNetBuySell")
            .abs()
            .max(num("ForeignInvestorsNetBuySell") + num("InvestmentTrustNetBuySell"));
        Ok(Quote {
            symbol: target.to_owned(),
            name: row
                .get("CompanyName")
                .or_else(|| row.get("Name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
            price: net,
            prev_close: 0.0,
            change: net,
            change_percent: 0.0,
            open: None,
            high: None,
            low: None,
            volume: net,
            amount: None,
            source: "market.tw_institutional".into(),
            market: Some("tw".into()),
            currency: Some("TWD".into()),
            as_of: row
                .get("Date")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
        })
    }
}

fn parse_tw_number(raw: &str) -> f64 {
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace() && *c != ',').collect();
    cleaned.parse::<f64>().unwrap_or(0.0)
}

fn requires_tw(symbol: &str) -> Result<()> {
    let upper = symbol.trim().to_ascii_uppercase();
    if upper.ends_with(".TW") || upper.ends_with(".TWO") {
        Ok(())
    } else {
        Err(PluginError::Lifecycle {
            plugin: "market.tw_institutional".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Taiwan institutional data requires .TW or .TWO suffix".into(),
        })
    }
}

#[async_trait]
impl MarketDataProvider for TwInstitutionalProvider {
    fn id(&self) -> &str {
        "market.tw_institutional"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            requires_tw(&symbol)?;
            if symbol.trim().to_ascii_uppercase().ends_with(".TWO") {
                let body = provider
                    .transport
                    .send("GET", "https://www.tpex.org.tw/openapi/v1/tpex_3insti_daily_trading", None)
                    .map_err(|message| PluginError::Lifecycle {
                        plugin: "market.tw_institutional".into(),
                        phase: dsa_plugin_api::LifecyclePhase::Start,
                        message,
                    })?
                    .body;
                return Self::parse_tpex(&symbol, &body);
            }
            let date = chrono::Utc::now().format("%Y%m%d").to_string();
            let url = format!(
                "https://www.twse.com.tw/rwd/zh/fund/T86?response=json&date={date}&selectType=ALLBUT0999"
            );
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.tw_institutional".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_twse(&symbol, &body, &date)
        })
        .await
    }

    async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
        Err(PluginError::Lifecycle {
            plugin: "market.tw_institutional".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Taiwan institutional data has no OHLC history endpoint".into(),
        })
    }

    fn supports(&self, symbol: &str, operation: market_core::ProviderOperation) -> bool {
        operation == market_core::ProviderOperation::Quote && requires_tw(symbol).is_ok()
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
impl Plugin for TwInstitutionalProvider {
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
    fn parses_twse_fixture() {
        let body = r#"{"data":[["2330","台積電","0","0","1000","0","0","500","0","0","0","1500","0"]]}"#;
        let quote = TwInstitutionalProvider::parse_twse("2330.TW", body, "20261226").unwrap();
        assert_eq!(quote.name, "台積電");
        assert_eq!(quote.volume, 1500.0);
    }

    #[test]
    fn parses_tpex_fixture() {
        let body = r#"[{"SecuritiesCompanyCode":"6505","CompanyName":"台塑化","ForeignInvestorsNetBuySell":"1,200","InvestmentTrustNetBuySell":"300","TotalNetBuySell":"1,500","Date":"20261226"}]"#;
        let quote = TwInstitutionalProvider::parse_tpex("6505.TWO", body).unwrap();
        assert_eq!(quote.name, "台塑化");
        assert_eq!(quote.volume, 1500.0);
    }

    #[test]
    fn rejects_non_taiwan_symbols() {
        assert!(requires_tw("600519").is_err());
        assert!(requires_tw("2330.TW").is_ok());
    }
}
