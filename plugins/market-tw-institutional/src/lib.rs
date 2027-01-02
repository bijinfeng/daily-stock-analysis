//! Taiwan institutional-investor net buy/sell adapter. TWSE T86 for listed
//! (`.TW`) and TPEx OpenAPI for OTC (`.TWO`), matching the upstream fetcher.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, InstitutionalFlow, MarketDataProvider, ProviderHealth, Quote};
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
                .provides("market.institutional_flow")
                .capability("network.http:www.twse.com.tw")
                .capability("network.http:www.tpex.org.tw")
                .build(),
            transport,
        }
    }

    /// T86 columns are matched by name, not position: a reordered feed must
    /// not silently attribute one institution's shares to another.
    pub fn parse_twse(symbol: &str, body: &str, trade_date: &str) -> Result<InstitutionalFlow> {
        requires_tw(symbol)?;
        let value: Value = serde_json::from_str(body)
            .map_err(|error| flow_error(format!("invalid TWSE JSON: {error}")))?;
        let target = market_core::symbol::normalize(symbol);
        let target = target.trim_end_matches(".TW").trim_end_matches(".TWO");
        let fields = value
            .get("fields")
            .and_then(Value::as_array)
            .ok_or_else(|| flow_error("TWSE has no fields header"))?;
        let index = |key: &str| fields.iter().position(|field| field.as_str() == Some(key));
        let code_index = index("證券代號").ok_or_else(|| flow_error("TWSE has no code field"))?;
        let row = value
            .get("data")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter().filter_map(Value::as_array).find(|row| {
                    row.get(code_index)
                        .and_then(Value::as_str)
                        .is_some_and(|code| code.trim() == target)
                })
            })
            .ok_or_else(|| flow_error(format!("TWSE has no row for {target}")))?;
        let cell = |key: &str| index(key).and_then(|index| row.get(index));
        let foreign_net = required_number(cell("外陸資買賣超股數(不含外資自營商)"))?;
        let trust_net = required_number(cell("投信買賣超股數"))?;
        let dealer_net = required_number(cell("自營商買賣超股數"))?;
        let total_net = total_or_sum(
            cell("三大法人買賣超股數"),
            foreign_net,
            trust_net,
            dealer_net,
        )?;
        let date = value
            .get("date")
            .and_then(Value::as_str)
            .unwrap_or(trade_date);
        validate_date(date)?;
        Ok(InstitutionalFlow {
            symbol: target.to_owned(),
            name: cell("證券名稱")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned(),
            trade_date: date.to_owned(),
            foreign_net,
            trust_net,
            dealer_net,
            total_net,
            source: "market.tw_institutional".into(),
        })
    }

    pub fn parse_tpex(symbol: &str, body: &str) -> Result<InstitutionalFlow> {
        requires_tw(symbol)?;
        let value: Value = serde_json::from_str(body)
            .map_err(|error| flow_error(format!("invalid TPEx JSON: {error}")))?;
        let target = market_core::symbol::normalize(symbol);
        let target = target.trim_end_matches(".TWO").trim_end_matches(".TW");
        let row = value
            .as_array()
            .and_then(|rows| {
                rows.iter().find(|row| {
                    row.get("SecuritiesCompanyCode")
                        .and_then(Value::as_str)
                        .is_some_and(|code| code.trim() == target)
                })
            })
            .ok_or_else(|| flow_error(format!("TPEx has no row for {target}")))?;
        let foreign_net = required_number(row.get("Foreign Investors include Mainland Area Investors (Foreign Dealers excluded)-Difference"))?;
        let trust_net = required_number(row.get("SecuritiesInvestmentTrustCompanies-Difference"))?;
        let dealer_net = required_number(row.get("Dealers-Difference"))?;
        let total_net = total_or_sum(
            row.get("TotalDifference"),
            foreign_net,
            trust_net,
            dealer_net,
        )?;
        let raw_date = row.get("Date").and_then(Value::as_str).unwrap_or("");
        let trade_date =
            if raw_date.len() == 7 && raw_date.bytes().all(|byte| byte.is_ascii_digit()) {
                let year = raw_date[..3]
                    .parse::<i32>()
                    .map_err(|_| flow_error("invalid TPEx date"))?
                    + 1911;
                format!("{year}{}", &raw_date[3..])
            } else {
                return Err(flow_error("invalid TPEx Minguo date"));
            };
        validate_date(&trade_date)?;
        Ok(InstitutionalFlow {
            symbol: target.to_owned(),
            name: row
                .get("CompanyName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned(),
            trade_date,
            foreign_net,
            trust_net,
            dealer_net,
            total_net,
            source: "market.tw_institutional".into(),
        })
    }
}

fn flow_error(message: impl Into<String>) -> PluginError {
    PluginError::Lifecycle {
        plugin: "market.tw_institutional".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: message.into(),
    }
}

fn parse_tw_number(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    value.as_i64().or_else(|| {
        let cleaned: String = value
            .as_str()?
            .chars()
            .filter(|c| !c.is_whitespace() && *c != ',')
            .collect();
        cleaned.parse().ok()
    })
}

fn required_number(value: Option<&Value>) -> Result<i64> {
    parse_tw_number(value).ok_or_else(|| flow_error("missing or invalid institutional component"))
}

fn total_or_sum(value: Option<&Value>, foreign: i64, trust: i64, dealer: i64) -> Result<i64> {
    if let Some(total) = parse_tw_number(value) {
        return Ok(total);
    }
    foreign
        .checked_add(trust)
        .and_then(|sum| sum.checked_add(dealer))
        .ok_or_else(|| flow_error("institutional total exceeds signed share range"))
}

fn validate_date(date: &str) -> Result<()> {
    chrono::NaiveDate::parse_from_str(date, "%Y%m%d")
        .map(|_| ())
        .map_err(|_| flow_error("invalid institutional trade date"))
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

    async fn quote(&self, _symbol: &str) -> Result<Quote> {
        Err(flow_error("institutional flows are not price quotes"))
    }

    fn supports_institutional_flow(&self, symbol: &str) -> bool {
        requires_tw(symbol).is_ok()
    }

    async fn institutional_flow(&self, symbol: &str) -> Result<Option<InstitutionalFlow>> {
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
                return Self::parse_tpex(&symbol, &body).map(Some);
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
            Self::parse_twse(&symbol, &body, &date).map(Some)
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

    fn supports(&self, _symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        false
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
        let body = r#"{"fields":["證券代號","證券名稱","外陸資買賣超股數(不含外資自營商)","投信買賣超股數","自營商買賣超股數","三大法人買賣超股數"],"data":[["2330","台積電","1000","500","0","1500"]]}"#;
        let flow = TwInstitutionalProvider::parse_twse("2330.TW", body, "20261226").unwrap();
        assert_eq!(flow.name, "台積電");
        assert_eq!(flow.total_net, 1500);
    }

    #[test]
    fn parses_tpex_fixture() {
        let body = r#"[{"SecuritiesCompanyCode":"6505","CompanyName":"台塑化","Foreign Investors include Mainland Area Investors (Foreign Dealers excluded)-Difference":"1,200","SecuritiesInvestmentTrustCompanies-Difference":"300","Dealers-Difference":"0","TotalDifference":"1,500","Date":"1151226"}]"#;
        let flow = TwInstitutionalProvider::parse_tpex("6505.TWO", body).unwrap();
        assert_eq!(flow.name, "台塑化");
        assert_eq!(flow.total_net, 1500);
    }

    #[test]
    fn twse_flow_is_signed_shares_not_a_price() {
        for (raw, expected) in [("-1,500", -1500), ("1,500", 1500)] {
            let body = serde_json::json!({
                "fields": ["證券代號", "證券名稱", "外陸資買賣超股數(不含外資自營商)", "投信買賣超股數", "自營商買賣超股數", "三大法人買賣超股數"],
                "date": "20261226",
                "data": [["2330", "台積電", "-1000", "500", "-1000", raw]]
            }).to_string();
            let flow = TwInstitutionalProvider::parse_twse("2330.TW", &body, "20261226").unwrap();
            let value = serde_json::to_value(flow).unwrap();
            assert_eq!(value["totalNet"], expected);
            assert_eq!(value["foreignNet"], -1000);
            assert_eq!(value["trustNet"], 500);
            assert_eq!(value["dealerNet"], -1000);
            assert!(value.get("price").is_none());
            assert!(value.get("volume").is_none());
        }
    }

    #[test]
    fn tpex_flow_preserves_official_negative_total_and_all_components() {
        let body = r#"[{"SecuritiesCompanyCode":"6505","CompanyName":"台塑化","Foreign Investors include Mainland Area Investors (Foreign Dealers excluded)-Difference":"-1,200","SecuritiesInvestmentTrustCompanies-Difference":"300","Dealers-Difference":"-600","TotalDifference":"-1,500","Date":"1151226"}]"#;
        let value =
            serde_json::to_value(TwInstitutionalProvider::parse_tpex("6505.TWO", body).unwrap())
                .unwrap();
        assert_eq!(value["totalNet"], -1500);
        assert_eq!(value["foreignNet"], -1200);
        assert_eq!(value["trustNet"], 300);
        assert_eq!(value["dealerNet"], -600);
        assert_eq!(value["tradeDate"], "20261226");
        assert!(value.get("price").is_none());
    }

    #[tokio::test]
    async fn institutional_provider_cannot_supply_registry_quotes_or_history() {
        let transport = Arc::new(dsa_service_http::FixtureTransport::default());
        transport.add("GET https://www.tpex.org.tw/openapi/v1/tpex_3insti_daily_trading", dsa_service_http::FixtureResponse {
            status: 200, headers: Default::default(),
            body: r#"[{"SecuritiesCompanyCode":"6505","CompanyName":"台塑化","Foreign Investors include Mainland Area Investors (Foreign Dealers excluded)-Difference":"-1200","SecuritiesInvestmentTrustCompanies-Difference":"300","Dealers-Difference":"-600","TotalDifference":"-1500","Date":"1151226"}]"#.into(),
        });
        let provider = Arc::new(TwInstitutionalProvider::new(transport));
        let registry = market_core::MarketRegistry::default();
        registry.register(provider.clone());
        assert!(
            registry.lookup_quote("6505.TWO").await.is_err(),
            "signed flow must not be selected as a price"
        );
        assert!(registry.cached_quote("6505.TWO").is_none());
        assert!(!provider.supports("6505.TWO", market_core::ProviderOperation::Quote));
        assert!(!provider.supports("6505.TWO", market_core::ProviderOperation::History));
        assert!(provider.quote("6505.TWO").await.is_err());
        assert!(provider.supports_institutional_flow("6505.TWO"));
        assert!(!provider.supports_institutional_flow("AAPL"));
        // Quote/history selection and even a direct quote call left the local
        // fixture unconsumed; only the independent flow operation fetches it.
        let flow = provider
            .institutional_flow("6505.TWO")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(flow.total_net, -1500);
        assert_eq!(flow.trade_date, "20261226");
    }

    #[test]
    fn twse_headers_keep_components_aligned_and_payload_date_wins() {
        let body = r#"{"date":"20261225","fields":["三大法人買賣超股數","自營商買賣超股數","證券代號","投信買賣超股數","外陸資買賣超股數(不含外資自營商)"],"data":[["-1500","-600","2330","300","-1200"]]}"#;
        let flow = TwInstitutionalProvider::parse_twse("2330.TW", body, "20261226").unwrap();
        assert_eq!(
            (
                flow.foreign_net,
                flow.trust_net,
                flow.dealer_net,
                flow.total_net
            ),
            (-1200, 300, -600, -1500)
        );
        assert_eq!(flow.trade_date, "20261225");
    }

    #[test]
    fn missing_total_uses_signed_component_sum_but_missing_component_is_not_zero() {
        for (total, expected) in [("--", -1500), ("0", 0), ("1500", 1500)] {
            let mut row = serde_json::json!({
                "SecuritiesCompanyCode": "6505", "Date": "1151226",
                "Foreign Investors include Mainland Area Investors (Foreign Dealers excluded)-Difference": -1200,
                "SecuritiesInvestmentTrustCompanies-Difference": "300",
                "Dealers-Difference": "-600", "TotalDifference": total,
            });
            let body = serde_json::json!([row.clone()]).to_string();
            let flow = TwInstitutionalProvider::parse_tpex("6505.TWO", &body).unwrap();
            assert_eq!(flow.total_net, expected);
            row.as_object_mut().unwrap().remove("Dealers-Difference");
            let body = serde_json::json!([row]).to_string();
            assert!(TwInstitutionalProvider::parse_tpex("6505.TWO", &body).is_err());
        }
    }

    #[test]
    fn invalid_flow_dates_do_not_produce_attributed_records() {
        let body = r#"[{"SecuritiesCompanyCode":"6505","Foreign Investors include Mainland Area Investors (Foreign Dealers excluded)-Difference":"0","SecuritiesInvestmentTrustCompanies-Difference":"0","Dealers-Difference":"0","TotalDifference":"0","Date":"1151332"}]"#;
        assert!(TwInstitutionalProvider::parse_tpex("6505.TWO", body).is_err());
        assert!(
            TwInstitutionalProvider::parse_twse("2330.TW", r#"{"data":[["2330"]]}"#, "20261226")
                .is_err()
        );
    }

    #[test]
    fn rejects_non_taiwan_symbols() {
        assert!(requires_tw("600519").is_err());
        assert!(requires_tw("2330.TW").is_ok());
    }
}
