use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use decision_signals_core::{DecisionSignals, DecisionSignalsCore};
use dsa_plugin_host::PluginHost;
use dsa_service_api::{router_with, ApiState, AuthState, DesktopProof};
use dsa_service_decision_signals_api::routes;
use dsa_service_storage::Database;
use dsa_ui_api::UiRegistry;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

fn state(with_service: bool, enabled: bool) -> Arc<ApiState> {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let host = Arc::new(PluginHost::new());
    if with_service {
        host.register(Box::new(DecisionSignalsCore::new(db.clone())))
            .unwrap();
        host.set_enabled("decision-signals-core", enabled).unwrap();
    }
    let state = ApiState::new(
        host,
        Arc::new(RwLock::new(UiRegistry::default())),
        Arc::new(AuthState::disabled()),
        Arc::new(DesktopProof::disabled()),
    );
    state.extensions.insert(DecisionSignals::new(db));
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

fn payload(source_report_id: i64) -> Value {
    json!({
        "stock_code": "600519",
        "stock_name": "贵州茅台",
        "market": "cn",
        "source_type": "analysis",
        "source_agent": "api-test",
        "source_report_id": source_report_id,
        "trace_id": format!("trace-{source_report_id}"),
        "decision_profile": "balanced",
        "market_phase": "postmarket",
        "trigger_source": "api",
        "action": "buy",
        "confidence": 0.75,
        "score": 80,
        "horizon": "3d",
        "entry_low": 100.0,
        "stop_loss": 95.0,
        "reason": "突破平台",
        "data_quality_summary": {"level": "good"},
        "metadata": {
            "market_phase_summary": {"session_date": "2024-01-02"},
            "holding_state": "holding",
            "profile_source": "auto_default"
        }
    })
}

fn seed_bars(db: &Database, code: &str) {
    for (date, close) in [
        ("2024-01-02", 100.0),
        ("2024-01-03", 103.0),
        ("2024-01-04", 104.0),
        ("2024-01-05", 105.0),
    ] {
        db.connection()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO stock_daily(code, date, open, high, low, close) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![code, date, close, close + 1.0, close - 1.0, close],
            )
            .unwrap();
    }
}

#[tokio::test]
async fn disabled_or_missing_plugin_returns_service_unavailable() {
    for with_service in [false, true] {
        let state = state(with_service, false);
        let (status, body) = request(state, "GET", "/api/v1/decision-signals", None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "service_unavailable");
    }
}

#[tokio::test]
async fn create_list_get_latest_and_status_patch() {
    let state = state(true, true);
    let (status, created) =
        request(state.clone(), "POST", "/api/v1/decision-signals", Some(payload(3001))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["created"], true);
    assert_eq!(created["item"]["stock_code"], "600519");
    assert_eq!(created["item"]["action_label"], "买入");
    assert_eq!(created["item"]["plan_quality"], "partial");
    assert_eq!(created["item"]["decision_profile"], "balanced");
    let id = created["item"]["id"].as_i64().unwrap();

    // The exact same identity is returned with created=false and no overwrite.
    let mut duplicate = payload(3001);
    duplicate["reason"] = json!("second reason");
    let (_, dup) =
        request(state.clone(), "POST", "/api/v1/decision-signals", Some(duplicate)).await;
    assert_eq!(dup["created"], false);
    assert_eq!(dup["item"]["id"], id);
    assert_eq!(dup["item"]["reason"], "突破平台");

    let (status, page) = request(
        state.clone(),
        "GET",
        "/api/v1/decision-signals?stock_code=600519&market=cn&page=1&page_size=10",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 1);
    assert_eq!(page["page"], 1);
    assert_eq!(page["page_size"], 10);

    let (status, item) =
        request(state.clone(), "GET", &format!("/api/v1/decision-signals/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(item["id"], id);

    let (status, latest) = request(
        state.clone(),
        "GET",
        "/api/v1/decision-signals/latest/600519?limit=5",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(latest["total"], 1);
    assert_eq!(latest["items"][0]["id"], id);

    let (status, patched) = request(
        state.clone(),
        "PATCH",
        &format!("/api/v1/decision-signals/{id}/status"),
        Some(json!({"status": "closed"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["status"], "closed");
    assert_eq!(patched["metadata"]["profile_source"], "auto_default");

    let (status, error) = request(
        state,
        "PATCH",
        &format!("/api/v1/decision-signals/{id}/status"),
        Some(json!({"status": "active"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "validation_error");
}

#[tokio::test]
async fn create_rejects_explicit_null_profile_and_bad_pagination() {
    let state = state(true, true);
    let mut explicit_null = payload(3002);
    explicit_null["decision_profile"] = Value::Null;
    let (status, error) =
        request(state.clone(), "POST", "/api/v1/decision-signals", Some(explicit_null)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "validation_error");

    for uri in [
        "/api/v1/decision-signals?page=0",
        "/api/v1/decision-signals?page_size=101",
        "/api/v1/decision-signals/latest/600519?limit=0",
    ] {
        let (status, _) = request(state.clone(), "GET", uri, None).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
    }
}

#[tokio::test]
async fn outcome_run_list_stats_signal_outcomes_and_review() {
    let state = state(true, true);
    let (_, created) =
        request(state.clone(), "POST", "/api/v1/decision-signals", Some(payload(4301))).await;
    let id = created["item"]["id"].as_i64().unwrap();
    let db = state.extension::<DecisionSignals>().unwrap().database.clone();
    seed_bars(&db, "600519");

    let (status, run) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/outcomes/run",
        Some(json!({"signal_id": id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["evaluated"], 1);
    assert_eq!(run["created"], 1);
    assert_eq!(run["items"][0]["outcome"], "hit");
    assert_eq!(run["items"][0]["stock_return_pct"], 5.0);
    assert_eq!(run["items"][0]["holding_state"], "holding");

    let (_, second) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/outcomes/run",
        Some(json!({"signal_id": id})),
    )
    .await;
    assert_eq!(second["evaluated"], 0);
    assert_eq!(second["skipped"], 1);

    let (status, list) = request(
        state.clone(),
        "GET",
        &format!("/api/v1/decision-signals/outcomes?signal_id={id}&horizon=3d"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["horizon"], "3d");

    let (status, stats) =
        request(state.clone(), "GET", "/api/v1/decision-signals/outcomes/stats", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stats["total"], 1);
    assert_eq!(stats["hit"], 1);
    assert_eq!(stats["breakdowns"]["action"][0]["value"], "buy");
    assert_eq!(
        stats["profile_calibration"]["minimum_completed_sample_size"],
        30
    );
    assert_eq!(
        stats["profile_calibration"]["breakdowns"]["decision_profile"][0]["dimensions"]
            ["decision_profile"],
        "balanced"
    );

    let (status, signal_outcomes) = request(
        state.clone(),
        "GET",
        &format!("/api/v1/decision-signals/{id}/outcomes"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(signal_outcomes["items"][0]["signal_id"], id);

    let (status, review) = request(
        state.clone(),
        "GET",
        "/api/v1/decision-signals/stocks/600519/review?horizon=3d",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(review["stock_code"], "600519");
    assert_eq!(review["completed"], 1);
    assert_eq!(review["confidence_adjustment"], "observe");
}

#[tokio::test]
async fn feedback_get_empty_and_put_upsert() {
    let state = state(true, true);
    let (_, created) =
        request(state.clone(), "POST", "/api/v1/decision-signals", Some(payload(4302))).await;
    let id = created["item"]["id"].as_i64().unwrap();

    let (status, empty) = request(
        state.clone(),
        "GET",
        &format!("/api/v1/decision-signals/{id}/feedback"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["signal_id"], id);
    assert!(empty["feedback_value"].is_null());

    let (status, put) = request(
        state.clone(),
        "PUT",
        &format!("/api/v1/decision-signals/{id}/feedback"),
        Some(json!({
            "feedback_value": "useful",
            "reason_code": "matched_plan",
            "note": "后验表现符合预期",
            "source": "web"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(put["feedback_value"], "useful");
    assert_eq!(put["source"], "web");

    let (_, put2) = request(
        state.clone(),
        "PUT",
        &format!("/api/v1/decision-signals/{id}/feedback"),
        Some(json!({"feedback_value": "not_useful", "reason_code": "chase_high"})),
    )
    .await;
    assert_eq!(put2["feedback_value"], "not_useful");
    assert_eq!(put2["reason_code"], "chase_high");

    let (status, error) = request(
        state,
        "GET",
        "/api/v1/decision-signals/999999/feedback",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error["error"], "not_found");
}

fn insert_history(db: &Database, id: i64, stop_loss: f64, take_profit: f64) {
    let raw = json!({
        "sentiment_score": 85,
        "operation_advice": "买入",
        "confidence_level": "高",
        "analysis_summary": "趋势良好",
        "invalidation": "跌破 1600",
        "stop_loss": stop_loss,
        "take_profit": take_profit,
        "dashboard": {"battle_plan": {"sniper_points": {
            "ideal_buy": "1680", "secondary_buy": "1650"
        }}}
    });
    let context = json!({
        "market_phase_summary": {"phase": "postmarket"},
        "analysis_context_pack_overview": {"data_quality": {"level": "good"}}
    });
    db.connection()
        .unwrap()
        .execute(
            "INSERT INTO analysis_history(id, query_id, code, name, report_type, sentiment_score, \
             operation_advice, analysis_summary, raw_result, context_snapshot, created_at) \
             VALUES (?1, ?2, '600519', '贵州茅台', 'simple', 85, '买入', '趋势良好', ?3, ?4, '2024-01-02T08:00:00')",
            rusqlite::params![id, format!("query-{id}"), raw.to_string(), context.to_string()],
        )
        .unwrap();
}

#[tokio::test]
async fn reassess_preview_persist_and_guardrail_block() {
    let state = state(true, true);
    let db = state.extension::<DecisionSignals>().unwrap().database.clone();
    insert_history(&db, 9101, 1600.0, 1850.0);

    let (status, preview) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/reassess",
        Some(json!({"source_report_id": 9101, "decision_profile": "balanced", "persist": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["preview"]["action"], "buy");
    assert_eq!(preview["preview"]["score"], 85);
    assert_eq!(preview["preview"]["metadata"]["profile_source"], "user_selected");
    assert!(preview["item"].is_null());
    assert_eq!(preview["created"], false);

    let (status, persisted) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/reassess",
        Some(json!({"source_report_id": 9101, "decision_profile": "balanced", "persist": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{persisted}");
    assert_eq!(persisted["persist_status"], "created");
    assert_eq!(persisted["created"], true);
    assert_eq!(persisted["item"]["source_agent"], "decision_profile_reassess");
    assert_eq!(persisted["item"]["trigger_source"], "web:decision_profile_reassess");

    // Second persist is deduplicated.
    let (_, again) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/reassess",
        Some(json!({"source_report_id": 9101, "decision_profile": "balanced", "persist": true})),
    )
    .await;
    assert_eq!(again["persist_status"], "existing");
    assert_eq!(again["created"], false);

    // stop_loss >= take_profit is a guardrail-blocked contradiction.
    insert_history(&db, 9102, 1900.0, 1800.0);
    let (status, blocked) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/reassess",
        Some(json!({"source_report_id": 9102, "decision_profile": "balanced", "persist": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blocked}");
    assert_eq!(blocked["error"], "guardrail_blocked");
    assert_eq!(
        blocked["blocked_reason"],
        "actionable_signal_blocked_by_guardrail"
    );
    assert!(blocked["warnings"].as_array().unwrap().iter().any(|warning| {
        warning["code"] == "action_blocked_by_guardrail"
    }));
    assert!(blocked.get("created").is_none());

    let count: i64 = db
        .connection()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM decision_signals", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);

    let (status, missing) = request(
        state,
        "POST",
        "/api/v1/decision-signals/reassess",
        Some(json!({"source_report_id": 999999, "decision_profile": "balanced"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"], "source_report_not_found");
}

#[tokio::test]
async fn outcome_api_rejects_invalid_params_and_returns_404() {
    let state = state(true, true);

    let (status, _) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/outcomes/run",
        Some(json!({"signal_id": 999999})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = request(
        state.clone(),
        "POST",
        "/api/v1/decision-signals/outcomes/run",
        Some(json!({"horizons": ["bad"]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = request(
        state.clone(),
        "GET",
        "/api/v1/decision-signals/outcomes?outcome=bad",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    for uri in [
        "/api/v1/decision-signals/999999/outcomes",
        "/api/v1/decision-signals/999999",
    ] {
        let (status, body) = request(state.clone(), "GET", uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(body["error"], "not_found");
    }
}

#[tokio::test]
async fn search_routes_are_not_shadowed_by_signal_id_route() {
    let state = state(true, true);
    // `/outcomes/stats` must hit the stats handler, not `/{signal_id}`.
    let (status, stats) =
        request(state.clone(), "GET", "/api/v1/decision-signals/outcomes/stats", None).await;
    assert_eq!(status, StatusCode::OK, "{stats}");
    assert_eq!(stats["total"], 0);

    // `/stocks/.../review` must hit the review handler.
    let (status, review) = request(
        state.clone(),
        "GET",
        "/api/v1/decision-signals/stocks/600519/review",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["scope"], "stock");
}
