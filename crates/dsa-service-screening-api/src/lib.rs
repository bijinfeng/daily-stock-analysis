//! Screening API adapter over `screening-core`.
//!
//! Read paths (strategies, hard-filter check, history) need no market data.
//! Screening accepts caller-supplied snapshot rows. Required daily features
//! come from supplied observations or a host-injected adapter; full hard
//! conditions are rechecked before either write path persists candidates.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Utc;
use dsa_service_api::{ApiError, ApiState};
use dsa_service_config::{
    load_watchlist, save_watchlist, validate_watchlist_code, watchlist_match_key,
};
use rusqlite::OptionalExtension;
use screening_core::daily::{DEFAULT_DAILY_CANDIDATE_LIMIT, DailyFeatureProvider};
use screening_core::filter::check_hard_filters;
use screening_core::models::{Pick, filters_for_market};
use screening_core::strategy::{default_strategy_for_market, list_strategies};
use screening_core::{SavedViewInput, ScreenRequest, ScreeningError, ScreeningService};
use serde::Deserialize;
use serde_json::{Value, json};

/// Host-injected daily-feature adapter. This slice deliberately has no default
/// live-market provider. Missing required features without an adapter fail closed.
#[derive(Clone)]
pub struct DailyEnrichment {
    pub provider: Arc<dyn DailyFeatureProvider>,
    pub max_candidates: usize,
    pub timeout: Duration,
}

impl DailyEnrichment {
    pub fn new(provider: Arc<dyn DailyFeatureProvider>) -> Self {
        Self {
            provider,
            max_candidates: DEFAULT_DAILY_CANDIDATE_LIMIT,
            timeout: Duration::from_secs(10),
        }
    }
}

/// Shared by both write paths: no persistence or completed task can precede
/// enrichment, its deadline, and the full hard-filter recheck.
async fn evaluate_screen(
    state: &ApiState,
    service: &ScreeningService,
    request: &ScreenRequest,
) -> Result<screening_core::models::ScreenResult, ApiError> {
    let adapter = state.extension::<DailyEnrichment>();
    let provider = adapter.as_ref().map(|adapter| adapter.provider.as_ref());
    let limit = adapter
        .as_ref()
        .map_or(DEFAULT_DAILY_CANDIDATE_LIMIT, |adapter| {
            adapter.max_candidates
        });
    let timeout = adapter
        .as_ref()
        .map_or(Duration::from_secs(10), |adapter| adapter.timeout)
        .min(Duration::from_secs(30));
    tokio::time::timeout(timeout, service.screen_with_daily(request, provider, limit))
        .await
        .map_err(|_| ApiError::service_unavailable("required daily enrichment timed out"))?
        .map_err(map_error)
}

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
        ScreeningError::Conflict(message) => ApiError::conflict(message),
        ScreeningError::DailyEnrichment(message) => ApiError::service_unavailable(message),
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
    let items: Vec<Value> = list_strategies(&service.try_strategies().map_err(map_error)?)
        .into_iter()
        .map(|info| serde_json::to_value(info).unwrap_or(Value::Null))
        .collect();
    Ok(Json(json!({ "strategies": items })))
}

/// Full YAML documents; apply is a strict atomic upsert batch, validate is dry-run.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyBatch {
    sources: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyUpdate {
    source: String,
}

async fn validate_strategies(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<StrategyBatch>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let revisions = service
        .validate_strategies(&request.sources)
        .map_err(map_error)?;
    Ok(Json(json!({"strategies": revisions})))
}

async fn apply_strategies(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<StrategyBatch>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let revisions = service
        .apply_strategies(&request.sources)
        .map_err(map_error)?;
    Ok(Json(json!({"strategies": revisions})))
}

async fn update_strategy(
    State(state): State<Arc<ApiState>>,
    Path(name): Path<String>,
    Json(request): Json<StrategyUpdate>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let revision = service
        .update_strategy(&name, &request.source)
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(revision).map_err(|error| {
        ApiError::internal_error(error.to_string())
    })?))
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
    let service = service(&state)?;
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
    let strategies = service.try_strategies().map_err(map_error)?;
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
    let result = evaluate_screen(&state, &service, &request).await?;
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

async fn status(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let infos = list_strategies(&service.try_strategies().map_err(map_error)?);
    let mut markets: Vec<String> = infos
        .iter()
        .flat_map(|info| info.market_scope.iter().cloned())
        .map(|market| market.trim().to_ascii_lowercase())
        .filter(|market| !market.is_empty())
        .collect();
    markets.sort();
    markets.dedup();
    let runs: i64 = {
        let conn = service
            .database
            .connection()
            .map_err(|error| ApiError::internal_error(error.to_string()))?;
        conn.query_row("SELECT COUNT(*) FROM screening_runs", [], |row| row.get(0))
            .unwrap_or(0)
    };
    Ok(Json(json!({
        "enabled": true,
        "available": true,
        "engine": "builtin",
        "contract_version": "v1",
        "version": env!("CARGO_PKG_VERSION"),
        "strategy_count": infos.len(),
        "supported_markets": markets,
        "runs_persisted": runs,
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SourceHistoryQuery {
    limit: Option<i64>,
}

fn source_from_error(error: &str) -> String {
    let head = error.split(':').next().unwrap_or(error).trim();
    let head = head
        .strip_prefix("snapshot source fallback:")
        .unwrap_or(head)
        .trim();
    let token: String = head
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect();
    if token.is_empty() {
        "unknown".to_owned()
    } else {
        token.to_ascii_lowercase()
    }
}

async fn source_history(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SourceHistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let limit = query.limit.unwrap_or(100).clamp(1, 100);
    let runs = screening_core::list_runs(&service, limit).map_err(map_error)?;
    let mut sources: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    let mut fallback_runs = 0usize;
    let entry = |sources: &mut std::collections::BTreeMap<String, Value>, source: &str| {
        sources.entry(source.to_owned()).or_insert_with(|| {
            json!({
                "selected_runs": 0,
                "error_count": 0,
                "last_seen_at": null,
                "error_samples": [],
            })
        });
    };
    for run in &runs {
        let selected_source = run
            .snapshot_source
            .clone()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unknown".to_owned());
        entry(&mut sources, &selected_source);
        if let Some(item) = sources.get_mut(&selected_source) {
            item["selected_runs"] = json!(item["selected_runs"].as_u64().unwrap_or(0) + 1);
            if item["last_seen_at"].is_null() {
                item["last_seen_at"] = json!(run.created_at);
            }
        }
        let errors = run
            .result
            .as_ref()
            .map(|result| result.source_errors.clone())
            .unwrap_or_default();
        if !errors.is_empty() {
            fallback_runs += 1;
        }
        for error in errors {
            let source = source_from_error(&error);
            entry(&mut sources, &source);
            if let Some(item) = sources.get_mut(&source) {
                item["error_count"] = json!(item["error_count"].as_u64().unwrap_or(0) + 1);
                if item["last_seen_at"].is_null() {
                    item["last_seen_at"] = json!(run.created_at);
                }
                if let Some(samples) = item["error_samples"].as_array_mut() {
                    if samples.len() < 5 && !samples.iter().any(|sample| sample == &json!(error)) {
                        samples.push(json!(error));
                    }
                }
            }
        }
    }
    Ok(Json(json!({
        "enabled": true,
        "runs_analyzed": runs.len(),
        "fallback_runs": fallback_runs,
        "sources": sources,
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct HotspotQuery {
    provider: Option<String>,
    top: Option<i64>,
    refresh: Option<bool>,
    include_details: Option<bool>,
}

fn topic_tokens(raw: &str) -> Vec<String> {
    raw.split([';', ',', '、', '|', '/'])
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn hotspot_rows(picks: &[Pick], top: usize) -> Vec<Value> {
    let mut topics: std::collections::BTreeMap<
        String,
        (f64, Vec<Value>, std::collections::BTreeSet<String>),
    > = std::collections::BTreeMap::new();
    for pick in picks {
        let mut names = topic_tokens(&pick.industry);
        names.extend(topic_tokens(&pick.concepts));
        let weight = pick
            .board_heat_score
            .or(pick.industry_heat_score)
            .or(pick.concept_heat_score)
            .unwrap_or(pick.final_score);
        for topic in names {
            let entry = topics
                .entry(topic.clone())
                .or_insert_with(|| (0.0, Vec::new(), std::collections::BTreeSet::new()));
            entry.0 += weight.max(0.0);
            if entry.2.insert(pick.code.clone()) {
                entry.1.push(json!({
                    "code": pick.code,
                    "name": pick.name,
                    "change_pct": pick.change_pct,
                    "hot_stock_score": weight,
                    "role": "成分股",
                }));
            }
        }
    }
    let mut ranked: Vec<(String, f64, Vec<Value>, usize)> = topics
        .into_iter()
        .map(|(topic, (score, stocks, codes))| (topic, score, stocks, codes.len()))
        .collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    ranked.truncate(top);
    ranked
        .into_iter()
        .map(|(topic, score, stocks, count)| {
            let leader = stocks.first().cloned().unwrap_or(Value::Null);
            json!({
                "topic": topic,
                "name": topic,
                "canonical_topic": topic,
                "score": score,
                "stock_count": count,
                "stocks": stocks,
                "leader_stocks": if leader.is_null() { json!([]) } else { json!([leader]) },
            })
        })
        .collect()
}

fn recent_picks(service: &ScreeningService, limit: i64) -> Result<Vec<Pick>, ApiError> {
    let runs = screening_core::list_runs(service, limit).map_err(map_error)?;
    let mut picks = Vec::new();
    for run in runs {
        if let Some(result) = run.result {
            picks.extend(result.picks);
        }
    }
    Ok(picks)
}

async fn hotspots(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<HotspotQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let provider = query
        .provider
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    let top = query.top.unwrap_or(12).clamp(1, 50) as usize;
    let picks = recent_picks(&service, 50)?;
    let hotspots = hotspot_rows(&picks, top);
    let message = if hotspots.is_empty() {
        "No cached Screening hotspot snapshot. Run a screening first to populate hotspots."
            .to_owned()
    } else {
        format!(
            "{} hotspot(s) derived from recent screening runs",
            hotspots.len()
        )
    };
    Ok(Json(json!({
        "enabled": true,
        "provider": provider,
        "provider_used": "screening-runs",
        "fallback_used": false,
        "cache_used": true,
        "cached_at": null,
        "source_errors": [],
        "stale": false,
        "stale_age_hours": null,
        "hotspot_count": hotspots.len(),
        "hotspots": hotspots,
        "message": message,
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct HotspotDetailQuery {
    provider: Option<String>,
    refresh: Option<bool>,
    include_search: Option<bool>,
}

async fn hotspot_detail(
    State(state): State<Arc<ApiState>>,
    Path(topic): Path<String>,
    Query(_query): Query<HotspotDetailQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let topic = topic.trim().trim_matches('/').trim().to_owned();
    if topic.is_empty() {
        return Err(ApiError::bad_request_code(
            "screening_hotspot_topic_required",
            "热点题材名称不能为空",
        ));
    }
    let picks = recent_picks(&service, 50)?;
    let needle = topic.to_ascii_lowercase();
    let mut stocks = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for pick in &picks {
        let matches = topic_tokens(&pick.industry)
            .into_iter()
            .chain(topic_tokens(&pick.concepts))
            .any(|name| {
                name.to_ascii_lowercase().contains(&needle)
                    || needle.contains(&name.to_ascii_lowercase())
            });
        if !matches || !seen.insert(pick.code.clone()) {
            continue;
        }
        stocks.push(json!({
            "code": pick.code,
            "name": pick.name,
            "industry": pick.industry,
            "concepts": pick.concepts,
            "change_pct": pick.change_pct,
            "final_score": pick.final_score,
            "board_heat_score": pick.board_heat_score,
            "hot_stock_score": pick.board_heat_score.unwrap_or(pick.final_score),
            "role": "成分股",
        }));
    }
    let leader_stocks: Vec<Value> = stocks.iter().take(5).cloned().collect();
    let stock_count = stocks.len();
    Ok(Json(json!({
        "topic": topic,
        "name": topic,
        "canonical_topic": topic,
        "summary": if stock_count == 0 {
            format!("No screening picks currently reference {topic}.")
        } else {
            format!("{stock_count} screening pick(s) reference {topic}.")
        },
        "route": [],
        "stocks": stocks,
        "leader_stocks": leader_stocks,
        "stock_count": stock_count,
        "source_errors": [],
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ScreenTaskBody {
    market: Option<String>,
    strategy: Option<String>,
    max_results: Option<i64>,
    variant_seed: Option<String>,
    rows: Vec<Value>,
}

async fn start_screen_task(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<ScreenTaskBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let service = service(&state)?;
    let market = body
        .market
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cn".into());
    let strategy = body
        .strategy
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default_strategy(&market));
    let max_results = body.max_results.unwrap_or(20).clamp(1, 100);
    let request = ScreenRequest {
        strategy: strategy.clone(),
        market: market.clone(),
        max_output: Some(max_results),
        rows: body.rows,
        selection_seed: body.variant_seed.unwrap_or_default(),
        post_analyzers: Vec::new(),
        risk_enabled: true,
        portfolio_diversity_enabled: true,
    };
    let result = evaluate_screen(&state, &service, &request).await?;
    let run_id = screening_core::persist_run(&service, &result).map_err(map_error)?;
    let mut result_value = serde_json::to_value(&result).unwrap_or(Value::Null);
    if let Some(object) = result_value.as_object_mut() {
        object.insert("run_id".into(), Value::String(run_id.clone()));
    }
    let task_id = uuid::Uuid::new_v4().simple().to_string();
    let now = Utc::now().timestamp();
    let payload = json!({
        "task_id": task_id,
        "trace_id": task_id,
        "status": "completed",
        "progress": 100,
        "message": format!("选股已完成，共 {} 条候选", result.picks.len()),
        "run_id": run_id,
        "result": result_value,
    });
    {
        let conn = service
            .database
            .connection()
            .map_err(|error| ApiError::internal_error(error.to_string()))?;
        conn.execute(
            "INSERT INTO dsa_jobs(id, kind, state, attempts, payload, created_at, updated_at) \
             VALUES (?1, 'screening_screen', 'completed', 1, ?2, ?3, ?3)",
            rusqlite::params![task_id, payload.to_string(), now],
        )
        .map_err(|error| ApiError::internal_error(error.to_string()))?;
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "task_id": task_id,
            "trace_id": task_id,
            "status": "completed",
            "message": payload["message"],
            "strategy": strategy,
            "market": market,
            "max_results": max_results,
            "run_id": run_id,
        })),
    ))
}

async fn screen_task_status(
    State(state): State<Arc<ApiState>>,
    Path(task_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let conn = service
        .database
        .connection()
        .map_err(|error| ApiError::internal_error(error.to_string()))?;
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload FROM dsa_jobs WHERE id = ?1 AND kind = 'screening_screen'",
            [&task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| ApiError::internal_error(error.to_string()))?;
    let Some(payload) = payload else {
        return Err(ApiError::not_found_code(
            "screening_screen_task_not_found",
            format!("选股任务 {task_id} 不存在或已过期"),
        ));
    };
    let parsed: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
    Ok(Json(json!({
        "task_id": task_id,
        "trace_id": parsed.get("trace_id").cloned().unwrap_or(Value::Null),
        "status": parsed.get("status").cloned().unwrap_or(json!("completed")),
        "progress": parsed.get("progress").cloned().unwrap_or(json!(100)),
        "message": parsed.get("message").cloned().unwrap_or(Value::Null),
        "error": null,
        "result": parsed.get("result").cloned().unwrap_or(Value::Null),
    })))
}

fn parse_optional_json<T: Default + for<'de> Deserialize<'de>>(
    body: &Bytes,
) -> Result<T, ApiError> {
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|error| {
        ApiError::bad_request_code(
            "screening_invalid_request",
            format!("invalid JSON body: {error}"),
        )
    })
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct PromoteBody {
    top_n: Option<i64>,
}

async fn promote_watchlist(
    State(state): State<Arc<ApiState>>,
    Path(run_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let request: PromoteBody = parse_optional_json(&body)?;
    let top_n = request.top_n.unwrap_or(10).clamp(1, 30) as usize;
    let run = screening_core::get_run(&service, &run_id)
        .map_err(map_error)?
        .ok_or_else(|| {
            ApiError::not_found_code(
                "screening_run_not_found",
                format!("screening run not found: {run_id}"),
            )
        })?;
    let picks = run.result.map(|result| result.picks).unwrap_or_default();
    let mut watchlist = load_watchlist(&service.database);
    let mut existing: std::collections::BTreeSet<String> = watchlist
        .iter()
        .map(|code| watchlist_match_key(code))
        .collect();
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    for pick in picks.iter().take(top_n) {
        let Ok(code) = validate_watchlist_code(&pick.code) else {
            skipped.push(json!({"code": pick.code, "reason": "invalid_code"}));
            continue;
        };
        if existing.insert(watchlist_match_key(&code)) {
            watchlist.push(code.clone());
            added.push(json!({"code": code, "name": pick.name}));
        } else {
            skipped.push(json!({"code": code, "reason": "already_present"}));
        }
    }
    save_watchlist(&service.database, &watchlist)
        .map_err(|error| ApiError::internal_error(error.to_string()))?;
    Ok(Json(json!({
        "run_id": run_id,
        "top_n": top_n,
        "added_count": added.len(),
        "skipped_count": skipped.len(),
        "added": added,
        "skipped": skipped,
        "watchlist_count": watchlist.len(),
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct AnalyzeTopBody {
    top_n: Option<i64>,
    report_type: Option<String>,
}

async fn analyze_top(
    State(state): State<Arc<ApiState>>,
    Path(run_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let request: AnalyzeTopBody = parse_optional_json(&body)?;
    let top_n = request.top_n.unwrap_or(5).clamp(1, 10) as usize;
    let report_type = request.report_type.unwrap_or_else(|| "detailed".to_owned());
    if !matches!(
        report_type.as_str(),
        "simple" | "detailed" | "full" | "brief"
    ) {
        return Err(ApiError::bad_request_code(
            "screening_invalid_request",
            "report_type must be simple, detailed, full or brief",
        ));
    }
    let run = screening_core::get_run(&service, &run_id)
        .map_err(map_error)?
        .ok_or_else(|| {
            ApiError::not_found_code(
                "screening_run_not_found",
                format!("screening run not found: {run_id}"),
            )
        })?;
    let picks = run.result.map(|result| result.picks).unwrap_or_default();
    let requests = picks
        .iter()
        .take(top_n)
        .map(
            |pick| dsa_service_analysis_api::portfolio_jobs::ScreeningAnalysisRequest {
                run_id: run_id.clone(),
                stock_code: pick.code.clone(),
                stock_name: pick.name.clone(),
                report_type: report_type.clone(),
            },
        )
        .collect();
    let analyzed =
        dsa_service_analysis_api::portfolio_jobs::submit_screening_analysis(&state, requests)?;
    Ok(Json(json!({
        "run_id": run_id,
        "top_n": top_n,
        "report_type": report_type,
        "requested": analyzed.len(),
        "analyzed": analyzed,
        "message": format!("已提交 {} 条分析任务", analyzed.len()),
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SavedViewRequest {
    name: String,
    strategy: Option<String>,
    market: Option<String>,
    params: Option<Value>,
}

fn is_empty_params(params: &Value) -> bool {
    match params {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.trim().is_empty(),
        _ => false,
    }
}

async fn list_views(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let views = screening_core::list_saved_views(&service).map_err(map_error)?;
    Ok(Json(json!({ "views": views })))
}

async fn create_view(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<SavedViewRequest>,
) -> Result<Response, ApiError> {
    let service = service(&state)?;
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::unprocessable("name must not be empty"));
    }
    let params = match request.params {
        Some(params) if !is_empty_params(&params) => params,
        Some(_) => return Err(ApiError::unprocessable("params must not be empty")),
        None => return Err(ApiError::unprocessable("params is required")),
    };
    let view = match screening_core::create_saved_view(
        &service,
        SavedViewInput {
            name,
            strategy: request.strategy,
            market: request.market,
            params,
        },
    ) {
        Ok(view) => view,
        Err(ScreeningError::Conflict(message)) => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "screening_view_exists",
                    "message": message,
                })),
            )
                .into_response());
        }
        Err(error) => return Err(map_error(error)),
    };
    Ok(Json(serde_json::to_value(view).unwrap_or(Value::Null)).into_response())
}

async fn delete_view(
    State(state): State<Arc<ApiState>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    if !screening_core::delete_saved_view(&service, id).map_err(map_error)? {
        return Err(ApiError::not_found_code(
            "screening_view_not_found",
            format!("screening saved view not found: {id}"),
        ));
    }
    Ok(Json(json!({ "deleted": 1 })))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/screening/status", get(status))
        .route("/api/v1/screening/strategies", get(strategies))
        .route(
            "/api/v1/screening/strategies/validate",
            post(validate_strategies),
        )
        .route("/api/v1/screening/strategies/apply", post(apply_strategies))
        .route(
            "/api/v1/screening/strategies/{name}",
            axum::routing::put(update_strategy),
        )
        .route("/api/v1/screening/screen/check", post(check))
        .route("/api/v1/screening/screen", post(screen))
        .route("/api/v1/screening/screen/tasks", post(start_screen_task))
        .route(
            "/api/v1/screening/screen/tasks/{task_id}",
            get(screen_task_status),
        )
        .route("/api/v1/screening/history", get(history))
        .route("/api/v1/screening/history/{run_id}", get(history_detail))
        .route("/api/v1/screening/source-history", get(source_history))
        .route("/api/v1/screening/hotspots", get(hotspots))
        .route("/api/v1/screening/hotspots/{*topic}", get(hotspot_detail))
        .route(
            "/api/v1/screening/runs/{run_id}/promote-watchlist",
            post(promote_watchlist),
        )
        .route(
            "/api/v1/screening/runs/{run_id}/analyze-top",
            post(analyze_top),
        )
        .route("/api/v1/screening/views", get(list_views).post(create_view))
        .route("/api/v1/screening/views/{id}", delete(delete_view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{AuthState, DesktopProof, router_with};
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

    async fn call(
        state: Arc<ApiState>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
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
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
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

    #[tokio::test]
    async fn screen_tasks_hotspots_promote_and_analyze_top() {
        let state = state(true);
        let (status, accepted) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen/tasks",
            Some(json!({
                "strategy": "dual_low", "market": "cn", "max_results": 2,
                "rows": [{
                    "code": "600001", "name": "A", "amount": 100000000, "price": 10,
                    "total_mv": 10000000000u64, "pe_ratio": 8, "pb_ratio": 1,
                    "change_pct": 1.5, "industry": "AI", "concepts": "chips, AI"
                }]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        let task_id = accepted["task_id"].as_str().unwrap().to_owned();
        let run_id = accepted["run_id"].as_str().unwrap().to_owned();

        let (status, task) = call(
            state.clone(),
            "GET",
            &format!("/api/v1/screening/screen/tasks/{task_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{task}");
        assert_eq!(task["status"], "completed");
        assert_eq!(task["result"]["picks"][0]["code"], "600001");

        let (status, hotspots) =
            call(state.clone(), "GET", "/api/v1/screening/hotspots", None).await;
        assert_eq!(status, StatusCode::OK, "{hotspots}");
        assert!(hotspots["hotspot_count"].as_u64().unwrap() >= 1);

        let (status, detail) = call(
            state.clone(),
            "GET",
            "/api/v1/screening/hotspots/ai/chips",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["stock_count"], 1);

        let (status, promoted) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/screening/runs/{run_id}/promote-watchlist"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{promoted}");
        assert_eq!(promoted["added_count"], 1);
        assert_eq!(promoted["watchlist_count"], 1);

        let (status, analyzed) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/screening/runs/{run_id}/analyze-top"),
            Some(json!({"top_n": 1, "report_type": "detailed"})),
        )
        .await;
        // This fixture intentionally has screening support only. It must not
        // acknowledge analysis that has no executor; the composed server tests
        // cover successful execution with real analysis support attached.
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{analyzed}");
        assert_eq!(analyzed["error"], "service_unavailable");
        let analysis_rows: i64 = state
            .extension::<ScreeningService>()
            .unwrap()
            .database
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM dsa_jobs WHERE kind = 'analysis'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(analysis_rows, 0);

        let (status, status_body) =
            call(state.clone(), "GET", "/api/v1/screening/status", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(status_body["enabled"], true);

        let (status, source_history) =
            call(state, "GET", "/api/v1/screening/source-history", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(source_history["runs_analyzed"].as_u64().unwrap() >= 1);
    }

    mod daily_tests;

    fn custom_source(price_min: i64) -> String {
        format!(
            "name: custom_local\nversion: 999\nscreening:\n  enabled: true\n  market_scope: [cn]\n  hard_filters:\n    price_min: {price_min}\n"
        )
    }

    // Catches catalog-only saves and execution continuing to use a stale registry.
    #[tokio::test]
    async fn custom_lifecycle_rebuilds_execution_and_keeps_old_run_snapshot() {
        let state = state(true);
        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/strategies/apply",
            Some(json!({"sources": [custom_source(5)]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["strategies"][0]["version"], "1");
        let request = json!({"strategy": "custom_local", "market": "cn",
            "risk_enabled": false, "portfolio_diversity_enabled": false,
            "rows": [{"code": "600001", "name": "Local", "price": 10}]});
        let (status, first) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen",
            Some(request.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["picks"].as_array().unwrap().len(), 1);
        assert_eq!(first["strategy_version"], "1");
        assert_eq!(
            first["strategy_definition"]["screening"]["hard_filters"]["price_min"],
            5.0
        );
        assert_eq!(first["strategy_checksum"].as_str().unwrap().len(), 64);
        let run_id = first["run_id"].as_str().unwrap();
        let (_, before) = call(
            state.clone(),
            "GET",
            &format!("/api/v1/screening/history/{run_id}"),
            None,
        )
        .await;
        let (status, updated) = call(
            state.clone(),
            "PUT",
            "/api/v1/screening/strategies/custom_local",
            Some(json!({"source": custom_source(20)})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["version"], "2");
        let (status, second) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen",
            Some(request),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{second}");
        assert_eq!(second["strategy_version"], "2");
        assert!(second["picks"].as_array().unwrap().is_empty());
        assert_ne!(first["strategy_checksum"], second["strategy_checksum"]);
        let (status, checked) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen/check",
            Some(json!({"strategy": "custom_local", "snapshot": {"name": "Local", "price": 10}})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{checked}");
        assert_eq!(checked["passed"], false);
        assert_eq!(checked["strategy_version"], "2");
        let (_, after) = call(
            state,
            "GET",
            &format!("/api/v1/screening/history/{run_id}"),
            None,
        )
        .await;
        assert_eq!(after, before);
        assert_eq!(after["result"]["strategy_version"], "1");
        assert_eq!(
            after["result"]["strategy_checksum"],
            first["strategy_checksum"]
        );
    }

    // Catches validation that mutates state or publishes the first valid batch entry.
    #[tokio::test]
    async fn custom_validation_and_invalid_batch_do_not_publish() {
        let state = state(true);
        let (status, validated) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/strategies/validate",
            Some(json!({"sources": [custom_source(5)]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{validated}");
        let (_, catalog) = call(state.clone(), "GET", "/api/v1/screening/strategies", None).await;
        assert_eq!(catalog["strategies"].as_array().unwrap().len(), 12);
        let (status, invalid) = call(state.clone(), "POST", "/api/v1/screening/strategies/apply",
            Some(json!({"sources": [custom_source(5), "name: broken\nscreening:\n  enabled: true\n  hard_filters: {price_min: 20, price_max: 5}"]}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
        let (_, catalog) = call(state, "GET", "/api/v1/screening/strategies", None).await;
        assert_eq!(catalog["strategies"].as_array().unwrap().len(), 12);
    }

    // Updates during an actual enrichment await must affect only the next run.
    // A catalog re-resolution after await would reject the old run's candidate.
    #[tokio::test]
    async fn custom_run_pins_definition_across_daily_await_on_both_write_paths() {
        struct UpdateDuringEnrichment {
            service: ScreeningService,
            replacement: String,
        }
        impl DailyFeatureProvider for UpdateDuringEnrichment {
            fn enrich<'a>(
                &'a self,
                _market: &'a str,
                codes: &'a [String],
            ) -> screening_core::daily::DailyFeatureFuture<'a> {
                Box::pin(async move {
                    self.service
                        .update_strategy("custom_local", &self.replacement)
                        .unwrap();
                    tokio::task::yield_now().await;
                    Ok(codes
                        .iter()
                        .map(|code| (code.clone(), json!({"signal_score": 60})))
                        .collect())
                })
            }
        }
        for path in ["/api/v1/screening/screen", "/api/v1/screening/screen/tasks"] {
            let state = state(true);
            let original = custom_source(5) + "    signal_score_min: 50\n";
            let replacement = custom_source(20) + "    signal_score_min: 90\n";
            let service = state.extension::<ScreeningService>().unwrap();
            service.apply_strategies(&[original]).unwrap();
            state
                .extensions
                .insert(DailyEnrichment::new(Arc::new(UpdateDuringEnrichment {
                    service: (*service).clone(),
                    replacement,
                })));
            let (status, first) = call(state.clone(), "POST", path, Some(json!({
                "strategy": "custom_local", "rows": [{"code": "600001", "name": "Local", "price": 10}]
            }))).await;
            assert!(status.is_success(), "{first}");
            let id = first["run_id"].as_str().unwrap();
            let (_, detail) = call(
                state.clone(),
                "GET",
                &format!("/api/v1/screening/history/{id}"),
                None,
            )
            .await;
            assert_eq!(
                detail["result"]["strategy_version"], "1",
                "{path}: {detail}"
            );
            assert_eq!(detail["result"]["picks"].as_array().unwrap().len(), 1);
            assert_eq!(
                detail["result"]["strategy_definition"]["screening"]["hard_filters"]["signal_score_min"],
                50.0
            );
            assert_eq!(service.strategies()["custom_local"].version, "2");
        }
    }

    #[tokio::test]
    async fn custom_ids_cannot_collide_with_lifecycle_route_names() {
        let state = state(true);
        for name in ["validate", "apply"] {
            let yaml = custom_source(5).replace("custom_local", name);
            let (status, body) = call(
                state.clone(),
                "POST",
                "/api/v1/screening/strategies/apply",
                Some(json!({"sources": [yaml]})),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        let (_, catalog) = call(state, "GET", "/api/v1/screening/strategies", None).await;
        assert_eq!(catalog["strategies"].as_array().unwrap().len(), 12);
    }

    #[tokio::test]
    async fn custom_mutations_require_enabled_service() {
        for path in ["validate", "apply"] {
            let (status, body) = call(
                state(false),
                "POST",
                &format!("/api/v1/screening/strategies/{path}"),
                Some(json!({"sources": [custom_source(5)]})),
            )
            .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        }
    }

    #[tokio::test]
    async fn saved_views_roundtrip_and_validation() {
        let state = state(true);
        let (status, empty) = call(state.clone(), "GET", "/api/v1/screening/views", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empty["views"].as_array().unwrap().len(), 0);

        let (status, missing_name) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/views",
            Some(json!({"name": " ", "params": {"strategy": "dual_low"}})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{missing_name}");

        let (status, empty_params) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/views",
            Some(json!({"name": "My view", "params": {}})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{empty_params}");

        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/views",
            Some(json!({
                "name": "My view",
                "strategy": "dual_low",
                "market": "cn",
                "params": {"strategy": "dual_low", "max_results": 20}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["id"].as_i64().unwrap();
        assert_eq!(created["name"], "My view");
        assert_eq!(created["strategy"], "dual_low");
        assert_eq!(created["market"], "cn");
        assert_eq!(created["params"]["max_results"], 20);
        assert!(
            created["created_at"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );

        let (status, listed) = call(state.clone(), "GET", "/api/v1/screening/views", None).await;
        assert_eq!(status, StatusCode::OK);
        let views = listed["views"].as_array().unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0]["id"], id);

        let (status, duplicate) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/views",
            Some(json!({
                "name": "My view",
                "strategy": "dual_low",
                "market": "cn",
                "params": {"strategy": "dual_low", "max_results": 10}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{duplicate}");
        assert_eq!(duplicate["error"], "screening_view_exists");
        assert!(
            duplicate["message"]
                .as_str()
                .is_some_and(|message| message.contains("已存在同名视图")),
            "{duplicate}"
        );
        let (_, listed) = call(state.clone(), "GET", "/api/v1/screening/views", None).await;
        assert_eq!(listed["views"].as_array().unwrap().len(), 1);

        let (status, deleted) = call(
            state.clone(),
            "DELETE",
            &format!("/api/v1/screening/views/{id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{deleted}");
        assert_eq!(deleted["deleted"], 1);

        let (status, missing) = call(
            state.clone(),
            "DELETE",
            &format!("/api/v1/screening/views/{id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(missing["error"], "screening_view_not_found");

        let (_, listed) = call(state, "GET", "/api/v1/screening/views", None).await;
        assert_eq!(listed["views"].as_array().unwrap().len(), 0);
    }
}
