use super::*;
use axum::response::IntoResponse;
use dsa_service_storage::Database;
use http_body_util::BodyExt;
use std::sync::{Condvar, Mutex};

#[tokio::test]
async fn async_acceptance_returns_202_before_blocked_provider_finishes() {
    let (state, db, _) = fixture();
    let (release, started) = hold_provider(&state);
    let mut request = tokio::spawn(async move {
        analyze(
            State(state),
            Bytes::from_static(br#"{"stock_code":"600519","async_mode":true}"#),
        )
        .await
        .map(IntoResponse::into_response)
    });
    started.notified().await;
    let response = tokio::time::timeout(Duration::from_millis(200), &mut request).await;
    drop(release);
    assert!(
        response.is_ok(),
        "async acceptance waited for blocked execution"
    );
    assert_eq!(
        response.unwrap().unwrap().unwrap().status(),
        StatusCode::ACCEPTED
    );
    assert!(row_exists(&db), "202 requires durable acceptance");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_async_duplicates_are_rejected_atomically() {
    let (state, db, _) = fixture();
    let (release, _) = hold_provider(&state);
    let barrier = Arc::new(tokio::sync::Barrier::new(3));
    let requests: Vec<_> = (0..2)
        .map(|_| {
            let state = state.clone();
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                analyze(
                    State(state),
                    Bytes::from_static(br#"{"stock_code":"SH.600519","async_mode":true}"#),
                )
                .await
            })
        })
        .collect();
    barrier.wait().await;
    let responses = tokio::time::timeout(Duration::from_millis(200), async {
        let mut requests = requests.into_iter();
        (
            requests.next().unwrap().await.unwrap(),
            requests.next().unwrap().await.unwrap(),
        )
    })
    .await;
    drop(release);
    assert!(
        responses.is_ok(),
        "async duplicate admission blocked on execution"
    );
    let (one, two) = responses.unwrap();
    let mut statuses = [
        one.map(IntoResponse::into_response).unwrap().status(),
        two.map(IntoResponse::into_response).unwrap().status(),
    ];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::ACCEPTED, StatusCode::CONFLICT]);
    assert_eq!(
        db.connection()
            .unwrap()
            .query_row("SELECT count(*) FROM dsa_jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn review_admission_lock_cannot_be_bypassed_by_sync_flag() {
    let (state, _, _) = fixture();
    let (release, started) = hold_provider(&state);
    let accepted = market_review(State(state.clone()), Bytes::from_static(br#"{}"#))
        .await
        .unwrap();
    assert_eq!(accepted.0, StatusCode::ACCEPTED);
    started.notified().await;
    let second = tokio::time::timeout(
        Duration::from_millis(200),
        market_review(State(state), Bytes::from_static(br#"{"async_mode":false}"#)),
    )
    .await;
    drop(release);
    assert!(
        second.is_ok(),
        "review lock was bypassed and request waited for another execution"
    );
    assert_eq!(
        second.unwrap().unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
}

#[test]
fn upstream_symbol_forms_normalize_without_collapsing_index_identity() {
    for (raw, expected) in [
        ("SH.600519", "600519"),
        ("1810.HK", "HK01810"),
        ("7203.T", "7203.T"),
        ("005930.KS", "005930.KS"),
        ("2330.TW", "2330.TW"),
        ("BHP.AX", "BHP.AX"),
        ("usAAPL", "AAPL"),
        ("SH000001", "sh000001"),
        ("000001", "000001"),
        ("000300.CSI", "sh000300"),
    ] {
        assert_eq!(
            normalize_analysis_symbol(raw).as_deref(),
            Some(expected),
            "{raw}"
        );
    }
    assert!(normalize_analysis_symbol("csi000300").is_none());
}

#[test]
fn malformed_nonstring_batch_entries_are_not_silently_discarded() {
    let body = Bytes::from_static(br#"{"stock_codes":["600519",42,null,{}],"async_mode":true}"#);
    let parsed = parse_analyze_body(&body).unwrap();
    assert_eq!(parsed.rejected.len(), 3);
}

#[tokio::test]
async fn malformed_symbols_are_explicitly_rejected() {
    let (state, _, _) = fixture();
    let response = analyze(
        State(state),
        Bytes::from_static(br#"{"stock_code":"bad!!!","async_mode":true}"#),
    )
    .await;
    assert_eq!(
        response
            .map(IntoResponse::into_response)
            .unwrap_or_else(IntoResponse::into_response)
            .status(),
        StatusCode::BAD_REQUEST
    );
}

#[test]
fn batch_bound_counts_raw_tokens_without_silent_truncation() {
    for count in [21, 50] {
        let codes: Vec<_> = (0..count).map(|n| format!("{:06}", 600000 + n)).collect();
        let body = Bytes::from(json!({"stock_codes": codes, "async_mode": true}).to_string());
        assert_eq!(
            parse_analyze_body(&body).unwrap().codes.len(),
            count,
            "input was silently truncated"
        );
    }
    let body =
        Bytes::from(json!({"stock_codes": vec!["600519"; 51], "async_mode": true}).to_string());
    assert!(
        parse_analyze_body(&body).is_err(),
        "raw duplicates must count toward max50"
    );
}

#[tokio::test]
async fn stream_observes_jobs_created_after_connection() {
    let (state, _, _) = fixture();
    let mut body = tasks_stream(State(state.clone()))
        .await
        .unwrap()
        .into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(!first.is_empty());
    let Json(completed) = invoke(state, "analysis").await.unwrap();
    let mut events = String::new();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !events.contains("event: task_completed") {
            let later = body.frame().await;
            assert!(
                later.is_some(),
                "SSE closed after initial snapshot instead of delivering later lifecycle"
            );
            let data = later.unwrap().unwrap().into_data().unwrap();
            events.push_str(&String::from_utf8_lossy(&data));
        }
    })
    .await
    .unwrap();
    for event in [
        "task_created",
        "task_started",
        "task_progress",
        "task_completed",
    ] {
        assert!(
            events.contains(&format!("event: {event}")),
            "missing {event}"
        );
    }
    assert!(events.contains(completed["task_id"].as_str().unwrap()));
    assert!(events.contains("\"progress\":100"));
}

fn fixture() -> (Arc<ApiState>, Arc<Database>, JobQueue) {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let host = Arc::new(dsa_plugin_host::PluginHost::new());
    host.register(Box::new(analysis_core::AnalysisCore::new(db.clone())))
        .unwrap();
    let queue = JobQueue::default();
    let state = ApiState::new(
        host,
        Arc::new(std::sync::RwLock::new(dsa_ui_api::UiRegistry::default())),
        Arc::new(dsa_service_api::AuthState::disabled()),
        Arc::new(dsa_service_api::DesktopProof::disabled()),
    )
    .with_extension(AnalysisService::new(db.clone()))
    .with_extension(queue.clone());
    (Arc::new(state), db, queue)
}

fn adapter(db: Arc<Database>) -> Arc<ApiState> {
    let host = Arc::new(dsa_plugin_host::PluginHost::new());
    host.register(Box::new(analysis_core::AnalysisCore::new(db.clone())))
        .unwrap();
    Arc::new(
        ApiState::new(
            host,
            Arc::new(std::sync::RwLock::new(dsa_ui_api::UiRegistry::default())),
            Arc::new(dsa_service_api::AuthState::disabled()),
            Arc::new(dsa_service_api::DesktopProof::disabled()),
        )
        .with_extension(AnalysisService::new(db)),
    )
}

#[tokio::test]
async fn second_adapter_does_not_recover_live_work() {
    let (state, db, queue) = fixture();
    let (release, started) = hold_provider(&state);
    let request = tokio::spawn({
        let state = state.clone();
        async move { invoke(state, "analysis").await }
    });
    started.notified().await;
    let (id, _, _) = row(&db);
    readers(adapter(db.clone()), &id, "running").await;
    // List and SSE must also be safe as an adapter's very first operation.
    let Json(list) = list_tasks(State(adapter(db.clone())), Query(TaskListQuery::default()))
        .await
        .unwrap();
    assert_eq!(list["tasks"][0]["status"], "running");
    let stream = tasks_stream(State(adapter(db.clone())))
        .await
        .unwrap()
        .into_body()
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    assert!(
        std::str::from_utf8(&stream)
            .unwrap()
            .contains("\"status\":\"running\"")
    );
    assert_eq!(
        queue.get(&id).unwrap().state,
        dsa_service_jobs::JobState::Running
    );
    drop(release);
    assert!(request.await.unwrap().is_ok());
}

#[tokio::test]
async fn second_adapter_reconciles_shared_pending_writes() {
    let (state, db, _) = fixture();
    db.connection().unwrap().execute_batch("CREATE TRIGGER reject_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'completed' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
    assert!(invoke(state, "analysis").await.is_err());
    let (id, _, _) = row(&db);
    let second = adapter(db.clone());
    let result = task_status(State(second.clone()), Path(id.clone())).await;
    assert_eq!(
        result.unwrap_err().into_response().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        list_tasks(State(adapter(db.clone())), Query(TaskListQuery::default()))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        tasks_stream(State(adapter(db.clone())))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_terminal")
        .unwrap();
    readers(second, &id, "completed").await;
}

#[test]
fn concurrent_first_initialization_shares_queue_ownership() {
    let (state, _, _) = fixture();
    let barrier = Arc::new(std::sync::Barrier::new(9));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let state = state.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                job_runtime(&state).unwrap()
            })
        })
        .collect();
    barrier.wait();
    let runtimes: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    for runtime in &runtimes {
        assert!(Arc::ptr_eq(runtime, &runtimes[0]));
    }
}

#[tokio::test]
async fn suppressed_recovery_is_unavailable_and_retryable() {
    let (state, db, _) = fixture();
    insert_job(
        &db,
        "abandoned",
        "analysis",
        "running",
        &json!({"task_type":"analysis"}),
    )
    .unwrap();
    db.connection().unwrap().execute_batch("CREATE TRIGGER ignore_recovery BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'failed' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let response = task_status(State(state.clone()), Path("abandoned".into())).await;
    assert_eq!(
        response.unwrap_err().into_response().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(load_job(&db, "abandoned").unwrap().unwrap().1, "running");
    db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER ignore_recovery")
        .unwrap();
    readers(state, "abandoned", "failed").await;
    assert_eq!(row(&db).2["error_code"], "interrupted");
}

#[test]
fn suppressed_partial_recovery_rolls_back_and_preserves_unrelated_rows() {
    let (state, db, _) = fixture();
    for (id, task_type, status) in [
        ("a", "analysis", "pending"),
        ("b", "analysis", "running"),
        ("done", "analysis", "completed"),
        ("other", "other", "running"),
    ] {
        insert_job(&db, id, "analysis", status, &json!({"task_type":task_type})).unwrap();
    }
    db.connection().unwrap().execute_batch("CREATE TRIGGER ignore_recovery BEFORE UPDATE ON dsa_jobs WHEN OLD.id = 'b' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(job_runtime(&state).is_err());
    for (id, expected) in [
        ("a", "pending"),
        ("b", "running"),
        ("done", "completed"),
        ("other", "running"),
    ] {
        assert_eq!(load_job(&db, id).unwrap().unwrap().1, expected);
    }
    db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER ignore_recovery")
        .unwrap();
    assert!(job_runtime(&state).is_ok());
    for id in ["a", "b"] {
        assert_eq!(load_job(&db, id).unwrap().unwrap().1, "failed");
    }
    assert_eq!(load_job(&db, "done").unwrap().unwrap().1, "completed");
    assert_eq!(load_job(&db, "other").unwrap().unwrap().1, "running");
}

#[tokio::test]
async fn all_status_aliases_reconcile_cross_adapter_terminal_writes() {
    use tower::ServiceExt;
    let (state, db, _) = fixture();
    db.connection().unwrap().execute_batch("CREATE TRIGGER reject_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'completed' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
    assert!(invoke(state, "analysis").await.is_err());
    let (id, _, _) = row(&db);
    let app = routes().with_state(adapter(db.clone()));
    for prefix in [
        "/api/v1/analysis/status/",
        "/api/v1/market-sentiment/tasks/",
    ] {
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!("{prefix}{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_terminal")
        .unwrap();
    for prefix in [
        "/api/v1/analysis/status/",
        "/api/v1/market-sentiment/tasks/",
    ] {
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!("{prefix}{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["status"], "completed");
    }
}

#[tokio::test]
async fn cancellation_before_common_runner_panic_keeps_durable_outcome() {
    for kind in ["analysis", "market_review"] {
        let (state, db, queue) = fixture();
        let runtime = job_runtime(&state).unwrap();
        let cancel = queue.clone();
        assert!(
            runtime
                .execute(kind, json!({"task_type":kind}), move || {
                    let id = cancel.list()[0].id.clone();
                    cancel.cancel(&id).unwrap();
                    panic!("construction panic after cancellation");
                })
                .await
                .is_err()
        );
        let (id, stored, payload) = row(&db);
        assert_eq!(
            queue.get(&id).unwrap().state,
            dsa_service_jobs::JobState::Cancelled
        );
        assert_eq!(stored, "cancelled");
        assert_eq!(payload["error_code"], "cancelled");
        readers(state, &id, "cancelled").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retained_success_without_result_is_unavailable_for_both_sync_runners() {
    use tower::ServiceExt;
    for (kind, uri, body) in [
        (
            "analysis",
            "/api/v1/analysis/analyze",
            r#"{"stock_code":"600519"}"#,
        ),
        (
            "market_review",
            "/api/v1/analysis/market-review",
            r#"{"async_mode":false}"#,
        ),
    ] {
        let (state, db, queue) = fixture();
        job_runtime(&state).unwrap();
        let app = routes().with_state(state.clone());
        // Pause acceptance after enqueue, so a different queue runner wins
        // without executing analysis or producing an analysis result.
        let conn = db.connection().unwrap();
        let runner_state = state.clone();
        let request = tokio::spawn(async move {
            if kind == "market_review" {
                return market_review_sync(State(runner_state), Bytes::from_static(b"{}"))
                    .await
                    .map(IntoResponse::into_response)
                    .unwrap_or_else(IntoResponse::into_response);
            }
            app.oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap()
        });
        let id = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(job) = queue.list().first() {
                    break job.id.clone();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        queue
            .run(&id, 1, Duration::from_secs(1), |_, _| {
                Box::pin(async { Ok(()) })
            })
            .await
            .unwrap();
        drop(conn);
        let response = request.await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE, "{kind}");
        assert_eq!(
            queue.get(&id).unwrap().state,
            dsa_service_jobs::JobState::Succeeded
        );
        assert_ne!(load_job(&db, &id).unwrap().unwrap().1, "completed");
        assert_eq!(
            db.connection()
                .unwrap()
                .query_row("SELECT count(*) FROM analysis_history", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            task_status(State(state), Path(id))
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}

async fn invoke(state: Arc<ApiState>, kind: &str) -> Result<Json<Value>, ApiError> {
    if kind == "analysis" {
        analyze(
            State(state),
            Bytes::from_static(br#"{"stock_code":"600519"}"#),
        )
        .await
        .map(|(_, json)| json)
    } else {
        market_review_sync(State(state), Bytes::from_static(br#"{}"#)).await
    }
}

// Exercise the shared synchronous supervisor for review lifecycle regressions;
// the public review endpoint is intentionally always background acceptance.
async fn market_review_sync(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let request = parse_market_review_body(&body)?;
    let registry = llm_registry(&state);
    job_runtime(&state)?
        .execute(
            "market_review",
            json!({"task_type":"market_review","status":"pending"}),
            move || {
                Box::pin(execute_market_review(
                    service.clone(),
                    registry.clone(),
                    request.clone(),
                ))
            },
        )
        .await
        .map(Json)
}

fn row(db: &Database) -> (String, String, Value) {
    let conn = db.connection().unwrap();
    conn.query_row(
        "SELECT id, state, payload FROM dsa_jobs ORDER BY created_at DESC LIMIT 1",
        [],
        |r| {
            let payload: String = r.get(2)?;
            Ok((
                r.get(0)?,
                r.get(1)?,
                serde_json::from_str(&payload).unwrap(),
            ))
        },
    )
    .unwrap()
}

async fn readers(state: Arc<ApiState>, id: &str, expected: &str) {
    let Json(status) = task_status(State(state.clone()), Path(id.into()))
        .await
        .unwrap();
    let Json(flow) = task_flow(State(state.clone()), Path(id.into()))
        .await
        .unwrap();
    let Json(list) = list_tasks(State(state.clone()), Query(TaskListQuery::default()))
        .await
        .unwrap();
    let stream = tasks_stream(State(state))
        .await
        .unwrap()
        .into_body()
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    let first = std::str::from_utf8(&stream)
        .unwrap()
        .split("\n\n")
        .find(|event| event.starts_with("data: "))
        .unwrap()
        .strip_prefix("data: ")
        .unwrap();
    let stream: Value = serde_json::from_str(first).unwrap();
    assert_eq!(status["status"], expected);
    assert_eq!(flow["status"], expected);
    assert_eq!(list["tasks"][0]["status"], expected);
    assert_eq!(stream["tasks"][0]["status"], expected);
}

#[tokio::test]
async fn rejected_terminal_write_never_returns_false_completion_or_stale_read() {
    for kind in ["market_review", "analysis"] {
        let (state, db, _) = fixture();
        db.connection().unwrap().execute_batch(
            "CREATE TRIGGER reject_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'completed' BEGIN SELECT RAISE(FAIL, 'terminal fixture'); END;"
        ).unwrap();
        let response = invoke(state.clone(), kind).await;
        assert!(
            response.is_err(),
            "{kind}: rejected completion must not return completed"
        );
        assert_eq!(
            response.unwrap_err().into_response().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let (id, stored, _) = row(&db);
        assert_eq!(stored, "running");
        assert_eq!(
            task_status(State(state.clone()), Path(id.clone()))
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            task_flow(State(state.clone()), Path(id.clone()))
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            list_tasks(State(state.clone()), Query(TaskListQuery::default()))
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            tasks_stream(State(state.clone()))
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        db.connection()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_terminal")
            .unwrap();
        readers(state.clone(), &id, "completed").await;
        let (_, stored, payload) = row(&db);
        assert_eq!(stored, "completed");
        assert!(payload["record_id"].is_i64());
        assert_eq!(
            db.connection()
                .unwrap()
                .query_row("SELECT count(*) FROM analysis_history", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

#[tokio::test]
async fn silently_ignored_write_is_not_reported_as_durable_completion() {
    for kind in ["analysis", "market_review"] {
        let (state, db, _) = fixture();
        db.connection().unwrap().execute_batch(
            "CREATE TRIGGER ignore_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'completed' BEGIN SELECT RAISE(IGNORE); END;"
        ).unwrap();
        let response = invoke(state.clone(), kind).await;
        assert!(
            response.is_err(),
            "zero updated rows is not durable completion"
        );
        assert_eq!(
            response.unwrap_err().into_response().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let (id, _, _) = row(&db);
        assert!(
            task_status(State(state.clone()), Path(id.clone()))
                .await
                .is_err()
        );
        db.connection()
            .unwrap()
            .execute_batch("DROP TRIGGER ignore_terminal")
            .unwrap();
        readers(state, &id, "completed").await;
    }
}

#[tokio::test]
async fn rejected_running_write_never_dispatches_analysis_side_effects() {
    for kind in ["market_review", "analysis"] {
        let (state, db, queue) = fixture();
        db.connection().unwrap().execute_batch(
            "CREATE TRIGGER reject_running BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'running' BEGIN SELECT RAISE(FAIL, 'running fixture'); END;"
        ).unwrap();
        assert!(
            invoke(state.clone(), kind).await.is_err(),
            "{kind}: running write is required before dispatch"
        );
        let (id, stored, payload) = row(&db);
        assert_eq!(stored, "failed");
        assert_eq!(payload["error_code"], "state_persistence_failed");
        assert_eq!(
            queue.get(&id).unwrap().state,
            dsa_service_jobs::JobState::Failed
        );
        assert_eq!(
            db.connection()
                .unwrap()
                .query_row("SELECT count(*) FROM analysis_history", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        readers(state, &id, "failed").await;
    }
}

#[tokio::test]
async fn rejected_insert_cancels_phantom_queue_entry() {
    for kind in ["market_review", "analysis"] {
        let (state, db, queue) = fixture();
        db.connection().unwrap().execute_batch("CREATE TRIGGER reject_insert BEFORE INSERT ON dsa_jobs BEGIN SELECT RAISE(FAIL, 'insert fixture'); END;").unwrap();
        assert!(invoke(state, kind).await.is_err());
        assert_eq!(queue.list().len(), 1);
        assert_eq!(queue.list()[0].state, dsa_service_jobs::JobState::Cancelled);
    }
}

#[tokio::test]
async fn silently_ignored_insert_never_acknowledges_or_dispatches() {
    for kind in ["analysis", "market_review"] {
        let (state, db, queue) = fixture();
        db.connection().unwrap().execute_batch("CREATE TRIGGER ignore_insert BEFORE INSERT ON dsa_jobs BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(
            invoke(state, kind).await.is_err(),
            "missing inserted row must not be acknowledged"
        );
        assert_eq!(queue.list()[0].state, dsa_service_jobs::JobState::Cancelled);
        assert_eq!(
            db.connection()
                .unwrap()
                .query_row("SELECT count(*) FROM analysis_history", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn rejected_failure_write_is_reconciled_before_status_is_read() {
    for kind in ["market_review", "analysis"] {
        let (state, db, _) = fixture();
        db.connection().unwrap().execute_batch("DROP TABLE analysis_history; CREATE TRIGGER reject_failed BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'failed' BEGIN SELECT RAISE(FAIL, 'failed fixture'); END;").unwrap();
        assert_eq!(
            invoke(state.clone(), kind)
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let (id, _, _) = row(&db);
        assert!(
            task_status(State(state.clone()), Path(id.clone()))
                .await
                .is_err()
        );
        db.connection()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_failed")
            .unwrap();
        readers(state, &id, "failed").await;
        assert_eq!(row(&db).2["error_code"], "execution_failed");
    }
}

#[tokio::test]
async fn sync_adapter_does_not_implicitly_enable_unattached_portfolio_executor() {
    let (state, _, _) = fixture();
    let Json(completed) = invoke(state.clone(), "analysis").await.unwrap();
    assert_eq!(completed["status"], "completed");
    let result = portfolio_jobs::submit_position_analysis(
        &state,
        portfolio_jobs::PortfolioAnalysisRequest {
            stock_code: "600519".into(),
            account_id: 7,
            analysis_phase: "auto".into(),
            force: false,
        },
    );
    assert!(
        result.is_err(),
        "sync fallback must not change explicit portfolio attachment gating"
    );
    assert_eq!(
        result.unwrap_err().into_response().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn common_runner_panics_are_terminal_for_both_sync_job_kinds() {
    for kind in ["analysis", "market_review"] {
        for during_construction in [false, true] {
            let (state, db, queue) = fixture();
            let runtime = job_runtime(&state).unwrap();
            assert!(
                runtime
                    .execute(
                        kind,
                        json!({"task_type":kind, "status":"pending"}),
                        move || {
                            assert!(!during_construction, "executor construction panic");
                            Box::pin(async {
                                panic!("executor poll panic");
                            })
                        }
                    )
                    .await
                    .is_err()
            );
            let (id, stored, payload) = row(&db);
            assert_eq!(stored, "failed");
            assert_eq!(payload["error_code"], "executor_panicked");
            assert_eq!(
                queue.get(&id).unwrap().state,
                dsa_service_jobs::JobState::Failed
            );
            readers(state, &id, "failed").await;
        }
    }
}

#[tokio::test]
async fn startup_recovers_only_owned_nonterminal_tasks_without_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.sqlite");
    {
        let db = Database::open(&path).unwrap();
        db.migrate().unwrap();
        for (id, kind, task_type, state) in [
            ("analysis-pending", "analysis", "analysis", "pending"),
            ("analysis-running", "analysis", "analysis", "running"),
            (
                "market-pending",
                "market_review",
                "market_review",
                "pending",
            ),
            (
                "market-running",
                "market_review",
                "market_review",
                "running",
            ),
            ("done", "analysis", "analysis", "completed"),
            ("unrelated", "analysis", "other", "running"),
            ("sentiment", "sentiment", "sentiment", "running"),
        ] {
            insert_job(
                &db,
                id,
                kind,
                state,
                &json!({"task_type": task_type, "status": state}),
            )
            .unwrap();
        }
    }
    let db = Arc::new(Database::open(&path).unwrap());
    let queue = JobQueue::default();
    let _runtime =
        portfolio_jobs::PortfolioAnalysisJobs::new(AnalysisService::new(db.clone()), queue.clone())
            .unwrap();
    for id in [
        "analysis-pending",
        "analysis-running",
        "market-pending",
        "market-running",
    ] {
        let (_, state, payload) = load_job(&db, id).unwrap().unwrap();
        assert_eq!(state, "failed");
        assert_eq!(payload["error_code"], "interrupted");
    }
    for (id, expected) in [
        ("done", "completed"),
        ("unrelated", "running"),
        ("sentiment", "running"),
    ] {
        assert_eq!(load_job(&db, id).unwrap().unwrap().1, expected);
    }
    // No dispatch is performed by recovery.
    assert!(queue.list().is_empty());
}

// Only the external, blocking provider is controlled. Pipeline, queue, SQLite,
// and HTTP handler logic remain real. Releasing in Drop prevents hung workers
// when an assertion fails while the provider is waiting.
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
fn hold_provider(state: &ApiState) -> (Release, Arc<tokio::sync::Notify>) {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let registry = LlmRegistry::default();
    registry.register(Arc::new(HeldProvider {
        gate: gate.clone(),
        started: started.clone(),
    }));
    state.extensions.insert(registry);
    (Release(gate), started)
}

#[tokio::test(start_paused = true)]
async fn handler_timeout_is_terminal_in_sqlite_and_all_readers() {
    for kind in ["market_review", "analysis"] {
        let (state, db, _) = fixture();
        let (release, started) = hold_provider(&state);
        let request = tokio::spawn({
            let state = state.clone();
            async move { invoke(state, kind).await }
        });
        // Avoid paused-time auto-advance while the blocking provider starts.
        while !row_exists(&db) {
            tokio::task::yield_now().await;
        }
        while !started_waiting(&started).await {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(31)).await;
        assert!(request.await.unwrap().is_err());
        drop(release);
        let (id, stored, payload) = row(&db);
        assert_eq!(
            stored, "timed_out",
            "{kind}: timeout must finalize outside timed future"
        );
        assert_eq!(payload["error_code"], "timed_out");
        readers(state, &id, "failed").await;
    }
}
fn row_exists(db: &Database) -> bool {
    db.connection()
        .unwrap()
        .query_row("SELECT count(*) FROM dsa_jobs", [], |r| r.get::<_, i64>(0))
        .unwrap()
        > 0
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

#[tokio::test]
async fn disconnect_does_not_strand_acknowledged_execution() {
    for kind in ["market_review", "analysis"] {
        let (state, db, _) = fixture();
        let (release, started) = hold_provider(&state);
        let request = tokio::spawn({
            let state = state.clone();
            async move { invoke(state, kind).await }
        });
        started.notified().await;
        let (id, _, _) = row(&db);
        readers(state.clone(), &id, "running").await;
        request.abort();
        let _ = request.await;
        drop(release);
        let result = tokio::time::timeout(Duration::from_millis(300), async {
            loop {
                let (_, stored, _) = row(&db);
                if !matches!(stored.as_str(), "pending" | "running") {
                    return stored;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            result.ok().as_deref(),
            Some("completed"),
            "{kind}: accepted work needs an independent finalizer"
        );
        readers(state, &id, "completed").await;
    }
}

#[tokio::test]
async fn handler_cancellation_is_persisted_not_left_running() {
    for kind in ["market_review", "analysis"] {
        let (state, db, queue) = fixture();
        let (release, started) = hold_provider(&state);
        let request = tokio::spawn({
            let state = state.clone();
            async move { invoke(state, kind).await }
        });
        started.notified().await;
        let (id, _, _) = row(&db);
        queue.cancel(&id).unwrap();
        assert!(request.await.unwrap().is_err());
        drop(release);
        assert_eq!(row(&db).1, "cancelled");
        readers(state, &id, "cancelled").await;
    }
}
