//! Stock quote/history API adapter. This is a composition layer above
//! `market-core`: the generic API service stays free of finance concepts.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use dsa_plugin_api::PluginError;
use dsa_service_api::{ApiError, ApiState};
use market_core::{DailyBar, MarketRegistry, Quote};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct HistoryQuery {
    #[serde(default = "default_period")]
    period: String,
    #[serde(default = "default_days")]
    days: i64,
}

fn default_period() -> String {
    "daily".into()
}

fn default_days() -> i64 {
    30
}

async fn quote(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let registry = registry(&state)?;
    let code = validate_code(&stock_code)?;
    let quote = lookup_quote(&registry, &code).await?;
    Ok(Json(quote.to_legacy_json()))
}

async fn history(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let registry = registry(&state)?;
    let code = validate_code(&stock_code)?;
    if query.period != "daily" {
        return Err(ApiError::unprocessable(format!(
            "暂不支持 '{}' 周期，目前仅支持 'daily'。",
            query.period
        )));
    }
    if !(1..=365).contains(&query.days) {
        return Err(ApiError::unprocessable(format!(
            "days must be between 1 and 365, got {}",
            query.days
        )));
    }
    let bars = lookup_history(&registry, &code, query.days as usize).await?;
    Ok(Json(history_response(&code, &query.period, &bars)))
}

fn registry(state: &ApiState) -> Result<Arc<MarketRegistry>, ApiError> {
    state.extension::<MarketRegistry>().ok_or_else(|| {
        ApiError::service_unavailable("market data service is not available")
    })
}

fn validate_code(raw: &str) -> Result<String, ApiError> {
    let code = raw.trim();
    if code.is_empty()
        || code.len() > 32
        || !code.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_'
        })
    {
        return Err(ApiError::bad_request("invalid stock code"));
    }
    Ok(code.to_owned())
}

async fn lookup_quote(registry: &MarketRegistry, code: &str) -> Result<Quote, ApiError> {
    registry.lookup_quote(code).await.map_err(map_provider_error)
}

async fn lookup_history(
    registry: &MarketRegistry,
    code: &str,
    days: usize,
) -> Result<Vec<DailyBar>, ApiError> {
    registry
        .lookup_history(code, days)
        .await
        .map_err(map_provider_error)
}

fn map_provider_error(error: PluginError) -> ApiError {
    if matches!(error, PluginError::MissingProvision { .. }) {
        return ApiError::service_unavailable(error.to_string());
    }
    let message = error.to_string();
    if message.contains("not configured")
        || message.contains("not implemented")
        || message.contains("supports")
        || message.contains("no provider available")
        || message.contains("no history bars")
    {
        ApiError::service_unavailable(message)
    } else {
        ApiError::bad_gateway(message)
    }
}

fn history_response(code: &str, period: &str, bars: &[DailyBar]) -> Value {
    let data: Vec<Value> = bars.iter().map(|bar| bar.to_legacy_json()).collect();
    serde_json::json!({
        "stock_code": code,
        "stock_name": Value::Null,
        "period": period,
        "data": data,
        "price_adjustment": "unknown",
        "ohlc_synthesized": false,
    })
}

/// Router fragment mounted under the protected API surface.
pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/stocks/{stock_code}/quote", get(quote))
        .route("/api/v1/stocks/{stock_code}/history", get(history))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::Request;
    use dsa_plugin_api::Result as PluginResult;
    use dsa_plugin_host::PluginHost;
    use axum::http::StatusCode;
    use axum::response::Response;
    use dsa_service_api::{router_with, AuthState, DesktopProof};
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use market_core::{
        DailyBar, MarketDataProvider, MarketRegistry, ProviderHealth, Quote,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::RwLock;
    use tower::ServiceExt;

    struct Stub {
        id: &'static str,
        fail: bool,
        quote_calls: Arc<AtomicUsize>,
        history_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MarketDataProvider for Stub {
        fn id(&self) -> &str {
            self.id
        }
        async fn quote(&self, symbol: &str) -> PluginResult<Quote> {
            self.quote_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(PluginError::Lifecycle {
                    plugin: self.id.into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message: "fixture failure".into(),
                });
            }
            Ok(Quote {
                symbol: symbol.into(),
                name: "贵州茅台".into(),
                price: 1728.0,
                prev_close: 1699.0,
                change: 29.0,
                change_percent: 1.71,
                open: Some(1700.0),
                high: Some(1735.0),
                low: Some(1690.0),
                volume: 123456.0,
                amount: Some(213456789.0),
                source: self.id.into(),
                market: Some("cn".into()),
                currency: Some("CNY".into()),
                as_of: "2026-12-28 15:00:00".into(),
            })
        }
        async fn history(&self, symbol: &str, _days: usize) -> PluginResult<Vec<DailyBar>> {
            self.history_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(PluginError::Lifecycle {
                    plugin: self.id.into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message: "fixture history failure".into(),
                });
            }
            Ok(vec![DailyBar {
                symbol: symbol.into(),
                trade_date: "2026-12-25".into(),
                open: 1700.0,
                high: 1735.0,
                low: 1690.0,
                close: 1728.0,
                volume: 123456.0,
                amount: Some(213456789.0),
                source: self.id.into(),
                prev_close: Some(1699.0),
            }])
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id.into(),
                healthy: !self.fail,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    fn test_state(registry: Arc<MarketRegistry>) -> Arc<ApiState> {
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(registry);
        Arc::new(state)
    }

    async fn body_json(response: Response) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn quote_uses_legacy_contract_and_falls_back_after_failure() {
        let registry = Arc::new(MarketRegistry::default());
        let primary = Arc::new(AtomicUsize::new(0));
        let backup = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(Stub {
            id: "market.a_primary",
            fail: true,
            quote_calls: primary.clone(),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        registry.register(Arc::new(Stub {
            id: "market.z_backup",
            fail: false,
            quote_calls: backup.clone(),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/600519/quote")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["stock_code"], "600519");
        assert_eq!(body["current_price"], 1728.0);
        assert_eq!(body["stock_name"], "贵州茅台");
        assert_eq!(body["change_percent"], 1.71);
        assert_eq!(primary.load(Ordering::SeqCst), 1);
        assert_eq!(backup.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn history_returns_legacy_bars() {
        let registry = Arc::new(MarketRegistry::default());
        registry.register(Arc::new(Stub {
            id: "market.primary",
            fail: false,
            quote_calls: Arc::new(AtomicUsize::new(0)),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/600519/history?period=daily&days=30")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["stock_code"], "600519");
        assert_eq!(body["period"], "daily");
        assert_eq!(body["data"][0]["date"], "2026-12-25");
        assert_eq!(body["data"][0]["close"], 1728.0);
        assert_eq!(body["data"][0]["change_percent"], 1.7068864037669218);
    }

    #[tokio::test]
    async fn history_rejects_non_daily_and_out_of_range_days() {
        let registry = Arc::new(MarketRegistry::default());
        let app = router_with(test_state(registry), routes());
        for uri in [
            "/api/v1/stocks/600519/history?period=weekly&days=30",
            "/api/v1/stocks/600519/history?period=daily&days=0",
            "/api/v1/stocks/600519/history?period=daily&days=366",
        ] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
            assert_eq!(body_json(response).await["error"], "unprocessable");
        }
    }

    #[tokio::test]
    async fn no_provider_returns_service_unavailable_json() {
        let registry = Arc::new(MarketRegistry::default());
        let app = router_with(test_state(registry), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/600519/quote")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body_json(response).await["error"], "service_unavailable");
    }
}
