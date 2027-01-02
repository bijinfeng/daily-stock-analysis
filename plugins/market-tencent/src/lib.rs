//! Tencent quote adapter. Parsing is kept pure so fixtures can validate the wire format
//! without network access.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{
    AdjustmentMode, AdjustmentSpec, AmountUnit, CapabilityAvailability, CapabilityUnavailable,
    DailyBar, DataUnits, MarketDataProvider, ProviderCapability, ProviderHealth, ProviderOperation,
    Quote, VolumeUnit,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct TencentProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl TencentProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.tencent")
                .name("Tencent Finance")
                .description("Tencent A-share and global quote endpoint")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:qt.gtimg.cn")
                .build(),
            transport,
        }
    }

    pub fn parse_quote(symbol: &str, body: &str) -> Result<Quote> {
        let payload = body
            .split_once('=')
            .map(|(_, value)| value.trim().trim_end_matches(';').trim_matches('"'))
            .unwrap_or(body.trim());
        let fields: Vec<&str> = payload.split('~').collect();
        if fields.len() < 5 {
            return Err(PluginError::Lifecycle {
                plugin: "market.tencent".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "malformed Tencent quote payload".into(),
            });
        }
        let parse = |index: usize| -> f64 {
            fields
                .get(index)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0)
        };
        let price = parse(3);
        let prev_close = parse(4);
        let change = if price != 0.0 && prev_close != 0.0 {
            price - prev_close
        } else {
            parse(31)
        };
        let change_percent = if prev_close != 0.0 && price != 0.0 {
            change / prev_close * 100.0
        } else {
            parse(32)
        };
        let normalized_symbol = market_core::symbol::normalize(symbol);
        Ok(Quote {
            symbol: normalized_symbol,

            name: fields.get(1).copied().unwrap_or("").into(),
            price,
            prev_close,
            change,
            change_percent,
            open: fields.get(5).and_then(|v| v.parse().ok()),
            high: fields.get(33).and_then(|v| v.parse().ok()),
            low: fields.get(34).and_then(|v| v.parse().ok()),
            volume: market_core::convert_volume(parse(6), volume_unit(symbol)),
            amount: fields.get(37).and_then(|v| v.parse().ok()),
            source: "market.tencent".into(),
            market: Some(market_core::symbol::market_of(symbol).as_str().into()),
            currency: Some(market_core::symbol::market_of(symbol).currency().into()),
            as_of: fields.get(30).copied().unwrap_or("").into(),
        })
    }

    pub fn parse_history(symbol: &str, body: &str) -> Result<Vec<DailyBar>> {
        let mut bars = Vec::new();
        for line in body.lines().skip(1) {
            let fields: Vec<&str> = line.split(',').collect();
            if fields.len() < 7 {
                continue;
            }
            let open = fields[1].parse::<f64>().unwrap_or(0.0);
            let close = fields[2].parse::<f64>().unwrap_or(0.0);
            let high = fields[3].parse::<f64>().unwrap_or(0.0);
            let low = fields[4].parse::<f64>().unwrap_or(0.0);
            let volume = market_core::convert_volume(
                fields[5].parse::<f64>().unwrap_or(0.0),
                volume_unit(symbol),
            );
            let amount = fields.get(6).and_then(|v| v.parse::<f64>().ok());
            if open == 0.0 && close == 0.0 {
                continue;
            }
            bars.push(DailyBar {
                symbol: symbol.into(),
                trade_date: fields[0].into(),
                open,
                high,
                low,
                close,
                volume,
                amount,
                source: "market.tencent".into(),
                prev_close: None,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        for index in 1..bars.len() {
            bars[index].prev_close = Some(bars[index - 1].close);
        }
        Ok(bars)
    }

    fn request(&self, symbol: &str) -> Result<String> {
        let code = normalize_symbol(symbol);
        let url = format!("https://qt.gtimg.cn/q={code}");
        self.transport
            .send_with_headers("GET", &url, &[("Referer", "https://finance.qq.com")], None)
            .map(|response| response.body)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.tencent".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message,
            })
    }
}

fn volume_unit(symbol: &str) -> VolumeUnit {
    match market_core::symbol::market_of(symbol) {
        market_core::symbol::Market::Cn
            if !market_core::symbol::normalize(symbol).starts_with("688") => VolumeUnit::Lots,
        market_core::symbol::Market::Cn => VolumeUnit::Shares,
        market_core::symbol::Market::Hk => VolumeUnit::Native,
        _ => VolumeUnit::Native,
    }
}

fn normalize_symbol(symbol: &str) -> String {
    let trimmed = symbol.trim();
    let lower = trimmed.to_ascii_lowercase();
    if ["sh", "sz", "hk", "us"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        let normalized = market_core::symbol::normalize(trimmed);
        if market_core::symbol::market_of(trimmed) == market_core::symbol::Market::Hk {
            let code = normalized.trim_start_matches("HK").trim_start_matches('.');
            return format!("hk{:0>5}", code);
        }
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            return market_core::symbol::cn_prefixed(&normalized);
        }
        return lower;
    }
    let normalized = market_core::symbol::normalize(trimmed);
    match market_core::symbol::market_of(trimmed) {
        market_core::symbol::Market::Hk => {
            let code = normalized.trim_start_matches("HK").trim_start_matches('.');
            format!("hk{:0>5}", code)
        }
        market_core::symbol::Market::Cn => market_core::symbol::cn_prefixed(&normalized),
        _ => format!("us{}", normalized.trim_end_matches(".US")),
    }
}

#[async_trait]
impl MarketDataProvider for TencentProvider {
    fn id(&self) -> &str {
        "market.tencent"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let code = symbol.to_owned();
        market_core::run_provider(move || {
            let body = provider.request(&code)?;
            TencentProvider::parse_quote(&code, &body)
        })
        .await
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let code = symbol.to_owned();
        market_core::run_provider(move || provider.history_blocking(&code, days)).await
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }

    fn supports(&self, symbol: &str, _operation: ProviderOperation) -> bool {
        matches!(
            market_core::symbol::market_of(symbol),
            market_core::symbol::Market::Cn | market_core::symbol::Market::Hk
        )
    }

    fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
        let market = market_core::symbol::market_of(symbol);
        let supported = matches!(
            market,
            market_core::symbol::Market::Cn | market_core::symbol::Market::Hk
        );
        let units = match market {
            market_core::symbol::Market::Cn => DataUnits {
                volume: VolumeUnit::Shares,
                amount: AmountUnit::Currency,
            },
            market_core::symbol::Market::Hk => DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Currency,
            },
            _ => DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Unavailable,
            },
        };
        ProviderCapability {
            provider: self.id().into(),
            market,
            operation,
            availability: if supported {
                CapabilityAvailability::Available
            } else {
                CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
            },
            units,
            adjustment: AdjustmentSpec {
                mode: if operation == ProviderOperation::History {
                    AdjustmentMode::Qfq
                } else {
                    AdjustmentMode::Native
                },
                factor: None,
            },
        }
    }
}

impl TencentProvider {
    fn history_blocking(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let code = normalize_symbol(symbol);
        let range = if code.starts_with("sh") { "sh" } else { "sz" };
        let url = format!(
            "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get?param={code},day,,,{days},qfq"
        );
        let body = self
            .transport
            .send("GET", &url, None)
            .map_err(|message| PluginError::Lifecycle {
                plugin: "market.tencent".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message,
            })?
            .body;
        let value: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| PluginError::Lifecycle {
                plugin: "market.tencent".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: e.to_string(),
            })?;
        let rows = value
            .pointer(&format!("/data/{code}/qfqday"))
            .or_else(|| value.pointer(&format!("/data/{code}/day")))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut bars = Vec::new();
        for row in rows {
            let Some(values) = row.as_array() else {
                continue;
            };
            if values.len() < 6 {
                continue;
            }
            let text = |i: usize| values.get(i).and_then(|v| v.as_str()).unwrap_or("");
            let parse = |i: usize| text(i).parse::<f64>().unwrap_or(0.0);
            bars.push(DailyBar {
                symbol: symbol.into(),
                trade_date: text(0).into(),
                open: parse(1),
                close: parse(2),
                high: parse(3),
                low: parse(4),
                volume: market_core::convert_volume(parse(5), volume_unit(symbol)),
                amount: text(6).parse::<f64>().ok(),
                source: "market.tencent".into(),
                prev_close: None,
            });
        }
        let _ = range;
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        for index in 1..bars.len() {
            bars[index].prev_close = Some(bars[index - 1].close);
        }
        Ok(bars)
    }
}

#[async_trait]
impl Plugin for TencentProvider {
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
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use std::collections::HashMap;

    #[test]
    fn parses_tencent_quote_fixture() {
        let body = "v_sh600519=\"1~贵州茅台~600519~1728.00~1700.00~...~1728.00~...\";";
        let quote = TencentProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.name, "贵州茅台");
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.prev_close, 1700.0);
        assert_eq!(quote.source, "market.tencent");
    }

    #[test]
    fn normalizes_supported_tencent_symbol_forms() {
        assert_eq!(normalize_symbol("600519"), "sh600519");
        assert_eq!(normalize_symbol("SZ.000001"), "sz000001");
        assert_eq!(normalize_symbol("00700.HK"), "hk00700");
        assert_eq!(normalize_symbol("HK00700"), "hk00700");
        assert_eq!(normalize_symbol("HK.00700"), "hk00700");
    }

    #[test]
    fn mainland_quote_lot_fixture_normalizes_to_shares() {
        let body = "v_sh600519=\"1~贵州茅台~600519~1728.00~1700.00~0~2~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~2026-12-28 15:00:00~1.65~0.10~0~0~0~0~0~100.0\";";
        let quote = TencentProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.volume, 200.0);
        assert_eq!(quote.symbol, "600519");
    }

    #[test]
    fn hk_quote_fixture_does_not_use_mainland_lot_conversion() {
        let body = "v_hk00700=\"1~腾讯控股~00700~418.20~420.60~0~2~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~2026-12-28 15:00:00~1.65~0.10~0~0~0~0~0~100.0\";";
        let quote = TencentProvider::parse_quote("00700.HK", body).unwrap();
        assert_eq!(quote.volume, 2.0);
        assert_eq!(quote.symbol, "HK00700");
    }

    #[test]
    fn history_volume_fixture_converts_cn_lots_and_preserves_hk_native() {
        let cn = TencentProvider::parse_history(
            "600519",
            "date,open,close,high,low,volume,amount\n2026-12-28,10,11,12,9,2,20\n",
        )
        .unwrap();
        assert_eq!(cn[0].volume, 200.0);

        let hk = TencentProvider::parse_history(
            "00700.HK",
            "date,open,close,high,low,volume,amount\n2026-12-28,10,11,12,9,2,20\n",
        )
        .unwrap();
        assert_eq!(hk[0].volume, 2.0);
    }

    #[test]
    fn star_quote_and_history_volumes_are_already_shares() {
        let quote_body = "v_sh688001=\"1~华兴源创~688001~10.00~9.00~0~2~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~2026-12-28 15:00:00~1.0~0.1~0~0~0~0~0~0~0~100.0\";";
        let quote = TencentProvider::parse_quote("688001", quote_body).unwrap();
        assert_eq!(quote.volume, 2.0);

        let history = TencentProvider::parse_history(
            "688001",
            "date,open,close,high,low,volume,amount\n2026-12-28,10,11,12,9,2,20\n",
        )
        .unwrap();
        assert_eq!(history[0].volume, 2.0);
    }

    #[test]
    fn reverse_history_fixture_is_sorted_before_prev_close_derivation() {
        let body = "date,open,close,high,low,volume,amount\n2026-12-29,12,13,14,11,2,20\n2026-12-28,10,11,12,9,3,30\n";
        let bars = TencentProvider::parse_history("600519", body).unwrap();
        assert_eq!(
            bars.iter()
                .map(|bar| bar.trade_date.as_str())
                .collect::<Vec<_>>(),
            ["2026-12-28", "2026-12-29"]
        );
        assert_eq!(bars[0].prev_close, None);
        assert_eq!(bars[1].prev_close, Some(11.0));
    }

    #[test]
    fn tencent_capabilities_are_market_scoped() {
        let provider = TencentProvider::new(Arc::new(FixtureTransport::default()));
        let cn = provider.capability("600519", ProviderOperation::History);
        let hk = provider.capability("00700.HK", ProviderOperation::Quote);
        let us = provider.capability("AAPL", ProviderOperation::Quote);
        assert_eq!(cn.availability, CapabilityAvailability::Available);
        assert_eq!(cn.units.volume, VolumeUnit::Shares);
        assert_eq!(cn.units.amount, AmountUnit::Currency);
        assert_eq!(cn.adjustment.mode, AdjustmentMode::Qfq);
        assert_eq!(hk.availability, CapabilityAvailability::Available);
        assert_eq!(hk.units.volume, VolumeUnit::Native);
        assert_eq!(
            us.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        );
    }

    #[test]
    fn malformed_fixture_is_rejected() {
        assert!(TencentProvider::parse_quote("600519", "v_sh600519=\"nope\";").is_err());
    }

    #[tokio::test]
    async fn uses_injected_fixture_transport() {
        let transport = Arc::new(FixtureTransport::default());
        let body = "v_sh600519=\"1~贵州茅台~600519~1728.00~1700.00~0~10~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~0~2026-12-28 15:00:00~1.65~0.10~0~0~0~0~0~0~0~0~100.0\";";
        transport.add(
            "GET https://qt.gtimg.cn/q=sh600519",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: body.into(),
            },
        );
        let provider = TencentProvider::new(transport);
        let quote = provider.quote("600519").await.unwrap();
        assert_eq!(quote.price, 1728.0);
    }
}
