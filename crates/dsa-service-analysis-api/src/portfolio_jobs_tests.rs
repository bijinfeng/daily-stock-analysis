use super::*;
use dsa_service_storage::Database;
use std::sync::atomic::{AtomicUsize, Ordering};

fn runtime() -> PortfolioAnalysisJobs {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    PortfolioAnalysisJobs::new(AnalysisService::new(db), JobQueue::default()).unwrap()
}

fn state_for_runtime(runtime: &PortfolioAnalysisJobs) -> Arc<ApiState> {
    let host = Arc::new(dsa_plugin_host::PluginHost::new());
    host.register(Box::new(analysis_core::AnalysisCore::new(
        runtime.service.database().clone(),
    )))
    .unwrap();
    let state = ApiState::new(
        host,
        Arc::new(std::sync::RwLock::new(dsa_ui_api::UiRegistry::default())),
        Arc::new(dsa_service_api::AuthState::disabled()),
        Arc::new(dsa_service_api::DesktopProof::disabled()),
    );
    state.extensions.insert(runtime.service.clone());
    state.extensions.insert(runtime.clone());
    Arc::new(state)
}

fn request(phase: &str, force: bool) -> PortfolioAnalysisRequest {
    PortfolioAnalysisRequest {
        stock_code: "600519".into(),
        account_id: 7,
        analysis_phase: phase.into(),
        force,
    }
}

async fn terminal(runtime: &PortfolioAnalysisJobs, id: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (_, state, payload) = load_job(runtime.service.database(), id).unwrap().unwrap();
            if !matches!(state.as_str(), "pending" | "running") {
                return payload;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("durable task must become terminal")
}

#[tokio::test]
async fn successful_job_stores_real_history_and_remains_queryable() {
    let runtime = runtime();
    let accepted = runtime.submit(request("intraday", false), None).unwrap();
    let id = accepted["task_id"].as_str().unwrap();
    assert_eq!(accepted["trace_id"], id);
    assert_eq!(accepted["status"], "pending");
    // submit persists synchronously, before the spawned executor can be polled.
    let (_, state, payload) = load_job(runtime.service.database(), id).unwrap().unwrap();
    assert_eq!(state, "pending");
    assert_eq!(payload["portfolio_account_id"], 7);
    assert_eq!(payload["analysis_phase"], "intraday");
    let completed = terminal(&runtime, id).await;
    assert_eq!(completed["status"], "completed", "{completed}");
    let record_id = completed["record_id"].as_i64().unwrap();
    let report = runtime
        .service
        .detail(&record_id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(report).unwrap()["meta"]["stock_code"],
        "600519"
    );
    assert_eq!(completed["progress"], 100);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_duplicate_submissions_share_one_active_execution() {
    let mut runtime = runtime();
    let calls = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(tokio::sync::Notify::new());
    runtime.executor = Arc::new({
        let calls = calls.clone();
        let started = started.clone();
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            started.notify_one();
            Box::pin(std::future::pending())
        }
    });
    let runtime = Arc::new(runtime);
    let submissions = (0..8)
        .map(|_| {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.submit(request("intraday", false), None).unwrap() })
        })
        .collect::<Vec<_>>();
    let mut ids = std::collections::BTreeSet::new();
    for submission in submissions {
        ids.insert(
            submission.await.unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert_eq!(
        ids.len(),
        1,
        "equivalent active requests must be atomic/idempotent"
    );
    started.notified().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let id = ids.into_iter().next().unwrap();
    runtime.queue.cancel(&id).unwrap();
    assert_eq!(terminal(&runtime, &id).await["status"], "cancelled");
}

#[tokio::test]
async fn deduplication_separates_accounts_and_phases_but_reuses_active_force_requests() {
    let mut runtime = runtime();
    runtime.executor = Arc::new(|_, _, _| Box::pin(std::future::pending()));
    let first = runtime.submit(request("premarket", false), None).unwrap();
    let forced = runtime.submit(request("premarket", true), None).unwrap();
    assert_eq!(forced["task_id"], first["task_id"]);
    assert_eq!(forced["duplicate"], true);
    let phase = runtime.submit(request("postmarket", false), None).unwrap();
    let mut other_account = request("premarket", false);
    other_account.account_id = 8;
    let account = runtime.submit(other_account, None).unwrap();
    assert_ne!(phase["task_id"], first["task_id"]);
    assert_ne!(account["task_id"], first["task_id"]);
    for accepted in [first, phase, account] {
        let id = accepted["task_id"].as_str().unwrap();
        runtime.queue.cancel(id).unwrap();
        assert_eq!(terminal(&runtime, id).await["status"], "cancelled");
    }
}

#[tokio::test]
async fn force_and_phase_are_preserved_and_terminal_jobs_can_be_resubmitted() {
    let runtime = runtime();
    let first = runtime.submit(request("premarket", false), None).unwrap();
    let id = first["task_id"].as_str().unwrap();
    terminal(&runtime, id).await;
    let next = runtime.submit(request("premarket", true), None).unwrap();
    assert_ne!(next["task_id"], id);
    let result = terminal(&runtime, next["task_id"].as_str().unwrap()).await;
    assert_eq!(result["force"], true);
    assert_eq!(result["analysis_phase"], "premarket");
    assert_eq!(result["portfolio_account_id"], 7);
    // Cancelling a completed in-memory job must not rewrite the persisted result.
    runtime
        .queue
        .cancel(next["task_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        terminal(&runtime, next["task_id"].as_str().unwrap()).await["status"],
        "completed"
    );
}

#[tokio::test]
async fn execution_failure_and_panic_are_durable_terminal_errors() {
    for panic in [false, true] {
        let mut runtime = runtime();
        runtime.executor = Arc::new(move |_, _, _| {
            Box::pin(async move {
                if panic {
                    panic!("executor panic fixture");
                }
                Err("executor failed fixture".into())
            })
        });
        let accepted = runtime.submit(request("auto", false), None).unwrap();
        let result = terminal(&runtime, accepted["task_id"].as_str().unwrap()).await;
        assert_eq!(result["status"], "failed");
        let Json(queried) = task_status(
            State(state_for_runtime(&runtime)),
            Path(accepted["task_id"].as_str().unwrap().to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(queried["status"], "failed");
        assert!(queried["error"].as_str().unwrap().contains(if panic {
            "panic"
        } else {
            "executor failed fixture"
        }));
        assert!(result["error"].as_str().unwrap().contains(if panic {
            "panic"
        } else {
            "executor failed fixture"
        }));
        let count: i64 = runtime
            .service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM analysis_history", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[tokio::test]
async fn actual_pipeline_failure_is_a_queryable_failed_task() {
    let runtime = runtime();
    runtime
        .service
        .connection()
        .unwrap()
        .execute("DROP TABLE stock_daily", [])
        .unwrap();
    let accepted = runtime.submit(request("auto", false), None).unwrap();
    let result = terminal(&runtime, accepted["task_id"].as_str().unwrap()).await;
    assert_eq!(result["status"], "failed");
    assert!(result["error"].as_str().unwrap().contains("stock_daily"));
    assert!(result["record_id"].is_null());
}

#[tokio::test]
async fn timeout_is_persisted_and_never_overwritten_by_late_success() {
    let mut runtime = runtime();
    runtime.timeout = Duration::from_millis(10);
    let late = Arc::new(AtomicUsize::new(0));
    runtime.executor = Arc::new({
        let late = late.clone();
        move |_, _, _| {
            let late = late.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(60)).await;
                late.fetch_add(1, Ordering::SeqCst);
                Ok((vec![], vec![]))
            })
        }
    });
    let accepted = runtime.submit(request("auto", false), None).unwrap();
    let id = accepted["task_id"].as_str().unwrap();
    let result = terminal(&runtime, id).await;
    assert_eq!(result["status"], "failed");
    assert_eq!(result["error_code"], "timed_out");
    let Json(status) = task_status(State(state_for_runtime(&runtime)), Path(id.to_owned()))
        .await
        .unwrap();
    assert_eq!(status["status"], "failed");
    assert_eq!(
        status["error_code"], "timed_out",
        "timeout reason must be queryable over the existing status API"
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        late.load(Ordering::SeqCst),
        0,
        "timed-out future must be dropped"
    );
    assert_eq!(terminal(&runtime, id).await["error_code"], "timed_out");
}

#[tokio::test]
async fn queued_and_running_cancellation_are_persisted() {
    for running in [false, true] {
        let mut runtime = runtime();
        let started = Arc::new(tokio::sync::Notify::new());
        runtime.executor = Arc::new({
            let started = started.clone();
            move |_, _, _| {
                started.notify_one();
                Box::pin(std::future::pending())
            }
        });
        let accepted = runtime.submit(request("auto", false), None).unwrap();
        let id = accepted["task_id"].as_str().unwrap();
        if running {
            started.notified().await;
        }
        runtime.queue.cancel(id).unwrap();
        assert_eq!(terminal(&runtime, id).await["status"], "cancelled");
        let Json(queried) = task_status(State(state_for_runtime(&runtime)), Path(id.to_owned()))
            .await
            .unwrap();
        assert_eq!(queried["status"], "cancelled");
    }
}

#[tokio::test]
async fn reopening_database_fails_interrupted_jobs_without_replaying_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.sqlite");
    {
        let db = Database::open(&path).unwrap();
        db.migrate().unwrap();
        for (id, state) in [
            ("pending-job", "pending"),
            ("running-job", "running"),
            ("done-job", "completed"),
        ] {
            insert_job(
                &db,
                id,
                "analysis",
                state,
                &json!({
                    "task_type": "portfolio_analysis", "task_id": id, "status": state,
                    "portfolio_account_id": 7, "stock_codes": ["600519"],
                }),
            )
            .unwrap();
        }
        insert_job(
            &db,
            "other-job",
            "analysis",
            "running",
            &json!({"task_type": "analysis", "status": "running"}),
        )
        .unwrap();
    }
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime =
        PortfolioAnalysisJobs::new(AnalysisService::new(db), JobQueue::default()).unwrap();
    for id in ["pending-job", "running-job"] {
        let (_, state, payload) = load_job(runtime.service.database(), id).unwrap().unwrap();
        assert_eq!(state, "failed");
        assert_eq!(payload["error_code"], "interrupted");
        let Json(queried) = task_status(State(state_for_runtime(&runtime)), Path(id.to_owned()))
            .await
            .unwrap();
        assert_eq!(queried["status"], "failed");
        assert_eq!(queried["error_code"], "interrupted");
    }
    assert_eq!(
        load_job(runtime.service.database(), "done-job")
            .unwrap()
            .unwrap()
            .1,
        "completed"
    );
    assert_eq!(
        load_job(runtime.service.database(), "other-job")
            .unwrap()
            .unwrap()
            .1,
        "running"
    );
    assert!(
        runtime.queue.list().is_empty(),
        "no unsafe replay of interrupted work"
    );
}

#[tokio::test]
async fn failed_state_write_is_explicitly_unavailable_instead_of_permanently_pending() {
    use axum::response::IntoResponse;
    for rejected_state in ["running", "completed"] {
        let runtime = runtime();
        runtime
            .service
            .connection()
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER reject_job_update BEFORE UPDATE ON dsa_jobs \
             WHEN NEW.state = '{rejected_state}' BEGIN SELECT RAISE(FAIL, 'write fixture'); END;"
            ))
            .unwrap();
        let accepted = runtime.submit(request("auto", false), None).unwrap();
        let id = accepted["task_id"].as_str().unwrap();
        let state = state_for_runtime(&runtime);
        let response = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match task_status(State(state.clone()), Path(id.to_owned())).await {
                    Err(error) => break Err(error),
                    Ok(Json(body)) if body["status"] == "failed" => break Ok(body),
                    _ => tokio::task::yield_now().await,
                }
            }
        })
        .await
        .expect("storage failure must not leave the status API claiming pending/running forever");
        if rejected_state == "running" {
            let body = response.unwrap();
            assert_eq!(body["status"], "failed");
            assert_eq!(body["error_code"], "state_persistence_failed");
        } else {
            assert_eq!(
                response.unwrap_err().into_response().status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        runtime
            .service
            .connection()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_job_update")
            .unwrap();
        let Json(recovered) = task_status(State(state), Path(id.to_owned()))
            .await
            .unwrap();
        assert_eq!(
            recovered["status"],
            if rejected_state == "running" {
                "failed"
            } else {
                "completed"
            }
        );
        let (_, stored_state, _) = load_job(runtime.service.database(), id).unwrap().unwrap();
        assert_eq!(stored_state, recovered["status"].as_str().unwrap());
    }
}

#[tokio::test]
async fn insert_failure_cancels_unpersisted_queue_entry_without_dispatch() {
    let runtime = runtime();
    runtime
        .service
        .connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_job_insert BEFORE INSERT ON dsa_jobs \
         BEGIN SELECT RAISE(FAIL, 'insert fixture'); END;",
        )
        .unwrap();
    assert!(runtime.submit(request("auto", false), None).is_err());
    tokio::task::yield_now().await;
    let count: i64 = runtime
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM dsa_jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert!(
        runtime
            .queue
            .list()
            .iter()
            .all(|job| job.state == dsa_service_jobs::JobState::Cancelled)
    );
    let reports: i64 = runtime
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM analysis_history", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(reports, 0);
}

#[tokio::test]
async fn persistence_failure_never_dispatches_an_executor() {
    let mut runtime = runtime();
    let calls = Arc::new(AtomicUsize::new(0));
    runtime.executor = Arc::new({
        let calls = calls.clone();
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok((vec![], vec![])) })
        }
    });
    runtime
        .service
        .connection()
        .unwrap()
        .execute("DROP TABLE dsa_jobs", [])
        .unwrap();
    assert!(runtime.submit(request("auto", false), None).is_err());
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
