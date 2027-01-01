//! Alert API adapter over `alert-core`.

use std::sync::Arc;

use alert_core::indicators::Bar;
use alert_core::service::{
    requested_bars_for_rule, AlertError, AlertService, NotificationFilter, RuleFilter, RuleInput,
    RulePatch, TestContext, TriggerFilter,
};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use dsa_service_api::{ApiError, ApiState};
use market_core::MarketRegistry;
use serde::Deserialize;
use serde_json::{json, Value};

fn service(state: &ApiState) -> Result<AlertService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "alert-core");
    if !registered || !state.host.is_enabled("alert-core") {
        return Err(ApiError::service_unavailable(
            "alert-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<AlertService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("alert service is not attached"))
}

fn map_error(error: AlertError) -> ApiError {
    match error {
        AlertError::Validation(message) => {
            ApiError::bad_request_code("validation_error", without_prefix(&message))
        }
        AlertError::Unsupported(message) => ApiError::bad_request_code(
            "unsupported_alert_type",
            without_prefix(&message),
        ),
        AlertError::NotFound(message) => ApiError::not_found(without_prefix(&message)),
        AlertError::Database(error) => ApiError::internal_error(error.to_string()),
        AlertError::Storage(message) => ApiError::internal_error(message),
    }
}

const STRIPPABLE_PREFIXES: &[&str] = &[
    "rule",
    "alert",
    "validation",
    "validation_error",
    "unsupported_alert_type",
    "not_found",
];

/// Strip a known short error prefix such as `rule: ...`, but keep full readable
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

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RuleQuery {
    enabled: Option<bool>,
    alert_type: Option<String>,
    target_scope: Option<String>,
    target: Option<String>,
    source: Option<String>,
    page: Option<i64>,
    page_size: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TriggerQuery {
    rule_id: Option<i64>,
    target: Option<String>,
    status: Option<String>,
    page: Option<i64>,
    page_size: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct NotificationQuery {
    trigger_id: Option<i64>,
    channel: Option<String>,
    success: Option<bool>,
    page: Option<i64>,
    page_size: Option<i64>,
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

async fn create_rule(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<RuleInput>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let rule = service.create_rule(&input).map_err(map_error)?;
    Ok(Json(serde_json::to_value(rule).unwrap_or(Value::Null)))
}

async fn list_rules(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<RuleQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let (page, page_size) = page_params(query.page, query.page_size)?;
    let result = service
        .list_rules(&RuleFilter {
            enabled: query.enabled,
            alert_type: query.alert_type,
            target_scope: query.target_scope,
            target: query.target,
            source: query.source,
            page,
            page_size,
        })
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn get_rule(
    State(state): State<Arc<ApiState>>,
    Path(rule_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let rule = service.get_rule(rule_id).map_err(map_error)?;
    Ok(Json(serde_json::to_value(rule).unwrap_or(Value::Null)))
}

async fn update_rule(
    State(state): State<Arc<ApiState>>,
    Path(rule_id): Path<i64>,
    Json(patch): Json<RulePatch>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let rule = service.update_rule(rule_id, &patch).map_err(map_error)?;
    Ok(Json(serde_json::to_value(rule).unwrap_or(Value::Null)))
}

async fn delete_rule(
    State(state): State<Arc<ApiState>>,
    Path(rule_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let deleted = service.delete_rule(rule_id).map_err(map_error)?;
    Ok(Json(json!({"deleted": deleted})))
}

async fn set_rule_enabled(
    state: &ApiState,
    rule_id: i64,
    enabled: bool,
) -> Result<Json<Value>, ApiError> {
    let service = service(state)?;
    let rule = service.set_enabled(rule_id, enabled).map_err(map_error)?;
    Ok(Json(serde_json::to_value(rule).unwrap_or(Value::Null)))
}

async fn enable_rule(
    State(state): State<Arc<ApiState>>,
    Path(rule_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    set_rule_enabled(&state, rule_id, true).await
}

async fn disable_rule(
    State(state): State<Arc<ApiState>>,
    Path(rule_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    set_rule_enabled(&state, rule_id, false).await
}

async fn test_rule(
    State(state): State<Arc<ApiState>>,
    Path(rule_id): Path<i64>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let rule = service.get_rule(rule_id).map_err(map_error)?;
    let context = if body.is_empty() {
        market_context(&state, &rule).await
    } else {
        serde_json::from_slice::<TestContext>(&body)
            .map_err(|error| ApiError::bad_request(format!("invalid test payload: {error}")))?
    };
    let response = service.test_rule(rule_id, &context).map_err(map_error)?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}

async fn market_context(
    state: &ApiState,
    rule: &alert_core::service::AlertRule,
) -> TestContext {
    let registry = state.extension::<MarketRegistry>();
    market_context_for(registry.as_deref(), rule).await
}

/// Builds the market data context for a rule from the market registry: a quote
/// for price rules and daily history bars for indicator rules. Shared with the
/// server's background alert worker so dry-run tests and scheduled evaluation
/// see the same data.
pub async fn market_context_for(
    registry: Option<&MarketRegistry>,
    rule: &alert_core::service::AlertRule,
) -> TestContext {
    if rule.target_scope != "single_symbol" {
        return TestContext {
            evaluation_error: Some(format!(
                "target scope '{}' data source is unavailable for dry-run",
                rule.target_scope
            )),
            ..Default::default()
        };
    }
    let Some(registry) = registry else {
        return TestContext {
            evaluation_error: Some("market data service is not available".into()),
            ..Default::default()
        };
    };
    match rule.alert_type.as_str() {
        "price_cross" | "price_change_percent" => match registry.lookup_quote(&rule.target).await {
            Ok(quote) => TestContext {
                price: Some(quote.price),
                change_percent: Some(quote.change_percent),
                data_timestamp: Some(quote.as_of),
                data_source: Some(quote.source),
                ..Default::default()
            },
            Err(error) => TestContext {
                evaluation_error: Some(error.to_string()),
                ..Default::default()
            },
        },
        _ => {
            let Some(days) = requested_bars_for_rule(rule) else {
                return TestContext::default();
            };
            match registry.lookup_history(&rule.target, days).await {
                Ok(bars) => TestContext {
                    bars: bars
                        .into_iter()
                        .map(|bar| Bar {
                            date: bar.trade_date,
                            high: Some(bar.high),
                            low: Some(bar.low),
                            close: Some(bar.close),
                            volume: Some(bar.volume),
                        })
                        .collect(),
                    data_source: Some("daily_data".into()),
                    ..Default::default()
                },
                Err(error) => TestContext {
                    evaluation_error: Some(error.to_string()),
                    ..Default::default()
                },
            }
        }
    }
}

async fn list_triggers(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<TriggerQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let (page, page_size) = page_params(query.page, query.page_size)?;
    let result = service
        .list_triggers(&TriggerFilter {
            rule_id: query.rule_id,
            target: query.target,
            status: query.status,
            page,
            page_size,
        })
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn list_notifications(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<NotificationQuery>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let (page, page_size) = page_params(query.page, query.page_size)?;
    let result = service
        .list_notifications(&NotificationFilter {
            trigger_id: query.trigger_id,
            channel: query.channel,
            success: query.success,
            page,
            page_size,
        })
        .map_err(map_error)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/alerts/rules", get(list_rules).post(create_rule))
        .route(
            "/api/v1/alerts/rules/{rule_id}",
            get(get_rule).patch(update_rule).delete(delete_rule),
        )
        .route("/api/v1/alerts/rules/{rule_id}/enable", post(enable_rule))
        .route("/api/v1/alerts/rules/{rule_id}/disable", post(disable_rule))
        .route("/api/v1/alerts/rules/{rule_id}/test", post(test_rule))
        .route("/api/v1/alerts/triggers", get(list_triggers))
        .route("/api/v1/alerts/notifications", get(list_notifications))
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
            host.register(Box::new(alert_core::AlertCore::new(db.clone())))
                .unwrap();
        }
        let state = ApiState::new(
            host,
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        if with_service {
            state.extensions.insert(AlertService::new(db));
        }
        Arc::new(state)
    }

    async fn request(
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
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json)
    }

    fn rule_body() -> Value {
        json!({
            "name": "Moutai breakout",
            "target": "600519",
            "alert_type": "price_cross",
            "parameters": {"direction": "above", "price": 1800}
        })
    }

    #[tokio::test]
    async fn disabled_or_missing_plugin_returns_service_unavailable() {
        for with_service in [false, true] {
            let state = state(with_service);
            if with_service {
                state.host.set_enabled("alert-core", false).unwrap();
            }
            let (status, body) = request(state, "GET", "/api/v1/alerts/rules", None).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(body["error"], "service_unavailable");
        }
    }

    #[tokio::test]
    async fn rule_crud_enable_filters_and_deletion_work() {
        let state = state(true);
        let (status, created) = request(state.clone(), "POST", "/api/v1/alerts/rules", Some(rule_body())).await;
        assert_eq!(status, StatusCode::OK);
        let id = created["id"].as_i64().unwrap();
        assert_eq!(created["parameters"]["price"], 1800.0);

        let (status, page) = request(
            state.clone(),
            "GET",
            "/api/v1/alerts/rules?target_scope=single_symbol&target=600519&enabled=true",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["total"], 1);

        let (status, updated) = request(
            state.clone(),
            "PATCH",
            &format!("/api/v1/alerts/rules/{id}"),
            Some(json!({"cooldown_policy": null, "cooldown_policy": null})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");

        let (status, disabled) =
            request(state.clone(), "POST", &format!("/api/v1/alerts/rules/{id}/disable"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(disabled["enabled"], false);

        let (status, enabled) =
            request(state.clone(), "POST", &format!("/api/v1/alerts/rules/{id}/enable"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(enabled["enabled"], true);

        let (status, deleted) =
            request(state.clone(), "DELETE", &format!("/api/v1/alerts/rules/{id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["deleted"], 1);

        let (status, _) =
            request(state, "GET", &format!("/api/v1/alerts/rules/{id}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn patch_validation_matches_upstream_error_shapes() {
        let state = state(true);
        let (_, created) = request(state.clone(), "POST", "/api/v1/alerts/rules", Some(rule_body())).await;
        let id = created["id"].as_i64().unwrap();
        for (body, expected) in [
            (json!({}), "validation_error"),
            (json!({"enabled": null}), "validation_error"),
            (json!({"severity": null}), "validation_error"),
        ] {
            let (status, response) = request(
                state.clone(),
                "PATCH",
                &format!("/api/v1/alerts/rules/{id}"),
                Some(body),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(response["error"], expected);
        }
        let (status, response) = request(
            state,
            "POST",
            "/api/v1/alerts/rules",
            Some(json!({
                "target": "600519",
                "alert_type": "not_real",
                "parameters": {}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(response["error"], "unsupported_alert_type");
    }

    #[tokio::test]
    async fn dry_run_uses_explicit_context_and_never_writes_history() {
        let state = state(true);
        let (_, created) = request(state.clone(), "POST", "/api/v1/alerts/rules", Some(rule_body())).await;
        let id = created["id"].as_i64().unwrap();
        let (status, response) = request(
            state.clone(),
            "POST",
            &format!("/api/v1/alerts/rules/{id}/test"),
            Some(json!({"price": 1900.0})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["status"], "triggered");
        assert_eq!(response["observed_value"], 1900.0);
        let (_, triggers) = request(state.clone(), "GET", "/api/v1/alerts/triggers", None).await;
        assert_eq!(triggers["total"], 0);
        let (_, notifications) =
            request(state, "GET", "/api/v1/alerts/notifications", None).await;
        assert_eq!(notifications["total"], 0);
    }

    #[tokio::test]
    async fn non_single_dry_run_is_explicitly_unavailable_without_history() {
        let state = state(true);
        let (_, created) = request(
            state.clone(),
            "POST",
            "/api/v1/alerts/rules",
            Some(json!({
                "name": "Watchlist breakout",
                "target_scope": "watchlist",
                "target": "default",
                "alert_type": "price_cross",
                "parameters": {"direction": "above", "price": 1800}
            })),
        )
        .await;
        let id = created["id"].as_i64().unwrap();
        let (status, response) = request(
            state.clone(),
            "POST",
            &format!("/api/v1/alerts/rules/{id}/test"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["status"], "evaluation_error");
        assert_eq!(response["failed_count"], 1);
        assert!(response["message"]
            .as_str()
            .unwrap_or_default()
            .contains("target scope"));
        let (_, triggers) = request(state, "GET", "/api/v1/alerts/triggers", None).await;
        assert_eq!(triggers["total"], 0);
    }

    #[tokio::test]
    async fn provider_failure_is_an_evaluation_error_without_leaking_tokens() {
        let state = state(true);
        let (_, created) = request(state.clone(), "POST", "/api/v1/alerts/rules", Some(rule_body())).await;
        let id = created["id"].as_i64().unwrap();
        let (status, response) = request(
            state,
            "POST",
            &format!("/api/v1/alerts/rules/{id}/test"),
            Some(json!({"evaluation_error": "token=super-secret at https://example.test/hook"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["status"], "evaluation_error");
        assert_eq!(response["failed_count"], 1);
        assert!(!response["message"].as_str().unwrap().contains("super-secret"));
        assert!(!response["message"].as_str().unwrap().contains("example.test"));
    }

    #[test]
    fn without_prefix_keeps_readable_validation_messages() {
        assert_eq!(
            without_prefix("invalid min_drop: None"),
            "invalid min_drop: None"
        );
        assert_eq!(
            without_prefix("invalid direction: sideways"),
            "invalid direction: sideways"
        );
        assert_eq!(
            without_prefix("unsupported target_scope: market:foo"),
            "unsupported target_scope: market:foo"
        );
        assert_eq!(without_prefix("rule: name is required"), "name is required");
        assert_eq!(without_prefix("rule: None"), "rule: None");
        assert_eq!(without_prefix("rule: Some(1)"), "rule: Some(1)");
        assert_eq!(without_prefix("rule: "), "rule: ");
        assert_eq!(without_prefix("plain message"), "plain message");
    }

    #[tokio::test]
    async fn validation_errors_keep_field_and_value() {
        let state = state(true);
        let (status, response) = request(
            state.clone(),
            "POST",
            "/api/v1/alerts/rules",
            Some(json!({
                "name": "Light drop",
                "target_scope": "market",
                "target": "cn",
                "alert_type": "market_light_score_drop",
                "parameters": {}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(response["error"], "validation_error");
        assert_eq!(response["message"], "invalid min_drop: None");

        let (status, response) = request(
            state,
            "POST",
            "/api/v1/alerts/rules",
            Some(json!({
                "name": "Moutai sideways",
                "target": "600519",
                "alert_type": "price_cross",
                "parameters": {"direction": "sideways", "price": 1800}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(response["error"], "validation_error");
        assert_eq!(response["message"], "invalid direction: sideways");
    }

    #[tokio::test]
    async fn bad_pagination_is_rejected() {
        let state = state(true);
        for uri in [
            "/api/v1/alerts/rules?page=0",
            "/api/v1/alerts/triggers?page_size=101",
            "/api/v1/alerts/notifications?page_size=0",
        ] {
            let (status, _) = request(state.clone(), "GET", uri, None).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
        }
    }
}
