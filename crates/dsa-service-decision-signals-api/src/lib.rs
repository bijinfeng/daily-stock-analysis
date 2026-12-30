//! Decision-signals API adapter over `decision-signals-core`.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use decision_signals_core::models::{
    CreateSignalRequest, DecisionSignalError, FeedbackInput, OutcomeFilter, OutcomeRunInput,
    ReassessInput, SignalFilter, StatsFilter, StatusPatch,
};
use decision_signals_core::{DecisionSignals, DecisionSignalsCore};
use dsa_service_api::{ApiError, ApiState};
use serde_json::{json, Value};

const PLUGIN_ID: &str = "decision-signals-core";

fn service(state: &ApiState) -> Result<DecisionSignals, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == PLUGIN_ID);
    if !registered || !state.host.is_enabled(PLUGIN_ID) {
        return Err(ApiError::service_unavailable(
            "decision-signals-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<DecisionSignals>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("decision signals service is not attached"))
}

const STRIPPABLE_PREFIXES: &[&str] = &[
    "validation",
    "not_found",
    "guardrail_blocked",
    "source_report_not_found",
    "unsupported_report_type",
    "unsupported_report_snapshot",
    "unsupported_report",
    "signal",
    "decision_signal",
];

/// Strip a known short error prefix such as `signal: ...`, but keep full readable
/// messages like `invalid min_drop: None` or `invalid direction: sideways`.
fn without_prefix(message: &str) -> String {
    let Some((prefix, rest)) = message.split_once(": ") else {
        return message.to_owned();
    };
    let rest = rest.trim();
    let known = STRIPPABLE_PREFIXES
        .iter()
        .any(|candidate| prefix.trim().eq_ignore_ascii_case(candidate));
    let looks_like_option = rest.is_empty()
        || rest.eq_ignore_ascii_case("none")
        || (rest.starts_with("Some(") && rest.ends_with(')'));
    if known && !looks_like_option {
        rest.to_owned()
    } else {
        message.to_owned()
    }
}

fn map_error(error: DecisionSignalError) -> ApiError {
    match error {
        DecisionSignalError::Validation(message) => {
            ApiError::bad_request_code("validation_error", without_prefix(&message))
        }
        DecisionSignalError::NotFound(message) => ApiError::not_found(without_prefix(&message)),
        DecisionSignalError::SourceReportNotFound(message) => {
            ApiError::not_found_code("source_report_not_found", without_prefix(&message))
        }
        DecisionSignalError::UnsupportedReportType(message) => {
            ApiError::bad_request_code("unsupported_report_type", without_prefix(&message))
        }
        DecisionSignalError::UnsupportedReportSnapshot(message) => {
            ApiError::bad_request_code("unsupported_report_snapshot", without_prefix(&message))
        }
        DecisionSignalError::UnsupportedReport(message) => {
            ApiError::bad_request_code("unsupported_report", without_prefix(&message))
        }
        DecisionSignalError::GuardrailBlocked {
            blocked_reason,
            warnings,
        } => ApiError::bad_request_code(
            "guardrail_blocked",
            json!({
                "error": "guardrail_blocked",
                "message": "Reassessed decision signal was blocked by guardrail.",
                "blocked_reason": blocked_reason,
                "warnings": warnings,
            })
            .to_string(),
        ),
        DecisionSignalError::Database(error) => ApiError::internal_error(error.to_string()),
        DecisionSignalError::Storage(message) => ApiError::internal_error(message),
    }
}

fn to_value<T: serde::Serialize>(value: T) -> Json<Value> {
    Json(serde_json::to_value(value).unwrap_or(Value::Null))
}

fn page_params(page: Option<i64>, page_size: Option<i64>) -> Result<(i64, i64), ApiError> {
    let page = page.unwrap_or(1);
    let page_size = page_size.unwrap_or(20);
    if page < 1 {
        return Err(ApiError::unprocessable("page must be >= 1"));
    }
    if !(1..=100).contains(&page_size) {
        return Err(ApiError::unprocessable("page_size must be between 1 and 100"));
    }
    Ok((page, page_size))
}

async fn create_signal(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<CreateSignalRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let result = service
        .signals()
        .create_signal_request(&request)
        .map_err(map_error)?;
    Ok(Json(json!({"item": result.item, "created": result.created})))
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct ListQuery {
    stock_code: Option<String>,
    market: Option<String>,
    action: Option<String>,
    market_phase: Option<String>,
    decision_profile: Option<String>,
    source_type: Option<String>,
    source_report_id: Option<i64>,
    trace_id: Option<String>,
    trigger_source: Option<String>,
    status: Option<String>,
    created_from: Option<String>,
    created_to: Option<String>,
    expires_from: Option<String>,
    expires_to: Option<String>,
    holding_only: Option<bool>,
    account_id: Option<i64>,
    page: Option<i64>,
    page_size: Option<i64>,
}

async fn list_signals(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let (page, page_size) = page_params(query.page, query.page_size)?;
    let filter = SignalFilter {
        stock_code: query.stock_code,
        market: query.market,
        action: query.action,
        market_phase: query.market_phase,
        decision_profile: query.decision_profile,
        source_type: query.source_type,
        source_report_id: query.source_report_id,
        trace_id: query.trace_id,
        trigger_source: query.trigger_source,
        status: query.status,
        created_from: query.created_from,
        created_to: query.created_to,
        expires_from: query.expires_from,
        expires_to: query.expires_to,
        holding_only: query.holding_only.unwrap_or(false),
        account_id: query.account_id,
        page,
        page_size,
    };
    let result = service.signals().list_signals(&filter).map_err(map_error)?;
    Ok(to_value(result))
}

async fn get_signal(
    State(state): State<Arc<ApiState>>,
    Path(signal_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let item = service.signals().get_signal(signal_id).map_err(map_error)?;
    Ok(to_value(item))
}

async fn update_status(
    State(state): State<Arc<ApiState>>,
    Path(signal_id): Path<i64>,
    Json(patch): Json<StatusPatch>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let item = service
        .signals()
        .update_status(signal_id, &patch)
        .map_err(map_error)?;
    Ok(to_value(item))
}

async fn get_latest_active(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
    Query(query): Query<LatestQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(1);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::unprocessable("limit must be between 1 and 100"));
    }
    let result = service
        .signals()
        .get_latest_active(&stock_code, query.market.as_deref(), limit)
        .map_err(map_error)?;
    Ok(to_value(result))
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct LatestQuery {
    market: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct OutcomeListQuery {
    signal_id: Option<i64>,
    horizon: Option<String>,
    engine_version: Option<String>,
    eval_status: Option<String>,
    outcome: Option<String>,
    page: Option<i64>,
    page_size: Option<i64>,
}

async fn list_outcomes(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<OutcomeListQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let (page, page_size) = page_params(query.page, query.page_size)?;
    let filter = OutcomeFilter {
        signal_id: query.signal_id,
        horizon: query.horizon,
        engine_version: query.engine_version,
        eval_status: query.eval_status,
        outcome: query.outcome,
        page,
        page_size,
    };
    let result = service.outcomes().list_outcomes(&filter).map_err(map_error)?;
    Ok(to_value(result))
}

async fn run_outcomes(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<OutcomeRunInput>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let result = service.outcomes().run_outcomes(&input).map_err(map_error)?;
    Ok(to_value(result))
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct StatsQuery {
    horizons: Option<String>,
    engine_version: Option<String>,
    statuses: Option<String>,
}

fn split_csv(value: Option<&str>) -> Option<Vec<String>> {
    value.map(|raw| {
        raw.split(',')
            .map(|part| part.trim().to_owned())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
    })
    .filter(|list| !list.is_empty())
}

async fn outcome_stats(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<StatsQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let filter = StatsFilter {
        horizons: split_csv(query.horizons.as_deref()),
        engine_version: query.engine_version,
        statuses: split_csv(query.statuses.as_deref()),
    };
    let result = service.outcomes().get_stats(&filter).map_err(map_error)?;
    Ok(Json(result))
}

async fn list_signal_outcomes(
    State(state): State<Arc<ApiState>>,
    Path(signal_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let result = service
        .outcomes()
        .list_signal_outcomes(signal_id)
        .map_err(map_error)?;
    Ok(to_value(result))
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct ReviewQuery {
    horizon: Option<String>,
}

async fn stock_review(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
    Query(query): Query<ReviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let result = service
        .outcomes()
        .get_stock_review(&stock_code, query.horizon.as_deref())
        .map_err(map_error)?;
    Ok(Json(result))
}

async fn get_feedback(
    State(state): State<Arc<ApiState>>,
    Path(signal_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let item = service.signals().get_feedback(signal_id).map_err(map_error)?;
    Ok(to_value(item))
}

async fn put_feedback(
    State(state): State<Arc<ApiState>>,
    Path(signal_id): Path<i64>,
    Json(input): Json<FeedbackInput>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let item = service
        .signals()
        .put_feedback(signal_id, &input)
        .map_err(map_error)?;
    Ok(to_value(item))
}

async fn reassess(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<ReassessInput>,
) -> Response {
    let service = match service(&state) {
        Ok(service) => service,
        Err(error) => return error.into_response(),
    };
    match service.reassess(&input) {
        Ok(result) => to_value(result).into_response(),
        Err(DecisionSignalError::GuardrailBlocked {
            blocked_reason,
            warnings,
        }) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "guardrail_blocked",
                "message": "Reassessed decision signal was blocked by guardrail.",
                "blocked_reason": blocked_reason,
                "warnings": warnings,
            })),
        )
            .into_response(),
        Err(error) => map_error(error).into_response(),
    }
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route(
            "/api/v1/decision-signals",
            get(list_signals).post(create_signal),
        )
        .route("/api/v1/decision-signals/outcomes/run", post(run_outcomes))
        .route("/api/v1/decision-signals/outcomes", get(list_outcomes))
        .route("/api/v1/decision-signals/outcomes/stats", get(outcome_stats))
        .route(
            "/api/v1/decision-signals/stocks/{stock_code}/review",
            get(stock_review),
        )
        .route("/api/v1/decision-signals/reassess", post(reassess))
        .route(
            "/api/v1/decision-signals/latest/{stock_code}",
            get(get_latest_active),
        )
        .route("/api/v1/decision-signals/{signal_id}", get(get_signal))
        .route(
            "/api/v1/decision-signals/{signal_id}/status",
            patch(update_status),
        )
        .route(
            "/api/v1/decision-signals/{signal_id}/outcomes",
            get(list_signal_outcomes),
        )
        .route(
            "/api/v1/decision-signals/{signal_id}/feedback",
            get(get_feedback).put(put_feedback),
        )
}

/// Convenience composition helper for callers that want to attach the service
/// to an existing `ApiState` alongside the plugin registration.
pub fn attach(state: &ApiState, database: Arc<dsa_service_storage::Database>) {
    state.extensions.insert(DecisionSignals::new(database));
}

pub fn plugin(database: Arc<dsa_service_storage::Database>) -> DecisionSignalsCore {
    DecisionSignalsCore::new(database)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_prefix_keeps_readable_validation_messages() {
        assert_eq!(
            without_prefix("invalid confidence: None"),
            "invalid confidence: None"
        );
        assert_eq!(
            without_prefix("invalid action: sideways"),
            "invalid action: sideways"
        );
        assert_eq!(
            without_prefix("signal: name is required"),
            "name is required"
        );
        assert_eq!(without_prefix("validation: None"), "validation: None");
        assert_eq!(
            without_prefix("validation: Some(1)"),
            "validation: Some(1)"
        );
        assert_eq!(without_prefix("validation: "), "validation: ");
        assert_eq!(without_prefix("plain message"), "plain message");
    }

    #[test]
    fn map_error_preserves_readable_message() {
        let error = DecisionSignalError::Validation("invalid confidence: None".into());
        let mapped = map_error(error);
        let rendered = format!("{mapped:?}");
        assert!(rendered.contains("invalid confidence: None"), "{rendered}");
    }
}
