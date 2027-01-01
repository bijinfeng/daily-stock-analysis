//! RED contract tests for the screening analyze-top execution consumer.
//!
//! Every test goes through the production composed router and existing public
//! HTTP endpoints. No test-only production methods are added; storage failures
//! are injected with real SQLite triggers and the only controlled boundary is
//! an external LLM provider held in `spawn_blocking` for the timeout case.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use dsa_plugin_host::PluginHost;
use dsa_server::{build_router_full, default_ui_registry};
use dsa_service_api::AuthState;
use dsa_service_storage::Database;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn in_memory_db() -> Arc<Database> {
    let db = Arc::new(Database::in_memory().expect("in-memory database"));
    db.migrate().expect("migrations apply");
    db
}

fn build_app(
    db: Arc<Database>,
    with_analysis: bool,
    with_screening: bool,
    llm: Option<llm_core::LlmRegistry>,
) -> Router {
    let host = Arc::new(PluginHost::new());
    let analysis = if with_analysis {
        let core = analysis_core::AnalysisCore::new(db.clone());
        let service = core.service();
        host.register(Box::new(core)).expect("analysis plugin");
        Some(service)
    } else {
        None
    };
    let screening = if with_screening {
        let core = screening_core::ScreeningCore::new(db.clone());
        let service = core.service();
        host.register(Box::new(core)).expect("screening plugin");
        Some(service)
    } else {
        None
    };
    build_router_full(
        host,
        Arc::new(RwLock::new(default_ui_registry())),
        AuthState::disabled(),
        None,
        None,
        None,
        None,
        analysis,
        None,
        None,
        screening,
        llm,
        None,
        None,
    )
}

async fn call(app: &Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    let body = if let Some(body) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(body.to_string())
    } else {
        Body::empty()
    };
    let response = app
        .clone()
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

fn snapshot_rows() -> Value {
    json!([
        {
            "code": "600001", "name": "Alpha", "amount": 100000000, "price": 10,
            "total_mv": 10000000000u64, "pe_ratio": 8, "pb_ratio": 1, "change_pct": 0
        },
        {
            "code": "600002", "name": "Beta", "amount": 100000000, "price": 10,
            "total_mv": 10000000000u64, "pe_ratio": 8, "pb_ratio": 1, "change_pct": 0
        }
    ])
}

async fn create_run(app: &Router) -> (String, Vec<(String, String)>) {
    let (status, body) = call(
        app,
        "POST",
        "/api/v1/screening/screen",
        Some(json!({
            "strategy": "dual_low",
            "market": "cn",
            "max_results": 2,
            "rows": snapshot_rows(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "screen fixture failed: {body}");
    let run_id = body["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("missing run_id: {body}"))
        .to_owned();
    let picks = body["picks"]
        .as_array()
        .unwrap_or_else(|| panic!("missing picks: {body}"))
        .iter()
        .map(|pick| {
            (
                pick["code"].as_str().expect("pick code").to_owned(),
                pick["name"].as_str().expect("pick name").to_owned(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(picks.len(), 2, "fixture must yield two picks: {body}");
    (run_id, picks)
}

async fn analyze_top(app: &Router, run_id: &str, body: Value) -> (StatusCode, Value) {
    call(
        app,
        "POST",
        &format!("/api/v1/screening/runs/{run_id}/analyze-top"),
        Some(body),
    )
    .await
}

fn task_ids_by_code(body: &Value) -> BTreeMap<String, String> {
    let mut ids = BTreeMap::new();
    for entry in body["analyzed"]
        .as_array()
        .unwrap_or_else(|| panic!("missing analyzed array: {body}"))
    {
        let code = entry["code"].as_str().expect("code").to_owned();
        let task_id = entry["task_id"]
            .as_str()
            .unwrap_or_else(|| panic!("missing task_id: {entry}"))
            .to_owned();
        assert!(!task_id.is_empty(), "empty task_id: {entry}");
        assert!(
            ids.insert(code, task_id).is_none(),
            "duplicate code in analyzed: {body}"
        );
    }
    ids
}

/// Polls the existing public status endpoint. Uses real time/yield (not tokio
/// timers) so it is also safe inside paused-time timeout tests.
async fn wait_terminal(app: &Router, task_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (status, body) = call(
            app,
            "GET",
            &format!("/api/v1/analysis/status/{task_id}"),
            None,
        )
        .await;
        if status == StatusCode::OK
            && body["status"]
                .as_str()
                .is_some_and(|value| !matches!(value, "pending" | "running"))
        {
            return body;
        }
        if Instant::now() >= deadline {
            panic!(
                "screening analysis task {task_id} never reached a terminal state; last response: {status} {body}"
            );
        }
        tokio::task::yield_now().await;
    }
}

fn analysis_job_count(db: &Database) -> i64 {
    db.connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM dsa_jobs WHERE kind = 'analysis'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn analysis_history_count(db: &Database) -> i64 {
    db.connection()
        .unwrap()
        .query_row("SELECT count(*) FROM analysis_history", [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn job_state(db: &Database, task_id: &str) -> String {
    let id = task_id.replace('\'', "''");
    db.connection()
        .unwrap()
        .query_row(
            &format!("SELECT state FROM dsa_jobs WHERE id = '{id}'"),
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn analyze_top_executes_real_analysis_through_status_and_history() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, picks) = create_run(&app).await;

    let (status, accepted) = analyze_top(
        &app,
        &run_id,
        json!({"top_n": 1, "report_type": "detailed"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["requested"], 1, "{accepted}");
    let entry = &accepted["analyzed"][0];
    assert_eq!(
        entry["status"], "pending",
        "submit acknowledgement must not claim completion: {accepted}"
    );
    assert_eq!(entry["code"], picks[0].0);

    let task_id = entry["task_id"].as_str().expect("task_id").to_owned();
    let terminal = wait_terminal(&app, &task_id).await;
    assert_eq!(terminal["status"], "completed", "{terminal}");
    assert_eq!(terminal["task_type"], "screening_analysis", "{terminal}");
    assert_eq!(terminal["progress"], 100, "{terminal}");
    let (status, listed) = call(&app, "GET", "/api/v1/analysis/tasks", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let tasks = listed["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1, "{listed}");
    assert_eq!(tasks[0]["task_id"], task_id);
    assert_eq!(tasks[0]["status"], "completed");
    assert_eq!(tasks[0]["task_type"], "screening_analysis");
    assert_eq!(tasks[0]["record_id"], terminal["record_id"]);
    let record_id = terminal["record_id"]
        .as_i64()
        .unwrap_or_else(|| panic!("completed task has no record_id: {terminal}"));

    let (status, history) = call(&app, "GET", &format!("/api/v1/history/{record_id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(history["meta"]["stock_code"], picks[0].0);

    let (status, flow) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/tasks/{task_id}/flow"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{flow}");
    assert_eq!(flow["status"], "completed", "{flow}");

    // Repeated reads and a short settle window must not create terminal duplicates.
    let (status, again) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/status/{task_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["status"], "completed", "{again}");
    assert_eq!(again["record_id"], record_id, "{again}");
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(job_state(&db, &task_id), "completed");
    assert_eq!(analysis_job_count(&db), 1);
    assert_eq!(analysis_history_count(&db), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_analyze_top_batch_is_idempotent_and_runs_once() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, picks) = create_run(&app).await;
    let body = json!({"top_n": 2, "report_type": "detailed"});

    let barrier = Arc::new(tokio::sync::Barrier::new(3));
    let submit = || {
        let app = app.clone();
        let run_id = run_id.clone();
        let body = body.clone();
        let barrier = barrier.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            analyze_top(&app, &run_id, body).await
        })
    };
    let left = submit();
    let right = submit();
    barrier.wait().await;
    let (left_status, left) = left.await.unwrap();
    let (right_status, right) = right.await.unwrap();
    assert_eq!(left_status, StatusCode::OK, "{left}");
    assert_eq!(right_status, StatusCode::OK, "{right}");
    let left_ids = task_ids_by_code(&left);
    let right_ids = task_ids_by_code(&right);
    assert_eq!(left_ids.len(), 2, "{left}");
    assert_eq!(right_ids.len(), 2, "{right}");
    assert_eq!(
        left_ids, right_ids,
        "identical concurrent batches must return the same task ids; left={left}, right={right}"
    );

    for (code, _) in &picks {
        let id = left_ids.get(code).expect("task id for pick");
        let terminal = wait_terminal(&app, id).await;
        assert_eq!(terminal["status"], "completed", "{terminal}");
    }
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(analysis_job_count(&db), 2, "one durable job per pick");
    assert_eq!(
        analysis_history_count(&db),
        2,
        "concurrent duplicate requests must run analysis once per pick"
    );
}

#[tokio::test]
async fn repeated_analyze_top_after_terminal_reuses_tasks_and_history() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, _) = create_run(&app).await;
    let body = json!({"top_n": 2, "report_type": "detailed"});

    let (status, first) = analyze_top(&app, &run_id, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first_ids = task_ids_by_code(&first);
    assert_eq!(first_ids.len(), 2, "{first}");
    for id in first_ids.values() {
        let terminal = wait_terminal(&app, id).await;
        assert_eq!(terminal["status"], "completed", "{terminal}");
    }
    assert_eq!(analysis_history_count(&db), 2);

    let (status, second) = analyze_top(&app, &run_id, body).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let second_ids = task_ids_by_code(&second);
    assert_eq!(
        second_ids, first_ids,
        "same batch after terminal must reuse task ids: first={first}, second={second}"
    );
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        analysis_job_count(&db),
        2,
        "terminal resubmission must not add durable jobs: {second}"
    );
    assert_eq!(
        analysis_history_count(&db),
        2,
        "terminal resubmission must not add analysis history: {second}"
    );
}

// Expanding a terminal batch must reuse its prefix and execute only the new pick.
#[tokio::test]
async fn expanding_analyze_top_reuses_terminal_prefix_and_only_analyzes_new_pick() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, picks) = create_run(&app).await;

    let (status, first) = analyze_top(
        &app,
        &run_id,
        json!({"top_n": 1, "report_type": "detailed"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first_ids = task_ids_by_code(&first);
    assert_eq!(first_ids.len(), 1, "{first}");
    let first_id = first_ids.get(&picks[0].0).unwrap();
    let first_terminal = wait_terminal(&app, first_id).await;
    assert_eq!(first_terminal["status"], "completed", "{first_terminal}");
    let first_record = first_terminal["record_id"].as_i64().unwrap();
    assert_eq!(analysis_job_count(&db), 1);
    assert_eq!(analysis_history_count(&db), 1);

    let expanded_request = json!({"top_n": 2, "report_type": "detailed"});
    let (status, expanded) = analyze_top(&app, &run_id, expanded_request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{expanded}");
    let expanded_ids = task_ids_by_code(&expanded);
    assert_eq!(expanded_ids.len(), 2, "{expanded}");
    assert_eq!(expanded_ids.get(&picks[0].0), Some(first_id), "{expanded}");
    let new_id = expanded_ids.get(&picks[1].0).unwrap();
    assert_ne!(new_id, first_id, "the new pick needs its own job");
    assert_eq!(expanded["analyzed"][0]["status"], "completed", "{expanded}");
    assert_eq!(expanded["analyzed"][1]["status"], "pending", "{expanded}");
    assert_eq!(analysis_job_count(&db), 2, "exactly one new durable job");
    let new_terminal = wait_terminal(&app, new_id).await;
    assert_eq!(new_terminal["status"], "completed", "{new_terminal}");
    let new_record = new_terminal["record_id"].as_i64().unwrap();
    assert_ne!(
        new_record, first_record,
        "the new pick saves its own history"
    );
    assert_eq!(
        analysis_history_count(&db),
        2,
        "exactly one new history row"
    );

    let (status, repeated) = analyze_top(&app, &run_id, expanded_request).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(task_ids_by_code(&repeated), expanded_ids, "{repeated}");
    for (id, record_id) in [(first_id, first_record), (new_id, new_record)] {
        let terminal = wait_terminal(&app, id).await;
        assert_eq!(terminal["status"], "completed", "{terminal}");
        assert_eq!(terminal["record_id"], record_id, "{terminal}");
    }
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(analysis_job_count(&db), 2, "repeat must not add jobs");
    assert_eq!(
        analysis_history_count(&db),
        2,
        "repeat must not add history"
    );
}

#[tokio::test]
async fn legacy_screening_pending_job_is_interrupted_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.sqlite");
    let legacy_id = "legacy-screening-pending";
    {
        let db = Database::open(&path).unwrap();
        db.migrate().unwrap();
        let payload = json!({
            "task_id": legacy_id,
            "stock_code": "600001",
            "stock_name": "Alpha",
            "report_type": "detailed",
            "run_id": "legacy-run",
            "query_source": "screening"
        });
        let encoded = payload.to_string().replace('\'', "''");
        db.connection()
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO dsa_jobs(id, kind, state, attempts, payload, created_at, updated_at) \
                 VALUES ('{legacy_id}', 'analysis', 'pending', 0, '{encoded}', 1, 1)"
            ))
            .unwrap();
    }

    let db = Arc::new(Database::open(&path).unwrap());
    let app = build_app(db.clone(), true, true, None);
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/status/{legacy_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["status"], "failed",
        "legacy orphan screening job must be reconciled on restart: {body}"
    );
    assert_eq!(body["error_code"], "interrupted", "{body}");
    assert_eq!(job_state(&db, legacy_id), "failed");
    assert_eq!(analysis_history_count(&db), 0, "{body}");
}

// Catches recovery that handles only legacy rows, replays active rows, or
// accidentally rewrites terminal/unrelated jobs on a file-backed restart.
#[tokio::test]
async fn screening_restart_interrupts_new_active_rows_and_preserves_terminal_and_unrelated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.sqlite");
    let fixtures = [
        ("new-pending", "analysis", "pending", "screening_analysis"),
        ("new-running", "analysis", "running", "screening_analysis"),
        (
            "new-completed",
            "analysis",
            "completed",
            "screening_analysis",
        ),
        ("new-failed", "analysis", "failed", "screening_analysis"),
        ("new-timeout", "analysis", "timed_out", "screening_analysis"),
        (
            "new-cancelled",
            "analysis",
            "cancelled",
            "screening_analysis",
        ),
        ("unrelated", "analysis", "running", "other"),
        ("unrelated-kind", "other", "pending", "screening_analysis"),
    ];
    let mut originals = BTreeMap::new();
    {
        let db = Database::open(&path).unwrap();
        db.migrate().unwrap();
        for (id, kind, state, task_type) in fixtures {
            let payload = json!({
                "task_id": id, "task_type": task_type, "query_source": "screening",
                "run_id": "fixture-run", "stock_code": "600001", "report_type": "brief",
                "status": state, "record_id": 42, "error_code": "original", "report": {"saved": true}
            });
            db.connection().unwrap().execute(
                "INSERT INTO dsa_jobs(id, kind, state, attempts, payload, created_at, updated_at) VALUES (?1, ?2, ?3, 0, ?4, 1, 1)",
                (id, kind, state, payload.to_string()),
            ).unwrap();
            originals.insert(id, payload);
        }
    }
    let db = Arc::new(Database::open(&path).unwrap());
    let app = build_app(db.clone(), true, true, None);
    for id in ["new-pending", "new-running"] {
        let (status, body) =
            call(&app, "GET", &format!("/api/v1/analysis/status/{id}"), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "failed", "{body}");
        assert_eq!(body["error_code"], "interrupted", "{body}");
        assert_eq!(job_state(&db, id), "failed");
    }
    for (id, _, state, _) in fixtures.into_iter().skip(2) {
        let stored: (String, String, i64) = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT state, payload, updated_at FROM dsa_jobs WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(stored.0, state, "{id}");
        assert_eq!(
            serde_json::from_str::<Value>(&stored.1).unwrap(),
            originals[id],
            "{id}"
        );
        assert_eq!(stored.2, 1, "untouched job timestamp: {id}");
    }
    assert_eq!(analysis_history_count(&db), 0, "recovery must not replay");
}

// Catches stock-only dedupe and hardcoded detailed execution: report types are
// independently keyed and forwarded all the way into real saved history.
#[tokio::test]
async fn report_types_have_distinct_stable_tasks_and_forward_to_saved_history() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, picks) = create_run(&app).await;
    let mut ids = BTreeMap::new();
    for report_type in ["simple", "detailed", "full", "brief"] {
        let request = json!({"top_n": 1, "report_type": report_type});
        let (status, accepted) = analyze_top(&app, &run_id, request.clone()).await;
        assert_eq!(status, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["analyzed"][0]["status"], "pending");
        let id = accepted["analyzed"][0]["task_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            !ids.values().any(|previous| previous == &id),
            "report types must not share task IDs"
        );
        let terminal = wait_terminal(&app, &id).await;
        assert_eq!(terminal["status"], "completed", "{terminal}");
        let record_id = terminal["record_id"].as_i64().unwrap();
        let (status, history) =
            call(&app, "GET", &format!("/api/v1/history/{record_id}"), None).await;
        assert_eq!(status, StatusCode::OK, "{history}");
        assert_eq!(history["meta"]["stock_code"], picks[0].0, "{history}");
        assert_eq!(history["meta"]["report_type"], report_type, "{history}");
        let (status, repeated) = analyze_top(&app, &run_id, request).await;
        assert_eq!(status, StatusCode::OK, "{repeated}");
        assert_eq!(repeated["analyzed"][0]["task_id"], id, "{repeated}");
        assert_eq!(repeated["analyzed"][0]["status"], "completed", "{repeated}");
        ids.insert(report_type, id);
    }
    assert_eq!(analysis_job_count(&db), 4);
    assert_eq!(analysis_history_count(&db), 4);
}

#[tokio::test]
async fn analyze_top_insert_failure_leaves_no_pending_rows_or_history() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, _) = create_run(&app).await;
    db.connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_second_analysis_insert BEFORE INSERT ON dsa_jobs \
             WHEN NEW.kind = 'analysis' \
             AND (SELECT count(*) FROM dsa_jobs WHERE kind = 'analysis') >= 1 \
             BEGIN SELECT RAISE(FAIL, 'injected batch insert failure'); END;",
        )
        .unwrap();

    let body = json!({"top_n": 2, "report_type": "detailed"});
    let (status, failed) = analyze_top(&app, &run_id, body.clone()).await;
    assert!(
        status.is_server_error(),
        "storage failure must not acknowledge success: {status} {failed}"
    );
    assert_eq!(
        analysis_job_count(&db),
        0,
        "mid-batch insert failure must leave no pending rows: {failed}"
    );
    assert_eq!(analysis_history_count(&db), 0);

    db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_second_analysis_insert")
        .unwrap();
    let (status, retried) = analyze_top(&app, &run_id, body).await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    let ids = task_ids_by_code(&retried);
    assert_eq!(ids.len(), 2, "{retried}");
    for id in ids.values() {
        let terminal = wait_terminal(&app, id).await;
        assert_eq!(terminal["status"], "completed", "{terminal}");
    }
    assert_eq!(analysis_job_count(&db), 2);
    assert_eq!(analysis_history_count(&db), 2);
}

#[tokio::test]
async fn analyze_top_without_analysis_service_is_unavailable() {
    let db = in_memory_db();
    let app = build_app(db.clone(), false, true, None);
    let (run_id, _) = create_run(&app).await;

    let (status, body) = analyze_top(
        &app,
        &run_id,
        json!({"top_n": 2, "report_type": "detailed"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "missing analysis support must be explicit: {status} {body}"
    );
    assert_eq!(
        analysis_job_count(&db),
        0,
        "unavailable analyze-top must not persist pending rows: {body}"
    );
    assert_eq!(analysis_history_count(&db), 0);
}

#[tokio::test]
async fn analyze_top_pipeline_failure_is_queryable_failed_terminal() {
    let db = in_memory_db();
    let app = build_app(db.clone(), true, true, None);
    let (run_id, _) = create_run(&app).await;
    db.connection()
        .unwrap()
        .execute_batch("DROP TABLE stock_daily")
        .unwrap();

    let (status, accepted) = analyze_top(
        &app,
        &run_id,
        json!({"top_n": 1, "report_type": "detailed"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let task_id = accepted["analyzed"][0]["task_id"]
        .as_str()
        .expect("task_id")
        .to_owned();
    let terminal = wait_terminal(&app, &task_id).await;
    assert_eq!(terminal["status"], "failed", "{terminal}");
    assert_eq!(terminal["error_code"], "execution_failed", "{terminal}");
    assert!(
        terminal["error"]
            .as_str()
            .is_some_and(|message| message.contains("stock_daily")),
        "pipeline error must be queryable: {terminal}"
    );
    assert!(terminal["record_id"].is_null(), "{terminal}");
    assert_eq!(job_state(&db, &task_id), "failed");
    assert_eq!(analysis_history_count(&db), 0);

    let (status, again) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/status/{task_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["status"], "failed", "{again}");
    assert_eq!(again["error_code"], "execution_failed", "{again}");
    assert_eq!(job_state(&db, &task_id), "failed");
}

struct Release(Arc<(Mutex<bool>, Condvar)>);
impl Drop for Release {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}

struct HeldProvider {
    gate: Arc<(Mutex<bool>, Condvar)>,
    started: Arc<tokio::sync::Notify>,
}

impl llm_core::LlmProvider for HeldProvider {
    fn descriptor(&self) -> llm_core::ProviderDescriptor {
        llm_core::ProviderDescriptor {
            id: "fixture".into(),
            plugin_id: "fixture".into(),
            display_name: "fixture".into(),
            protocol: "fixture".into(),
            enabled: true,
            configured: true,
            models: vec![llm_core::ModelDescriptor {
                id: "fixture-model".into(),
                provider: "fixture".into(),
                display_name: "fixture".into(),
                context_window: None,
            }],
            default_model: "fixture-model".into(),
            base_url: String::new(),
        }
    }

    fn chat(
        &self,
        _: &llm_core::ChatRequest,
    ) -> Result<llm_core::ChatResponse, llm_core::LlmError> {
        self.started.notify_one();
        let mut released = self.gate.0.lock().unwrap();
        while !*released {
            released = self.gate.1.wait(released).unwrap();
        }
        Ok(llm_core::ChatResponse {
            content: "fixture narrative".into(),
            model: "fixture-model".into(),
            provider: "fixture".into(),
            usage: Default::default(),
            finish_reason: None,
            latency_ms: 0,
        })
    }
}

fn hold_provider() -> (Release, Arc<tokio::sync::Notify>, llm_core::LlmRegistry) {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let registry = llm_core::LlmRegistry::default();
    registry.register(Arc::new(HeldProvider {
        gate: gate.clone(),
        started: started.clone(),
    }));
    (Release(gate), started, registry)
}

async fn started_waiting(started: &tokio::sync::Notify) -> bool {
    use std::future::Future;
    use std::task::{Context, Poll};
    let mut future = Box::pin(started.notified());
    let waker = std::task::Waker::noop();
    matches!(
        future.as_mut().poll(&mut Context::from_waker(waker)),
        Poll::Ready(_)
    )
}

#[tokio::test(start_paused = true)]
async fn analyze_top_timeout_is_terminal_and_not_overwritten() {
    let db = in_memory_db();
    let (release, started, registry) = hold_provider();
    let app = build_app(db.clone(), true, true, Some(registry));
    let (run_id, _) = create_run(&app).await;

    let (status, accepted) = analyze_top(
        &app,
        &run_id,
        json!({"top_n": 1, "report_type": "detailed"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let task_id = accepted["analyzed"][0]["task_id"]
        .as_str()
        .expect("task_id")
        .to_owned();

    // Do not advance paused time while the blocking provider starts.
    let dispatch_deadline = Instant::now() + Duration::from_secs(3);
    while !started_waiting(&started).await {
        if Instant::now() >= dispatch_deadline {
            let (_, last) = call(
                &app,
                "GET",
                &format!("/api/v1/analysis/status/{task_id}"),
                None,
            )
            .await;
            panic!("screening analyze-top never dispatched the provider; last status: {last}");
        }
        tokio::task::yield_now().await;
    }

    tokio::time::advance(Duration::from_secs(31)).await;
    let terminal = wait_terminal(&app, &task_id).await;
    assert_eq!(terminal["status"], "failed", "{terminal}");
    assert_eq!(terminal["error_code"], "timed_out", "{terminal}");
    assert_eq!(job_state(&db, &task_id), "timed_out");

    // Release the late blocking provider; terminal timeout must stay immutable.
    drop(release);
    std::thread::sleep(Duration::from_millis(50));
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    let (status, after) = call(
        &app,
        "GET",
        &format!("/api/v1/analysis/status/{task_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["status"], "failed", "{after}");
    assert_eq!(after["error_code"], "timed_out", "{after}");
    assert_eq!(job_state(&db, &task_id), "timed_out");
    assert_eq!(analysis_history_count(&db), 0);
}
