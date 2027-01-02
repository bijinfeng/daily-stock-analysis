//! Analysis, history, comparison and market-sentiment API adapter.
//!
//! This router is intentionally a thin HTTP surface over `analysis-core`.
//! It does not own providers or models: snapshot inputs and LLM outputs are
//! accepted explicitly or left to phase-4 plugins.

pub mod portfolio_jobs;

#[cfg(test)]
mod lifecycle_tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use analysis_core::error::AnalysisError;
use analysis_core::export::{ExportFormat, export_filename, export_report};
use analysis_core::pipeline::{self, AnalysisArtifact};
use analysis_core::sentiment::{Breadth, NarrativeFields, PoolSnapshot, extract_narrative_fields};
use analysis_core::service::AnalysisService;
use analysis_core::share::{render_share_html, render_share_svg};
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::NaiveDate;
use dsa_service_api::{ApiError, ApiState};
use dsa_service_jobs::JobQueue;
use llm_core::{ChatMessage, ChatRequest as LlmChatRequest, LlmRegistry};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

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

fn storage_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal_error(format!("storage: {error}"))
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
    let row = service
        .find_history(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    let diagnostics = service.diagnostics(&record_id).map_err(map_error)?;
    let context = analysis_core::report::parse_json(row.context_snapshot.as_deref());
    let raw = analysis_core::report::parse_json(row.raw_result.as_deref());
    let has_context = !context.is_null();
    let has_raw = !raw.is_null();
    let has_summary = row
        .analysis_summary
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let has_news = row
        .news_content
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let model_used = raw
        .get("model_used")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut steps = vec![
        json!({
            "name": "load_record",
            "step": "load_record",
            "status": "completed",
            "detail": format!("record {} (stock {})", row.id, row.code),
        }),
        json!({
            "name": "market_context",
            "step": "market_context",
            "status": if has_context { "completed" } else { "skipped" },
            "detail": if has_context { "context_snapshot stored" } else { "no context snapshot stored" },
        }),
        json!({
            "name": "analysis",
            "step": "analysis",
            "status": if has_raw || row.sentiment_score.is_some() { "completed" } else { "skipped" },
            "detail": match row.sentiment_score {
                Some(score) => format!("sentiment_score={score}"),
                None => "no stored score".to_owned(),
            },
        }),
        json!({
            "name": "llm_narrative",
            "step": "llm_narrative",
            "status": if has_summary { "completed" } else { "skipped" },
            "detail": model_used
                .as_deref()
                .map(|model| format!("model={model}"))
                .unwrap_or_else(|| if has_summary { "summary stored".into() } else { "no summary stored".into() }),
        }),
        json!({
            "name": "news",
            "step": "news",
            "status": if has_news { "completed" } else { "skipped" },
            "detail": if has_news { "news_content stored" } else { "no news stored" },
        }),
    ];
    if let Some(summary) = diagnostics.as_ref() {
        steps.push(json!({
            "name": "diagnostics",
            "step": "diagnostics",
            "status": "completed",
            "detail": summary.get("status").and_then(Value::as_str).unwrap_or("available"),
        }));
    }
    Ok(Json(json!({
        "record_id": record_id,
        "id": row.id,
        "query_id": row.query_id,
        "stock_code": row.code,
        "stock_name": row.name,
        "report_type": row.report_type,
        "status": "completed",
        "steps": steps,
        "diagnostics": diagnostics,
    })))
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

async fn share_image_html(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Response, ApiError> {
    let service = service(&state)?;
    let report = service
        .detail(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Body::from(render_share_html(&report)))
        .map_err(|error| ApiError::internal_error(error.to_string()))
}

async fn share_image(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
) -> Result<Response, ApiError> {
    let service = service(&state)?;
    let report = service
        .detail(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")
        .body(Body::from(render_share_svg(&report)))
        .map_err(|error| ApiError::internal_error(error.to_string()))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ExportQuery {
    format: Option<String>,
}

async fn history_export(
    State(state): State<Arc<ApiState>>,
    Path(record_id): Path<String>,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    let service = service(&state)?;
    let report = service
        .detail(&record_id)
        .map_err(map_error)?
        .ok_or_else(|| ApiError::not_found("analysis record not found"))?;
    let format = ExportFormat::parse(query.format.as_deref().unwrap_or("markdown"))
        .ok_or_else(|| ApiError::unprocessable("format must be markdown or json"))?;
    let filename = export_filename(&report, format);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, format.content_type())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(export_report(&report, format)))
        .map_err(|error| ApiError::internal_error(error.to_string()))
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
    let service = service(&state)?;
    let code = stock_code.trim().to_owned();
    if code.is_empty() {
        return Err(ApiError::unprocessable("stock code must not be empty"));
    }
    let conn = service.database().connection().map_err(storage_error)?;
    let deleted = conn
        .execute(
            "DELETE FROM analysis_history WHERE code = ?1",
            rusqlite::params![code],
        )
        .map_err(storage_error)?;
    Ok(Json(json!({"deleted": deleted, "stock_code": code})))
}

async fn delete_history(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<HistoryWriteRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    if request.record_ids.is_empty() {
        return Err(ApiError::unprocessable("record_ids must not be empty"));
    }
    if request.record_ids.iter().any(|id| *id <= 0) {
        return Err(ApiError::unprocessable("record ids must be positive"));
    }
    let mut ids = request.record_ids.clone();
    ids.sort_unstable();
    ids.dedup();
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let conn = service.database().connection().map_err(storage_error)?;
    let sql = format!("DELETE FROM analysis_history WHERE id IN ({placeholders})");
    let params: Vec<&dyn rusqlite::ToSql> =
        ids.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
    let deleted = conn
        .execute(&sql, params.as_slice())
        .map_err(storage_error)?;
    Ok(Json(json!({"deleted": deleted, "record_ids": ids})))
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

fn derive_pools_from_stock_daily(
    db: &dsa_service_storage::Database,
    trade_date: &str,
) -> Result<PoolSnapshot, ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let session: Option<String> = conn
        .query_row(
            "SELECT MAX(date) FROM stock_daily WHERE date <= ?1",
            rusqlite::params![trade_date],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    let Some(session) = session.filter(|value| !value.trim().is_empty()) else {
        return Err(ApiError::unprocessable(format!(
            "no stock_daily market data available on or before {trade_date}"
        )));
    };
    let mut stmt = conn
        .prepare("SELECT pct_chg, amount FROM stock_daily WHERE date = ?1 AND pct_chg IS NOT NULL")
        .map_err(storage_error)?;
    let rows = stmt
        .query_map(rusqlite::params![session], |row| {
            Ok((row.get::<_, f64>(0)?, row.get::<_, Option<f64>>(1)?))
        })
        .map_err(storage_error)?;
    let mut advancing = 0i64;
    let mut declining = 0i64;
    let mut unchanged = 0i64;
    let mut turnover = 0.0f64;
    let mut total = 0i64;
    for row in rows {
        let (pct, amount) = row.map_err(storage_error)?;
        total += 1;
        if pct > 0.0 {
            advancing += 1;
        } else if pct < 0.0 {
            declining += 1;
        } else {
            unchanged += 1;
        }
        if let Some(value) = amount.filter(|value| value.is_finite() && *value > 0.0) {
            turnover += value;
        }
    }
    if total == 0 {
        return Err(ApiError::unprocessable(format!(
            "no stock_daily rows available for session {session}"
        )));
    }
    let requested_at = format!("{session}T15:00:01+08:00");
    let collected_at = format!("{session}T15:05:00+08:00");
    let breadth = Breadth {
        advancing_count: Some(advancing),
        declining_count: Some(declining),
        unchanged_count: Some(unchanged),
        advancing_ratio: (total > 0).then_some(advancing as f64 / total as f64),
        turnover_yuan: (turnover > 0.0).then_some(turnover),
        provider: Some("stock_daily".into()),
        status: "available".into(),
        requested_at: Some(requested_at),
        collected_at: Some(collected_at),
        coverage: Some(json!({
            "trade_date": session,
            "received": total,
            "expected": total,
            "source": "sqlite.stock_daily",
        })),
    };
    Ok(PoolSnapshot {
        breadth: Some(breadth),
        ..Default::default()
    })
}

fn to_pools(
    db: &dsa_service_storage::Database,
    request: SentimentSnapshotRequest,
) -> Result<PoolSnapshot, ApiError> {
    if request.closed.is_none() && request.breadth.is_none() {
        return derive_pools_from_stock_daily(db, &request.trade_date);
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
    let pools = to_pools(service.database(), request)?;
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

fn derive_trend_sessions(
    db: &dsa_service_storage::Database,
    end_date: &str,
    window: usize,
) -> Result<Vec<String>, ApiError> {
    let needed = window + 1;
    let conn = db.connection().map_err(storage_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT date FROM stock_daily WHERE date <= ?1 \
             AND date IS NOT NULL AND date != '' ORDER BY date DESC LIMIT ?2",
        )
        .map_err(storage_error)?;
    let rows = stmt
        .query_map(rusqlite::params![end_date, needed as i64], |row| {
            row.get::<_, String>(0)
        })
        .map_err(storage_error)?;
    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.map_err(storage_error)?);
    }
    sessions.reverse();
    if sessions.len() == needed && sessions.last().is_some_and(|date| date == end_date) {
        return Ok(sessions);
    }
    drop(stmt);
    drop(conn);
    // Weekday fallback: walk backwards from end_date (inclusive) for `needed` weekdays.
    use chrono::Datelike;
    let end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d")
        .map_err(|_| ApiError::unprocessable(format!("invalid_trade_date: {end_date}")))?;
    if matches!(end.weekday().number_from_monday(), 6 | 7) {
        return Err(ApiError::unprocessable(format!(
            "invalid_trade_date: {end_date} is not a trading session and no verified calendar data is available"
        )));
    }
    let mut cursor = end;
    let mut fallback: Vec<String> = Vec::new();
    while fallback.len() < needed {
        if !matches!(cursor.weekday().number_from_monday(), 6 | 7) {
            fallback.push(cursor.format("%Y-%m-%d").to_string());
        }
        cursor = cursor
            .pred_opt()
            .ok_or_else(|| ApiError::unprocessable("date out of range"))?;
    }
    fallback.reverse();
    Ok(fallback)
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
    let explicit: Vec<String> = query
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
        .unwrap_or_default();
    let sessions = if explicit.is_empty() {
        derive_trend_sessions(service.database(), &query.end_date, limit)?
    } else {
        explicit
    };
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

fn deterministic_narrative(trade_date: &str, snapshot: Option<&Value>) -> NarrativeFields {
    if let Some(metrics) = snapshot
        .and_then(|value| value.get("metrics"))
        .filter(|value| !value.is_null())
    {
        let advancing = metrics
            .get("advancing_count")
            .and_then(Value::as_i64)
            .map(|value| value.to_string())
            .unwrap_or_else(|| "n/a".into());
        let declining = metrics
            .get("declining_count")
            .and_then(Value::as_i64)
            .map(|value| value.to_string())
            .unwrap_or_else(|| "n/a".into());
        let ratio = metrics
            .get("advancing_ratio")
            .and_then(Value::as_f64)
            .map(|value| format!("{:.2}", value * 100.0))
            .unwrap_or_else(|| "n/a".into());
        let limit_up = metrics
            .get("limit_up_count")
            .and_then(Value::as_i64)
            .map(|value| value.to_string())
            .unwrap_or_else(|| "n/a".into());
        return NarrativeFields {
            analysis: Some(format!(
                "{trade_date} 市场情绪快照：上涨 {advancing} 家，下跌 {declining} 家，上涨占比 {ratio}%，涨停 {limit_up} 家。"
            )),
            next_day_watch: Some("关注上涨占比与涨停晋级率是否延续，以及成交额变化。".into()),
            risk_notes: Some("确定性摘要仅基于已存储的市场快照指标，不构成投资建议。".into()),
        };
    }
    NarrativeFields {
        analysis: Some(format!(
            "{trade_date} 市场情绪叙述：未提供文本或结构化字段，使用确定性摘要占位。"
        )),
        next_day_watch: Some("补充市场快照或叙述字段后可生成更完整的观察要点。".into()),
        risk_notes: Some("确定性摘要，不构成投资建议。".into()),
    }
}

async fn create_narrative(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<NarrativePayload>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    validate_date(&request.trade_date, "invalid_trade_date")?;
    let mut model = request.model.clone();
    let mut fields = match (request.fields.clone(), request.text.as_deref()) {
        (Some(fields), _) => fields,
        (None, Some(text)) => {
            let extracted = extract_narrative_fields(Some(text));
            if extracted.analysis.is_none()
                && extracted.next_day_watch.is_none()
                && extracted.risk_notes.is_none()
            {
                return Err(ApiError::unprocessable(
                    "narrative text did not contain any valid narrative field",
                ));
            }
            extracted
        }
        (None, None) => {
            let snapshot = service
                .get_snapshot(&request.trade_date)
                .map_err(map_error)?;
            let snapshot_value = snapshot
                .as_ref()
                .and_then(|value| serde_json::to_value(value).ok());
            if let Some(registry) = llm_registry(&state) {
                let prompt = format!(
                    "Write a JSON object with keys analysis, next_day_watch and risk_notes \
                     summarizing the market sentiment narrative for {}. \
                     Stored snapshot: {}",
                    request.trade_date,
                    snapshot_value
                        .as_ref()
                        .map(Value::to_string)
                        .unwrap_or_else(|| "none".into())
                );
                if let Some((text, used_model)) =
                    llm_narrative(&registry, prompt, "market_review", None).await
                {
                    let extracted = extract_narrative_fields(Some(&text));
                    if extracted.analysis.is_some()
                        || extracted.next_day_watch.is_some()
                        || extracted.risk_notes.is_some()
                    {
                        model = model.or(Some(used_model));
                        extracted
                    } else {
                        deterministic_narrative(&request.trade_date, snapshot_value.as_ref())
                    }
                } else {
                    deterministic_narrative(&request.trade_date, snapshot_value.as_ref())
                }
            } else {
                deterministic_narrative(&request.trade_date, snapshot_value.as_ref())
            }
        }
    };
    if fields.analysis.is_none() && fields.next_day_watch.is_none() && fields.risk_notes.is_none() {
        fields = deterministic_narrative(&request.trade_date, None);
    }
    if !request.persist {
        return Ok(Json(serde_json::to_value(fields).unwrap_or(Value::Null)));
    }
    let result = service
        .store_narrative(&request.trade_date, &fields, model.as_deref())
        .map_err(map_error)?;
    Ok(Json(result))
}

fn job_queue(state: &ApiState) -> JobQueue {
    state
        .extension::<JobQueue>()
        .map(|queue| (*queue).clone())
        .unwrap_or_default()
}

struct SyncJobRuntime(Arc<portfolio_jobs::PortfolioAnalysisJobs>);

// Adapters without the server's portfolio extension still need one shared
// pending-write owner. Serialize first attachment, never recover per request.
// A separate extension preserves the portfolio endpoint's explicit enablement.
fn job_runtime(state: &ApiState) -> Result<Arc<portfolio_jobs::PortfolioAnalysisJobs>, ApiError> {
    if let Some(runtime) = state.extension::<portfolio_jobs::PortfolioAnalysisJobs>() {
        return Ok(runtime);
    }
    if let Some(runtime) = state.extension::<SyncJobRuntime>() {
        return Ok(runtime.0.clone());
    }
    static INITIALIZE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = INITIALIZE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(runtime) = state.extension::<SyncJobRuntime>() {
        return Ok(runtime.0.clone());
    }
    let runtime = Arc::new(portfolio_jobs::PortfolioAnalysisJobs::new(
        service(state)?,
        job_queue(state),
    )?);
    state.extensions.insert(SyncJobRuntime(runtime.clone()));
    Ok(runtime)
}

fn llm_registry(state: &ApiState) -> Option<LlmRegistry> {
    let registry = state
        .extension::<LlmRegistry>()
        .map(|registry| (*registry).clone())?;
    registry
        .descriptors()
        .iter()
        .any(|provider| provider.enabled && provider.configured)
        .then_some(registry)
}

fn insert_job(
    db: &dsa_service_storage::Database,
    task_id: &str,
    kind: &str,
    state: &str,
    payload: &Value,
) -> Result<(), ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let now = chrono::Utc::now().timestamp();
    let changed = conn
        .execute(
            "INSERT INTO dsa_jobs(id, kind, state, attempts, payload, created_at, updated_at) \
         VALUES (?1, ?2, ?3, 0, ?4, ?5, ?5)",
            rusqlite::params![task_id, kind, state, payload.to_string(), now],
        )
        .map_err(storage_error)?;
    if changed != 1 {
        return Err(storage_error("job insert did not persist a row"));
    }
    Ok(())
}

fn update_job(
    db: &dsa_service_storage::Database,
    task_id: &str,
    state: &str,
    payload: &Value,
) -> Result<(), ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let now = chrono::Utc::now().timestamp();
    // A stale supervisor must not replace a completed result with running input.
    let changed = conn
        .execute(
            "UPDATE dsa_jobs SET state = ?2, payload = ?3, updated_at = ?4, \
         attempts = CASE WHEN attempts = 0 THEN 1 ELSE attempts END WHERE id = ?1 \
         AND NOT (state = 'completed' AND ?2 = 'running')",
            rusqlite::params![task_id, state, payload.to_string(), now],
        )
        .map_err(storage_error)?;
    if changed != 1 {
        return Err(storage_error("job update did not persist a row"));
    }
    Ok(())
}

fn load_job(
    db: &dsa_service_storage::Database,
    task_id: &str,
) -> Result<Option<(String, String, Value)>, ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT kind, state, payload FROM dsa_jobs WHERE id = ?1 \
             AND kind IN ('analysis', 'market_review', 'sentiment')",
            rusqlite::params![task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage_error)?;
    Ok(row.map(|(kind, state, payload)| {
        (
            kind,
            state,
            serde_json::from_str(&payload).unwrap_or(Value::Null),
        )
    }))
}

fn job_status(state: &str) -> &'static str {
    match state {
        "pending" | "queued" => "pending",
        "running" => "running",
        "completed" | "succeeded" => "completed",
        "cancelled" => "cancelled",
        "failed" | "timeout" | "timed_out" => "failed",
        _ => "pending",
    }
}

fn rfc3339(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0)
        .map(|value| value.to_rfc3339())
        .unwrap_or_default()
}

fn list_task_rows(db: &dsa_service_storage::Database, limit: i64) -> Result<Vec<Value>, ApiError> {
    list_task_rows_filtered(db, limit, false)
}

fn list_task_rows_filtered(
    db: &dsa_service_storage::Database,
    limit: i64,
    active_only: bool,
) -> Result<Vec<Value>, ApiError> {
    let conn = db.connection().map_err(storage_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, state, payload, created_at, updated_at FROM dsa_jobs \
             WHERE kind IN ('analysis', 'market_review') \
             AND (?2 = 0 OR state IN ('pending', 'running')) \
             ORDER BY created_at DESC, updated_at DESC LIMIT ?1",
        )
        .map_err(storage_error)?;
    let rows = stmt
        .query_map(rusqlite::params![limit, active_only], |row| {
            let id: String = row.get(0)?;
            let kind: String = row.get(1)?;
            let state: String = row.get(2)?;
            let payload_raw: String = row.get(3)?;
            let created_at: i64 = row.get(4)?;
            let updated_at: i64 = row.get(5)?;
            Ok((id, kind, state, payload_raw, created_at, updated_at))
        })
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    Ok(rows
        .into_iter()
        .map(|(id, kind, state, payload_raw, created_at, updated_at)| {
            let payload: Value = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);
            let status = job_status(&state);
            let stock_code = payload
                .get("stock_code")
                .cloned()
                .or_else(|| {
                    payload
                        .get("stock_codes")
                        .and_then(Value::as_array)
                        .and_then(|items| items.first().cloned())
                })
                .unwrap_or(Value::Null);
            json!({
                "task_id": id,
                "trace_id": payload.get("trace_id").cloned().unwrap_or(json!(id)),
                "kind": kind,
                "task_type": payload.get("task_type").cloned().unwrap_or(json!(kind)),
                "status": status,
                "progress": payload.get("progress").cloned().unwrap_or(json!(if status == "completed" { 100 } else { 0 })),
                "message": payload.get("message").cloned().unwrap_or(Value::Null),
                "error": payload.get("error").cloned().unwrap_or(Value::Null),
                "error_code": payload.get("error_code").cloned().unwrap_or(Value::Null),
                "stock_code": stock_code,
                "record_id": payload.get("record_id").cloned().unwrap_or(Value::Null),
                "created_at": rfc3339(created_at),
                "updated_at": rfc3339(updated_at),
            })
        })
        .collect())
}

#[derive(Debug, Clone, Default)]
struct AnalyzeRequest {
    codes: Vec<String>,
    report_type: String,
    language: String,
    async_mode: bool,
    rejected: Vec<Value>,
}

// Match code syntax, not names: name lookup needs a provider and must not turn
// malformed tokens into apparently successful deterministic reports.
fn normalize_analysis_symbol(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut code = raw.to_ascii_uppercase();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    // Explicit exchange indices keep a different identity from a bare stock.
    // Frozen upstream manifest identities/aliases; no online name resolution.
    let index_key = code.replace("SH.", "SH").replace("SZ.", "SZ");
    const INDICES: &[&str] = &[
        "sh000001",
        "sh000009",
        "sh000010",
        "sh000015",
        "sh000016",
        "sh000300",
        "sh000688",
        "sh000852",
        "sh000905",
        "sh000906",
        "sh000922",
        "sh000941",
        "sz399001",
        "sz399005",
        "sz399006",
        "sz399296",
        "sz399303",
        "sz399324",
        "sz399330",
        "sz399365",
        "sz399967",
        "sz399975",
        "sz399986",
        "sz399989",
        "sz399997",
        "sz980092",
        "csi930606",
        "csi930955",
        "csi931052",
        "csi931446",
        "csi931643",
        "csi932365",
        "csi932366",
    ];
    for canonical in INDICES {
        let upper = canonical.to_ascii_uppercase();
        let (exchange, number) = if upper.starts_with("CSI") {
            upper.split_at(3)
        } else {
            upper.split_at(2)
        };
        if index_key == upper || code == format!("{number}.{exchange}") {
            return Some((*canonical).to_owned());
        }
    }
    match code.as_str() {
        "SZ399300" | "000300.CSI" => return Some("sh000300".into()),
        "SZ399905" | "000905.CSI" => return Some("sh000905".into()),
        "SZ399922" | "000922.CSI" => return Some("sh000922".into()),
        "SPX" | "GSPC" | "^GSPC" => return Some("^GSPC".into()),
        "DJI" | "DJIA" | "^DJI" => return Some("^DJI".into()),
        "IXIC" | "NASDAQ" | "^IXIC" => return Some("^IXIC".into()),
        "NDX" | "^NDX" => return Some("^NDX".into()),
        "VIX" | "^VIX" => return Some("^VIX".into()),
        "RUT" | "^RUT" => return Some("^RUT".into()),
        _ => {}
    }
    if code.starts_with("US") && (!raw.bytes().all(|c| c.is_ascii_uppercase()) || code.len() > 5) {
        code = code[2..].trim_start_matches('.').to_owned();
    }
    if let Some(base) = code.strip_suffix(".US") {
        code = base.to_owned();
    }
    if let Some((base, class)) = code.split_once('-') {
        if class.len() == 1 {
            code = format!("{base}.{class}");
        }
    }
    for prefix in ["SH.", "SZ.", "SS.", "BJ.", "SH", "SZ", "SS", "BJ"] {
        if let Some(base) = code.strip_prefix(prefix) {
            if digits(base) && base.len() == 6 {
                return Some(base.into());
            }
        }
    }
    if let Some(base) = code.strip_prefix("HK.").or_else(|| code.strip_prefix("HK")) {
        if digits(base) && base.len() <= 5 {
            return Some(format!("HK{base:0>5}"));
        }
    }
    if digits(&code) {
        return match code.len() {
            6 => Some(code),
            4..=5 => Some(format!("HK{code:0>5}")),
            _ => None,
        };
    }
    if let Some((base, suffix)) = code.rsplit_once('.') {
        if digits(base) {
            return match suffix {
                "SH" | "SZ" | "SS" | "BJ" if base.len() == 6 => Some(base.into()),
                "HK" if base.len() <= 5 => Some(format!("HK{base:0>5}")),
                "T" if (4..=5).contains(&base.len()) => Some(code),
                "KS" | "KQ" if base.len() == 6 => Some(code),
                "TW" | "TWO" if (4..=6).contains(&base.len()) => Some(code),
                _ => None,
            };
        }
        if suffix == "AX"
            && (1..=6).contains(&base.len())
            && base.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return Some(code);
        }
    }
    let ticker = code.strip_prefix("US.").unwrap_or(&code);
    let mut parts = ticker.split(['.', '-']);
    let base = parts.next().unwrap_or_default();
    let valid = (1..=5).contains(&base.len())
        && base.bytes().all(|c| c.is_ascii_uppercase())
        && parts.clone().count() <= 1
        && parts.all(|part| {
            (1..=2).contains(&part.len()) && part.bytes().all(|c| c.is_ascii_uppercase())
        });
    valid.then(|| ticker.to_owned())
}

fn collect_codes(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(code) => out.push(code.clone()),
        Value::Array(items) => {
            for item in items {
                collect_codes(item, out);
            }
        }
        Value::Object(map) => {
            for key in ["stock_code", "code", "symbol", "stock"] {
                if let Some(code) = map.get(key).and_then(Value::as_str) {
                    out.push(code.to_owned());
                    return;
                }
            }
            out.push(format!("invalid entry: {value}"));
        }
        _ => out.push(format!("invalid entry: {value}")),
    }
}

fn parse_analyze_body(body: &Bytes) -> Result<AnalyzeRequest, ApiError> {
    let value: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body)
            .map_err(|error| ApiError::unprocessable(format!("invalid JSON body: {error}")))?
    };
    let mut raw_codes = Vec::new();
    let mut report_type = None;
    let mut language = None;
    match &value {
        Value::Object(map) => {
            for key in [
                "stock_codes",
                "codes",
                "symbols",
                "stock_code_list",
                "stocks",
                "stock_code",
                "code",
                "symbol",
                "stock",
            ] {
                if let Some(entry) = map.get(key) {
                    collect_codes(entry, &mut raw_codes);
                }
            }
            report_type = map
                .get("report_type")
                .and_then(Value::as_str)
                .map(str::to_owned);
            language = map
                .get("language")
                .or_else(|| map.get("report_language"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        other => collect_codes(other, &mut raw_codes),
    }
    let async_mode = value
        .get("async_mode")
        .or_else(|| value.get("async"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if raw_codes
        .iter()
        .filter(|code| !code.trim().is_empty())
        .count()
        > 50
    {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "single analysis request supports at most 50 nonempty inputs",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut codes = Vec::new();
    let mut rejected = Vec::new();
    for raw in raw_codes.into_iter().filter(|code| !code.trim().is_empty()) {
        if let Some(code) = normalize_analysis_symbol(&raw) {
            // Async admission reports repeated normalized inputs as duplicates.
            if async_mode || seen.insert(code.clone()) {
                codes.push(code);
            }
        } else {
            rejected.push(
                json!({"stock_code": raw, "message": "unsupported or malformed analysis symbol"}),
            );
        }
    }
    if codes.is_empty() {
        if !rejected.is_empty() {
            return Err(ApiError::bad_request_code(
                "validation_error",
                "unsupported or malformed analysis symbol",
            ));
        }
        return Err(ApiError::unprocessable(
            "validation_error: stock_code, stock_codes or symbols is required",
        ));
    }
    if !async_mode && !rejected.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "unsupported or malformed analysis symbol",
        ));
    }
    let report_type = report_type
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "detailed".to_owned());
    let language = match language.as_deref().map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("en") => "en".to_owned(),
        _ => "zh".to_owned(),
    };
    Ok(AnalyzeRequest {
        codes,
        report_type,
        language,
        async_mode,
        rejected,
    })
}

async fn llm_narrative(
    registry: &LlmRegistry,
    prompt: String,
    call_type: &str,
    stock_code: Option<String>,
) -> Option<(String, String)> {
    let request = LlmChatRequest {
        model: String::new(),
        messages: vec![
            ChatMessage::system(
                "You are a disciplined equity analyst. Summarize the supplied deterministic \
                 analysis in 3-4 sentences without inventing prices or fundamentals.",
            ),
            ChatMessage::user(prompt),
        ],
        temperature: Some(0.3),
        max_tokens: Some(800),
        stream: false,
        call_type: Some(call_type.to_owned()),
        stock_code,
        session_id: None,
    };
    let registry = registry.clone();
    match tokio::task::spawn_blocking(move || registry.chat(None, &request)).await {
        Ok(Ok(response)) if !response.content.trim().is_empty() => {
            Some((response.content, response.model))
        }
        _ => None,
    }
}

fn stock_narrative_prompt(artifact: &AnalysisArtifact, language: &str) -> String {
    let lang = if language == "en" {
        "English"
    } else {
        "Chinese"
    };
    format!(
        "Write the narrative summary in {lang}.\nStock: {}\nScore: {:?}\nAdvice: {:?}\nTrend: {:?}\nSummary: {}",
        artifact.code,
        artifact.sentiment_score,
        artifact.operation_advice,
        artifact.trend_prediction,
        artifact.analysis_summary.as_deref().unwrap_or("")
    )
}

async fn execute_analysis(
    service: AnalysisService,
    registry: Option<LlmRegistry>,
    request: AnalyzeRequest,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut results = Vec::new();
    let mut flow = vec![
        json!({"step": "validate", "status": "completed"}),
        json!({"step": "load_market_data", "status": "completed"}),
    ];
    for code in &request.codes {
        let mut artifact = {
            let conn = service.connection().map_err(|error| error.to_string())?;
            pipeline::analyze_stock(&conn, code, &request.report_type, &request.language, None)
                .map_err(|error| error.to_string())?
        };
        if let Some(registry) = registry.as_ref() {
            let prompt = stock_narrative_prompt(&artifact, &request.language);
            if let Some((text, model)) =
                llm_narrative(registry, prompt, "analysis", Some(code.clone())).await
            {
                pipeline::apply_narrative(&mut artifact, &text, Some(&model));
                flow.push(json!({"step": "llm_narrative", "status": "completed", "model": model}));
            } else {
                flow.push(
                    json!({"step": "llm_narrative", "status": "skipped", "reason": "llm_error"}),
                );
            }
        } else {
            flow.push(
                json!({"step": "llm_narrative", "status": "skipped", "reason": "no_provider"}),
            );
        }
        let (record_id, report) = {
            let conn = service.connection().map_err(|error| error.to_string())?;
            let id =
                pipeline::save_artifact(&conn, &artifact).map_err(|error| error.to_string())?;
            drop(conn);
            let report = service
                .detail(&id.to_string())
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "saved report missing".to_owned())?;
            (id, report)
        };
        results.push(json!({
            "stock_code": code,
            "record_id": record_id,
            "query_id": artifact.query_id,
            "report": report,
        }));
    }
    flow.push(json!({"step": "persist_history", "status": "completed"}));
    Ok((results, flow))
}

fn analysis_result(results: Vec<Value>, flow: Vec<Value>) -> Value {
    let first = results.first().cloned().unwrap_or(Value::Null);
    json!({
        "record_id": first["record_id"], "query_id": first["query_id"],
        "report": first["report"], "message": format!("分析完成，共 {} 条", results.len()),
        "results": results, "flow": flow,
    })
}

async fn execute_market_review(
    service: AnalysisService,
    registry: Option<LlmRegistry>,
    request: MarketReviewRequest,
) -> Result<Value, String> {
    let mut flow = vec![
        json!({"step": "validate", "status": "completed"}),
        json!({"step": "load_sentiment_snapshot", "status": "completed"}),
    ];
    let mut artifact = {
        let conn = service.connection().map_err(|error| error.to_string())?;
        pipeline::market_review(
            &conn,
            &request.region,
            request.trade_date.as_deref(),
            &request.language,
            None,
        )
        .map_err(|error| error.to_string())?
    };
    if let Some(registry) = registry.as_ref() {
        let prompt = format!(
            "Write the market review narrative in {}.\nRegion: {}\nSummary: {}",
            if request.language == "en" {
                "English"
            } else {
                "Chinese"
            },
            request.region,
            artifact.analysis_summary.as_deref().unwrap_or("")
        );
        if let Some((text, model)) = llm_narrative(registry, prompt, "market_review", None).await {
            pipeline::apply_narrative(&mut artifact, &text, Some(&model));
            flow.push(json!({"step": "llm_narrative", "status": "completed", "model": model}));
        } else {
            flow.push(json!({"step": "llm_narrative", "status": "skipped", "reason": "llm_error"}));
        }
    } else {
        flow.push(json!({"step": "llm_narrative", "status": "skipped", "reason": "no_provider"}));
    }
    let (record_id, report) = {
        let conn = service.connection().map_err(|error| error.to_string())?;
        let id = pipeline::save_artifact(&conn, &artifact).map_err(|error| error.to_string())?;
        drop(conn);
        let report = service
            .detail(&id.to_string())
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "saved report missing".to_owned())?;
        (id, report)
    };
    flow.push(json!({"step": "persist_history", "status": "completed"}));
    Ok(json!({
        "message": "市场复盘完成", "region": request.region,
        "record_id": record_id, "query_id": artifact.query_id, "report": report,
        "results": [{"region": request.region, "record_id": record_id, "query_id": artifact.query_id, "report": report}],
        "flow": flow,
    }))
}

async fn analyze(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let service = service(&state)?;
    let request = parse_analyze_body(&body)?;
    let runtime = job_runtime(&state)?;
    if request.async_mode {
        return runtime
            .submit_analysis(request, llm_registry(&state))
            .map(|(status, value)| (status, Json(value)));
    }
    let initial = json!({
        "task_type": "analysis", "stock_codes": request.codes,
        "report_type": request.report_type, "language": request.language,
        "status": "pending", "progress": 0, "flow": [],
    });
    let registry = llm_registry(&state);
    let payload = runtime
        .execute("analysis", initial, move || {
            let service = service.clone();
            let request = request.clone();
            let registry = registry.clone();
            Box::pin(async move {
                let (results, flow) = execute_analysis(service, registry, request).await?;
                Ok(analysis_result(results, flow))
            })
        })
        .await?;
    let task_id = payload["task_id"].clone();
    let results = payload["results"].as_array().cloned().unwrap_or_default();
    let report = payload["report"].clone();
    let mut response = json!({
        "task_id": task_id,
        "trace_id": task_id,
        "status": "completed",
        "message": payload["message"],
        "record_id": payload["record_id"],
        "query_id": payload["query_id"],
        "results": results,
        "report": report,
        "flow": payload["flow"],
    });
    if let (Some(object), Some(report_object)) = (response.as_object_mut(), report.as_object()) {
        for (key, value) in report_object {
            object.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Ok((StatusCode::OK, Json(response)))
}

#[derive(Debug, Clone, Default)]
struct MarketReviewRequest {
    region: String,
    trade_date: Option<String>,
    language: String,
}

fn parse_market_review_body(body: &Bytes) -> Result<MarketReviewRequest, ApiError> {
    let value: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body)
            .map_err(|error| ApiError::unprocessable(format!("invalid JSON body: {error}")))?
    };
    let map = value.as_object();
    let region = map
        .and_then(|map| {
            map.get("region")
                .or_else(|| map.get("market"))
                .or_else(|| map.get("market_region"))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_else(|| "cn".to_owned());
    let trade_date = map
        .and_then(|map| map.get("trade_date").or_else(|| map.get("date")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(date) = trade_date.as_deref() {
        validate_date(date, "invalid_trade_date")?;
    }
    let language = match map
        .and_then(|map| map.get("language").or_else(|| map.get("report_language")))
        .and_then(Value::as_str)
    {
        Some(value) if value.eq_ignore_ascii_case("en") => "en".to_owned(),
        _ => "zh".to_owned(),
    };
    Ok(MarketReviewRequest {
        region,
        trade_date,
        language,
    })
}

async fn market_review(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    // Review always uses background admission; an analysis-mode flag cannot
    // bypass the global active-review lock.
    let service = service(&state)?;
    let request = parse_market_review_body(&body)?;
    let runtime = job_runtime(&state)?;
    let registry = llm_registry(&state);
    let payload = json!({"task_type":"market_review", "region":request.region,
        "trade_date":request.trade_date,"language":request.language,"status":"pending","progress":0,"flow":[]});
    let result = runtime.submit_background("market_review", payload, move || {
        Box::pin(execute_market_review(
            service.clone(),
            registry.clone(),
            request.clone(),
        ))
    })?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TaskListQuery {
    limit: Option<i64>,
    status: Option<String>,
}

async fn list_tasks(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<TaskListQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let mut tasks = job_runtime(&state)?.read_tasks(limit)?;
    if let Some(status) = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        tasks.retain(|task| task["status"].as_str() == Some(status));
    }
    let total = tasks.len();
    Ok(Json(
        json!({ "tasks": tasks, "items": tasks, "total": total }),
    ))
}

async fn task_status(
    State(state): State<Arc<ApiState>>,
    Path(task_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (kind, state_str, payload) =
        job_runtime(&state)?.read_task(&task_id)?.ok_or_else(|| {
            ApiError::not_found_code(
                "analysis_task_not_found",
                format!("分析任务 {task_id} 不存在或已过期"),
            )
        })?;
    let status = job_status(&state_str);
    let flow = payload.get("flow").cloned().unwrap_or(json!([]));
    let result = payload
        .get("results")
        .and_then(Value::as_array)
        .and_then(|items| items.first().cloned())
        .unwrap_or_else(|| {
            if payload.get("report").is_some() {
                json!({
                    "record_id": payload.get("record_id"),
                    "report": payload.get("report"),
                })
            } else {
                Value::Null
            }
        });
    Ok(Json(json!({
        "task_id": task_id,
        "trace_id": payload.get("trace_id").cloned().unwrap_or(json!(task_id)),
        "kind": kind,
        "task_type": payload.get("task_type").cloned().unwrap_or(json!(kind)),
        "status": status,
        "progress": payload.get("progress").cloned().unwrap_or(json!(if status == "completed" { 100 } else { 0 })),
        "message": payload.get("message").cloned().unwrap_or(Value::Null),
        "error": payload.get("error").cloned().unwrap_or(Value::Null),
        "error_code": payload.get("error_code").cloned().unwrap_or(Value::Null),
        "record_id": payload.get("record_id").cloned().unwrap_or(Value::Null),
        "result": result,
        "flow": flow,
    })))
}

async fn task_flow(
    State(state): State<Arc<ApiState>>,
    Path(task_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (_, state_str, payload) = job_runtime(&state)?.read_task(&task_id)?.ok_or_else(|| {
        ApiError::not_found_code(
            "analysis_task_not_found",
            format!("分析任务 {task_id} 不存在或已过期"),
        )
    })?;
    let status = job_status(&state_str);
    let mut steps = payload
        .get("flow")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if steps.is_empty() {
        steps = vec![
            json!({"step": "queued", "status": "completed"}),
            json!({"step": "analysis", "status": if status == "completed" { "completed" } else { status }}),
        ];
    }
    Ok(Json(json!({
        "task_id": task_id,
        "status": status,
        "steps": steps,
        "flow": steps,
    })))
}

async fn tasks_stream(State(state): State<Arc<ApiState>>) -> Result<Response, ApiError> {
    let runtime = job_runtime(&state)?;
    // Subscribe before snapshot to close the admission/replay race. A concurrent
    // transition may appear in both replay and live data (task_id is stable),
    // but cannot be lost between them.
    let receiver = runtime.subscribe();
    let (history, active, fence) = runtime.read_stream_initial()?;
    let mut initial = sse_event("connected", &json!({"message":"Connected to task stream"}));
    initial.push_str(&format!(
        "data: {}\n\n",
        json!({"type":"tasks","tasks":history})
    ));
    for task in &active {
        initial.push_str(&sse_event("task_created", task));
    }
    let mut watermarks = BTreeMap::new();
    for task in history.iter().chain(&active) {
        advance_stream_watermark(&mut watermarks, task);
    }
    let stream = futures_util::stream::unfold(
        (Some(initial), receiver, runtime, watermarks, None, fence),
        |(mut initial, mut receiver, runtime, mut watermarks, mut retry_at, mut fence)| async move {
            let frame = if let Some(initial) = initial.take() {
                initial
            } else {
                loop {
                    // A failed resync remains owed even after resetting the receiver.
                    // Use a fixed retry deadline so live traffic cannot starve recovery.
                    let deadline = retry_at
                        .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(30));
                    match tokio::time::timeout_at(deadline, receiver.recv()).await {
                        Ok(Ok((sequence, event, payload))) => {
                            // Buffered notifications may precede the initial or
                            // lag-resync snapshot. Never regress its durable state.
                            // Once recovery is owed, all suppressed notifications
                            // are covered by that snapshot, not silently discarded.
                            if retry_at.is_some() {
                                continue;
                            }
                            let fresh_creation = event == "task_created" && sequence > fence;
                            match stream_notification_is_current(
                                &runtime,
                                &mut watermarks,
                                &payload,
                                fresh_creation,
                            ) {
                                Ok(true) => break sse_event(&event, &payload),
                                Ok(false) => {}
                                Err(_) => {
                                    retry_at =
                                        Some(tokio::time::Instant::now() + Duration::from_secs(30));
                                    break stream_state_error();
                                }
                            }
                        }
                        Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                            // Reset the cursor BEFORE snapshot; pre-reset events
                            // are durable, and later ones are covered by watermarks.
                            receiver = receiver.resubscribe();
                            if retry_at.is_some() {
                                continue;
                            }
                            break match stream_resync(&runtime, &mut watermarks, &mut fence) {
                                Ok(frame) => {
                                    retry_at = None;
                                    frame
                                }
                                Err(_) => {
                                    retry_at =
                                        Some(tokio::time::Instant::now() + Duration::from_secs(30));
                                    stream_state_error()
                                }
                            };
                        }
                        Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
                        Err(_) => {
                            // Retry durable finalization even without a polling client.
                            let _ = runtime.reconcile_pending();
                            let mut frame = sse_event(
                                "heartbeat",
                                &json!({"timestamp":chrono::Utc::now().to_rfc3339()}),
                            );
                            if retry_at.is_some() {
                                receiver = receiver.resubscribe();
                                match stream_resync(&runtime, &mut watermarks, &mut fence) {
                                    Ok(resync) => {
                                        retry_at = None;
                                        frame.push_str(&resync);
                                    }
                                    Err(_) => {
                                        retry_at = Some(
                                            tokio::time::Instant::now() + Duration::from_secs(30),
                                        );
                                        frame.push_str(&stream_state_error());
                                    }
                                }
                            }
                            break frame;
                        }
                    }
                }
            };
            Some((
                Ok::<_, std::convert::Infallible>(Bytes::from(frame)),
                (initial, receiver, runtime, watermarks, retry_at, fence),
            ))
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .map_err(|error| ApiError::internal_error(error.to_string()))
}

fn stream_state_error() -> String {
    sse_event("error", &json!({"error":"state_unavailable","retry":true}))
}

fn stream_resync(
    runtime: &portfolio_jobs::PortfolioAnalysisJobs,
    watermarks: &mut BTreeMap<String, (u8, u64)>,
    fence: &mut u64,
) -> Result<String, ApiError> {
    // Deliberately uncapped: a bounded history cannot recover every lost terminal.
    // A paged durable cursor is outside this process-local notification protocol.
    let (tasks, snapshot_fence) = runtime.read_tasks_with_fence(i64::MAX)?;
    *fence = snapshot_fence;
    let mut frame = sse_event("tasks_resync", &json!({"type":"tasks","tasks":tasks}));
    for task in &tasks {
        advance_stream_watermark(watermarks, task);
        // Existing named-event listeners must recover without knowing tasks_resync.
        let event = match task["status"].as_str() {
            Some("completed") => "task_completed",
            Some("failed") => "task_failed",
            Some("cancelled") => "task_cancelled",
            Some("running") => "task_progress",
            _ => "task_created",
        };
        frame.push_str(&sse_event(event, task));
    }
    Ok(frame)
}

fn stream_notification_is_current(
    runtime: &portfolio_jobs::PortfolioAnalysisJobs,
    watermarks: &mut BTreeMap<String, (u8, u64)>,
    task: &Value,
    fresh_creation: bool,
) -> Result<bool, ApiError> {
    if let Some(id) = task["task_id"].as_str() {
        if !fresh_creation
            && !watermarks.contains_key(id)
            && matches!(
                task["status"].as_str(),
                Some("pending" | "queued" | "running" | "processing")
            )
        {
            // Terminal entries may have been evicted (or omitted from initial
            // history). Never let a buffered active notification resurrect one.
            if let Some((_, state, mut durable)) = runtime.read_task(id)? {
                durable["task_id"] = json!(id);
                durable["status"] = json!(job_status(&state));
                let stale = stream_position(task) < stream_position(&durable);
                advance_stream_watermark(watermarks, &durable);
                if stale {
                    return Ok(false);
                }
            }
        }
    }
    Ok(advance_stream_watermark(watermarks, task))
}

fn stream_position(task: &Value) -> (u8, u64) {
    let phase = match task["status"].as_str() {
        Some("pending" | "queued") => 0,
        Some("running" | "processing") => 1,
        _ => 2,
    };
    (phase, task["progress"].as_u64().unwrap_or(0))
}

fn advance_stream_watermark(watermarks: &mut BTreeMap<String, (u8, u64)>, task: &Value) -> bool {
    let (Some(id), Some(_)) = (task["task_id"].as_str(), task["status"].as_str()) else {
        return true;
    };
    let next = stream_position(task);
    if watermarks.get(id).is_some_and(|previous| next < *previous) {
        return false;
    }
    watermarks.insert(id.to_owned(), next);
    if next.0 == 2 {
        // Active tasks are never evicted. Terminal history is only a cache;
        // notifications for evicted IDs must be checked against durable state.
        let expired: Vec<_> = watermarks
            .iter()
            .filter(|(_, (phase, _))| *phase == 2)
            .skip(portfolio_jobs::TASK_EVENT_CAPACITY)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            watermarks.remove(&id);
        }
    }
    true
}

fn sse_event(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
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
            get(share_image_html),
        )
        .route("/api/v1/history/{record_id}/share-image", get(share_image))
        .route("/api/v1/history/{record_id}/export", get(history_export))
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
        .route("/api/v1/market-sentiment/tasks/{task_id}", get(task_status))
        .route("/api/v1/analysis/analyze", post(analyze))
        .route("/api/v1/analysis/market-review", post(market_review))
        .route("/api/v1/analysis/status/{task_id}", get(task_status))
        .route("/api/v1/analysis/tasks", get(list_tasks))
        .route("/api/v1/analysis/tasks/stream", get(tasks_stream))
        .route("/api/v1/analysis/tasks/{task_id}/flow", get(task_flow))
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
        .stock_bar(
            query.start_date.as_deref(),
            query.end_date.as_deref(),
            limit,
        )
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}
