//! Stock quote/history API adapter. This is a composition layer above
//! `market-core`: the generic API service stays free of finance concepts.

mod stock_import;
mod stock_names;
mod stock_vision;
mod stock_xlsx;

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::header;
use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use dsa_plugin_api::PluginError;
use dsa_service_api::{ApiError, ApiState};
use dsa_service_config::{
    load_watchlist, save_watchlist, validate_watchlist_code, watchlist_match_key,
};
use dsa_service_storage::Database;
use market_core::stock_input::{StockInputResponse, StockNameResolver};
use market_core::vision::{VisionError, VisionImage, VisionRegistry};
use market_core::{DailyBar, MarketData, MarketRegistry, ProviderOperation, Quote};
use serde::Deserialize;
use serde_json::{Value, json};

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
    let mut body = quote.data.to_legacy_json();
    body["freshness"] = json!(quote.freshness);
    Ok(Json(body))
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
    let mut body = history_response(&code, &query.period, &bars.data);
    body["freshness"] = json!(bars.freshness);
    Ok(Json(body))
}

#[derive(Deserialize)]
struct CapabilityQuery {
    #[serde(default = "default_capability_symbol")]
    symbol: String,
}

fn default_capability_symbol() -> String {
    "600519".into()
}

async fn data_overview(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<CapabilityQuery>,
) -> Result<Json<Value>, ApiError> {
    // Support is market-specific; the default preserves the A-share overview.
    // Capability means implementation support, not a promise of provider health.
    let symbol = validate_code(&query.symbol)?;
    let registry = state.extension::<MarketRegistry>();
    let providers: Vec<Value> = registry
        .as_ref()
        .map(|registry| {
            registry
                .health_snapshot()
                .into_iter()
                .map(|health| {
                    json!({
                        "id": health.id,
                        "enabled": registry.is_enabled(&health.id),
                        "healthy": health.healthy,
                        "latency_ms": health.latency_ms,
                        "last_error": health.last_error,
                        "realtime_quote": registry.provider(&health.id).is_some_and(|provider| {
                            provider.supports(&symbol, ProviderOperation::Quote)
                        }),
                        "daily_history": registry.provider(&health.id).is_some_and(|provider| {
                            provider.supports(&symbol, ProviderOperation::History)
                        }),
                        "institutional_flow": registry.provider(&health.id).is_some_and(|provider| {
                            provider.supports_institutional_flow(&symbol)
                        }),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let provider_order = registry
        .as_ref()
        .map(|registry| registry.default_order())
        .unwrap_or_default();
    let cache = registry
        .as_ref()
        .map(|registry| {
            let (hits, misses) = registry.cache_stats();
            json!({"hits": hits, "misses": misses})
        })
        .unwrap_or_else(|| json!({"hits": 0, "misses": 0}));
    let datasets = state
        .extension::<Database>()
        .map(|db| dataset_stats(&db))
        .unwrap_or_default();
    Ok(Json(json!({
        "generated_at": Utc::now().to_rfc3339(),
        "capability_symbol": symbol,
        "providers": providers,
        "provider_order": provider_order,
        "cache": cache,
        "datasets": datasets,
        "capabilities": {
            "realtime_quote": registry.as_ref().is_some_and(|registry| {
                registry.supports_operation(&symbol, ProviderOperation::Quote)
            }),
            "daily_history": registry.as_ref().is_some_and(|registry| {
                registry.supports_operation(&symbol, ProviderOperation::History)
            }),
            "sqlite_history_fallback": registry.as_ref().is_some_and(|registry| {
                registry.has_history_store()
            }),
            "institutional_flow": registry.as_ref().is_some_and(|registry| {
                registry.ids().iter().filter_map(|id| registry.provider(id))
                    .any(|provider| provider.supports_institutional_flow(&symbol))
            }),
            "intraday": false,
            "fundamentals": false,
            "news": false,
            "portfolio": true,
            "screening": true,
            "backtest": true,
        }
    })))
}

fn dataset_stats(db: &Database) -> Vec<Value> {
    let Ok(connection) = db.connection() else {
        return Vec::new();
    };
    let count = |sql: &str| -> i64 {
        connection
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap_or(0)
    };
    let stock_stats = connection
        .query_row(
            "SELECT COUNT(*), MIN(date), MAX(date) FROM stock_daily",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .unwrap_or((0, None, None));
    vec![
        json!({
            "name": "stock_daily",
            "rows": stock_stats.0,
            "from_date": stock_stats.1,
            "to_date": stock_stats.2,
        }),
        json!({"name": "analysis_history", "rows": count("SELECT COUNT(*) FROM analysis_history")}),
        json!({"name": "backtest_results", "rows": count("SELECT COUNT(*) FROM backtest_results")}),
        json!({"name": "screening_runs", "rows": count("SELECT COUNT(*) FROM screening_runs")}),
        json!({"name": "intelligence_items", "rows": count("SELECT COUNT(*) FROM intelligence_items")}),
        json!({"name": "news_intel", "rows": count("SELECT COUNT(*) FROM news_intel")}),
        json!({"name": "portfolio_trades", "rows": count("SELECT COUNT(*) FROM portfolio_trades")}),
    ]
}

fn database(state: &ApiState) -> Result<Arc<Database>, ApiError> {
    state
        .extension::<Database>()
        .ok_or_else(|| ApiError::service_unavailable("storage service is not attached"))
}

fn watchlist_response(codes: Vec<String>, message: impl Into<String>) -> Json<Value> {
    Json(json!({
        "stock_codes": codes,
        "message": message.into(),
    }))
}

async fn get_watchlist(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let codes = load_watchlist(&db);
    let message = format!("当前自选 {} 只股票", codes.len());
    Ok(watchlist_response(codes, message))
}

#[derive(Debug, Deserialize)]
struct WatchlistRequest {
    #[serde(alias = "code")]
    stock_code: String,
}

async fn add_to_watchlist(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<WatchlistRequest>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let code = validate_watchlist_code(&request.stock_code)
        .map_err(|message| ApiError::bad_request_code("invalid_stock_code", message))?;
    let mut codes = load_watchlist(&db);
    let key = watchlist_match_key(&code);
    if !codes
        .iter()
        .any(|existing| watchlist_match_key(existing) == key)
    {
        codes.push(code.clone());
        save_watchlist(&db, &codes).map_err(|error| ApiError::internal_error(error.to_string()))?;
    }
    Ok(watchlist_response(codes, format!("已加入 {code}")))
}

async fn remove_from_watchlist(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<WatchlistRequest>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let code = validate_watchlist_code(&request.stock_code)
        .map_err(|message| ApiError::bad_request_code("invalid_stock_code", message))?;
    let key = watchlist_match_key(&code);
    let mut codes = load_watchlist(&db);
    codes.retain(|existing| watchlist_match_key(existing) != key);
    save_watchlist(&db, &codes).map_err(|error| ApiError::internal_error(error.to_string()))?;
    Ok(watchlist_response(codes, format!("已移除 {code}")))
}

#[derive(Debug, Deserialize)]
struct ParseImportJson {
    text: String,
}

fn input_error(error: stock_import::InputError) -> ApiError {
    ApiError::bad_request_code(error.code, error.message)
}

fn multipart_error(error: axum::extract::multipart::MultipartError) -> ApiError {
    if error.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::bad_request_code("file_too_large", "multipart upload exceeds size limit")
    } else {
        ApiError::bad_request("invalid multipart form")
    }
}

async fn read_upload(
    mut multipart: Multipart,
    limit: usize,
) -> Result<(String, String, Vec<u8>), ApiError> {
    let mut file = None;
    let mut consumed = 0usize;
    while let Some(mut field) = multipart.next_field().await.map_err(multipart_error)? {
        let is_file = field.name() == Some("file");
        if is_file && file.is_some() {
            return Err(ApiError::bad_request("only one file is allowed"));
        }
        let filename = field.file_name().unwrap_or("").to_owned();
        let mime = field
            .content_type()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
            consumed = consumed.saturating_add(chunk.len());
            if consumed > limit + 64 * 1024
                || (is_file && bytes.len().saturating_add(chunk.len()) > limit)
            {
                return Err(ApiError::bad_request_code(
                    "file_too_large",
                    "uploaded file exceeds size limit",
                ));
            }
            if is_file {
                bytes.extend_from_slice(&chunk);
            }
        }
        if is_file {
            file = Some((filename, mime, bytes));
        }
    }
    file.ok_or_else(|| ApiError::bad_request("file field is required"))
}

async fn parse_import(
    State(state): State<Arc<ApiState>>,
    request: Request,
) -> Result<Json<StockInputResponse>, ApiError> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let resolver = state.extension::<StockNameResolver>();
    let response = if content_type.split(';').next().unwrap_or("").trim() == "application/json" {
        let Json(body) = Json::<ParseImportJson>::from_request(request, &())
            .await
            .map_err(|_| ApiError::bad_request_code("invalid_json", "invalid JSON text body"))?;
        stock_import::parse_text(&body.text, resolver.as_deref()).map_err(input_error)?
    } else if content_type.starts_with("multipart/form-data") {
        let multipart = Multipart::from_request(request, &())
            .await
            .map_err(|_| ApiError::bad_request("invalid multipart form"))?;
        let (filename, mime, bytes) = read_upload(multipart, stock_import::MAX_FILE_BYTES).await?;
        stock_import::parse_file(&filename, &mime, &bytes, resolver.as_deref())
            .map_err(input_error)?
    } else {
        return Err(ApiError::bad_request(
            "use application/json text or multipart/form-data file",
        ));
    };
    Ok(Json(response))
}

#[derive(Default, Deserialize)]
struct ExtractQuery {
    #[serde(default)]
    include_raw: bool,
}

fn vision_error(error: VisionError) -> ApiError {
    match error {
        VisionError::Unavailable => {
            ApiError::service_unavailable("no vision provider is configured")
        }
        VisionError::ProviderFailed(_) => ApiError::bad_gateway("vision_provider_failed"),
        VisionError::TimedOut => ApiError::bad_gateway("vision_provider_timed_out"),
        VisionError::InvalidOutput => ApiError::bad_gateway("invalid_vision_output"),
    }
}

async fn extract_from_image(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<ExtractQuery>,
    request: Request,
) -> Result<Json<StockInputResponse>, ApiError> {
    let multipart = Multipart::from_request(request, &())
        .await
        .map_err(|_| ApiError::bad_request("invalid multipart form"))?;
    let (filename, mime, bytes) = read_upload(multipart, stock_vision::MAX_IMAGE_BYTES).await?;
    if filename.trim().is_empty() {
        return Err(ApiError::bad_request("image upload filename is required"));
    }
    stock_vision::validate_image(&mime, &bytes).map_err(input_error)?;
    let vision = state
        .extension::<VisionRegistry>()
        .ok_or_else(|| vision_error(VisionError::Unavailable))?;
    let raw = vision
        .extract(VisionImage {
            bytes,
            mime_type: mime,
        })
        .await
        .map_err(vision_error)?;
    Ok(Json(
        stock_vision::parse_output(raw, query.include_raw).map_err(vision_error)?,
    ))
}

#[derive(Debug, Deserialize)]
struct ProfileQuery {
    #[serde(default = "default_history_days")]
    history_days: i64,
}

fn default_history_days() -> i64 {
    60
}

async fn profile(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Value>, ApiError> {
    let code = validate_code(&stock_code)?;
    if !(1..=365).contains(&query.history_days) {
        return Err(ApiError::unprocessable(
            "history_days must be between 1 and 365",
        ));
    }
    let generated_at = Utc::now().to_rfc3339();
    let Some(db) = state.extension::<Database>() else {
        return Ok(Json(json!({
            "stock_code": code,
            "stock_name": Value::Null,
            "generated_at": generated_at,
            "history_days": query.history_days,
            "quote": {"status": "unavailable"},
            "history": {"status": "unavailable", "bar_count": 0},
            "analysis": {"status": "unavailable", "record_count": 0},
            "news": {"status": "unavailable", "item_count": 0, "items": []},
            "portfolio": {"status": "unavailable", "position_count": 0, "quantity": 0.0},
            "alerts": {"status": "unavailable", "rule_count": 0},
            "data_quality": "unavailable",
        })));
    };
    let connection = db
        .connection()
        .map_err(|error| ApiError::internal_error(error.to_string()))?;
    let upper = code.to_ascii_uppercase();
    let history_stats = connection
        .query_row(
            "SELECT COUNT(*), MIN(date), MAX(date) FROM stock_daily WHERE code = ?1",
            [&upper],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .unwrap_or((0, None, None));
    let latest_bar = connection
        .query_row(
            "SELECT date, open, high, low, close, volume, amount, pct_chg, data_source\n\
             FROM stock_daily WHERE code = ?1 ORDER BY date DESC LIMIT 1",
            [&upper],
            |row| {
                Ok(json!({
                    "date": row.get::<_, String>(0)?,
                    "open": row.get::<_, Option<f64>>(1)?,
                    "high": row.get::<_, Option<f64>>(2)?,
                    "low": row.get::<_, Option<f64>>(3)?,
                    "close": row.get::<_, Option<f64>>(4)?,
                    "volume": row.get::<_, Option<f64>>(5)?,
                    "amount": row.get::<_, Option<f64>>(6)?,
                    "change_percent": row.get::<_, Option<f64>>(7)?,
                    "data_source": row.get::<_, Option<String>>(8)?,
                }))
            },
        )
        .ok();
    let analysis_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM analysis_history WHERE code = ?1",
            [&upper],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let latest_analysis = connection
        .query_row(
            "SELECT id, report_type, sentiment_score, operation_advice, trend_prediction, created_at\n\
             FROM analysis_history WHERE code = ?1 ORDER BY id DESC LIMIT 1",
            [&upper],
            |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "report_type": row.get::<_, Option<String>>(1)?,
                    "sentiment_score": row.get::<_, Option<i64>>(2)?,
                    "operation_advice": row.get::<_, Option<String>>(3)?,
                    "trend_prediction": row.get::<_, Option<String>>(4)?,
                    "created_at": row.get::<_, Option<String>>(5)?,
                }))
            },
        )
        .ok();
    let news_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM news_intel WHERE code = ?1",
            [&upper],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let news_items: Vec<Value> = connection
        .prepare(
            "SELECT id, title, url, source, published_date, snippet FROM news_intel\n\
             WHERE code = ?1 ORDER BY COALESCE(published_date, fetched_at) DESC, id DESC LIMIT 5",
        )
        .ok()
        .and_then(|mut statement| {
            statement
                .query_map([&upper], |row| {
                    Ok(json!({
                        "id": row.get::<_, i64>(0)?,
                        "title": row.get::<_, String>(1)?,
                        "url": row.get::<_, String>(2)?,
                        "source": row.get::<_, Option<String>>(3)?,
                        "published_date": row.get::<_, Option<String>>(4)?,
                        "snippet": row.get::<_, Option<String>>(5)?,
                    }))
                })
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
        })
        .unwrap_or_default();
    let portfolio = connection
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(quantity), 0.0) FROM portfolio_positions WHERE UPPER(symbol) = ?1",
            [&upper],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
        )
        .unwrap_or((0, 0.0));
    let alert_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM alert_rules WHERE UPPER(target) = ?1",
            [&upper],
            |row| row.get(0),
        )
        .unwrap_or(0);
    drop(connection);
    let has_history = history_stats.0 > 0;
    let has_analysis = analysis_count > 0;
    let data_quality = if has_history && has_analysis {
        "ok"
    } else if has_history || has_analysis || news_count > 0 {
        "partial"
    } else {
        "missing"
    };
    Ok(Json(json!({
        "stock_code": upper,
        "stock_name": Value::Null,
        "generated_at": generated_at,
        "history_days": query.history_days,
        "quote": {
            "status": if latest_bar.is_some() { "history_close" } else { "missing" },
            "latest_bar": latest_bar,
        },
        "history": {
            "status": if has_history { "ok" } else { "missing" },
            "bar_count": history_stats.0,
            "from_date": history_stats.1,
            "to_date": history_stats.2,
        },
        "analysis": {
            "status": if has_analysis { "ok" } else { "missing" },
            "record_count": analysis_count,
            "latest": latest_analysis,
        },
        "news": {
            "status": if news_count > 0 { "ok" } else { "missing" },
            "item_count": news_count,
            "items": news_items,
        },
        "portfolio": {
            "status": if portfolio.0 > 0 { "held" } else { "not_held" },
            "position_count": portfolio.0,
            "quantity": portfolio.1,
        },
        "alerts": {
            "status": if alert_count > 0 { "ok" } else { "none" },
            "rule_count": alert_count,
        },
        "data_quality": data_quality,
    })))
}

fn registry(state: &ApiState) -> Result<Arc<MarketRegistry>, ApiError> {
    state
        .extension::<MarketRegistry>()
        .ok_or_else(|| ApiError::service_unavailable("market data service is not available"))
}

fn validate_code(raw: &str) -> Result<String, ApiError> {
    let code = raw.trim();
    if code.is_empty()
        || code.len() > 32
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        return Err(ApiError::bad_request("invalid stock code"));
    }
    Ok(code.to_owned())
}

async fn lookup_quote(
    registry: &MarketRegistry,
    code: &str,
) -> Result<MarketData<Quote>, ApiError> {
    registry
        .lookup_quote_with_metadata(code)
        .await
        .map_err(map_provider_error)
}

async fn lookup_history(
    registry: &MarketRegistry,
    code: &str,
    days: usize,
) -> Result<MarketData<Vec<DailyBar>>, ApiError> {
    registry
        .lookup_history_with_metadata(code, days)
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
        "price_adjustment": price_adjustment_for(bars),
        "ohlc_synthesized": false,
    })
}

/// Adjustment mode requested from the upstream provider that produced the
/// bars. Providers that ask for forward-adjusted history are listed
/// explicitly; the rest return unadjusted bars, so the UI shows a real label
/// instead of the old `unknown` placeholder.
fn price_adjustment_for(bars: &[DailyBar]) -> &'static str {
    let source = bars
        .first()
        .map(|bar| bar.source.as_str())
        .unwrap_or_default();
    match source {
        "market.efinance" | "market.akshare" | "market.baostock" | "market.tencent"
        | "market.eastmoney" | "market.tickflow" | "market.futu" | "market.longbridge"
        | "market.yfinance" => "qfq",
        _ => "none",
    }
}

/// Router fragment mounted under the protected API surface.
pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/data/overview", get(data_overview))
        .route("/api/v1/data/capabilities", get(data_overview))
        .route(
            "/api/v1/stocks/extract-from-image",
            axum::routing::post(extract_from_image).layer(DefaultBodyLimit::max(
                stock_vision::MAX_IMAGE_BYTES + 64 * 1024,
            )),
        )
        .route(
            "/api/v1/stocks/parse-import",
            axum::routing::post(parse_import).layer(DefaultBodyLimit::max(
                stock_import::MAX_FILE_BYTES + 64 * 1024,
            )),
        )
        .route("/api/v1/stocks/watchlist", get(get_watchlist))
        .route(
            "/api/v1/stocks/watchlist/add",
            axum::routing::post(add_to_watchlist),
        )
        .route(
            "/api/v1/stocks/watchlist/remove",
            axum::routing::post(remove_from_watchlist),
        )
        .route("/api/v1/stocks/{stock_code}/profile", get(profile))
        .route("/api/v1/stocks/{stock_code}/quote", get(quote))
        .route("/api/v1/stocks/{stock_code}/history", get(history))
}

#[cfg(test)]
mod tests {
    mod stock_input_contract;

    use super::*;
    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::Request;
    use axum::http::StatusCode;
    use axum::response::Response;
    use dsa_plugin_api::Result as PluginResult;
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{AuthState, DesktopProof, router_with};
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use market_core::{DailyBar, MarketDataProvider, MarketRegistry, ProviderHealth, Quote};
    use std::sync::RwLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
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
        fn supports(&self, symbol: &str, operation: market_core::ProviderOperation) -> bool {
            if self.id == "market.quote_only" {
                return symbol == "AAPL" && operation == market_core::ProviderOperation::Quote;
            }
            true
        }
        async fn quote(&self, symbol: &str) -> PluginResult<Quote> {
            self.quote_calls.fetch_add(1, Ordering::SeqCst);
            if self.id.starts_with("market.stalled") {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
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
            if self.id.starts_with("market.stalled") {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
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

    struct FlowOnly;

    #[async_trait]
    impl MarketDataProvider for FlowOnly {
        fn id(&self) -> &str {
            "market.a_flow_only"
        }
        fn supports(&self, _: &str, _: ProviderOperation) -> bool {
            false
        }
        fn supports_institutional_flow(&self, symbol: &str) -> bool {
            symbol.ends_with(".TW")
        }
        async fn quote(&self, _: &str) -> PluginResult<Quote> {
            panic!("non-price feed must never be selected for a quote")
        }
        async fn history(&self, _: &str, _: usize) -> PluginResult<Vec<DailyBar>> {
            panic!("non-price feed must never be selected for OHLC")
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id().into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    #[tokio::test]
    async fn flow_only_capability_never_becomes_an_http_price_or_history() {
        let registry = Arc::new(MarketRegistry::default());
        registry.register(Arc::new(FlowOnly));
        let app = router_with(test_state(registry.clone()), routes());
        for operation in ["quote", "history"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/stocks/2330.TW/{operation}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            let body = body_json(response).await;
            assert_eq!(body["current_price"], Value::Null);
            assert_eq!(body["data"], Value::Null);
        }
        for (symbol, enabled, expected) in [
            ("2330.TW", true, true),
            ("AAPL", true, false),
            ("2330.TW", false, false),
        ] {
            registry.set_enabled("market.a_flow_only", enabled);
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/data/capabilities?symbol={symbol}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body = body_json(response).await;
            assert_eq!(body["capabilities"]["realtime_quote"], false);
            assert_eq!(body["capabilities"]["daily_history"], false);
            assert_eq!(body["capabilities"]["institutional_flow"], expected);
            assert_eq!(body["providers"][0]["institutional_flow"], expected);
        }
    }

    #[tokio::test]
    async fn quote_fallback_skips_supplementary_feed_and_uses_price_provider() {
        let registry = Arc::new(MarketRegistry::default());
        registry.register(Arc::new(FlowOnly));
        registry.register(Arc::new(Stub {
            id: "market.z_price",
            fail: false,
            quote_calls: Arc::new(AtomicUsize::new(0)),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stocks/2330.TW/quote")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["current_price"], 1728.0);
        assert_eq!(body["freshness"]["source"], "market.z_price");
    }

    fn test_state(registry: Arc<MarketRegistry>) -> Arc<ApiState> {
        let database = Arc::new(Database::in_memory().unwrap());
        database.migrate().unwrap();
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(registry);
        state.extensions.insert_arc(database);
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
        assert_eq!(body["update_time"], "2026-12-28 15:00:00");
        assert_eq!(body["freshness"]["source"], "market.z_backup");
        assert_eq!(body["freshness"]["cache"], "none");
        assert_eq!(body["freshness"]["stale"], false);
        assert!(body["freshness"]["fetched_at"].as_i64().is_some());
        assert_eq!(body["freshness"]["age_seconds"], 0);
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
        assert_eq!(body["price_adjustment"], "none");
        assert_eq!(body["freshness"]["source"], "market.primary");
        assert_eq!(body["freshness"]["stale"], false);
        assert_eq!(body["freshness"]["cache"], "none");
        assert!(body["freshness"]["fetched_at"].as_i64().is_some());
        assert!(body["freshness"]["max_age_seconds"].as_u64().unwrap() > 0);
    }

    #[tokio::test]
    async fn history_reports_price_adjustment_from_provider_source() {
        for (provider_id, expected) in [("market.tencent", "qfq"), ("market.hithink", "none")] {
            let registry = Arc::new(MarketRegistry::default());
            registry.register(Arc::new(Stub {
                id: provider_id,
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
            assert_eq!(response.status(), StatusCode::OK, "{provider_id}");
            let body = body_json(response).await;
            assert_eq!(body["price_adjustment"], expected, "{provider_id}");
        }
    }

    #[test]
    fn price_adjustment_maps_known_forward_adjusted_providers() {
        let bar = |source: &str| DailyBar {
            symbol: "600519".into(),
            trade_date: "2026-12-25".into(),
            open: 1.0,
            high: 1.0,
            low: 1.0,
            close: 1.0,
            volume: 1.0,
            amount: None,
            source: source.into(),
            prev_close: None,
        };
        assert_eq!(price_adjustment_for(&[]), "none");
        assert_eq!(price_adjustment_for(&[bar("market.tencent")]), "qfq");
        assert_eq!(price_adjustment_for(&[bar("market.efinance")]), "qfq");
        assert_eq!(price_adjustment_for(&[bar("market.baostock")]), "qfq");
        assert_eq!(price_adjustment_for(&[bar("market.hithink")]), "none");
        assert_eq!(price_adjustment_for(&[bar("market.tushare")]), "none");
    }

    #[tokio::test]
    async fn data_overview_and_capabilities_return_registry_and_dataset_stats() {
        let registry = Arc::new(MarketRegistry::default());
        registry.register(Arc::new(Stub {
            id: "market.primary",
            fail: false,
            quote_calls: Arc::new(AtomicUsize::new(0)),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry), routes());
        for uri in ["/api/v1/data/overview", "/api/v1/data/capabilities"] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let body = body_json(response).await;
            assert!(
                body["generated_at"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "{uri}: {body}"
            );
            let providers = body["providers"].as_array().unwrap();
            assert_eq!(providers.len(), 1, "{uri}");
            assert_eq!(providers[0]["id"], "market.primary");
            assert_eq!(providers[0]["enabled"], true);
            assert_eq!(providers[0]["healthy"], true);
            assert!(
                body["provider_order"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == "market.primary")
            );
            let datasets = body["datasets"].as_array().unwrap();
            assert!(datasets.iter().any(|dataset| {
                dataset["name"] == "stock_daily" && dataset["rows"].as_i64() == Some(0)
            }));
            assert_eq!(body["capabilities"]["realtime_quote"], true);
            assert_eq!(body["capabilities"]["daily_history"], true);
            assert_eq!(body["capabilities"]["screening"], true);
            assert_eq!(body["capabilities"]["backtest"], true);
            assert_eq!(body["cache"]["hits"], 0);
            assert_eq!(body["cache"]["misses"], 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_quote_and_history_chains_return_http_error_within_total_budget() {
        let registry = Arc::new(MarketRegistry::default());
        for id in ["market.stalled_a", "market.stalled_b", "market.stalled_c"] {
            registry.register(Arc::new(Stub {
                id,
                fail: false,
                quote_calls: Arc::new(AtomicUsize::new(0)),
                history_calls: Arc::new(AtomicUsize::new(0)),
            }));
        }
        let app = router_with(test_state(registry), routes());
        for operation in ["quote", "history"] {
            let started = tokio::time::Instant::now();
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/stocks/600519/{operation}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY, "{operation}");
            assert!(
                started.elapsed() <= std::time::Duration::from_secs(16),
                "{operation}"
            );
            let body = body_json(response).await;
            assert_eq!(body["error"], "bad_gateway");
            assert_eq!(body["freshness"], Value::Null);
        }
    }

    #[tokio::test]
    async fn legacy_sqlite_fallback_remains_visibly_stale_on_repeated_reads() {
        let registry = Arc::new(MarketRegistry::default());
        let state = test_state(registry.clone());
        let db = state.extension::<Database>().unwrap();
        db.connection().unwrap().execute(
            "INSERT INTO stock_daily(code, date, close, data_source) VALUES ('600519', '2000-01-03', 10.5, 'market.tencent')",
            [],
        ).unwrap();
        registry.attach_history_store(Arc::new(market_core::SqliteHistoryStore::new(db)));
        let app = router_with(state, routes());
        for _ in 0..2 {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/v1/stocks/600519/history?days=30")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_json(response).await;
            assert_eq!(body["data"][0]["close"], 10.5);
            assert_eq!(body["price_adjustment"], "qfq");
            assert_eq!(body["freshness"]["source"], "market.tencent");
            assert_eq!(body["freshness"]["cache"], "sqlite");
            assert_eq!(body["freshness"]["stale"], true);
            assert_eq!(body["freshness"]["fetched_at"], Value::Null);
            assert_eq!(body["freshness"]["age_seconds"], Value::Null);
        }
    }

    #[tokio::test]
    async fn sqlite_history_exposes_known_age_and_max_age_without_renewing_it() {
        for (age, stale) in [(0_i64, false), (172800, true)] {
            let registry = Arc::new(MarketRegistry::default());
            let state = test_state(registry.clone());
            let db = state.extension::<Database>().unwrap();
            let fetched_at = Utc::now().timestamp() - age;
            db.connection().unwrap().execute(
                "INSERT INTO stock_daily(code, date, close, data_source, fetched_at) VALUES ('600519', '2000-01-03', 10.5, 'market.tencent', ?1)",
                [fetched_at],
            ).unwrap();
            registry.attach_history_store(Arc::new(market_core::SqliteHistoryStore::new(db)));
            let app = router_with(state, routes());
            for read_index in 0..2 {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri("/api/v1/stocks/600519/history?days=30")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = body_json(response).await;
                let freshness = &body["freshness"];
                let expected_cache = if read_index == 1 && !stale {
                    "memory"
                } else {
                    "sqlite"
                };
                assert_eq!(freshness["cache"], expected_cache);
                assert_eq!(freshness["source"], "market.tencent");
                assert_eq!(freshness["stale"], stale);
                assert_eq!(freshness["fetched_at"], fetched_at);
                let actual_age = freshness["age_seconds"].as_u64().unwrap();
                assert!(actual_age >= age as u64);
                assert_eq!(
                    actual_age >= freshness["max_age_seconds"].as_u64().unwrap(),
                    stale
                );
            }
            let response = app
                .oneshot(
                    Request::builder()
                        .uri("/api/v1/data/capabilities")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body = body_json(response).await;
            assert_eq!(body["capabilities"]["daily_history"], false);
            assert_eq!(body["capabilities"]["sqlite_history_fallback"], true);
        }
    }

    #[tokio::test]
    async fn all_provider_errors_are_reported_without_fabricating_prices_or_history() {
        let registry = Arc::new(MarketRegistry::default());
        registry.register(Arc::new(Stub {
            id: "market.offline",
            fail: true,
            quote_calls: Arc::new(AtomicUsize::new(0)),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry), routes());
        for operation in ["quote", "history"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/stocks/600519/{operation}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            let body = body_json(response).await;
            assert!(body["message"].as_str().unwrap().contains("failure"));
            assert_eq!(body["data"], Value::Null);
            assert_eq!(body["current_price"], Value::Null);
        }
    }

    #[tokio::test]
    async fn fresh_quote_memory_hit_preserves_original_fetch_metadata() {
        let registry = Arc::new(MarketRegistry::default());
        let calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(Stub {
            id: "market.primary",
            fail: false,
            quote_calls: calls.clone(),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry), routes());
        let mut fetched_at = Value::Null;
        for (code, expected_cache) in [("600519", "none"), ("600519.SH", "memory")] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/stocks/{code}/quote"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_json(response).await;
            assert_eq!(body["freshness"]["cache"], expected_cache);
            assert_eq!(body["freshness"]["stale"], false);
            if expected_cache == "none" {
                fetched_at = body["freshness"]["fetched_at"].clone();
                assert!(fetched_at.as_i64().is_some());
            } else {
                assert_eq!(body["freshness"]["fetched_at"], fetched_at);
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn capability_declarations_respect_symbol_operation_and_enabled_state() {
        let registry = Arc::new(MarketRegistry::default());
        registry.register(Arc::new(Stub {
            id: "market.quote_only",
            fail: false,
            quote_calls: Arc::new(AtomicUsize::new(0)),
            history_calls: Arc::new(AtomicUsize::new(0)),
        }));
        let app = router_with(test_state(registry.clone()), routes());
        for (symbol, quote_supported) in [("AAPL", true), ("600519", false)] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/data/capabilities?symbol={symbol}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body = body_json(response).await;
            assert_eq!(body["capability_symbol"], symbol);
            assert_eq!(body["capabilities"]["realtime_quote"], quote_supported);
            assert_eq!(body["capabilities"]["daily_history"], false);
            assert_eq!(body["providers"][0]["daily_history"], false);
        }
        registry.set_enabled("market.quote_only", false);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/data/capabilities?symbol=AAPL")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = body_json(response).await;
        assert_eq!(body["capabilities"]["realtime_quote"], false);
        assert_eq!(body["capabilities"]["daily_history"], false);
    }

    #[tokio::test]
    async fn empty_registry_does_not_advertise_live_history_or_quotes() {
        let app = router_with(test_state(Arc::new(MarketRegistry::default())), routes());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/data/capabilities")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = body_json(response).await;
        assert_eq!(body["capabilities"]["realtime_quote"], false);
        assert_eq!(body["capabilities"]["daily_history"], false);
        assert_eq!(body["capabilities"]["sqlite_history_fallback"], false);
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
