//! Token usage API over `usage-core`.
//!
//! Mirrors the original `/api/v1/usage/summary` and `/api/v1/usage/dashboard`
//! response shapes: a period, calendar dates, totals, breakdowns by call type
//! and model, and the newest call records.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use dsa_service_api::{ApiError, ApiState};
use serde::Deserialize;
use serde_json::Value;
use usage_core::UsageService;

fn service(state: &ApiState) -> Result<UsageService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "usage-core");
    if !registered || !state.host.is_enabled("usage-core") {
        return Err(ApiError::service_unavailable(
            "usage-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<UsageService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("usage service is not attached"))
}

#[derive(Debug, Deserialize)]
struct SummaryQuery {
    period: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DashboardQuery {
    period: Option<String>,
    limit: Option<i64>,
}

async fn summary(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let period = query.period.unwrap_or_else(|| "month".into());
    let summary = service.summary(&period);
    Ok(Json(serde_json::to_value(summary).unwrap_or(Value::Null)))
}

async fn dashboard(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<DashboardQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let period = query.period.unwrap_or_else(|| "month".into());
    let limit = query.limit.unwrap_or(50);
    let limit = limit.clamp(1, 200) as usize;
    let dashboard = service.dashboard(&period, limit);
    Ok(Json(serde_json::to_value(dashboard).unwrap_or(Value::Null)))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/usage/summary", get(summary))
        .route("/api/v1/usage/dashboard", get(dashboard))
}
