//! Longbridge OpenAPI adapter backed by the official `longbridge` Rust SDK
//! (5.8.0, MIT OR Apache-2.0).
//!
//! Authentication mirrors the upstream fetcher: an API key triple (app key,
//! app secret, access token) or an OAuth client. This plugin only pulls
//! quotes and candlesticks — no trading API is exposed.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use longbridge::quote::{
    AdjustType,
    Candlestick,
    Period,
    QuoteContext,
    SecurityQuote,
    TradeSessions,
};
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Longbridge API credentials. `app_key` + `app_secret` + `access_token`
/// mirrors `Config::from_apikey`; `oauth_client_id` is accepted so an OAuth
/// token cache can be supplied later without changing the plugin contract.
#[derive(Debug, Clone, Default)]
pub struct Credentials {
    pub app_key: Option<String>,
    pub app_secret: Option<String>,
    pub access_token: Option<String>,
}

impl Credentials {
    pub fn from_env() -> Self {
        Self {
            app_key: std::env::var("LONGBRIDGE_APP_KEY").ok(),
            app_secret: std::env::var("LONGBRIDGE_APP_SECRET").ok(),
            access_token: std::env::var("LONGBRIDGE_ACCESS_TOKEN").ok(),
        }
    }

    fn complete(&self) -> Option<(&str, &str, &str)> {
        let key = self.app_key.as_deref()?.trim();
        let secret = self.app_secret.as_deref()?.trim();
        let token = self.access_token.as_deref()?.trim();
        (!key.is_empty() && !secret.is_empty() && !token.is_empty()).then_some((key, secret, token))
    }
}

#[derive(Clone)]
pub struct LongbridgeProvider {
    manifest: PluginManifest,
    credentials: Credentials,
    http_url: Option<String>,
    context: Arc<Mutex<Option<QuoteContext>>>,
}

fn error(message: impl Into<String>) -> PluginError {
    PluginError::Lifecycle {
        plugin: "market.longbridge".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: message.into(),
    }
}

impl LongbridgeProvider {
    pub fn new(credentials: Credentials) -> Self {
        Self {
            manifest: PluginManifest::builder("market.longbridge")
                .name("Longbridge OpenAPI")
                .description("Longbridge quote and candlestick data via the official Rust SDK")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:openapi.longbridge.cn")
                .capability("network.http:openapi.longbridge.com")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "appKey": {"type": "string", "secret": true},
                        "appSecret": {"type": "string", "secret": true},
                        "accessToken": {"type": "string", "secret": true},
                        "httpUrl": {"type": "string"}
                    }
                }))
                .build(),
            credentials,
            http_url: None,
            context: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_http_url(mut self, url: impl Into<String>) -> Self {
        self.http_url = Some(url.into());
        self
    }

    /// Maps to Longbridge symbol form: `AAPL.US`, `0700.HK`, `600519.SH`,
    /// `000001.SZ`. Mirrors upstream's `_to_longbridge_symbol`.
    pub fn longbridge_symbol(raw: &str) -> Option<String> {
        let normalized = symbol::normalize(raw);
        if normalized.is_empty() {
            return None;
        }
        let upper = normalized.to_ascii_uppercase();
        if upper.ends_with(".US") || upper.ends_with(".HK") {
            return Some(upper);
        }
        if upper.ends_with(".SH") || upper.ends_with(".SZ") {
            return Some(upper);
        }
        if upper.starts_with("HK") {
            let digits = upper.trim_start_matches("HK").trim_start_matches('0');
            if digits.is_empty() {
                return None;
            }
            return Some(format!("{digits}.HK"));
        }
        if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
            let suffix = if normalized.starts_with('6') || normalized.starts_with('5') {
                "SH"
            } else {
                "SZ"
            };
            return Some(format!("{normalized}.{suffix}"));
        }
        if (4..=5).contains(&normalized.len()) && normalized.chars().all(|c| c.is_ascii_digit()) {
            let digits = normalized.trim_start_matches('0');
            if digits.is_empty() {
                return None;
            }
            return Some(format!("{digits}.HK"));
        }
        if upper.chars().all(|c| c.is_ascii_alphabetic() || c == '.') {
            return Some(format!("{upper}.US"));
        }
        None
    }

    fn decimal_to_f64(value: rust_decimal::Decimal) -> f64 {
        use rust_decimal::prelude::ToPrimitive;
        value.to_f64().unwrap_or(0.0)
    }

    /// Converts an SDK quote into the domain quote. Kept pure so fixtures can
    /// verify the mapping without a live account.
    pub fn from_security_quote(raw_symbol: &str, quote: &SecurityQuote) -> Quote {
        let price = Self::decimal_to_f64(quote.last_done);
        let prev_close = Self::decimal_to_f64(quote.prev_close);
        let change = price - prev_close;
        let market = symbol::market_of(raw_symbol);
        Quote {
            symbol: symbol::normalize(raw_symbol),
            name: String::new(),
            price,
            prev_close,
            change,
            change_percent: if prev_close != 0.0 {
                change / prev_close * 100.0
            } else {
                0.0
            },
            open: Some(Self::decimal_to_f64(quote.open)),
            high: Some(Self::decimal_to_f64(quote.high)),
            low: Some(Self::decimal_to_f64(quote.low)),
            volume: quote.volume as f64,
            amount: Some(Self::decimal_to_f64(quote.turnover)),
            source: "market.longbridge".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: quote.timestamp.to_string(),
        }
    }

    pub fn from_candlestick(raw_symbol: &str, bar: &Candlestick) -> DailyBar {
        DailyBar {
            symbol: symbol::normalize(raw_symbol),
            trade_date: bar.timestamp.date().to_string(),
            open: Self::decimal_to_f64(bar.open),
            high: Self::decimal_to_f64(bar.high),
            low: Self::decimal_to_f64(bar.low),
            close: Self::decimal_to_f64(bar.close),
            volume: bar.volume as f64,
            amount: Some(Self::decimal_to_f64(bar.turnover)),
            source: "market.longbridge".into(),
            prev_close: None,
        }
    }

    async fn context(&self) -> Result<QuoteContext> {
        let mut guard = self.context.lock().await;
        if let Some(context) = guard.as_ref() {
            return Ok(context.clone());
        }
        let (key, secret, token) = self
            .credentials
            .complete()
            .ok_or_else(|| PluginError::InvalidConfig {
                plugin: "market.longbridge".into(),
                message: "appKey, appSecret and accessToken are required".into(),
            })?;
        let config = longbridge::Config::from_apikey(key, secret, token);
        let config = match self.http_url.as_deref() {
            Some(url) if !url.is_empty() => config.http_url(url),
            _ => config,
        };
        let (context, _receiver) = QuoteContext::new(Arc::new(config));
        *guard = Some(context.clone());
        Ok(context)
    }
}

#[async_trait]
impl MarketDataProvider for LongbridgeProvider {
    fn id(&self) -> &str {
        "market.longbridge"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let code = Self::longbridge_symbol(symbol_raw)
            .ok_or_else(|| error("Longbridge does not support this symbol"))?;
        let context = self.context().await?;
        let quotes = context
            .quote([code])
            .await
            .map_err(|e| error(format!("Longbridge quote failed: {e}")))?;
        let quote = quotes
            .first()
            .ok_or_else(|| error("Longbridge returned no quote"))?;
        Ok(Self::from_security_quote(symbol_raw, quote))
    }

    async fn history(&self, symbol_raw: &str, days: usize) -> Result<Vec<DailyBar>> {
        let code = Self::longbridge_symbol(symbol_raw)
            .ok_or_else(|| error("Longbridge does not support this symbol"))?;
        let context = self.context().await?;
        let count = days.clamp(1, 1000);
        let bars = context
            .candlesticks(code, Period::Day, count, AdjustType::ForwardAdjust, TradeSessions::Intraday)
            .await
            .map_err(|e| error(format!("Longbridge candlesticks failed: {e}")))?;
        let mut out: Vec<DailyBar> = bars
            .iter()
            .map(|bar| Self::from_candlestick(symbol_raw, bar))
            .collect();
        out.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        for index in 1..out.len() {
            out[index].prev_close = Some(out[index - 1].close);
        }
        Ok(out)
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: self.credentials.complete().is_some(),
            latency_ms: None,
            last_error: None,
        }
    }
}

#[async_trait]
impl Plugin for LongbridgeProvider {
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
    fn maps_longbridge_symbols() {
        assert_eq!(LongbridgeProvider::longbridge_symbol("600519").unwrap(), "600519.SH");
        assert_eq!(LongbridgeProvider::longbridge_symbol("000001").unwrap(), "000001.SZ");
        assert_eq!(LongbridgeProvider::longbridge_symbol("00700").unwrap(), "700.HK");
        assert_eq!(LongbridgeProvider::longbridge_symbol("HK00700").unwrap(), "700.HK");
        assert_eq!(LongbridgeProvider::longbridge_symbol("AAPL").unwrap(), "AAPL.US");
        assert!(LongbridgeProvider::longbridge_symbol("").is_none());
    }

    #[test]
    fn credentials_require_all_three_fields() {
        let complete = Credentials {
            app_key: Some("k".into()),
            app_secret: Some("s".into()),
            access_token: Some("t".into()),
        };
        assert!(complete.complete().is_some());
        let missing = Credentials {
            app_key: Some("k".into()),
            ..Default::default()
        };
        assert!(missing.complete().is_none());
    }
}
