//! Analysis, history, comparison and market-sentiment API adapter.
//!
//! This router is intentionally a thin HTTP surface over `analysis-core`.
//! It does not own providers or models: snapshot inputs and LLM outputs are
//! accepted explicitly or left to phase-4 plugins.

use std::collections::BTreeMap;
use std::sync::Arc;

use analysis_core::error::AnalysisError;
use analysis_core::sentiment::{Breadth, NarrativeFields, PoolSnapshot, extract_narrative_fields};
use analysis_core::service::AnalysisService;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::NaiveDate;
use dsa_service_api::{ApiError, ApiState};
use serde::Deserialize;
use serde_json::{Value, json};

fn service(state: &ApiState) -> Result<AnalysisService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "analysis-core");
    if !registered || !state.host.is_enabled("analysis-core") {
        return Err(ApiError::service_unavailable(
            "analysis-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<AnalysisService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("analysis service is not attached"))
}

fn map_error(error: AnalysisError) -> ApiError {
    match error {
        AnalysisError::Validation(message) => ApiError::unprocessable(message),
        AnalysisError::NotFound(message) => ApiError::not_found(message),
        AnalysisError::Unavailable(message) => ApiError::service_unavailable(message),
        AnalysisError::NotAttached(message) => {
            ApiError::service_unavailable(format!("{message} plugin is not attached"))
        }
        AnalysisError::Database(message) => ApiError::internal_error(message),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct HistoryQuery {
    stock_code: Option<String>,
    report_type: Option<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    page: Option<i64>,
    limit: Option<i64>,
}

async fn list_history(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let page = query.page.unwrap_or(1);
    let limit = query.limit.unwrap_or(20);
    let response = service
        .list_history(
            query.stock_code.as_deref(),
            query.report_type.as_deref(),
            query.start_date.as_deref(),
            query.end_date.as_deref(),
            page,
            limit,
        )
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}

async fn history_detail(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let report = service
        .detail(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Ok(Json(serde_json::to_value(report).unwrap_or(Value::Null)))
}

async fn history_markdown(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let content = service
        .markdown(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Ok(Json(json!({"content": content})))
}

async fn history_diagnostics(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let summary = service
        .diagnostics(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Ok(Json(summary))
}

async fn history_flow(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    service
        .find_history(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Err(ApiError::service_unavailable(
        "run-flow reconstruction is owned by the phase-4 run-flow plugin and not attached in phase 1",
    ))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct NewsQuery {
    limit: Option<i64>,
}

async fn history_news(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
    Query(query): Query<NewsQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::unprocessable("limit must be between 1 and 100"));
    }
    let response = service
        .history_news(&record_id, limit)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}

async fn unavailable_share_image_html(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    service
        .find_history(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Err(ApiError::service_unavailable(
        "share-image HTML rendering is owned by the phase-4 share-image plugin and not attached in phase 1",
    ))
}

async fn unavailable_share_image(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    service
        .find_history(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Err(ApiError::service_unavailable(
        "PNG share-image rendering is owned by the phase-4 share-image plugin and not attached in phase 1",
    ))
}

async fn history_comparison(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
    Query(query): Query<ComparisonQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(5);
    if limit == 0 || limit > 50 {
        return Err(ApiError::unprocessable("limit must be between 1 and 50"));
    }
    let items = service
        .signal_changes(
            &stock_code,
            limit,
            query.exclude_query_id.as_deref(),
            query.report_language.as_deref(),
        )
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(items).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ComparisonQuery {
    limit: Option<usize>,
    exclude_query_id: Option<String>,
    report_language: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct HistoryWriteRequest {
    record_ids: Vec<i64>,
}

async fn delete_history_by_code(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    if stock_code.trim().is_empty() {
        return Err(ApiError::bad_request_code(
            "invalid_stock_code",
            "stock code must not be empty",
        ));
    }
    Err(ApiError::service_unavailable(
        "history deletion is owned by the storage mutation plugin and not attached in phase 1",
    ))
}

async fn delete_history(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<HistoryWriteRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    if request.record_ids.iter().any(|id| *id <= 0) {
        return Err(ApiError::bad_request_code(
            "invalid_record_id",
            "record ids must be positive",
        ));
    }
    Err(ApiError::service_unavailable(
        "history deletion is owned by the storage mutation plugin and not attached in phase 1",
    ))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SentimentBreadthInput {
    advancing_count: Option<i64>,
    declining_count: Option<i64>,
    unchanged_count: Option<i64>,
    advancing_ratio: Option<f64>,
    turnover_yuan: Option<f64>,
    provider: Option<String>,
    status: Option<String>,
    requested_at: Option<String>,
    collected_at: Option<String>,
    coverage: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SentimentSnapshotRequest {
    trade_date: String,
    previous_date: String,
    closed: Option<BTreeMap<String, u32>>,
    broken: Option<BTreeMap<String, u32>>,
    previous: Option<BTreeMap<String, u32>>,
    previous_closed: Option<BTreeMap<String, u32>>,
    down: Option<BTreeMap<String, u32>>,
    breadth: Option<SentimentBreadthInput>,
    response_dates: BTreeMap<String, String>,
    #[serde(default)]
    persist: bool,
}

fn to_pools(request: SentimentSnapshotRequest) -> Result<PoolSnapshot, ApiError> {
    if request.closed.is_none() && request.breadth.is_none() {
        return Err(ApiError::service_unavailable(
            "limit-pool and market-stats providers are owned by phase-4 plugins; supply a verified snapshot input or attach a provider",
        ));
    }
    let mut breadth = request.breadth.map(|b| Breadth {
        advancing_count: b.advancing_count,
        declining_count: b.declining_count,
        unchanged_count: b.unchanged_count,
        advancing_ratio: b.advancing_ratio,
        turnover_yuan: b.turnover_yuan,
        provider: b.provider,
        status: b.status.unwrap_or_else(|| "available".into()),
        requested_at: b.requested_at,
        collected_at: b.collected_at,
        coverage: b.coverage,
    });
    if let Some(b) = breadth.as_mut() {
        if b.status == "available"
            && (b.advancing_count.is_none()
                || b.declining_count.is_none()
                || b.unchanged_count.is_none()
                || b.advancing_ratio.is_none()
                || b.turnover_yuan.is_none())
        {
            b.status = "partial".into();
        }
        let coverage_partial = b
            .coverage
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|coverage| {
                let received = coverage.get("received")?.as_u64()?;
                let expected = coverage.get("expected")?.as_u64()?;
                Some(received < expected)
            })
            .unwrap_or(false);
        if coverage_partial {
            b.status = "partial".into();
        }
    }
    Ok(PoolSnapshot {
        closed: request.closed,
        broken: request.broken,
        previous: request.previous,
        previous_closed: request.previous_closed,
        down: request.down,
        breadth,
        response_dates: request.response_dates,
    })
}

fn validate_date(value: &str, code: &'static str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| ApiError::unprocessable(format!("{code}: invalid date {value}")))
}

async fn create_snapshot(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<SentimentSnapshotRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let service = service(&state)?;
    validate_date(&request.trade_date, "invalid_trade_date")?;
    validate_date(&request.previous_date, "invalid_previous_date")?;
    let trade_date = request.trade_date.clone();
    let previous_date = request.previous_date.clone();
    let persist = request.persist;
    let pools = to_pools(request)?;
    if persist {
        let result = service
            .store_snapshot(&trade_date, &previous_date, pools)
            .map_err(map_error)?;
        Ok((StatusCode::CREATED, Json(result)))
    } else {
        let snapshot = service
            .compute_snapshot(&trade_date, &previous_date, pools)
            .map_err(map_error)?;
        Ok((
            StatusCode::OK,
            Json(serde_json::to_value(snapshot).unwrap_or(Value::Null)),
        ))
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SnapshotListQuery {
    end_date: Option<String>,
    limit: Option<usize>,
}

async fn list_snapshots(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SnapshotListQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(30);
    if !(1..=120).contains(&limit) {
        return Err(ApiError::unprocessable("limit must be between 1 and 120"));
    }
    let end_date = query
        .end_date
        .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
    validate_date(&end_date, "invalid_trade_date")?;
    let items = service
        .list_snapshots(&end_date, limit)
        .map_err(map_error)?;
    Ok(Json(json!({"items": items})))
}

async fn get_snapshot(
    State(state): State<Arc<ApiState>>,
    Path(trade_date): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    validate_date(&trade_date, "invalid_trade_date")?;
    let snapshot = service
        .get_snapshot(&trade_date)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("sentiment snapshot not found"))?;
    Ok(Json(serde_json::to_value(snapshot).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TrendQuery {
    end_date: String,
    limit: Option<usize>,
    /// Comma-separated dates from the verified A-share trading calendar.
    sessions: Option<String>,
}

async fn get_trend(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<TrendQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    validate_date(&query.end_date, "invalid_trade_date")?;
    let limit = query.limit.unwrap_or(30);
    if !matches!(limit, 10 | 30 | 60) {
        return Err(ApiError::unprocessable(
            "invalid_trend_window: use 10, 30 or 60 trading sessions",
        ));
    }
    let sessions: Vec<String> = query
        .sessions
        .as_deref()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .filter(|values: &Vec<String>| !values.is_empty())
        .ok_or_else(|| {
            ApiError::service_unavailable(
                "trade calendar provider is owned by the market-calendar plugin; pass a verified sessions list or attach a provider",
            )
        })?;
    for session in &sessions {
        validate_date(session, "invalid_trade_date")?;
    }
    let trend = service
        .trend(&query.end_date, limit, &sessions)
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(trend).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize)]
struct NarrativePayload {
    trade_date: String,
    text: Option<String>,
    fields: Option<NarrativeFields>,
    model: Option<String>,
    #[serde(default)]
    persist: bool,
}

async fn create_narrative(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<NarrativePayload>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    validate_date(&request.trade_date, "invalid_trade_date")?;
    let fields = match (request.fields, request.text.as_deref()) {
        (Some(fields), _) => fields,
        (None, Some(text)) => extract_narrative_fields(Some(text)),
        (None, None) => {
            return Err(ApiError::service_unavailable(
                "LLM narrative generation is owned by the phase-4 llm plugin; supply fields or text for strict parsing",
            ));
        }
    };
    if fields.analysis.is_none() && fields.next_day_watch.is_none() && fields.risk_notes.is_none() {
        return Err(ApiError::unprocessable(
            "narrative text did not contain any valid narrative field",
        ));
    }
    if !request.persist {
        return Ok(Json(serde_json::to_value(fields).unwrap_or(Value::Null)));
    }
    let result = service
        .store_narrative(&request.trade_date, &fields, request.model.as_deref())
        .map_err(map_error)?;
    Ok(Json(result))
}

async fn unavailable_analysis() -> Result<Json<Value>, ApiError> {
    Err(ApiError::service_unavailable(
        "stock analysis execution belongs to the phase-4 analysis plugin (LLM, news and market providers are not attached)",
    ))
}

async fn unavailable_market_review() -> Result<Json<Value>, ApiError> {
    Err(ApiError::service_unavailable(
        "market review execution belongs to the phase-4 analysis and provider plugins and is not attached in phase 1",
    ))
}

async fn unavailable_tasks() -> Result<Json<Value>, ApiError> {
    Err(ApiError::service_unavailable(
        "analysis task execution and progress streaming belong to the phase-4 jobs/provider plugins",
    ))
}

async fn unavailable_task_status(
    State(state): State<Arc<ApiState>>,
    Path(_task_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Err(ApiError::service_unavailable(
        "analysis task status belongs to the phase-4 jobs/provider plugins; no task was executed in phase 1",
    ))
}

async fn unavailable_task_stream(
    State(state): State<Arc<ApiState>>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Err(ApiError::service_unavailable(
        "analysis task SSE streaming belongs to the phase-4 jobs/provider plugins",
    ))
}

async fn unavailable_task_flow(
    State(state): State<Arc<ApiState>>,
    Path(_task_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Err(ApiError::service_unavailable(
        "analysis task run-flow belongs to the phase-4 run-flow plugin",
    ))
}

async fn unavailable_sentiment_task(
    State(state): State<Arc<ApiState>>,
    Path(_task_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Err(ApiError::service_unavailable(
        "market sentiment task lookup belongs to the phase-4 jobs plugin; no task was executed in phase 1",
    ))
}

/// Router fragment merged under the authenticated API surface.
pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/history", get(list_history).delete(delete_history))
        .route("/api/v1/history/stocks", get(stock_bar))
        .route("/api/v1/history/daily", get(daily_history))
        .route(
            "/api/v1/history/by-code/{stock_code}",
            axum::routing::delete(delete_history_by_code),
        )
        .route(
            "/api/v1/history/comparison/{stock_code}",
            get(history_comparison),
        )
        .route("/api/v1/history/{record_id}", get(history_detail))
        .route(
            "/api/v1/history/{record_id}/diagnostics",
            get(history_diagnostics),
        )
        .route("/api/v1/history/{record_id}/flow", get(history_flow))
        .route("/api/v1/history/{record_id}/news", get(history_news))
        .route(
            "/api/v1/history/{record_id}/share-image-html",
            get(unavailable_share_image_html),
        )
        .route(
            "/api/v1/history/{record_id}/share-image",
            get(unavailable_share_image),
        )
        .route(
            "/api/v1/history/{record_id}/markdown",
            get(history_markdown),
        )
        .route(
            "/api/v1/market-sentiment/snapshots",
            get(list_snapshots).post(create_snapshot),
        )
        .route(
            "/api/v1/market-sentiment/snapshots/{trade_date}",
            get(get_snapshot),
        )
        .route("/api/v1/market-sentiment/trend", get(get_trend))
        .route(
            "/api/v1/market-sentiment/narratives",
            post(create_narrative),
        )
        .route(
            "/api/v1/market-sentiment/tasks/{task_id}",
            get(unavailable_sentiment_task),
        )
        .route("/api/v1/analysis/analyze", post(unavailable_analysis))
        .route(
            "/api/v1/analysis/market-review",
            post(unavailable_market_review),
        )
        .route(
            "/api/v1/analysis/status/{task_id}",
            get(unavailable_task_status),
        )
        .route("/api/v1/analysis/tasks", get(unavailable_tasks))
        .route("/api/v1/analysis/tasks/stream", get(unavailable_task_stream))
        .route(
            "/api/v1/analysis/tasks/{task_id}/flow",
            get(unavailable_task_flow),
        )
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct DailyQuery {
    date: Option<String>,
    language: Option<String>,
    page: Option<i64>,
    limit: Option<i64>,
}

async fn daily_history(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<DailyQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(20);
    let page = query.page.unwrap_or(1);
    if page < 1 || !(1..=100).contains(&limit) {
        return Err(ApiError::unprocessable(
            "page must be >= 1 and limit must be between 1 and 100",
        ));
    }
    if let Some(date) = query.date.as_deref() {
        validate_date(date, "invalid_date")?;
    }
    if let Some(language) = query.language.as_deref() {
        if !matches!(language, "zh" | "en" | "ko") {
            return Err(ApiError::unprocessable(
                "invalid_language: use zh, en or ko",
            ));
        }
    }
    let response = service
        .daily_history(
            query.date.as_deref(),
            query.language.as_deref(),
            page,
            limit,
        )
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct StockQuery {
    start_date: Option<String>,
    end_date: Option<String>,
    limit: Option<i64>,
}

async fn stock_bar(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<StockQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(200);
    if !(1..=500).contains(&limit) {
        return Err(ApiError::unprocessable("limit must be between 1 and 500"));
    }
    if let Some(date) = query.start_date.as_deref() {
        validate_date(date, "invalid_start_date")?;
    }
    if let Some(date) = query.end_date.as_deref() {
        validate_date(date, "invalid_end_date")?;
    }
    let response = service
        .stock_bar(query.start_date.as_deref(), query.end_date.as_deref(), limit)
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}
