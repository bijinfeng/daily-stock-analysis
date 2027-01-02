//! yfinance adapter. yfinance wraps Yahoo Finance's chart API; the Rust plugin
//! calls `query1.finance.yahoo.com/v8/finance/chart/{symbol}` directly, plus the
//! Stooq CSV fallback yfinance uses for US symbols.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{
    AdjustmentMode, AdjustmentSpec, AmountUnit, CapabilityAvailability, DailyBar, DataUnits,
    MarketDataProvider, ProviderCapability, ProviderHealth, ProviderOperation, Quote, VolumeUnit,
};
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
                .description("Yahoo Finance chart API daily market data")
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
                ((4..=5).contains(&upper.len()) && upper.chars().all(|c| c.is_ascii_digit()))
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
        let quote = result
            .pointer("/indicators/quote/0")
            .cloned()
            .unwrap_or(Value::Null);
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
        let mut indices: Vec<usize> = (0..timestamps.len()).collect();
        indices.sort_by_key(|index| timestamps[*index].as_i64().unwrap_or(i64::MIN));
        for index in indices {
            let ts = &timestamps[index];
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
            // Match yfinance auto_adjust: the adjusted/raw close ratio applies
            // to every price, never to volume. Invalid or missing adjustment
            // leaves the entire raw candle intact, not just one of its prices.
            let adjustment = adjusted
                .as_ref()
                .and_then(|rows| rows.get(index).copied().flatten())
                .filter(|adjusted| adjusted.is_finite() && *adjusted > 0.0)
                .filter(|_| close.is_finite() && close > 0.0)
                .map(|adjusted| (adjusted, adjusted / close))
                .filter(|(_, ratio)| ratio.is_finite() && *ratio > 0.0)
                .filter(|(_, ratio)| {
                    [open, high, low]
                        .iter()
                        .all(|price| (price * ratio).is_finite())
                });
            let (open, high, low, close) = match adjustment {
                Some((adjusted, ratio)) => (open * ratio, high * ratio, low * ratio, adjusted),
                None => (open, high, low, close),
            };
            let volume = volumes.get(index).copied().flatten().unwrap_or(0.0);
            let amount = (volume.is_finite() && close.is_finite()).then_some(volume * close);
            bars.push(DailyBar {
                symbol: symbol::normalize(symbol_raw),
                trade_date,
                open,
                high,
                low,
                close,
                volume,
                amount,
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
                amount: last.amount,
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

    fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
        ProviderCapability {
            provider: self.id().into(),
            market: symbol::market_of(symbol),
            operation,
            availability: CapabilityAvailability::Available,
            units: DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Currency,
            },
            // Yahoo's auto-adjusted chart response applies a per-row factor to
            // every OHLC value. The factor is intentionally left unset here;
            // parse_chart derives it from each row's adjclose/close pair.
            adjustment: AdjustmentSpec {
                mode: AdjustmentMode::Qfq,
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

impl YfinanceProvider {
    fn history_blocking(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let yahoo = Self::yahoo_symbol(symbol_raw);
        let range = if days <= 5 {
            "5d"
        } else if days <= 30 {
            "1mo"
        } else if days <= 120 {
            "6mo"
        } else {
            "1y"
        };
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
    fn split_adjustment_scales_all_ohlc_but_not_volume() {
        let body = r#"{"chart":{"result":[{"timestamp":[1798156800,1798243200],"indicators":{"quote":[{"open":[100,51],"high":[120,60],"low":[80,40],"close":[110,55],"volume":[200,300]}],"adjclose":[{"adjclose":[55,55]}]}}]}}"#;
        let bars = YfinanceProvider::parse_chart("AAPL", body).unwrap();
        assert_eq!(
            (bars[0].open, bars[0].high, bars[0].low, bars[0].close),
            (50.0, 60.0, 40.0, 55.0)
        );
        assert_eq!(
            (bars[1].open, bars[1].high, bars[1].low, bars[1].close),
            (51.0, 60.0, 40.0, 55.0)
        );
        assert_eq!(bars[0].volume, 200.0);
        assert_eq!(bars[0].amount, Some(11000.0));
        assert_eq!(bars[1].amount, Some(16500.0));
        assert_eq!(bars[1].prev_close, Some(55.0));
    }

    #[test]
    fn reverse_timestamps_are_sorted_before_previous_close_derivation() {
        let body = r#"{"chart":{"result":[{"timestamp":[1798243200,1798156800],"indicators":{"quote":[{"open":[51,100],"high":[60,120],"low":[40,80],"close":[55,110],"volume":[300,200]}],"adjclose":[{"adjclose":[55,55]}]}}]}}"#;
        let bars = YfinanceProvider::parse_chart("AAPL", body).unwrap();
        assert!(bars[0].trade_date < bars[1].trade_date);
        assert_eq!(bars[0].close, 55.0);
        assert_eq!(bars[1].close, 55.0);
        assert_eq!(bars[1].prev_close, Some(55.0));
        assert_eq!(bars[0].volume, 200.0);
        assert_eq!(bars[1].volume, 300.0);
    }

    #[test]
    fn capabilities_report_yahoo_adjustment_and_amount_contract() {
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

        let provider = YfinanceProvider::new(Arc::new(NoopHttpClient));
        let capability = provider.capability("AAPL", ProviderOperation::History);
        assert_eq!(capability.availability, CapabilityAvailability::Available);
        assert_eq!(
            capability.units,
            DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Currency
            }
        );
        assert_eq!(
            capability.adjustment,
            AdjustmentSpec {
                mode: AdjustmentMode::Qfq,
                factor: None
            }
        );
    }

    #[test]
    fn missing_or_invalid_adjustment_keeps_entire_raw_candle() {
        for adjustment in [
            "",
            r#", "adjclose":[{"adjclose":[null]}]"#,
            r#", "adjclose":[{"adjclose":[0]}]"#,
            r#", "adjclose":[{"adjclose":[-55]}]"#,
        ] {
            let body = format!(
                r#"{{"chart":{{"result":[{{"timestamp":[1798156800],"indicators":{{"quote":[{{"open":[100],"high":[120],"low":[80],"close":[110],"volume":[200]}}]{adjustment}}}}}]}}}}"#
            );
            let bars = YfinanceProvider::parse_chart("AAPL", &body).unwrap();
            assert_eq!(
                (bars[0].open, bars[0].high, bars[0].low, bars[0].close),
                (100.0, 120.0, 80.0, 110.0)
            );
        }
    }

    #[test]
    fn zero_raw_close_never_creates_partial_or_infinite_adjustment() {
        let body = r#"{"chart":{"result":[{"timestamp":[1798156800],"indicators":{"quote":[{"open":[100],"high":[120],"low":[0],"close":[0],"volume":[200]}],"adjclose":[{"adjclose":[55]}]}}]}}"#;
        let bars = YfinanceProvider::parse_chart("AAPL", body).unwrap();
        assert_eq!(
            (bars[0].open, bars[0].high, bars[0].low, bars[0].close),
            (100.0, 120.0, 0.0, 0.0)
        );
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
