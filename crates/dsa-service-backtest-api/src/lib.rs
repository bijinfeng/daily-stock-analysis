//! Backtest API adapter. The generic API service stays free of finance types.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use backtest_core::parameterized::{run as run_parameterized, BacktestParams};
use backtest_core::service::{
    BacktestError, BacktestService, ResultFilter, RunRequest,
};
use chrono::NaiveDate;
use dsa_service_api::{ApiError, ApiState};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
struct PerformanceQuery {
    eval_window_days: Option<i64>,
    engine_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResultsQuery {
    code: Option<String>,
    eval_window_days: Option<i64>,
    analysis_date_from: Option<NaiveDate>,
    analysis_date_to: Option<NaiveDate>,
    page: Option<i64>,
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ParameterizedRequest {
    #[serde(default)]
    bars: Vec<ParameterizedBar>,
    #[serde(default)]
    params: BacktestParams,
}

#[derive(Debug, Deserialize)]
struct ParameterizedBar {
    date: NaiveDate,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    #[serde(default)]
    volume: f64,
}

fn service(state: &ApiState) -> Result<BacktestService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "backtest-core");
    if !registered || !state.host.is_enabled("backtest-core") {
        return Err(ApiError::service_unavailable(
            "backtest-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<BacktestService>()
        .map(|service| (*service).clone_service())
        .ok_or_else(|| ApiError::service_unavailable("backtest service is not attached"))
}

trait CloneService {
    fn clone_service(&self) -> BacktestService;
}

impl CloneService for BacktestService {
    fn clone_service(&self) -> BacktestService {
        BacktestService { db: self.db.clone() }
    }
}

fn map_error(error: BacktestError) -> ApiError {
    match error {
        BacktestError::Invalid(message) => ApiError::unprocessable(message),
        BacktestError::NotFound(message) => ApiError::not_found(message),
        BacktestError::Sqlite(error) => ApiError::service_unavailable(error.to_string()),
        BacktestError::Storage(message) => ApiError::service_unavailable(message),
    }
}

async fn run_backtest(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<RunRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let stats = service.run(&request).map_err(map_error)?;
    Ok(Json(serde_json::to_value(stats).unwrap_or(Value::Null)))
}

async fn results(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<ResultsQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    if let (Some(from), Some(to)) = (query.analysis_date_from, query.analysis_date_to) {
        if from > to {
            return Err(ApiError::unprocessable(
                "analysis_date_from cannot be after analysis_date_to",
            ));
        }
    }
    let page = service
        .results(&ResultFilter {
            code: query.code,
            eval_window_days: query.eval_window_days,
            analysis_date_from: query.analysis_date_from,
            analysis_date_to: query.analysis_date_to,
            page: query.page.unwrap_or(1),
            limit: query.limit.unwrap_or(20),
        })
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(page).unwrap_or(Value::Null)))
}

async fn overall_performance(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<PerformanceQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let performance = service
        .performance("overall", None, query.eval_window_days, query.engine_version.as_deref())
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("未找到整体回测汇总"))?;
    Ok(Json(serde_json::to_value(performance.summary).unwrap_or(Value::Null)))
}

async fn stock_performance(
    State(state): State<Arc<ApiState>>,
    Path(code): Path<String>,
    Query(query): Query<PerformanceQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let performance = service
        .performance(
            "stock",
            Some(&code),
            query.eval_window_days,
            query.engine_version.as_deref(),
        )
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found(format!("未找到 {code} 的回测汇总")))?;
    Ok(Json(serde_json::to_value(performance.summary).unwrap_or(Value::Null)))
}

async fn parameterized(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<ParameterizedRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let bars: Vec<backtest_core::parameterized::Bar> = request
        .bars
        .into_iter()
        .map(|b| backtest_core::parameterized::Bar {
            date: b.date,
            open: b.open,
            high: b.high,
            low: b.low,
            close: b.close,
            volume: b.volume,
        })
        .collect();
    let result = run_parameterized(&bars, &request.params)
        .map_err(ApiError::unprocessable)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn strategy_catalog(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Ok(Json(json!({
        "strategies": [
            {"id": "ma_cross", "label": "均线交叉", "description": "快速均线上穿慢速均线买入，下穿卖出"},
            {"id": "buy_and_hold", "label": "买入持有", "description": "首个交易日开盘买入并持有至窗口结束"},
            {"id": "rsi_reversion", "label": "RSI 均值回归", "description": "Wilder RSI 低位买入、高位卖出"}
        ]
    })))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/backtest/run", post(run_backtest))
        .route("/api/v1/backtest/results", get(results))
        .route("/api/v1/backtest/performance", get(overall_performance))
        .route(
            "/api/v1/backtest/performance/{code}",
            get(stock_performance),
        )
        .route("/api/v1/backtest/strategies", get(strategy_catalog))
        .route("/api/v1/backtest/parameterized", post(parameterized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{router_with, AuthState, DesktopProof};
    use dsa_service_storage::Database;
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use std::sync::RwLock;
    use tower::ServiceExt;

    fn state(with_service: bool) -> Arc<ApiState> {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let host = Arc::new(PluginHost::new());
        if with_service {
            host.register(Box::new(backtest_core::BacktestCore::new(db.clone()))).unwrap();
        }
        let state = ApiState::new(
            host.clone(),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        if with_service {
            state.extensions.insert(BacktestService::new(db));
        }
        Arc::new(state)
    }

    async fn body(response: axum::response::Response) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn missing_plugin_returns_service_unavailable() {
        let app = router_with(state(false), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/backtest/performance")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let json = body(response).await;
        assert_eq!(json["error"], "service_unavailable");
    }

    #[tokio::test]
    async fn empty_performance_is_valid_zero_summary() {
        let app = router_with(state(true), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/backtest/performance?eval_window_days=10")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body(response).await;
        assert_eq!(json["total_evaluations"], 0);
        assert_eq!(json["quant_metrics"]["sample_count"], 0);
    }

    #[tokio::test]
    async fn stock_performance_without_rows_is_not_found() {
        let app = router_with(state(true), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/backtest/performance/600519")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn invalid_ranges_and_windows_are_unprocessable() {
        for uri in [
            "/api/v1/backtest/results?analysis_date_from=2026-02-02&analysis_date_to=2026-01-01",
            "/api/v1/backtest/performance?eval_window_days=0",
            "/api/v1/backtest/performance?eval_window_days=121",
        ] {
            let app = router_with(state(true), routes());
            let response = app
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
        }
    }

    #[tokio::test]
    async fn parameterized_backtest_contract_returns_curve_trades_and_assumptions() {
        let app = router_with(state(true), routes());
        let payload = json!({
            "params": {"strategy": "ma_cross", "fast_period": 2, "slow_period": 3,
                       "commission_bps": 0, "slippage_bps": 0},
            "bars": [
                {"date":"2024-01-01","open":10,"high":11,"low":9,"close":10},
                {"date":"2024-01-02","open":10,"high":11,"low":9,"close":10},
                {"date":"2024-01-03","open":10,"high":12,"low":9,"close":11},
                {"date":"2024-01-04","open":12,"high":13,"low":11,"close":12}
            ]
        });
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/backtest/parameterized")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body(response).await;
        assert_eq!(json["trade_count"], 1);
        assert!(json["equity_curve"].as_array().unwrap().len() == 4);
        assert!(json["monthly_returns"].is_object());
        assert!(json["assumptions"].as_array().unwrap().len() >= 4);
    }

    #[tokio::test]
    async fn parameterized_invalid_parameters_return_422() {
        let app = router_with(state(true), routes());
        let payload = json!({"params": {"strategy": "ma_cross", "fast_period": 5, "slow_period": 3}, "bars": []});
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/backtest/parameterized")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}
