//! End-to-end composition gate for the real portfolio -> analysis job chain.
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use dsa_plugin_host::PluginHost;
use dsa_service_api::AuthState;
use dsa_service_storage::Database;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};
use tower::ServiceExt;

async fn call(app: &Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn composed_server_executes_and_exposes_portfolio_analysis_job() {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let host = Arc::new(PluginHost::new());
    host.register(Box::new(portfolio_core::PortfolioCore::new(db.clone())))
        .unwrap();
    host.register(Box::new(analysis_core::AnalysisCore::new(db.clone())))
        .unwrap();
    let app = dsa_server::build_router_full(
        host,
        Arc::new(RwLock::new(dsa_server::default_ui_registry())),
        AuthState::disabled(),
        None,
        None,
        None,
        Some(portfolio_core::service::PortfolioService::new(db.clone())),
        Some(analysis_core::service::AnalysisService::new(db.clone())),
        None,
        None,
        None,
        None,
        None,
        None,
    );
    let (status, account) = call(
        &app,
        "POST",
        "/api/v1/portfolio/accounts",
        Some(json!({"name": "Fixture"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{account}");
    let (status, trade) = call(
        &app,
        "POST",
        "/api/v1/portfolio/trades",
        Some(json!({
            "account_id": account["id"], "symbol": "600519", "trade_date": "2026-01-02",
            "side": "buy", "quantity": 100, "price": 10,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{trade}");
    let (status, accepted) = call(
        &app,
        "POST",
        "/api/v1/portfolio/positions/600519/analysis",
        Some(json!({"analysis_phase": "postmarket"})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
    let id = accepted["task_id"].as_str().unwrap();
    let completed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let (status, body) =
                call(&app, "GET", &format!("/api/v1/analysis/status/{id}"), None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            if body["status"] != "pending" && body["status"] != "running" {
                break body;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("production composition must attach an executor");
    assert_eq!(completed["status"], "completed", "{completed}");
    let record = completed["record_id"].as_i64().unwrap();
    let (status, history) = call(&app, "GET", &format!("/api/v1/history/{record}"), None).await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(history["meta"]["stock_code"], "600519");
    let state: String = db
        .connection()
        .unwrap()
        .query_row("SELECT state FROM dsa_jobs WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(state, "completed");
}
