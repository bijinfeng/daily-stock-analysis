//! Futu OpenD adapter (read-only).
//!
//! Futu quotes are only reachable through a local OpenD gateway; the wire
//! protocol is protobuf over TCP with an RSA/AES handshake, implemented by
//! `truefix-futu-client` (Apache-2.0 OR MIT). This plugin pulls snapshots and
//! daily K-lines — no trading API is imported or exposed.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use market_core::{
    AdjustmentMode, AdjustmentSpec, AmountUnit, CapabilityAvailability, CapabilityUnavailable,
    DailyBar, DataUnits, MarketDataProvider, ProviderCapability, ProviderHealth, ProviderOperation,
    Quote, VolumeUnit,
};
#[cfg(feature = "futu-client")]
use tokio::sync::Mutex;
#[cfg(feature = "futu-client")]
use truefix_futu_client::pb::qot_common::{KlType, RehabType};
#[cfg(feature = "futu-client")]
use truefix_futu_client::{FutuClient, FutuClientConfig};

/// Futu `QotMarket` values used by this plugin.
const MARKET_HK: i32 = 1;
const MARKET_US: i32 = 11;
const MARKET_SH: i32 = 21;
const MARKET_SZ: i32 = 22;

fn supported_market(market: market_core::symbol::Market) -> bool {
    matches!(
        market,
        market_core::symbol::Market::Cn
            | market_core::symbol::Market::Hk
            | market_core::symbol::Market::Us
    )
}

fn adjustment_mode_for_market(market: market_core::symbol::Market) -> AdjustmentMode {
    match market {
        market_core::symbol::Market::Hk => AdjustmentMode::None,
        market_core::symbol::Market::Cn | market_core::symbol::Market::Us => {
            AdjustmentMode::Forward
        }
        _ => AdjustmentMode::Native,
    }
}

#[cfg(feature = "futu-client")]
fn rehab_type_for_market(market: i32) -> RehabType {
    if market == MARKET_HK {
        RehabType::None
    } else {
        RehabType::Forward
    }
}

#[derive(Clone)]
pub struct FutuProvider {
    manifest: PluginManifest,
    host: String,
    port: u16,
    client_id: String,
    #[cfg(feature = "futu-client")]
    client: std::sync::Arc<Mutex<Option<FutuClient>>>,
}

fn error(message: impl Into<String>) -> PluginError {
    PluginError::Lifecycle {
        plugin: "market.futu".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: message.into(),
    }
}

impl FutuProvider {
    pub fn new(host: impl Into<String>, port: u16, client_id: impl Into<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.futu")
                .name("Futu OpenD")
                .description("Futu HK/A-share/US quote and daily K-line via a local OpenD gateway")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.sockets:127.0.0.1:11111")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "host": {"type": "string"},
                        "port": {"type": "number"},
                        "clientId": {"type": "string"}
                    }
                }))
                .build(),
            host: host.into(),
            port,
            client_id: client_id.into(),
            #[cfg(feature = "futu-client")]
            client: std::sync::Arc::new(Mutex::new(None)),
        }
    }

    /// Maps a symbol to Futu's `(market, code)` pair.
    ///
    /// `600519` -> (21, "600519"), `000001` -> (22, "000001"),
    /// `00700`/`HK00700` -> (1, "00700"), `AAPL` -> (11, "AAPL").
    pub fn security(raw: &str) -> Option<(i32, String)> {
        let upper = raw.trim().to_ascii_uppercase();
        if upper.is_empty() {
            return None;
        }
        // HK forms: HK00700, HK.00700, 00700.HK, or a bare 1-5 digit code.
        let hk_digits = if let Some(rest) = upper.strip_prefix("HK.") {
            Some(rest.to_owned())
        } else if let Some(rest) = upper.strip_prefix("HK") {
            Some(rest.to_owned())
        } else if let Some(rest) = upper.strip_suffix(".HK") {
            Some(rest.to_owned())
        } else if (1..=5).contains(&upper.len()) && upper.chars().all(|c| c.is_ascii_digit()) {
            Some(upper.clone())
        } else {
            None
        };
        if let Some(digits) = hk_digits {
            if !digits.is_empty() && digits.len() <= 5 && digits.chars().all(|c| c.is_ascii_digit())
            {
                return Some((MARKET_HK, format!("{digits:0>5}")));
            }
            return None;
        }
        // US forms: AAPL, AAPL.US, US.AAPL.
        let us = upper
            .strip_suffix(".US")
            .or_else(|| upper.strip_prefix("US."))
            .unwrap_or(&upper);
        if !us.is_empty()
            && us.len() <= 10
            && us.chars().all(|c| c.is_ascii_alphabetic() || c == '.')
        {
            return Some((MARKET_US, us.to_owned()));
        }
        // A-share: 6 digits, optional prefix/suffix markers.
        let normalized = market_core::symbol::normalize(raw);
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            let market = if normalized.starts_with('6') || normalized.starts_with('5') {
                MARKET_SH
            } else {
                MARKET_SZ
            };
            return Some((market, normalized));
        }
        None
    }

    #[cfg(feature = "futu-client")]
    async fn client(&self) -> Result<FutuClient> {
        let mut guard = self.client.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(client.clone());
        }
        let config = FutuClientConfig {
            host: self.host.clone(),
            port: self.port,
            client_id: self.client_id.clone(),
            ..Default::default()
        };
        let client = FutuClient::connect(config)
            .await
            .map_err(|e| error(format!("OpenD connect failed: {e}")))?;
        *guard = Some(client.clone());
        Ok(client)
    }

    /// Maps an OpenD `SnapshotBasicData` onto the domain quote.
    #[allow(clippy::too_many_arguments)]
    pub fn from_snapshot(
        raw: &str,
        name: String,
        price: f64,
        prev_close: f64,
        open: f64,
        high: f64,
        low: f64,
        volume: f64,
        amount: Option<f64>,
        as_of: String,
    ) -> Quote {
        let change = price - prev_close;
        let market = market_core::symbol::market_of(raw);
        Quote {
            symbol: market_core::symbol::normalize(raw),
            name,
            price,
            prev_close,
            change,
            change_percent: if prev_close != 0.0 {
                change / prev_close * 100.0
            } else {
                0.0
            },
            open: Some(open),
            high: Some(high),
            low: Some(low),
            volume,
            amount,
            source: "market.futu".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of,
        }
    }

    /// Maps an OpenD `KLine` onto a domain bar. Returns `None` for blank
    /// points, which OpenD inserts for halts/suspended sessions.
    #[cfg(feature = "futu-client")]
    pub fn from_kline(
        raw: &str,
        bar: &truefix_futu_client::pb::qot_common::KLine,
    ) -> Option<DailyBar> {
        if bar.is_blank {
            return None;
        }
        let close = bar.close_price?;
        let open = bar.open_price.unwrap_or(close);
        let high = bar.high_price.unwrap_or(close);
        let low = bar.low_price.unwrap_or(close);
        Some(DailyBar {
            symbol: market_core::symbol::normalize(raw),
            trade_date: bar.time.split(' ').next().unwrap_or("").to_owned(),
            open,
            high,
            low,
            close,
            volume: bar.volume.unwrap_or(0) as f64,
            amount: bar.turnover,
            source: "market.futu".into(),
            prev_close: bar.last_close_price,
        })
    }
}

#[async_trait]
impl MarketDataProvider for FutuProvider {
    fn id(&self) -> &str {
        "market.futu"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let (market, code) =
            Self::security(symbol).ok_or_else(|| error("Futu does not support this symbol"))?;
        #[cfg(not(feature = "futu-client"))]
        {
            let _ = (market, code);
            return Err(error(
                "market.futu requires the futu-client feature (enabled by dsa-server/full)",
            ));
        }
        #[cfg(feature = "futu-client")]
        {
            let client = self.client().await?;
            let response = client
                .quote()
                .get_security_snapshot(truefix_futu_client::quote::GetSecuritySnapshotRequest {
                    security_list: vec![truefix_futu_client::pb::qot_common::Security {
                        market,
                        code,
                    }],
                    header: None,
                })
                .await
                .map_err(|e| error(format!("OpenD snapshot failed: {e}")))?;
            let snapshot = response
                .snapshot_list
                .first()
                .ok_or_else(|| error("OpenD returned no snapshot"))?;
            let basic = &snapshot.basic;
            Ok(Self::from_snapshot(
                symbol,
                basic.name.clone().unwrap_or_default(),
                basic.cur_price,
                basic.last_close_price,
                basic.open_price,
                basic.high_price,
                basic.low_price,
                basic.volume as f64,
                Some(basic.turnover),
                basic.update_time.clone(),
            ))
        }
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let (market, code) =
            Self::security(symbol).ok_or_else(|| error("Futu does not support this symbol"))?;
        #[cfg(not(feature = "futu-client"))]
        {
            let _ = (market, code, days);
            return Err(error(
                "market.futu requires the futu-client feature (enabled by dsa-server/full)",
            ));
        }
        #[cfg(feature = "futu-client")]
        {
            let client = self.client().await?;
            let response = client
                .quote()
                .get_kl(truefix_futu_client::quote::GetKlRequest {
                    rehab_type: rehab_type_for_market(market) as i32,
                    kl_type: KlType::Day as i32,
                    security: Some(truefix_futu_client::pb::qot_common::Security { market, code }),
                    req_num: days.clamp(1, 1000) as i32,
                    header: None,
                })
                .await
                .map_err(|e| error(format!("OpenD kline failed: {e}")))?;
            let mut bars: Vec<DailyBar> = response
                .kl_list
                .iter()
                .filter_map(|bar| Self::from_kline(symbol, bar))
                .collect();
            bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
            for index in 1..bars.len() {
                bars[index].prev_close = Some(bars[index - 1].close);
            }
            Ok(bars)
        }
    }

    fn health(&self) -> ProviderHealth {
        #[cfg(feature = "futu-client")]
        let (healthy, last_error) = (self.host == "127.0.0.1" && self.port == 11111, None);
        #[cfg(not(feature = "futu-client"))]
        let (healthy, last_error) = (
            false,
            Some("futu-client feature disabled; enable dsa-server/full".into()),
        );
        ProviderHealth {
            id: self.id().into(),
            healthy,
            latency_ms: None,
            last_error,
        }
    }

    fn supports(&self, symbol: &str, _operation: ProviderOperation) -> bool {
        if !supported_market(market_core::symbol::market_of(symbol)) {
            return false;
        }
        #[cfg(feature = "futu-client")]
        {
            true
        }
        #[cfg(not(feature = "futu-client"))]
        {
            false
        }
    }

    fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
        let market = market_core::symbol::market_of(symbol);
        let availability = if !supported_market(market) {
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        } else {
            #[cfg(feature = "futu-client")]
            {
                CapabilityAvailability::Available
            }
            #[cfg(not(feature = "futu-client"))]
            {
                CapabilityAvailability::Unavailable(CapabilityUnavailable::MissingConfiguration)
            }
        };
        let adjustment = if operation == ProviderOperation::History {
            AdjustmentSpec {
                mode: adjustment_mode_for_market(market),
                factor: None,
            }
        } else {
            AdjustmentSpec {
                mode: AdjustmentMode::Native,
                factor: None,
            }
        };
        ProviderCapability {
            provider: self.id().into(),
            market,
            operation,
            availability,
            units: DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Currency,
            },
            adjustment,
        }
    }
}

#[async_trait]
impl Plugin for FutuProvider {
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
    #[cfg(feature = "futu-client")]
    use truefix_futu_client::pb::qot_common::KLine;

    #[test]
    fn maps_futu_securities() {
        assert_eq!(
            FutuProvider::security("600519").unwrap(),
            (21, "600519".into())
        );
        assert_eq!(
            FutuProvider::security("000001").unwrap(),
            (22, "000001".into())
        );
        assert_eq!(
            FutuProvider::security("HK00700").unwrap(),
            (1, "00700".into())
        );
        assert_eq!(
            FutuProvider::security("00700").unwrap(),
            (1, "00700".into())
        );
        assert_eq!(
            FutuProvider::security("700.HK").unwrap(),
            (1, "00700".into())
        );
        assert_eq!(FutuProvider::security("AAPL").unwrap(), (11, "AAPL".into()));
        assert_eq!(
            FutuProvider::security("AAPL.US").unwrap(),
            (11, "AAPL".into())
        );
        assert!(FutuProvider::security("").is_none());
    }

    #[test]
    fn snapshot_projection_produces_quote() {
        let quote = FutuProvider::from_snapshot(
            "00700",
            "腾讯控股".into(),
            418.2,
            420.6,
            420.0,
            421.0,
            416.0,
            123456.0,
            Some(51_600_000.0),
            "2026-12-26 16:08:00".into(),
        );
        assert_eq!(quote.name, "腾讯控股");
        assert!(quote.change_percent < 0.0);
        assert_eq!(quote.source, "market.futu");
        assert_eq!(quote.currency.as_deref(), Some("HKD"));
    }

    #[test]
    fn capability_uses_market_specific_futu_adjustments_and_native_volume() {
        let provider = FutuProvider::new("127.0.0.1", 11111, "fixture");
        let hk = provider.capability("00700", ProviderOperation::History);
        let cn = provider.capability("600519", ProviderOperation::History);
        let us = provider.capability("AAPL", ProviderOperation::History);
        assert_eq!(hk.adjustment.mode, AdjustmentMode::None);
        assert_eq!(cn.adjustment.mode, AdjustmentMode::Forward);
        assert_eq!(us.adjustment.mode, AdjustmentMode::Forward);
        assert_eq!(hk.units.volume, VolumeUnit::Native);
        assert_eq!(hk.units.amount, AmountUnit::Currency);
    }

    #[test]
    fn unsupported_futu_market_is_typed_unavailable() {
        let provider = FutuProvider::new("127.0.0.1", 11111, "fixture");
        let capability = provider.capability("7203.T", ProviderOperation::History);
        assert_eq!(
            capability.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        );
    }

    #[cfg(not(feature = "futu-client"))]
    #[test]
    fn disabled_futu_client_is_explicitly_unavailable() {
        let provider = FutuProvider::new("127.0.0.1", 11111, "fixture");
        let capability = provider.capability("600519", ProviderOperation::Quote);
        assert_eq!(
            capability.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::MissingConfiguration)
        );
    }

    #[test]
    fn native_futu_volume_fixture_is_not_lot_converted() {
        let quote = FutuProvider::from_snapshot(
            "600519",
            "fixture".into(),
            10.0,
            10.0,
            10.0,
            10.0,
            10.0,
            2.0,
            None,
            "2026-12-26 16:08:00".into(),
        );
        assert_eq!(quote.volume, 2.0);
    }

    #[test]
    #[cfg(feature = "futu-client")]
    fn rehab_type_matches_futu_market_without_network() {
        assert_eq!(rehab_type_for_market(MARKET_HK) as i32, RehabType::None as i32);
        assert_eq!(rehab_type_for_market(MARKET_SH) as i32, RehabType::Forward as i32);
        assert_eq!(rehab_type_for_market(MARKET_US) as i32, RehabType::Forward as i32);
    }

    #[test]
    #[cfg(feature = "futu-client")]
    fn kline_projection_skips_blank_points() {
        let bar = KLine {
            time: "2026-12-25 15:00:00".into(),
            is_blank: false,
            high_price: Some(1735.0),
            open_price: Some(1700.0),
            low_price: Some(1690.0),
            close_price: Some(1728.0),
            last_close_price: Some(1699.0),
            volume: Some(123456),
            turnover: Some(213_456_789.0),
            ..Default::default()
        };
        let mapped = FutuProvider::from_kline("600519", &bar).unwrap();
        assert_eq!(mapped.trade_date, "2026-12-25");
        assert_eq!(mapped.close, 1728.0);
        assert_eq!(mapped.prev_close, Some(1699.0));
        assert_eq!(mapped.volume, 123456.0);
        let blank = KLine {
            is_blank: true,
            ..bar
        };
        assert!(FutuProvider::from_kline("600519", &blank).is_none());
    }
}
