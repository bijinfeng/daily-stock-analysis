//! Tencent quote adapter. Parsing is kept pure so fixtures can validate the wire format
//! without network access.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, PluginError, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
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
            fields.get(index).and_then(|v| v.parse().ok()).unwrap_or(0.0)
        };
        let price = parse(3);
        let prev_close = parse(4);
        let change = if price != 0.0 && prev_close != 0.0 { price - prev_close } else { parse(31) };
        let change_percent = if prev_close != 0.0 && price != 0.0 {
            change / prev_close * 100.0
        } else {
            parse(32)
        };
        Ok(Quote {
            symbol: fields.first().copied().unwrap_or(symbol).into(),
            name: fields.get(1).copied().unwrap_or("").into(),
            price,
            prev_close,
            change,
            change_percent,
            open: fields.get(5).and_then(|v| v.parse().ok()),
            high: fields.get(33).and_then(|v| v.parse().ok()),
            low: fields.get(34).and_then(|v| v.parse().ok()),
            volume: parse(6),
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
            let volume = fields[5].parse::<f64>().unwrap_or(0.0);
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

fn normalize_symbol(symbol: &str) -> String {
    let trimmed = symbol.trim();
    if trimmed.starts_with("sh") || trimmed.starts_with("sz") || trimmed.starts_with("hk") || trimmed.starts_with("us") {
        return trimmed.to_ascii_lowercase();
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        if trimmed.starts_with('6') {
            format!("sh{trimmed}")
        } else {
            format!("sz{trimmed}")
        }
    } else {
        format!("us{trimmed}")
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
        let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| PluginError::Lifecycle {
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
            let Some(values) = row.as_array() else { continue };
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
                volume: parse(5),
                amount: text(6).parse::<f64>().ok(),
                source: "market.tencent".into(),
                prev_close: None,
            });
        }
        let _ = range;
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

