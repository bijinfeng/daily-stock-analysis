//! Portfolio API adapter over `portfolio-core`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use base64::Engine;
use chrono::{Local, NaiveDate};
use dsa_service_api::{ApiError, ApiState};
use market_core::MarketRegistry;
use portfolio_core::service::{
    AccountInput, AccountPatch, CashInput, CorporateActionInput, PortfolioError, PortfolioService,
    QuotePrice, TradeInput,
};
use serde::Deserialize;
use serde_json::Value;

fn service(state: &ApiState) -> Result<PortfolioService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "portfolio-core");
    if !registered || !state.host.is_enabled("portfolio-core") {
        return Err(ApiError::service_unavailable(
            "portfolio-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<PortfolioService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("portfolio service is not attached"))
}

fn map_error(error: PortfolioError) -> ApiError {
    match error {
        PortfolioError::Validation(message) => {
            ApiError::bad_request_code("validation_error", without_prefix(&message))
        }
        PortfolioError::NotFound(message) => ApiError::not_found(without_prefix(&message)),
        PortfolioError::Conflict(message) => {
            ApiError::bad_request_code("portfolio_conflict", without_prefix(&message))
        }
        PortfolioError::Oversell(message) => {
            ApiError::bad_request_code("portfolio_oversell", without_prefix(&message))
        }
        PortfolioError::Database(error) => ApiError::internal_error(error.to_string()),
        PortfolioError::Storage(message) => ApiError::internal_error(message),
    }
}

const STRIPPABLE_PREFIXES: &[&str] = &[
    "validation",
    "validation_error",
    "not_found",
    "conflict",
    "oversell",
    "portfolio",
    "position",
    "trade",
];

/// Strip a known short error prefix such as `portfolio: ...`, but keep full readable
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

fn today() -> NaiveDate {
    Local::now().date_naive()
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct AccountQuery {
    include_inactive: bool,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct AccountListQuery {
    account_id: Option<i64>,
    date_from: Option<NaiveDate>,
    date_to: Option<NaiveDate>,
    symbol: Option<String>,
    side: Option<String>,
    direction: Option<String>,
    action_type: Option<String>,
    page: Option<i64>,
    page_size: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SnapshotQuery {
    account_id: Option<i64>,
    as_of: Option<NaiveDate>,
    cost_method: Option<String>,
    include_realtime: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RiskQuery {
    account_id: Option<i64>,
    as_of: Option<NaiveDate>,
    cost_method: Option<String>,
    concentration_alert_pct: Option<f64>,
    drawdown_alert_pct: Option<f64>,
    stop_loss_alert_pct: Option<f64>,
    stop_loss_near_ratio: Option<f64>,
}

fn paging(query: &AccountListQuery) -> Result<(i64, i64), ApiError> {
    let page = query.page.unwrap_or(1);
    let page_size = query.page_size.unwrap_or(20);
    if page < 1 {
        return Err(ApiError::unprocessable("page must be >= 1"));
    }
    if !(1..=100).contains(&page_size) {
        return Err(ApiError::unprocessable(
            "page_size must be between 1 and 100",
        ));
    }
    Ok((page, page_size))
}

async fn create_account(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<AccountInput>,
) -> Result<Json<Value>, ApiError> {
    let account = service(&state)?.create_account(&input).map_err(map_error)?;
    Ok(Json(serde_json::to_value(account).unwrap_or(Value::Null)))
}

async fn list_accounts(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<AccountQuery>,
) -> Result<Json<Value>, ApiError> {
    let accounts = service(&state)?
        .list_accounts(query.include_inactive)
        .map_err(map_error)?;
    Ok(Json(serde_json::json!({ "accounts": accounts })))
}

async fn update_account(
    State(state): State<Arc<ApiState>>,
    Path(account_id): Path<i64>,
    Json(patch): Json<AccountPatch>,
) -> Result<Json<Value>, ApiError> {
    let account = service(&state)?
        .update_account(account_id, &patch)
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(account).unwrap_or(Value::Null)))
}

async fn delete_account(
    State(state): State<Arc<ApiState>>,
    Path(account_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if !service(&state)?
        .deactivate_account(account_id)
        .map_err(map_error)?
    {
        return Err(ApiError::not_found(format!(
            "portfolio account not found: {account_id}"
        )));
    }
    Ok(Json(serde_json::json!({"deleted": 1})))
}

async fn create_trade(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<TradeInput>,
) -> Result<Json<Value>, ApiError> {
    let id = service(&state)?.record_trade(&input).map_err(map_error)?;
    Ok(Json(serde_json::json!({"id": id})))
}

async fn list_trades(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<AccountListQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size) = paging(&query)?;
    let mut result = service(&state)?
        .list_trades(query.account_id, page, page_size)
        .map_err(map_error)?;
    if let Some(side) = query.side.as_deref() {
        result
            .items
            .retain(|trade| trade.side.eq_ignore_ascii_case(side));
    }
    if let Some(symbol) = query.symbol.as_deref() {
        result
            .items
            .retain(|trade| trade.symbol.eq_ignore_ascii_case(symbol.trim()));
    }
    if let Some(from) = query.date_from {
        result
            .items
            .retain(|trade| trade.trade_date.as_str() >= from.to_string().as_str());
    }
    if let Some(to) = query.date_to {
        result
            .items
            .retain(|trade| trade.trade_date.as_str() <= to.to_string().as_str());
    }
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn delete_trade(
    State(state): State<Arc<ApiState>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let deleted = service(&state)?.delete_trade(id).map_err(map_error)?;
    if deleted == 0 {
        return Err(ApiError::not_found(format!("trade not found: {id}")));
    }
    Ok(Json(serde_json::json!({"deleted": deleted})))
}

async fn create_cash(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<CashInput>,
) -> Result<Json<Value>, ApiError> {
    let id = service(&state)?.record_cash(&input).map_err(map_error)?;
    Ok(Json(serde_json::json!({"id": id})))
}

async fn list_cash(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<AccountListQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size) = paging(&query)?;
    let result = service(&state)?
        .list_cash(query.account_id, page, page_size)
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn delete_cash(
    State(state): State<Arc<ApiState>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let deleted = service(&state)?.delete_cash(id).map_err(map_error)?;
    if deleted == 0 {
        return Err(ApiError::not_found(format!("cash entry not found: {id}")));
    }
    Ok(Json(serde_json::json!({"deleted": deleted})))
}

async fn create_corporate_action(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<CorporateActionInput>,
) -> Result<Json<Value>, ApiError> {
    let id = service(&state)?
        .record_corporate_action(&input)
        .map_err(map_error)?;
    Ok(Json(serde_json::json!({"id": id})))
}

async fn list_corporate_actions(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<AccountListQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size) = paging(&query)?;
    let result = service(&state)?
        .list_corporate_actions(query.account_id, page, page_size)
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn delete_corporate_action(
    State(state): State<Arc<ApiState>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let deleted = service(&state)?
        .delete_corporate_action(id)
        .map_err(map_error)?;
    if deleted == 0 {
        return Err(ApiError::not_found(format!(
            "corporate action not found: {id}"
        )));
    }
    Ok(Json(serde_json::json!({"deleted": deleted})))
}

/// Fetch live quotes from the same market registry used by the watchlist and
/// data center, keyed by upper-case symbol. Returns an empty map when the
/// registry is unavailable or the snapshot is for a historical date.
async fn live_quotes(
    state: &ApiState,
    snapshot: &portfolio_core::service::PortfolioSnapshot,
    as_of: NaiveDate,
) -> BTreeMap<String, QuotePrice> {
    if as_of != today() {
        return BTreeMap::new();
    }
    let Some(registry) = state.extension::<MarketRegistry>() else {
        return BTreeMap::new();
    };
    let mut symbols: Vec<String> = Vec::new();
    for position in snapshot
        .accounts
        .iter()
        .flat_map(|account| account.positions.iter())
    {
        let symbol = position.symbol.trim();
        if symbol.is_empty() {
            continue;
        }
        if !symbols
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(symbol))
        {
            symbols.push(symbol.to_owned());
        }
    }
    let mut quotes = BTreeMap::new();
    for symbol in symbols {
        let Ok(quote) = registry.lookup_quote(&symbol).await else {
            continue;
        };
        if !quote.price.is_finite() || quote.price <= 0.0 {
            continue;
        }
        let price = QuotePrice {
            price: quote.price,
            source: quote.source,
            as_of: quote.as_of,
        };
        quotes.insert(symbol.trim().to_ascii_uppercase(), price.clone());
        quotes.insert(
            market_core::symbol::normalize(&symbol).to_ascii_uppercase(),
            price,
        );
    }
    quotes
}

async fn snapshot(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SnapshotQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let as_of = query.as_of.unwrap_or_else(today);
    let cost_method = query.cost_method.as_deref().unwrap_or("fifo");
    let mut snapshot = service
        .snapshot(query.account_id, as_of, cost_method)
        .map_err(map_error)?;
    if query.include_realtime.unwrap_or(true) {
        let quotes = live_quotes(&state, &snapshot, as_of).await;
        if !quotes.is_empty() {
            snapshot = service
                .snapshot_with_quotes(query.account_id, as_of, cost_method, &quotes)
                .map_err(map_error)?;
        }
    }
    Ok(Json(serde_json::to_value(snapshot).unwrap_or(Value::Null)))
}

async fn risk(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<RiskQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let as_of = query.as_of.unwrap_or_else(today);
    let cost_method = query.cost_method.as_deref().unwrap_or("fifo");
    let snapshot = service
        .snapshot(query.account_id, as_of, cost_method)
        .map_err(map_error)?;
    let quotes = live_quotes(&state, &snapshot, as_of).await;
    let report = service
        .risk_report_with_quotes(
            query.account_id,
            as_of,
            cost_method,
            query.concentration_alert_pct.unwrap_or(35.0),
            query.drawdown_alert_pct.unwrap_or(15.0),
            query.stop_loss_alert_pct.unwrap_or(10.0),
            query.stop_loss_near_ratio.unwrap_or(0.8),
            &quotes,
        )
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(report).unwrap_or(Value::Null)))
}

#[derive(Debug, Default)]
struct ImportForm {
    broker: Option<String>,
    file: Option<Vec<u8>>,
    account_id: Option<i64>,
    dry_run: bool,
}

async fn parse_multipart(multipart: &mut Multipart) -> Result<ImportForm, ApiError> {
    let mut form = ImportForm::default();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("invalid multipart form: {error}")))?
    {
        let name = field.name().unwrap_or_default().to_owned();
        match name.as_str() {
            "broker" => {
                form.broker = Some(
                    field
                        .text()
                        .await
                        .map_err(|error| ApiError::bad_request(error.to_string()))?,
                );
            }
            "account_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|error| ApiError::bad_request(error.to_string()))?;
                form.account_id = Some(text.trim().parse::<i64>().map_err(|_| {
                    ApiError::bad_request_code("validation_error", "invalid account_id")
                })?);
            }
            "dry_run" => {
                let text = field
                    .text()
                    .await
                    .map_err(|error| ApiError::bad_request(error.to_string()))?;
                form.dry_run = matches!(
                    text.trim().to_ascii_lowercase().as_str(),
                    "true" | "1" | "yes"
                );
            }
            "file" => {
                form.file = Some(
                    field
                        .bytes()
                        .await
                        .map_err(|error| ApiError::bad_request(error.to_string()))?
                        .to_vec(),
                );
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }
    Ok(form)
}

async fn parse_import(
    State(state): State<Arc<ApiState>>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let form = parse_multipart(&mut multipart).await?;
    let broker = form
        .broker
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request_code("validation_error", "broker is required"))?;
    let bytes = form
        .file
        .ok_or_else(|| ApiError::bad_request_code("validation_error", "file is required"))?;
    let parsed = portfolio_core::import::parse_csv(&broker, &bytes).map_err(map_error)?;
    Ok(Json(serde_json::to_value(parsed).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct JsonImportRequest {
    broker: String,
    content_base64: String,
}

async fn parse_import_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<JsonImportRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(request.content_base64.trim())
        .map_err(|_| ApiError::bad_request_code("validation_error", "invalid base64 content"))?;
    let parsed = portfolio_core::import::parse_csv(&request.broker, &bytes).map_err(map_error)?;
    Ok(Json(serde_json::to_value(parsed).unwrap_or(Value::Null)))
}

async fn commit_import(
    State(state): State<Arc<ApiState>>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let form = parse_multipart(&mut multipart).await?;
    let account_id = form
        .account_id
        .ok_or_else(|| ApiError::bad_request_code("validation_error", "account_id is required"))?;
    let broker = form
        .broker
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request_code("validation_error", "broker is required"))?;
    let bytes = form
        .file
        .ok_or_else(|| ApiError::bad_request_code("validation_error", "file is required"))?;
    let parsed = portfolio_core::import::parse_csv(&broker, &bytes).map_err(map_error)?;
    let result = portfolio_core::import::commit(
        &service,
        account_id,
        &broker,
        &parsed.records,
        form.dry_run,
    )
    .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct CommitImportJson {
    broker: String,
    content_base64: String,
    account_id: i64,
    dry_run: bool,
}

async fn commit_import_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<CommitImportJson>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(request.content_base64.trim())
        .map_err(|_| ApiError::bad_request_code("validation_error", "invalid base64 content"))?;
    let parsed = portfolio_core::import::parse_csv(&request.broker, &bytes).map_err(map_error)?;
    let result = portfolio_core::import::commit(
        &service,
        request.account_id,
        &request.broker,
        &parsed.records,
        request.dry_run,
    )
    .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn import_brokers(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Ok(Json(serde_json::json!({
        "brokers": portfolio_core::import::list_brokers()
    })))
}

async fn import_formats(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    Ok(Json(serde_json::json!({
        "formats": portfolio_core::import::list_formats()
    })))
}

fn decode_base64(content: &str) -> Result<Vec<u8>, ApiError> {
    base64::engine::general_purpose::STANDARD
        .decode(content.trim())
        .map_err(|_| ApiError::bad_request_code("validation_error", "invalid base64 content"))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct FlexImportRequest {
    content_base64: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct FlexCommitRequest {
    content_base64: String,
    account_id: i64,
    dry_run: bool,
}

async fn parse_flex_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<FlexImportRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let bytes = decode_base64(&request.content_base64)?;
    let parsed = portfolio_core::import::parse_flex(&bytes).map_err(map_error)?;
    Ok(Json(serde_json::to_value(parsed).unwrap_or(Value::Null)))
}

async fn commit_flex_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<FlexCommitRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let bytes = decode_base64(&request.content_base64)?;
    let parsed = portfolio_core::import::parse_flex(&bytes).map_err(map_error)?;
    let result = portfolio_core::import::commit(
        &service,
        request.account_id,
        &parsed.broker,
        &parsed.records,
        request.dry_run,
    )
    .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct XlsxImportRequest {
    content_base64: String,
    broker: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct XlsxCommitRequest {
    content_base64: String,
    broker: Option<String>,
    account_id: i64,
    dry_run: bool,
}

async fn parse_xlsx_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<XlsxImportRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let bytes = decode_base64(&request.content_base64)?;
    let parsed =
        portfolio_core::import::parse_xlsx(&bytes, request.broker.as_deref()).map_err(map_error)?;
    Ok(Json(serde_json::to_value(parsed).unwrap_or(Value::Null)))
}

async fn commit_xlsx_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<XlsxCommitRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let bytes = decode_base64(&request.content_base64)?;
    let parsed =
        portfolio_core::import::parse_xlsx(&bytes, request.broker.as_deref()).map_err(map_error)?;
    let result = portfolio_core::import::commit(
        &service,
        request.account_id,
        &parsed.broker,
        &parsed.records,
        request.dry_run,
    )
    .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TextImportRequest {
    content: String,
    content_base64: Option<String>,
    broker: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TextCommitRequest {
    content: String,
    content_base64: Option<String>,
    broker: Option<String>,
    account_id: i64,
    dry_run: bool,
}

fn resolve_text_content(content: String, content_base64: Option<&str>) -> Result<String, ApiError> {
    if !content.is_empty() {
        return Ok(content);
    }
    match content_base64.filter(|value| !value.trim().is_empty()) {
        Some(encoded) => {
            let bytes = decode_base64(encoded)?;
            String::from_utf8(bytes).map_err(|_| {
                ApiError::bad_request_code("validation_error", "content_base64 is not valid UTF-8")
            })
        }
        None => Ok(String::new()),
    }
}

async fn parse_text_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<TextImportRequest>,
) -> Result<Json<Value>, ApiError> {
    let _service = service(&state)?;
    let content = resolve_text_content(request.content, request.content_base64.as_deref())?;
    let parsed = portfolio_core::import::parse_text(&content, request.broker.as_deref())
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(parsed).unwrap_or(Value::Null)))
}

async fn commit_text_json(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<TextCommitRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let content = resolve_text_content(request.content, request.content_base64.as_deref())?;
    let parsed = portfolio_core::import::parse_text(&content, request.broker.as_deref())
        .map_err(map_error)?;
    let result = portfolio_core::import::commit(
        &service,
        request.account_id,
        &parsed.broker,
        &parsed.records,
        request.dry_run,
    )
    .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct FxRefreshQuery {
    account_id: Option<i64>,
    as_of: Option<NaiveDate>,
}

async fn refresh_fx(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<FxRefreshQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let as_of = query.as_of.unwrap_or_else(today);
    let snapshot = service
        .snapshot(query.account_id, as_of, "fifo")
        .map_err(map_error)?;
    let pairs: std::collections::BTreeSet<(String, String)> = snapshot
        .accounts
        .iter()
        .flat_map(|account| {
            account
                .fx_rates
                .iter()
                .map(|fx| (fx.from_currency.clone(), fx.to_currency.clone()))
        })
        .collect();
    let config = dsa_service_config::load_system_config(&service.db);
    let refresh_enabled = config
        .get("portfolio_fx_refresh_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pairs: Vec<_> = pairs.into_iter().collect();
    let registry = state.extension::<MarketRegistry>();
    let lookups = if !refresh_enabled {
        vec![None; pairs.len()]
    } else if let Some(registry) = &registry {
        registry
            .lookup_fx_pairs(&pairs, &as_of.to_string())
            .await
            .into_iter()
            .map(Some)
            .collect()
    } else {
        vec![Some(market_core::FxLookup::Unsupported); pairs.len()]
    };
    let mut results = Vec::new();
    let mut updated_count = 0;
    let mut stale_count = 0;
    let mut error_count = 0;
    for ((from, to), result) in pairs.iter().zip(lookups) {
        let (status, error, rate) = match result {
            None => ("disabled", None, None),
            Some(market_core::FxLookup::Unsupported) => ("unsupported", None, None),
            Some(market_core::FxLookup::Failed(message)) => {
                error_count += 1;
                ("failed", Some(message), None)
            }
            Some(market_core::FxLookup::Rate(rate)) => {
                let stale = rate.rate_date != as_of.to_string();
                // A validated provider response is fresh for its own observation date.
                // Relative age belongs to the response/snapshot, not the persisted row.
                let observation_stale = false;
                service.db.connection().map_err(|e| ApiError::internal_error(e.to_string()))?.execute(
                    "INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(from_currency,to_currency,rate_date) DO UPDATE SET rate=excluded.rate,source=excluded.source,is_stale=excluded.is_stale,updated_at=excluded.updated_at",
                    (&rate.from_currency,&rate.to_currency,&rate.rate_date,rate.rate,&rate.source,observation_stale,&rate.updated_at),
                ).map_err(|e| ApiError::internal_error(e.to_string()))?;
                updated_count += 1;
                if stale {
                    stale_count += 1;
                }
                (
                    if stale { "updated_stale" } else { "updated" },
                    None,
                    Some(rate),
                )
            }
        };
        if rate.is_none() {
            stale_count += 1;
        }
        results.push(serde_json::json!({"from_currency":from,"to_currency":to,"status":status,"error":error,"rate":rate}));
    }
    Ok(Json(serde_json::json!({
        "as_of": as_of.to_string(), "account_count":snapshot.accounts.len(),
        "refresh_enabled":refresh_enabled,
        "disabled_reason": if refresh_enabled { Value::Null } else { Value::String("portfolio_fx_refresh_enabled is false".into()) },
        "pair_count":pairs.len(), "updated_count":updated_count,"stale_count":stale_count,"error_count":error_count,"pairs":results,
    })))
}

async fn equity_history(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SnapshotQuery>,
) -> Result<Json<Value>, ApiError> {
    let history = service(&state)?
        .equity_history(
            query.account_id,
            query.as_of.unwrap_or_else(today),
            query.cost_method.as_deref().unwrap_or("fifo"),
        )
        .map_err(map_error)?;
    Ok(Json(
        serde_json::to_value(history).map_err(|e| ApiError::internal_error(e.to_string()))?,
    ))
}

fn normalize_position_symbol(raw: &str) -> String {
    let mut value = raw.trim().to_ascii_uppercase();
    for suffix in [".SH", ".SZ", ".BJ", ".HK"] {
        if let Some(stripped) = value.strip_suffix(suffix) {
            value = stripped.to_owned();
            break;
        }
    }
    for prefix in ["SH", "SZ", "BJ", "HK"] {
        if let Some(stripped) = value.strip_prefix(prefix) {
            if !stripped.is_empty() && stripped.chars().all(|ch| ch.is_ascii_digit()) {
                value = stripped.to_owned();
                break;
            }
        }
    }
    value
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct PositionAnalysisRequest {
    account_id: Option<i64>,
    analysis_phase: Option<String>,
    force: Option<bool>,
}

async fn analyze_position(
    State(state): State<Arc<ApiState>>,
    Path(symbol): Path<String>,
    Json(request): Json<PositionAnalysisRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let service = service(&state)?;
    let target = normalize_position_symbol(&symbol);
    if target.is_empty() {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "symbol must not be empty",
        ));
    }
    let phase = request
        .analysis_phase
        .as_deref()
        .unwrap_or("auto")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        phase.as_str(),
        "auto" | "premarket" | "intraday" | "postmarket"
    ) {
        return Err(ApiError::bad_request_code(
            "validation_error",
            "analysis_phase must be auto, premarket, intraday or postmarket",
        ));
    }
    let snapshot = service
        .snapshot(request.account_id, today(), "fifo")
        .map_err(map_error)?;
    let mut matches = Vec::new();
    for account in &snapshot.accounts {
        for position in &account.positions {
            if position.quantity <= 0.0 {
                continue;
            }
            if normalize_position_symbol(&position.symbol) == target {
                matches.push((account.account_id, position.symbol.clone()));
            }
        }
    }
    if matches.is_empty() {
        return Err(ApiError::not_found_code(
            "not_found",
            format!("No non-zero portfolio position for {target}"),
        ));
    }
    if request.account_id.is_none() {
        let account_ids: std::collections::BTreeSet<i64> =
            matches.iter().map(|(account_id, _)| *account_id).collect();
        if account_ids.len() > 1 {
            return Err(ApiError::bad_request_code(
                "ambiguous_position_account",
                format!("{target} is held in multiple accounts; pass account_id"),
            ));
        }
    }
    let accepted = dsa_service_analysis_api::portfolio_jobs::submit_position_analysis(
        &state,
        dsa_service_analysis_api::portfolio_jobs::PortfolioAnalysisRequest {
            stock_code: matches[0].1.clone(),
            account_id: matches[0].0,
            analysis_phase: phase,
            force: request.force.unwrap_or(false),
        },
    )?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route(
            "/api/v1/portfolio/accounts",
            get(list_accounts).post(create_account),
        )
        .route(
            "/api/v1/portfolio/accounts/{account_id}",
            axum::routing::put(update_account).delete(delete_account),
        )
        .route(
            "/api/v1/portfolio/trades",
            get(list_trades).post(create_trade),
        )
        .route("/api/v1/portfolio/trades/{trade_id}", delete(delete_trade))
        .route(
            "/api/v1/portfolio/cash-ledger",
            get(list_cash).post(create_cash),
        )
        .route(
            "/api/v1/portfolio/cash-ledger/{entry_id}",
            delete(delete_cash),
        )
        .route(
            "/api/v1/portfolio/corporate-actions",
            get(list_corporate_actions).post(create_corporate_action),
        )
        .route(
            "/api/v1/portfolio/corporate-actions/{action_id}",
            delete(delete_corporate_action),
        )
        .route("/api/v1/portfolio/snapshot", get(snapshot))
        .route("/api/v1/portfolio/risk", get(risk))
        .route("/api/v1/portfolio/equity-history", get(equity_history))
        .route("/api/v1/portfolio/imports/csv/brokers", get(import_brokers))
        .route(
            "/api/v1/portfolio/imports/csv/parse",
            axum::routing::post(parse_import),
        )
        .route(
            "/api/v1/portfolio/imports/csv/parse-json",
            axum::routing::post(parse_import_json),
        )
        .route(
            "/api/v1/portfolio/imports/csv/commit",
            axum::routing::post(commit_import),
        )
        .route(
            "/api/v1/portfolio/imports/csv/commit-json",
            axum::routing::post(commit_import_json),
        )
        .route("/api/v1/portfolio/imports/formats", get(import_formats))
        .route(
            "/api/v1/portfolio/imports/flex/parse-json",
            axum::routing::post(parse_flex_json),
        )
        .route(
            "/api/v1/portfolio/imports/flex/commit-json",
            axum::routing::post(commit_flex_json),
        )
        .route(
            "/api/v1/portfolio/imports/xlsx/parse-json",
            axum::routing::post(parse_xlsx_json),
        )
        .route(
            "/api/v1/portfolio/imports/xlsx/commit-json",
            axum::routing::post(commit_xlsx_json),
        )
        .route(
            "/api/v1/portfolio/imports/text/parse-json",
            axum::routing::post(parse_text_json),
        )
        .route(
            "/api/v1/portfolio/imports/text/commit-json",
            axum::routing::post(commit_text_json),
        )
        .route(
            "/api/v1/portfolio/fx/refresh",
            axum::routing::post(refresh_fx),
        )
        .route(
            "/api/v1/portfolio/positions/{symbol}/analysis",
            axum::routing::post(analyze_position),
        )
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
            host.register(Box::new(portfolio_core::PortfolioCore::new(db.clone())))
                .unwrap();
        }
        let state = ApiState::new(
            host,
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        if with_service {
            state.extensions.insert_arc(db.clone());
            state.extensions.insert(PortfolioService::new(db));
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
        let response = router_with(state, routes().merge(dsa_service_analysis_api::routes()))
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

    include!("fx_equity_tests.rs");

    #[tokio::test]
    async fn disabled_plugin_returns_service_unavailable() {
        let (status, body) = call(state(false), "GET", "/api/v1/portfolio/accounts", None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "service_unavailable");
    }

    #[tokio::test]
    async fn account_trade_snapshot_roundtrip_matches_fifo() {
        let state = state(true);
        let (status, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main", "broker": "Demo", "market": "cn", "base_currency": "CNY"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{account}");
        let id = account["id"].as_i64().unwrap();
        for body in [
            serde_json::json!({"account_id": id, "event_date": "2026-01-01", "direction": "in", "amount": 100000}),
            serde_json::json!({"account_id": id, "symbol": "600519", "trade_date": "2026-01-02", "side": "buy", "quantity": 100, "price": 10, "fee": 10}),
            serde_json::json!({"account_id": id, "symbol": "600519", "trade_date": "2026-01-03", "side": "buy", "quantity": 100, "price": 20, "fee": 10}),
            serde_json::json!({"account_id": id, "symbol": "600519", "trade_date": "2026-01-04", "side": "sell", "quantity": 150, "price": 30, "fee": 10, "tax": 5}),
        ] {
            let path = if body.get("event_date").is_some() {
                "/api/v1/portfolio/cash-ledger"
            } else {
                "/api/v1/portfolio/trades"
            };
            let (status, response) = call(state.clone(), "POST", path, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{response}");
        }
        let (status, snapshot) = call(
            state,
            "GET",
            &format!(
                "/api/v1/portfolio/snapshot?account_id={id}&as_of=2026-01-05&cost_method=fifo"
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{snapshot}");
        let account = &snapshot["accounts"][0];
        assert_eq!(account["positions"][0]["quantity"], 50.0);
        assert_eq!(account["realized_pnl"], 2470.0);
        assert!(
            account["unrealized_pnl"].is_null(),
            "No dated price means P&L is unknown, not zero"
        );
        assert_eq!(snapshot["data_quality"], "incomplete");
    }

    #[tokio::test]
    async fn oversell_is_a_bad_request() {
        let state = state(true);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main"})),
        )
        .await;
        let id = account["id"].as_i64().unwrap();
        let (status, response) = call(
            state,
            "POST",
            "/api/v1/portfolio/trades",
            Some(serde_json::json!({"account_id": id, "symbol": "600519", "trade_date": "2026-01-02", "side": "sell", "quantity": 1, "price": 10})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(response["error"], "portfolio_oversell");
    }

    #[tokio::test]
    async fn csv_import_is_idempotent_and_supports_json_base64() {
        let state = state(true);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main"})),
        )
        .await;
        let account_id = account["id"].as_i64().unwrap();
        let csv = "成交日期,证券代码,买卖标志,成交数量,成交均价,成交编号,手续费,印花税\n2026-01-02,000001,买入,\"1,000\",1e2,,0\n";
        let content = base64::engine::general_purpose::STANDARD.encode(csv);
        let (status, parsed) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/imports/csv/parse-json",
            Some(serde_json::json!({"broker": "huatai", "content_base64": content})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{parsed}");
        assert_eq!(parsed["record_count"], 1);
        assert_eq!(
            parsed["records"][0]["dedup_hash"],
            "4993f6530f0d1ac20c32802fcec24a41aed98e807c4ff017b12fe4ce677693e3"
        );
        let request = serde_json::json!({
            "broker": "huatai",
            "content_base64": content,
            "account_id": account_id,
            "dry_run": false
        });
        let (status, first) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/imports/csv/commit-json",
            Some(request.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["inserted_count"], 1);
        let (_, second) = call(
            state,
            "POST",
            "/api/v1/portfolio/imports/csv/commit-json",
            Some(request),
        )
        .await;
        assert_eq!(second["inserted_count"], 0);
        assert_eq!(second["duplicate_count"], 1);
    }

    struct LiveQuoteStub;

    #[async_trait::async_trait]
    impl market_core::MarketDataProvider for LiveQuoteStub {
        fn id(&self) -> &str {
            "stub.live"
        }

        async fn quote(&self, symbol: &str) -> dsa_plugin_api::Result<market_core::Quote> {
            let price = match symbol.trim().to_ascii_uppercase().as_str() {
                "600036" => 44.83,
                "000001" => 12.16,
                "AAPL" => 339.98,
                other => {
                    return Err(dsa_plugin_api::PluginError::Lifecycle {
                        plugin: "stub.live".into(),
                        phase: dsa_plugin_api::LifecyclePhase::Start,
                        message: format!("unknown symbol {other}"),
                    });
                }
            };
            Ok(market_core::Quote {
                symbol: symbol.into(),
                name: symbol.into(),
                price,
                prev_close: price,
                change: 0.0,
                change_percent: 0.0,
                open: Some(price),
                high: Some(price),
                low: Some(price),
                volume: 100.0,
                amount: None,
                source: "stub.live".into(),
                market: None,
                currency: None,
                as_of: "2026-12-31 13:22:43".into(),
            })
        }

        async fn history(
            &self,
            _symbol: &str,
            _days: usize,
        ) -> dsa_plugin_api::Result<Vec<market_core::DailyBar>> {
            Ok(Vec::new())
        }

        fn health(&self) -> market_core::ProviderHealth {
            market_core::ProviderHealth {
                id: "stub.live".into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    #[tokio::test]
    async fn snapshot_uses_live_quotes_for_positions_without_history_cache() {
        let state = state(true);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main", "base_currency": "CNY"})),
        )
        .await;
        let id = account["id"].as_i64().unwrap();
        for body in [
            serde_json::json!({"account_id": id, "event_date": "2026-01-01", "direction": "in", "amount": 100000}),
            serde_json::json!({"account_id": id, "symbol": "600036", "trade_date": "2026-01-02", "side": "buy", "quantity": 100, "price": 40}),
            serde_json::json!({"account_id": id, "symbol": "000001", "trade_date": "2026-01-02", "side": "buy", "quantity": 200, "price": 10}),
            serde_json::json!({"account_id": id, "symbol": "AAPL", "market": "us", "currency": "USD", "trade_date": "2026-01-02", "side": "buy", "quantity": 10, "price": 300}),
        ] {
            let path = if body.get("event_date").is_some() {
                "/api/v1/portfolio/cash-ledger"
            } else {
                "/api/v1/portfolio/trades"
            };
            let (status, response) = call(state.clone(), "POST", path, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{response}");
        }
        let registry = Arc::new(market_core::MarketRegistry::default());
        registry.register(Arc::new(LiveQuoteStub));
        state.extensions.insert_arc(registry);
        state.extension::<Database>().unwrap().connection().unwrap().execute(
            "INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source) VALUES ('USD','CNY',?1,7,'fixture')",
            [today().to_string()],
        ).unwrap();
        let (status, snapshot) = call(
            state,
            "GET",
            &format!("/api/v1/portfolio/snapshot?account_id={id}&cost_method=fifo"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{snapshot}");
        let positions = snapshot["accounts"][0]["positions"].as_array().unwrap();
        assert_eq!(positions.len(), 3);
        for position in positions {
            assert_eq!(position["price_available"], true, "{position}");
            assert_eq!(position["price_source"], "live_quote", "{position}");
        }
        let value: f64 = positions
            .iter()
            .map(|position| position["market_value_base"].as_f64().unwrap())
            .sum();
        assert!(value > 0.0);
        assert!(snapshot["total_equity"].as_f64().unwrap() > 0.0);
    }

    #[tokio::test]
    async fn fx_refresh_reports_disabled_state_by_default() {
        let state = state(true);
        let (status, body) = call(state, "POST", "/api/v1/portfolio/fx/refresh", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["refresh_enabled"], false);
        assert_eq!(body["account_count"], 0);
        assert_eq!(body["pair_count"], 0);
    }

    #[tokio::test]
    async fn position_analysis_accepts_held_symbol_and_rejects_unknown() {
        let state = state(true);
        let db = state.extension::<Database>().unwrap();
        state
            .host
            .register(Box::new(analysis_core::AnalysisCore::new(db.clone())))
            .unwrap();
        let analysis = analysis_core::service::AnalysisService::new(db.clone());
        let queue = dsa_service_jobs::JobQueue::default();
        state.extensions.insert(
            dsa_service_analysis_api::portfolio_jobs::PortfolioAnalysisJobs::new(
                analysis.clone(),
                queue.clone(),
            )
            .unwrap(),
        );
        state.extensions.insert(analysis);
        state.extensions.insert(queue);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main", "base_currency": "CNY"})),
        )
        .await;
        let account_id = account["id"].as_i64().unwrap();
        let (status, trade) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/trades",
            Some(serde_json::json!({
                "account_id": account_id, "symbol": "600519.SH",
                "trade_date": "2026-01-02", "side": "buy",
                "quantity": 100, "price": 10
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{trade}");
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO stock_daily(code, date, close) VALUES ('600519.SH', '2026-01-02', 42)",
                [],
            )
            .unwrap();

        let (status, accepted) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/positions/600519/analysis",
            Some(serde_json::json!({"analysis_phase": "intraday"})),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert_eq!(accepted["status"], "pending");
        assert_eq!(accepted["analysis_phase"], "intraday");
        let db = state.extension::<Database>().unwrap();
        let count: i64 = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM dsa_jobs WHERE id = ?1",
                [accepted["task_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            count, 1,
            "202 must identify a persistent, queryable analysis job"
        );
        let id = accepted["task_id"].as_str().unwrap();
        let completed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let (status, body) = call(
                    state.clone(),
                    "GET",
                    &format!("/api/v1/analysis/status/{id}"),
                    None,
                )
                .await;
                assert_eq!(status, StatusCode::OK, "{body}");
                if body["status"] != "pending" && body["status"] != "running" {
                    break body;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("accepted task must execute");
        assert_eq!(completed["status"], "completed", "{completed}");
        assert_eq!(
            completed["result"]["report"]["meta"]["stock_code"],
            "600519.SH"
        );
        assert_eq!(completed["result"]["report"]["meta"]["current_price"], 42.0);
        let (status, history) = call(
            state.clone(),
            "GET",
            &format!("/api/v1/history/{}", completed["record_id"]),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{history}");
        assert_eq!(history["meta"]["stock_code"], "600519.SH");
        let (status, tasks) = call(state.clone(), "GET", "/api/v1/analysis/tasks", None).await;
        assert_eq!(status, StatusCode::OK, "{tasks}");
        assert!(
            tasks["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|task| task["task_id"] == id)
        );

        let (status, missing) = call(
            state,
            "POST",
            "/api/v1/portfolio/positions/000001/analysis",
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(missing["message"].as_str().unwrap().contains("000001"));
    }

    #[tokio::test]
    async fn position_analysis_without_executor_returns_unavailable() {
        let state = state(true);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main"})),
        )
        .await;
        let (status, trade) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/trades",
            Some(serde_json::json!({
                "account_id": account["id"], "symbol": "600519",
                "trade_date": "2026-01-02", "side": "buy", "quantity": 100, "price": 10
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{trade}");
        let (status, body) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/positions/600519/analysis",
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        let db = state.extension::<Database>().unwrap();
        let count: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM dsa_jobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            count, 0,
            "unavailable execution must not leave an orphan task"
        );
    }

    #[tokio::test]
    async fn import_formats_lists_supported_and_blocked_formats() {
        let (status, body) = call(
            state(true),
            "GET",
            "/api/v1/portfolio/imports/formats",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let formats = body["formats"].as_array().unwrap();
        let ids: Vec<&str> = formats
            .iter()
            .map(|item| item["format"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["csv", "flex", "xlsx", "text", "image"]);
        let csv = formats.iter().find(|item| item["format"] == "csv").unwrap();
        assert!(
            csv["brokers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|broker| broker == "huatai")
        );
        let image = formats
            .iter()
            .find(|item| item["format"] == "image")
            .unwrap();
        assert_eq!(image["available"], false);
    }

    #[tokio::test]
    async fn flex_import_parses_and_commits_with_dedup() {
        let state = state(true);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main"})),
        )
        .await;
        let account_id = account["id"].as_i64().unwrap();
        let xml = r#"<FlexQueryResponse><FlexStatements count="1"><FlexStatement accountId="U1"><Trades><Trade symbol="AAPL" tradeDate="20250102" quantity="100" tradePrice="150.5" buySell="BUY" ibCommission="-1.25" currency="USD" tradeID="T1"/></Trades></FlexStatement></FlexStatements></FlexQueryResponse>"#;
        let content = base64::engine::general_purpose::STANDARD.encode(xml);
        let (status, parsed) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/imports/flex/parse-json",
            Some(serde_json::json!({"content_base64": content})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{parsed}");
        assert_eq!(parsed["record_count"], 1);
        assert_eq!(parsed["records"][0]["symbol"], "AAPL");
        assert_eq!(parsed["records"][0]["fee"], 1.25);
        let request = serde_json::json!({
            "content_base64": content,
            "account_id": account_id,
            "dry_run": false
        });
        let (status, first) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/imports/flex/commit-json",
            Some(request.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["inserted_count"], 1);
        let (_, second) = call(
            state,
            "POST",
            "/api/v1/portfolio/imports/flex/commit-json",
            Some(request),
        )
        .await;
        assert_eq!(second["inserted_count"], 0);
        assert_eq!(second["duplicate_count"], 1);
    }

    #[tokio::test]
    async fn text_import_parses_and_commits_with_dedup() {
        let state = state(true);
        let (_, account) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/accounts",
            Some(serde_json::json!({"name": "Main"})),
        )
        .await;
        let account_id = account["id"].as_i64().unwrap();
        let text = "600519 买入 100 1500.00 2025-01-02\n2025-01-03,000001,买入,200,10.5,手续费5\n";
        let (status, parsed) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/imports/text/parse-json",
            Some(serde_json::json!({"content": text})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{parsed}");
        assert_eq!(parsed["record_count"], 2);
        assert_eq!(parsed["records"][1]["side"], "buy");
        assert_eq!(parsed["records"][1]["fee"], 5.0);
        let request = serde_json::json!({
            "content": text,
            "account_id": account_id,
            "dry_run": false
        });
        let (status, first) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/imports/text/commit-json",
            Some(request.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["inserted_count"], 2);
        let (_, second) = call(
            state,
            "POST",
            "/api/v1/portfolio/imports/text/commit-json",
            Some(request),
        )
        .await;
        assert_eq!(second["inserted_count"], 0);
        assert_eq!(second["duplicate_count"], 2);
    }

    fn minimal_xlsx() -> Vec<u8> {
        use std::io::Write;
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer
                .start_file("xl/worksheets/sheet1.xml", options)
                .unwrap();
            writer
                .write_all(
                    r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Date</t></is></c><c r="B1" t="inlineStr"><is><t>Symbol</t></is></c><c r="C1" t="inlineStr"><is><t>Side</t></is></c><c r="D1" t="inlineStr"><is><t>Quantity</t></is></c><c r="E1" t="inlineStr"><is><t>Price</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>2025-01-02</t></is></c><c r="B2" t="inlineStr"><is><t>600519</t></is></c><c r="C2" t="inlineStr"><is><t>买入</t></is></c><c r="D2"><v>100</v></c><c r="E2"><v>1500</v></c></row></sheetData></worksheet>"#
                        .as_bytes(),
                )
                .unwrap();
            writer.finish().unwrap();
        }
        buffer.into_inner()
    }

    #[tokio::test]
    async fn xlsx_import_parses_json_base64() {
        let state = state(true);
        let content = base64::engine::general_purpose::STANDARD.encode(minimal_xlsx());
        let (status, parsed) = call(
            state,
            "POST",
            "/api/v1/portfolio/imports/xlsx/parse-json",
            Some(serde_json::json!({"content_base64": content})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{parsed}");
        assert_eq!(parsed["record_count"], 1);
        assert_eq!(parsed["records"][0]["symbol"], "600519");
        assert_eq!(parsed["records"][0]["side"], "buy");
        assert_eq!(parsed["records"][0]["quantity"], 100.0);
        assert_eq!(parsed["records"][0]["price"], 1500.0);
    }
    #[test]
    fn without_prefix_keeps_readable_validation_messages() {
        assert_eq!(
            without_prefix("invalid quantity: None"),
            "invalid quantity: None"
        );
        assert_eq!(
            without_prefix("invalid side: sideways"),
            "invalid side: sideways"
        );
        assert_eq!(
            without_prefix("portfolio: name is required"),
            "name is required"
        );
        assert_eq!(without_prefix("conflict: None"), "conflict: None");
        assert_eq!(without_prefix("conflict: Some(1)"), "conflict: Some(1)");
        assert_eq!(without_prefix("conflict: "), "conflict: ");
        assert_eq!(without_prefix("plain message"), "plain message");
    }
}
