//! Stooq CSV quote/history adapter — the same public endpoint yfinance falls
//! back to for US symbols.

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
pub struct StooqProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl StooqProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.stooq")
                .name("Stooq")
                .description("Stooq CSV quote/history fallback used for US symbols")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:stooq.com")
                .build(),
            transport,
        }
    }

    /// Stooq uses `aapl.us`, `000001.sh` style symbols.
    pub fn stooq_symbol(raw: &str) -> String {
        let normalized = market_core::symbol::normalize(raw);
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            let suffix = if normalized.starts_with('6') || normalized.starts_with('5') {
                "sh"
            } else {
                "sz"
            };
            return format!("{normalized}.{suffix}");
        }
        normalized.to_ascii_lowercase()
    }

    /// Parses `Symbol,Date,Time,Open,High,Low,Close,Volume` CSV rows.
    pub fn parse_quote(symbol: &str, body: &str) -> Result<Quote> {
        let mut lines = body.lines();
        let header = lines.next().unwrap_or("");
        let has_header = header.to_ascii_lowercase().contains("close");
        let rows: Vec<&str> = if has_header {
            lines.filter(|line| !line.trim().is_empty()).collect()
        } else {
            std::iter::once(header)
                .chain(lines)
                .filter(|line| !line.trim().is_empty())
                .collect()
        };
        let last = rows.last().ok_or_else(|| PluginError::Lifecycle {
            plugin: "market.stooq".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "empty Stooq payload".into(),
        })?;
        let quoted = last
            .split(',')
            .map(|part| part.trim_matches('"'))
            .collect::<Vec<_>>();
        if quoted.len() < 7 {
            return Err(PluginError::Lifecycle {
                plugin: "market.stooq".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "malformed Stooq quote row".into(),
            });
        }
        // Single-line quote format: Symbol,Date,Time,Open,High,Low,Close,Volume
        let offset = if has_header { 0 } else { 0 };
        let (date, open, high, low, close, volume) = if quoted.len() >= 8 {
            (
                quoted.get(1 + offset).copied().unwrap_or(""),
                quoted
                    .get(3 + offset)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.0),
                quoted
                    .get(4 + offset)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.0),
                quoted
                    .get(5 + offset)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.0),
                quoted
                    .get(6 + offset)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.0),
                quoted
                    .get(7 + offset)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.0),
            )
        } else {
            return Err(PluginError::Lifecycle {
                plugin: "market.stooq".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "malformed Stooq quote row".into(),
            });
        };
        let _ = (symbol, date, open, high, low, close, volume);
        // Stooq's quote endpoint contains only the current daily row. Returning
        // a Quote here would fabricate prev_close/change as zero, so the valid
        // price row is intentionally surfaced as an explicit unavailable result.
        Err(PluginError::Lifecycle {
            plugin: "market.stooq".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Stooq quote previous close unavailable".into(),
        })
    }

    pub fn parse_history(symbol: &str, body: &str) -> Result<Vec<DailyBar>> {
        let mut bars = Vec::new();
        for line in body.lines() {
            let line = line.trim();
            if line.is_empty() || line.to_ascii_lowercase().starts_with("date") {
                continue;
            }
            let fields: Vec<&str> = line.split(',').collect();
            if fields.len() < 6 {
                continue;
            }
            let parse = |i: usize| fields[i].parse::<f64>().unwrap_or(0.0);
            if parse(1) == 0.0 && parse(4) == 0.0 {
                continue;
            }
            bars.push(DailyBar {
                symbol: market_core::symbol::normalize(symbol),
                trade_date: fields[0].into(),
                open: parse(1),
                high: parse(2),
                low: parse(3),
                close: parse(4),
                volume: parse(5),
                amount: None,
                source: "market.stooq".into(),
                prev_close: None,
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        for index in 1..bars.len() {
            bars[index].prev_close = Some(bars[index - 1].close);
        }
        Ok(bars)
    }
}

#[async_trait]
impl MarketDataProvider for StooqProvider {
    fn id(&self) -> &str {
        "market.stooq"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let code = Self::stooq_symbol(&symbol);
            let url = format!("https://stooq.com/q/l/?s={code}&i=d");
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.stooq".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
        let provider = self.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let code = Self::stooq_symbol(&symbol);
            let url = format!("https://stooq.com/q/d/l/?s={code}&i=d");
            let body = provider
                .transport
                .send("GET", &url, None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.stooq".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_history(&symbol, &body)
        })
        .await
    }

    fn supports(&self, symbol: &str, operation: ProviderOperation) -> bool {
        matches!(
            (market_core::symbol::market_of(symbol), operation),
            (market_core::symbol::Market::Us, ProviderOperation::History)
        )
    }

    fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
        let market = market_core::symbol::market_of(symbol);
        let availability = match (market, operation) {
            (market_core::symbol::Market::Us, ProviderOperation::History) => {
                CapabilityAvailability::Available
            }
            (market_core::symbol::Market::Us, ProviderOperation::Quote) => {
                CapabilityAvailability::Unavailable(CapabilityUnavailable::NotImplemented)
            }
            _ => CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket),
        };
        ProviderCapability {
            provider: self.id().into(),
            market,
            operation,
            availability,
            units: DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Unavailable,
            },
            adjustment: AdjustmentSpec {
                mode: AdjustmentMode::None,
                factor: None,
            },
        }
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
impl Plugin for StooqProvider {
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
    fn stooq_symbols_use_market_suffix() {
        assert_eq!(StooqProvider::stooq_symbol("600519"), "600519.sh");
        assert_eq!(StooqProvider::stooq_symbol("AAPL"), "aapl");
    }

    #[test]
    fn quote_without_previous_close_is_explicitly_unavailable() {
        let body = "Symbol,Date,Time,Open,High,Low,Close,Volume\nAAPL.US,2026-12-26,22:00:00,180.0,185.0,179.0,183.5,1234567\n";
        let result = StooqProvider::parse_quote("AAPL", body);
        assert!(matches!(
            result,
            Err(PluginError::Lifecycle { message, .. })
                if message.contains("previous close unavailable")
        ));
    }

    #[test]
    fn parses_history_csv_with_change() {
        let body = "Date,Open,High,Low,Close,Volume\n2026-12-24,170.0,175.0,169.0,172.0,1000\n2026-12-25,172.0,180.0,171.0,178.0,1500\n";
        let bars = StooqProvider::parse_history("AAPL", body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].prev_close, Some(172.0));
    }

    #[test]
    fn reverse_history_is_sorted_before_previous_close_derivation() {
        let body = "Date,Open,High,Low,Close,Volume\n2026-12-25,172.0,180.0,171.0,178.0,1500\n2026-12-24,170.0,175.0,169.0,172.0,1000\n";
        let bars = StooqProvider::parse_history("AAPL", body).unwrap();
        assert_eq!(
            bars.iter()
                .map(|bar| bar.trade_date.as_str())
                .collect::<Vec<_>>(),
            ["2026-12-24", "2026-12-25",]
        );
        assert_eq!(bars[0].prev_close, None);
        assert_eq!(bars[1].prev_close, Some(172.0));
    }

    #[test]
    fn capabilities_are_daily_us_extension_only() {
        struct NoopHttpClient;
        impl dsa_service_http::HttpClient for NoopHttpClient {
            fn send(
                &self,
                _method: &str,
                _url: &str,
                _body: Option<&str>,
            ) -> std::result::Result<dsa_service_http::FixtureResponse, String> {
                Err("not used by capability tests".into())
            }
        }

        let provider = StooqProvider::new(Arc::new(NoopHttpClient));
        let us = provider.capability("AAPL", ProviderOperation::History);
        assert_eq!(us.availability, CapabilityAvailability::Available);
        assert_eq!(
            us.units,
            DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Unavailable
            }
        );
        let quote = provider.capability("AAPL", ProviderOperation::Quote);
        assert_eq!(
            quote.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::NotImplemented)
        );
        assert_eq!(
            us.adjustment,
            AdjustmentSpec {
                mode: AdjustmentMode::None,
                factor: None
            }
        );

        let cn = provider.capability("600519", ProviderOperation::Quote);
        assert_eq!(
            cn.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        );
    }
}
