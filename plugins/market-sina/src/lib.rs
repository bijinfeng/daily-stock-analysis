//! Sina quote adapter: `https://hq.sinajs.cn/list=sh600519`.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::symbol;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use std::sync::Arc;

#[derive(Clone)]
pub struct SinaProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
}

impl SinaProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.sina")
                .name("Sina Finance")
                .description("A-share direct quote endpoint (hq.sinajs.cn)")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:hq.sinajs.cn")
                .build(),
            transport,
        }
    }

    pub fn parse_quote(symbol_raw: &str, body: &str) -> Result<Quote> {
        let payload = body
            .split_once('=')
            .map(|(_, value)| value.trim().trim_end_matches(';').trim_matches('"'))
            .unwrap_or(body.trim());
        let fields: Vec<&str> = payload.split(',').collect();
        if fields.len() < 32 {
            return Err(PluginError::Lifecycle {
                plugin: "market.sina".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "malformed Sina quote payload".into(),
            });
        }
        let parse = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let open = parse(1);
        let price = parse(3);
        let high = parse(4);
        let low = parse(5);
        let prev_close = parse(2);
        let volume = parse(8);
        let amount = fields.get(9).and_then(|v| v.parse::<f64>().ok());
        let change = price - prev_close;
        let change_percent = if prev_close != 0.0 { change / prev_close * 100.0 } else { 0.0 };
        let market = symbol::market_of(symbol_raw);
        Ok(Quote {
            symbol: symbol::normalize(symbol_raw),
            name: fields.first().copied().unwrap_or("").to_owned(),
            price,
            prev_close,
            change,
            change_percent,
            open: Some(open),
            high: Some(high),
            low: Some(low),
            volume,
            amount,
            source: "market.sina".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: format!("{} {}", fields.get(30).unwrap_or(&""), fields.get(31).unwrap_or(&"")),
        })
    }
}

#[async_trait]
impl MarketDataProvider for SinaProvider {
    fn id(&self) -> &str {
        "market.sina"
    }

    async fn quote(&self, symbol_raw: &str) -> Result<Quote> {
        let provider = self.clone();
        let symbol = symbol_raw.to_owned();
        market_core::run_provider(move || {
            let code = symbol::cn_prefixed(&symbol);
            let url = format!("https://hq.sinajs.cn/list={code}");
            let body = provider
                .transport
                .send_with_headers("GET", &url, &[("Referer", "https://finance.sina.com.cn")], None)
                .map_err(|message| PluginError::Lifecycle {
                    plugin: "market.sina".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message,
                })?
                .body;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
        Err(PluginError::Lifecycle {
            plugin: "market.sina".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "Sina history is not implemented".into(),
        })
    }

    fn supports(&self, _symbol: &str, operation: market_core::ProviderOperation) -> bool {
        operation == market_core::ProviderOperation::Quote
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
impl Plugin for SinaProvider {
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
    fn parses_sina_fixture() {
        let body = "var hq_str_sh600519=\"贵州茅台,1700.00,1699.00,1728.00,1735.00,1690.00,1727.90,1728.00,123456,213456789.00,100,1727.90,200,1727.80,300,1727.70,400,1727.60,500,1727.50,600,1728.10,700,1728.20,800,1728.30,900,1728.40,1000,1728.50,2026-12-28,15:00:00,00\";";
        let quote = SinaProvider::parse_quote("600519", body).unwrap();
        assert_eq!(quote.name, "贵州茅台");
        assert_eq!(quote.price, 1728.0);
        assert_eq!(quote.prev_close, 1699.0);
        assert!(quote.change_percent > 1.7 && quote.change_percent < 1.8);
    }

    #[test]
    fn rejects_malformed_payload() {
        assert!(SinaProvider::parse_quote("600519", "var hq_str_sh600519=\"nope\";").is_err());
    }
}
