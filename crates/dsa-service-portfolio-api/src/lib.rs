//! Portfolio API adapter over `portfolio-core`.

use std::sync::Arc;

use axum::extract::{Multipart, Path, Query, State};
use axum::routing::{delete, get};
use axum::{Json, Router};
use chrono::{Local, NaiveDate};
use base64::Engine;
use dsa_service_api::{ApiError, ApiState};
use portfolio_core::service::{
    AccountInput, AccountPatch, CashInput, CorporateActionInput, PortfolioError, PortfolioService,
    TradeInput,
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

fn without_prefix(message: &str) -> String {
    message
        .split_once(": ")
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_else(|| message.to_owned())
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
        return Err(ApiError::unprocessable("page_size must be between 1 and 100"));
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
        result.items.retain(|trade| trade.side.eq_ignore_ascii_case(side));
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

async fn snapshot(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SnapshotQuery>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = service(&state)?
        .snapshot(
            query.account_id,
            query.as_of.unwrap_or_else(today),
            query.cost_method.as_deref().unwrap_or("fifo"),
        )
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(snapshot).unwrap_or(Value::Null)))
}

async fn risk(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<RiskQuery>,
) -> Result<Json<Value>, ApiError> {
    let report = service(&state)?
        .risk_report(
            query.account_id,
            query.as_of.unwrap_or_else(today),
            query.cost_method.as_deref().unwrap_or("fifo"),
            query.concentration_alert_pct.unwrap_or(35.0),
            query.drawdown_alert_pct.unwrap_or(15.0),
            query.stop_loss_alert_pct.unwrap_or(10.0),
            query.stop_loss_near_ratio.unwrap_or(0.8),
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
                form.dry_run = matches!(text.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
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
        .route("/api/v1/portfolio/cash-ledger/{entry_id}", delete(delete_cash))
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
        .route("/api/v1/portfolio/imports/csv/brokers", get(import_brokers))
        .route("/api/v1/portfolio/imports/csv/parse", axum::routing::post(parse_import))
        .route("/api/v1/portfolio/imports/csv/parse-json", axum::routing::post(parse_import_json))
        .route("/api/v1/portfolio/imports/csv/commit", axum::routing::post(commit_import))
        .route("/api/v1/portfolio/imports/csv/commit-json", axum::routing::post(commit_import_json))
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
            state.extensions.insert(PortfolioService::new(db));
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
            &format!("/api/v1/portfolio/snapshot?account_id={id}&as_of=2026-01-05&cost_method=fifo"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{snapshot}");
        let account = &snapshot["accounts"][0];
        assert_eq!(account["positions"][0]["quantity"], 50.0);
        assert_eq!(account["realized_pnl"], 2470.0);
        assert_eq!(account["unrealized_pnl"], 0.0);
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
}
