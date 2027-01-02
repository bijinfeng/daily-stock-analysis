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

fn seed_bars(db: &Database) {
    let conn = db.connection().unwrap();
    for (index, close) in [10.0, 10.2, 10.5, 10.8, 11.0, 11.4, 11.8, 12.2, 12.6, 13.0]
        .iter()
        .enumerate()
    {
        conn.execute(
            "INSERT INTO stock_daily(code, date, close, volume, pct_chg, volume_ratio) \
             VALUES ('600519', ?1, ?2, 1000, 2.0, 1.6)",
            params![format!("2026-01-{:02}", index + 1), close],
        )
        .unwrap();
    }
}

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
    let state = Arc::new(
        state
            .with_extension(AnalysisService::new(db.clone()))
            .with_extension(dsa_service_jobs::JobQueue::default()),
    );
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
        "/api/v1/market-sentiment/trend?end_date=2026-11-12&limit=10",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["window_sessions"], 10);
    assert_eq!(body["session_dates"].as_array().unwrap().len(), 10);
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
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("no stock_daily market data")
    );

    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/analysis/analyze",
        Some(json!({"stock_code":"600519"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["stock_code"], "600519");

    host.set_enabled("analysis-core", false).unwrap();
    let (status, body) = call(&app, "GET", "/api/v1/history", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body["message"].as_str().unwrap().contains("disabled"));
}

async fn call_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, String) {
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
    let headers = response.headers().clone();
    let bytes = if uri.ends_with("/tasks/stream") {
        response
            .into_body()
            .frame()
            .await
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap()
    } else {
        response.into_body().collect().await.unwrap().to_bytes()
    };
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn analyze_persists_report_and_task_endpoints_expose_it() {
    let (app, db, _) = app();
    seed_bars(&db);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/analysis/analyze",
        Some(json!({"stock_codes": ["600519"], "report_type": "detailed", "language": "zh"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "completed");
    assert_eq!(body["meta"]["stock_code"], "600519");
    assert_eq!(body["summary"]["operation_advice"], "买入");
    assert_eq!(body["summary"]["action"], "buy");
    assert!(body["strategy"]["ideal_buy"].is_string());
    let task_id = body["task_id"].as_str().unwrap().to_owned();
    let record_id = body["record_id"].as_i64().unwrap();

    // Persisted report is listed by history.
    let (status, history) = call(
        &app,
        "GET",
        "/api/v1/history?stock_code=600519&page=1&limit=20",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(history["total"], 1);
    assert_eq!(history["items"][0]["id"], record_id);

    // Task list, status, flow.
    let (status, tasks) = call(&app, "GET", "/api/v1/analysis/tasks", None).await;
    assert_eq!(status, StatusCode::OK, "{tasks}");
    assert_eq!(tasks["total"], 1);
    assert_eq!(tasks["tasks"][0]["task_id"], task_id);
    assert_eq!(tasks["tasks"][0]["status"], "completed");
    let (status, status_body) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/status/{task_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{status_body}");
    assert_eq!(status_body["status"], "completed");
    assert_eq!(status_body["progress"], 100);
    assert_eq!(status_body["record_id"], record_id);
    assert!(status_body["result"]["report"]["meta"].is_object());
    let (status, flow) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/tasks/{task_id}/flow"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{flow}");
    let steps: Vec<&str> = flow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["step"].as_str().unwrap())
        .collect();
    assert!(steps.contains(&"validate"));
    assert!(steps.contains(&"persist_history"));
    assert!(steps.contains(&"llm_narrative"));

    // SSE task stream snapshot.
    let (status, headers, stream_body) =
        call_raw(&app, "GET", "/api/v1/analysis/tasks/stream", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("content-type").unwrap(), "text/event-stream");
    assert!(stream_body.contains("\"type\":\"tasks\""));
    assert!(stream_body.contains(&task_id));

    // Missing task -> 404.
    let (status, _) = call(&app, "GET", "/api/v1/analysis/status/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Validation: empty input -> 422.
    let (status, body) = call(&app, "POST", "/api/v1/analysis/analyze", Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/analysis/analyze",
        Some(json!({"stock_codes": []})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn analyze_accepts_aliases_and_multiple_codes() {
    let (app, db, _) = app();
    seed_bars(&db);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/analysis/analyze",
        Some(json!({"symbols": ["600519", "000001"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["results"].as_array().unwrap().len(), 2);
    assert_eq!(body["results"][1]["stock_code"], "000001");
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/analysis/analyze",
        Some(json!({"code": "600519", "language": "en"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["report_language"], "en");
    assert_eq!(body["summary"]["action_label"], "Buy");
}

#[tokio::test]
async fn market_review_builds_and_persists_report_and_sentiment_task_lookup() {
    let (app, db, _) = app();
    seed_bars(&db);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/analysis/market-review",
        Some(json!({"region": "cn", "trade_date": "2026-12-31"})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["status"], "accepted");
    let task_id = body["task_id"].as_str().unwrap().to_owned();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let (_, task) = call(
                &app,
                "GET",
                &format!("/api/v1/analysis/status/{task_id}"),
                None,
            )
            .await;
            if task["status"] == "completed" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (status, task) = call(
        &app,
        "GET",
        &format!("/api/v1/market-sentiment/tasks/{task_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{task}");
    assert_eq!(task["status"], "completed");
    assert_eq!(task["task_type"], "market_review");
    assert_eq!(
        task["result"]["report"]["meta"]["report_type"],
        "market_review"
    );
    assert_eq!(task["result"]["report"]["meta"]["stock_code"], "MARKET");
    assert!(
        task["result"]["report"]["summary"]["analysis_summary"]
            .as_str()
            .unwrap()
            .contains("上涨")
    );

    // Empty body defaults to cn region and accepts another run after terminal.
    let (status, _, body) = call_raw(&app, "POST", "/api/v1/analysis/market-review", None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(body.contains("\"region\":\"cn\""));
}

#[tokio::test]
async fn share_image_and_export_render_report_or_404() {
    let (app, db, _) = app();
    seed_history(&db);
    let (status, headers, html) =
        call_raw(&app, "GET", "/api/v1/history/1/share-image-html", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("贵州茅台"));

    let (status, headers, svg) = call_raw(&app, "GET", "/api/v1/history/1/share-image", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("image/svg+xml")
    );
    assert!(svg.starts_with("<svg"));
    assert!(svg.contains("600519"));

    let (status, headers, markdown) = call_raw(
        &app,
        "GET",
        "/api/v1/history/1/export?format=markdown",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("attachment")
    );
    assert!(markdown.starts_with("# 📊"));
    let (status, _, json_body) =
        call_raw(&app, "GET", "/api/v1/history/1/export?format=json", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json_body.contains("\"stock_code\": \"600519\""));

    let (status, _) = call(&app, "GET", "/api/v1/history/999/share-image-html", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, "GET", "/api/v1/history/999/share-image", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn history_flow_reconstructs_steps_from_stored_record() {
    let (app, db, _) = app();
    seed_history(&db);
    let (status, flow) = call(&app, "GET", "/api/v1/history/1/flow", None).await;
    assert_eq!(status, StatusCode::OK, "{flow}");
    assert_eq!(flow["stock_code"], "600519");
    assert_eq!(flow["record_id"], "1");
    assert_eq!(flow["status"], "completed");
    let steps = flow["steps"].as_array().unwrap();
    assert!(steps.len() >= 4);
    let names: Vec<&str> = steps
        .iter()
        .map(|step| step["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"load_record"));
    assert!(names.contains(&"analysis"));
    assert!(names.contains(&"llm_narrative"));
    let analysis = steps
        .iter()
        .find(|step| step["name"] == "analysis")
        .unwrap();
    assert_eq!(analysis["status"], "completed");

    let (status, missing) = call(&app, "GET", "/api/v1/history/999/flow", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
}

#[tokio::test]
async fn snapshot_derives_breadth_from_stock_daily_when_no_input_supplied() {
    let (app, db, _) = app();
    {
        let conn = db.connection().unwrap();
        for (code, pct, amount) in [
            ("600519", 2.0, 1_000_000.0),
            ("000001", -1.5, 2_000_000.0),
            ("000002", 0.0, 500_000.0),
        ] {
            conn.execute(
                "INSERT INTO stock_daily(code, date, close, volume, pct_chg, amount) \
                 VALUES (?1, '2026-11-13', 10.0, 1000, ?2, ?3)",
                params![code, pct, amount],
            )
            .unwrap();
        }
    }
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/market-sentiment/snapshots",
        Some(json!({
            "trade_date": "2026-11-13",
            "previous_date": "2026-11-12",
            "persist": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["metrics"]["advancing_count"], 1);
    assert_eq!(body["metrics"]["declining_count"], 1);
    assert_eq!(body["metrics"]["unchanged_count"], 1);
    assert_eq!(
        body["provider_trace"]["market_stats"]["provider"],
        "stock_daily"
    );
}

#[tokio::test]
async fn narrative_falls_back_to_deterministic_summary_without_llm() {
    let (app, _, _) = app();
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/market-sentiment/narratives",
        Some(json!({
            "trade_date": "2026-11-13",
            "persist": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["analysis"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    assert!(
        body["risk_notes"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
}

#[tokio::test]
async fn history_delete_by_ids_and_by_code_removes_rows() {
    let (app, db, _) = app();
    seed_history(&db);
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO analysis_history (query_id, code, name, report_type, created_at) \
             VALUES ('q2', '000001', '平安银行', 'detailed', '2024-01-02T12:00:00')",
            [],
        )
        .unwrap();
    }
    let (status, body) = call(
        &app,
        "DELETE",
        "/api/v1/history",
        Some(json!({"record_ids": [1]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted"], 1);
    let (status, body) = call(
        &app,
        "DELETE",
        "/api/v1/history",
        Some(json!({"record_ids": [1]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted"], 0);
    let (status, body) = call(
        &app,
        "DELETE",
        "/api/v1/history",
        Some(json!({"record_ids": []})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = call(
        &app,
        "DELETE",
        "/api/v1/history",
        Some(json!({"record_ids": [-3]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body) = call(&app, "DELETE", "/api/v1/history/by-code/000001", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted"], 1);
    let (status, body) = call(&app, "DELETE", "/api/v1/history/by-code/999999", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted"], 0);
}

#[tokio::test]
async fn trend_derives_sessions_from_stock_daily_and_weekday_fallback() {
    let (app_bars, db, _) = app();
    seed_bars(&db);
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO stock_daily(code, date, close, volume, pct_chg, volume_ratio) \
             VALUES ('600519', '2025-12-31', 9.8, 1000, 1.0, 1.2)",
            [],
        )
        .unwrap();
    }
    let (status, body) = call(
        &app_bars,
        "GET",
        "/api/v1/market-sentiment/trend?end_date=2026-01-10&limit=10",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["session_dates"].as_array().unwrap().len(), 10);
    assert_eq!(body["session_dates"][0], "2025-12-31");
    assert_eq!(body["session_dates"][1], "2026-01-01");
    assert_eq!(body["session_dates"][9], "2026-01-09");

    let (app_empty, _db_empty, _) = app();
    let (status, body) = call(
        &app_empty,
        "GET",
        "/api/v1/market-sentiment/trend?end_date=2026-11-12&limit=10",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let dates: Vec<&str> = body["session_dates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(dates.len(), 10);
    assert_eq!(dates[9], "2026-11-11");
    assert!(dates.iter().all(|date| {
        let day = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .unwrap()
            .format("%a")
            .to_string();
        day != "Sat" && day != "Sun"
    }));
}
