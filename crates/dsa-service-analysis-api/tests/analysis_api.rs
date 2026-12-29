use analysis_core::{AnalysisCore, service::AnalysisService};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use dsa_plugin_host::PluginHost;
use dsa_service_analysis_api::routes;
use dsa_service_api::{ApiState, AuthState, DesktopProof, router_with};
use dsa_service_storage::Database;
use dsa_ui_api::UiRegistry;
use http_body_util::BodyExt;
use rusqlite::params;
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};
use tower::ServiceExt;

fn app() -> (axum::Router, Arc<Database>, Arc<PluginHost>) {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let host = Arc::new(PluginHost::new());
    host.register(Box::new(AnalysisCore::new(db.clone())))
        .unwrap();
    let state = ApiState::new(
        host.clone(),
        Arc::new(RwLock::new(UiRegistry::default())),
        Arc::new(AuthState::disabled()),
        Arc::new(DesktopProof::disabled()),
    );
    let state = Arc::new(state.with_extension(AnalysisService::new(db.clone())));
    (router_with(state, routes()), db, host)
}

fn seed_history(db: &Database) {
    let conn = db.connection().unwrap();
    conn.execute(
        "INSERT INTO analysis_history \
         (query_id,code,name,report_type,sentiment_score,operation_advice,trend_prediction,\
          analysis_summary,raw_result,context_snapshot,created_at) \
         VALUES ('q1','600519','贵州茅台','detailed',75,'买入','看多','summary',?1,?2,'2024-01-01T12:00:00')",
        params![
            json!({"operation_advice":"买入","action":"buy","report_language":"en","model_used":"demo"}).to_string(),
            json!({"enhanced_context":{"realtime":{"price":1700.0,"change_pct":1.25,"volume_ratio":1.3,"turnover_rate":0.5}}}).to_string()
        ],
    )
    .unwrap();
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    let body = if let Some(body) = body {
        request = request.header("content-type", "application/json");
        Body::from(body.to_string())
    } else {
        Body::empty()
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn history_api_exposes_list_detail_markdown_and_comparison() {
    let (app, db, _) = app();
    seed_history(&db);

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/history?stock_code=600519&page=1&limit=20",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["stock_code"], "600519");
    assert_eq!(body["items"][0]["action"], "buy");
    assert_eq!(body["items"][0]["action_label"], "Buy");
    assert_eq!(body["items"][0]["current_price"], 1700.0);
    assert_eq!(body["items"][0]["volume_ratio"], 1.3);

    let (status, body) = call(&app, "GET", "/api/v1/history/q1", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["query_id"], "q1");
    assert_eq!(body["summary"]["sentiment_score"], 75);
    assert_eq!(body["details"]["raw_result"]["model_used"], "demo");

    let (status, body) = call(&app, "GET", "/api/v1/history/1/markdown", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["content"]
            .as_str()
            .unwrap()
            .starts_with("# 📊 贵州茅台 (600519) Analysis Report")
    );

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/history/comparison/600519?limit=5&report_language=en",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body[0]["action"], Value::Null);
    assert_eq!(body[0]["action_label"], Value::Null);

    let (status, body) = call(&app, "GET", "/api/v1/history/404", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
    let (status, _) = call(&app, "GET", "/api/v1/history?page=0", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn sentiment_api_persists_snapshot_and_narrative_and_lists_trend() {
    let (app, _, _) = app();
    let request = json!({
        "trade_date":"2026-11-13",
        "previous_date":"2026-11-12",
        "closed":{"000001":2,"000003":1},
        "broken":{},
        "previous":{"000001":1,"000002":1},
        "previous_closed":{"000001":1,"000002":1},
        "down":{},
        "breadth":{
            "advancing_count":7,
            "declining_count":2,
            "unchanged_count":1,
            "advancing_ratio":0.7,
            "turnover_yuan":250000000.0,
            "provider":"fallback",
            "status":"available",
            "requested_at":"2026-11-13T15:01:00+08:00",
            "collected_at":"2026-11-13T15:01:01+08:00"
        },
        "response_dates":{"previous_closed":"2026-11-12"},
        "persist":true
    });
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/market-sentiment/snapshots",
        Some(request),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["action"], "inserted");
    assert_eq!(body["quality_status"], "complete");

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/market-sentiment/snapshots/2026-11-13",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["metrics"]["limit_up_count"], 2);
    assert_eq!(body["metrics"]["promotions"]["1_to_2"]["rate"], 0.5);
    assert_eq!(body["completeness"]["previous_closed_date_verified"], true);
    assert!(body["narrative"].is_null());

    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/market-sentiment/narratives",
        Some(json!({
            "trade_date":"2026-11-13",
            "text":"```json\n{\"analysis\":\"偏暖\",\"next_day_watch\":\"看晋级率\",\"risk_notes\":\"防炸板\"}\n```",
            "model":"fake-model",
            "persist":true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["action"], "inserted");

    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/market-sentiment/narratives",
        Some(json!({
            "trade_date":"2026-11-13",
            "text":"{\"analysis\":\"one\"} and {\"analysis\":\"two\"}",
            "persist":false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "unprocessable");

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/market-sentiment/snapshots?end_date=2026-11-13&limit=30",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["narrative"]["analysis"], "偏暖");

    let sessions = (1..=11)
        .map(|day| format!("2026-11-{day:02}"))
        .collect::<Vec<_>>()
        .join(",");
    let uri =
        format!("/api/v1/market-sentiment/trend?end_date=2026-11-11&limit=10&sessions={sessions}");
    let (status, body) = call(&app, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["window_sessions"], 10);
    assert_eq!(body["session_dates"].as_array().unwrap().len(), 10);
    assert_eq!(body["missing_dates"].as_array().unwrap().len(), 10);

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/market-sentiment/trend?end_date=2026-11-11&limit=10",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

#[tokio::test]
async fn no_provider_and_stage_four_routes_fail_explicitly_and_disabled_plugin_is_unavailable() {
    let (app, _, host) = app();
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/market-sentiment/snapshots",
        Some(json!({"trade_date":"2026-11-13","previous_date":"2026-11-12"})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body["message"].as_str().unwrap().contains("phase-4"));

    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/analysis/analyze",
        Some(json!({"stock_code":"600519"})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    host.set_enabled("analysis-core", false).unwrap();
    let (status, body) = call(&app, "GET", "/api/v1/history", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body["message"].as_str().unwrap().contains("disabled"));
}
