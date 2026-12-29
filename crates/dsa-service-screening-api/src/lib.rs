//! Screening API adapter over `screening-core`.
//!
//! Read paths (strategies, hard-filter check, history) need no market data.
//! `POST /api/v1/screening/screen` evaluates caller-supplied snapshot rows so
//! the pipeline stays deterministic until a snapshot provider port is wired.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use dsa_service_api::{ApiError, ApiState};
use screening_core::filter::check_hard_filters;
use screening_core::models::filters_for_market;
use screening_core::strategy::{default_strategy_for_market, load_builtin_strategies};
use screening_core::{ScreenRequest, ScreeningError, ScreeningService};
use serde::Deserialize;
use serde_json::{json, Value};

fn service(state: &ApiState) -> Result<ScreeningService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "screening-core");
    if !registered || !state.host.is_enabled("screening-core") {
        return Err(ApiError::service_unavailable(
            "screening-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<ScreeningService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("screening service is not attached"))
}

fn map_error(error: ScreeningError) -> ApiError {
    match error {
        ScreeningError::Validation(message) => {
            ApiError::bad_request_code("screening_invalid_request", message)
        }
        ScreeningError::NotFound(message) => {
            ApiError::not_found_code("screening_not_found", message)
        }
        ScreeningError::Storage(message) => ApiError::internal_error(message),
    }
}

#[derive(Debug, Deserialize)]
struct HistoryQuery {
    limit: Option<i64>,
}

fn default_strategy(market: &str) -> String {
    default_strategy_for_market(market).to_owned()
}

async fn strategies(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let items: Vec<Value> = service
        .strategy_infos()
        .into_iter()
        .map(|info| serde_json::to_value(info).unwrap_or(Value::Null))
        .collect();
    Ok(Json(json!({ "strategies": items })))
}

#[derive(Debug, Deserialize)]
struct CheckRequest {
    #[serde(default)]
    strategy: Option<String>,
    #[serde(default = "default_market")]
    market: String,
    #[serde(default)]
    snapshot: Value,
}

fn default_market() -> String {
    "cn".into()
}

async fn check(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<CheckRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let market = request.market.trim().to_lowercase();
    if market.is_empty() {
        return Err(ApiError::bad_request_code(
            "screening_invalid_market",
            "market is required",
        ));
    }
    let strategy_id = request
        .strategy
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default_strategy(&market));
    let strategies = load_builtin_strategies();
    let strategy = strategies.get(&strategy_id).ok_or_else(|| {
        ApiError::bad_request_code(
            "screening_invalid_strategy",
            format!("unknown screening strategy: {strategy_id}"),
        )
    })?;
    let scope: Vec<String> = strategy
        .screening
        .market_scope
        .iter()
        .map(|item| item.trim().to_lowercase())
        .collect();
    if !scope.is_empty() && !scope.contains(&market) {
        return Err(ApiError::bad_request_code(
            "screening_invalid_market",
            format!("strategy {strategy_id} does not support market {market}"),
        ));
    }
    let filters = filters_for_market(&strategy.screening.hard_filters, &market);
    let checks = check_hard_filters(&request.snapshot, &filters).map_err(|error| {
        ApiError::bad_request_code("screening_invalid_snapshot", error.to_string())
    })?;
    let passed = checks.iter().all(|item| item.passed == Some(true));
    Ok(Json(json!({
        "strategy": strategy.name,
        "strategy_version": strategy.version,
        "market": market,
        "provenance": "supplied_snapshot",
        "passed": passed,
        "checks": checks,
    })))
}

#[derive(Debug, Deserialize, Default)]
struct ScreenBody {
    #[serde(default)]
    strategy: Option<String>,
    #[serde(default)]
    market: Option<String>,
    #[serde(default)]
    max_results: Option<i64>,
    #[serde(default)]
    variant_seed: Option<String>,
    #[serde(default)]
    rows: Vec<Value>,
    #[serde(default)]
    post_analyzers: Vec<String>,
    #[serde(default)]
    risk_enabled: Option<bool>,
    #[serde(default)]
    portfolio_diversity_enabled: Option<bool>,
}

async fn screen(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<ScreenBody>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let market = body
        .market
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cn".into());
    let strategy = body
        .strategy
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default_strategy(&market));
    let request = ScreenRequest {
        strategy,
        market,
        max_output: body.max_results,
        rows: body.rows,
        selection_seed: body.variant_seed.unwrap_or_default(),
        post_analyzers: body.post_analyzers,
        risk_enabled: body.risk_enabled.unwrap_or(true),
        portfolio_diversity_enabled: body.portfolio_diversity_enabled.unwrap_or(true),
    };
    let result = service.screen(&request).map_err(map_error)?;
    let run_id = screening_core::persist_run(&service, &result).map_err(map_error)?;
    let mut result_value = serde_json::to_value(&result).unwrap_or(Value::Null);
    if let Some(object) = result_value.as_object_mut() {
        object.insert("run_id".into(), Value::String(run_id));
    }
    Ok(Json(result_value))
}

async fn history(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let runs = screening_core::list_runs(&service, query.limit.unwrap_or(20)).map_err(map_error)?;
    let items: Vec<Value> = runs
        .into_iter()
        .map(|run| {
            json!({
                "run_id": run.run_id,
                "strategy": run.strategy,
                "market": run.market,
                "snapshot_count": run.snapshot_count,
                "after_filter_count": run.after_filter_count,
                "candidate_count": run.candidate_count,
                "created_at": run.created_at,
            })
        })
        .collect();
    Ok(Json(json!({ "runs": items })))
}

async fn history_detail(
    State(state): State<Arc<ApiState>>,
    Path(run_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let run = screening_core::get_run(&service, &run_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("screening run not found"))?;
    Ok(Json(serde_json::to_value(run).unwrap_or(Value::Null)))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/screening/strategies", get(strategies))
        .route("/api/v1/screening/screen/check", post(check))
        .route("/api/v1/screening/screen", post(screen))
        .route("/api/v1/screening/history", get(history))
        .route("/api/v1/screening/history/{run_id}", get(history_detail))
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
            host.register(Box::new(screening_core::ScreeningCore::new(db.clone())))
                .unwrap();
        }
        let state = ApiState::new(
            host,
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        if with_service {
            state.extensions.insert(ScreeningService::new(db));
        }
        Arc::new(state)
    }

    async fn call(state: Arc<ApiState>, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        let body = if let Some(body) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(body.to_string())
        } else {
            Body::empty()
        };
        let response = router_with(state, routes())
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn disabled_plugin_returns_service_unavailable() {
        let (status, body) = call(state(false), "GET", "/api/v1/screening/strategies", None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "service_unavailable");
    }

    #[tokio::test]
    async fn lists_builtin_strategies() {
        let (status, body) = call(state(true), "GET", "/api/v1/screening/strategies", None).await;
        assert_eq!(status, StatusCode::OK);
        let items = body["strategies"].as_array().unwrap();
        assert_eq!(items.len(), 12);
        assert!(items.iter().any(|item| item["name"] == "dual_low"));
    }

    #[tokio::test]
    async fn check_returns_condition_checks_and_passed_flag() {
        let (status, body) = call(
            state(true),
            "POST",
            "/api/v1/screening/screen/check",
            Some(json!({
                "strategy": "dual_low", "market": "cn",
                "snapshot": {"code": "600000", "name": "Example", "amount": 100000000,
                             "price": 10, "total_mv": 10000000000u64, "pe_ratio": 8,
                             "pb_ratio": 1, "change_pct": 0}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["passed"], true);
        assert_eq!(body["provenance"], "supplied_snapshot");
        assert!(!body["checks"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn check_rejects_unknown_strategy() {
        let (status, body) = call(
            state(true),
            "POST",
            "/api/v1/screening/screen/check",
            Some(json!({"strategy": "nope", "market": "cn", "snapshot": {"name": "X"}})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "screening_invalid_strategy");
    }

    #[tokio::test]
    async fn screen_persists_and_history_lists_runs() {
        let state = state(true);
        let (status, body) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen",
            Some(json!({
                "strategy": "dual_low", "market": "cn", "max_results": 2,
                "rows": [
                    {"code": "600001", "name": "A", "amount": 100000000, "price": 10,
                     "total_mv": 10000000000u64, "pe_ratio": 8, "pb_ratio": 1, "change_pct": 0},
                    {"code": "600002", "name": "ST Bad", "amount": 100000000, "price": 10}
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let run_id = body["run_id"].as_str().unwrap().to_owned();
        assert!(!run_id.is_empty());
        assert_eq!(body["snapshot_count"], 2);
        assert_eq!(body["after_filter_count"], 1);
        assert_eq!(body["picks"].as_array().unwrap().len(), 1);
        assert_eq!(body["picks"][0]["code"], "600001");

        let (status, history) = call(state.clone(), "GET", "/api/v1/screening/history", None).await;
        assert_eq!(status, StatusCode::OK);
        let runs = history["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["run_id"], run_id);

        let (status, detail) = call(
            state,
            "GET",
            &format!("/api/v1/screening/history/{run_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["strategy"], "dual_low");
        assert_eq!(detail["result"]["picks"][0]["code"], "600001");
    }
}
