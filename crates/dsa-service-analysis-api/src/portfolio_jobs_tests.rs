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

#[tokio::test(start_paused = true)]
async fn continuous_stream_heartbeats_and_disconnect_releases_subscription() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    assert_eq!(runtime.events.receiver_count(), 0);
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    assert_eq!(runtime.events.receiver_count(), 1);
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&first).contains("event: connected"));
    let heartbeat = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&heartbeat).contains("event: heartbeat"));
    drop(body);
    assert_eq!(runtime.events.receiver_count(), 0);
}

#[tokio::test]
async fn stream_connected_precedes_compatibility_snapshot() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let frame = String::from_utf8_lossy(&frame);
    assert!(frame.starts_with("event: connected\n"));
    assert!(frame.contains("\n\ndata: {\"tasks\":[],\"type\":\"tasks\"}\n\n"));
}

#[tokio::test]
async fn stream_initial_bounds_history_without_limiting_active_replay() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    for n in 0..150 {
        insert_job(
            runtime.service.database(),
            &format!("active-{n}"),
            "analysis",
            "running",
            &json!({"status":"running"}),
        )
        .unwrap();
    }
    runtime
        .service
        .connection()
        .unwrap()
        .execute("UPDATE dsa_jobs SET created_at = 1", [])
        .unwrap();
    for n in 0..300 {
        insert_job(
            runtime.service.database(),
            &format!("history-{n}"),
            "analysis",
            "completed",
            &json!({"status":"completed","report":"historic payload"}),
        )
        .unwrap();
    }
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let frame = String::from_utf8_lossy(&frame);
    let snapshot = frame
        .split("\n\n")
        .find(|event| event.starts_with("data: "))
        .unwrap();
    let snapshot: Value = serde_json::from_str(snapshot.strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(
        snapshot["tasks"].as_array().unwrap().len(),
        100,
        "compatibility history stays bounded"
    );
    let active: Vec<Value> = frame
        .split("\n\n")
        .filter_map(|event| event.strip_prefix("event: task_created\ndata: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();
    assert_eq!(
        active.len(),
        150,
        "every active task, including those older than history, must replay"
    );
    for n in 0..150 {
        assert!(
            active
                .iter()
                .any(|task| task["task_id"] == format!("active-{n}"))
        );
    }
    runtime.publish(
        "task_progress",
        json!({"task_id":"active-0","status":"running","progress":80}),
    );
    let progress = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&progress).contains("event: task_progress"));
    runtime.persist_terminal(
        "active-0",
        "completed",
        json!({"task_id":"active-0","status":"completed","progress":100}),
    );
    let completed = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&completed).contains("event: task_completed"));
}

#[test]
fn creation_during_snapshot_load_preserves_named_lifecycle_after_fast_completion() {
    let runtime = runtime();
    let mut receiver = runtime.subscribe();
    let id = "created-during-snapshot";
    let (rows, fence) = runtime
        .snapshot_with_fence(|| {
            // Admission without the pending-writes barrier can occur after the
            // last query, while the snapshot loader is still returning.
            let rows = list_task_rows(runtime.service.database(), i64::MAX)?;
            let mut task = json!({"task_id":id,"status":"pending","progress":0});
            insert_job(runtime.service.database(), id, "analysis", "pending", &task)?;
            runtime.publish("task_created", task.clone());
            task["status"] = json!("running");
            task["progress"] = json!(10);
            update_job(runtime.service.database(), id, "running", &task)?;
            runtime.publish("task_started", task.clone());
            runtime.publish("task_progress", task);
            Ok((rows, vec![]))
        })
        .unwrap();
    assert!(
        rows.is_empty(),
        "the new task was not covered by the snapshot"
    );
    // By the time live notifications are consumed, the durable lookup sees a
    // terminal task. A conservative fence must still admit its entire lifecycle.
    runtime.persist_terminal(
        id,
        "completed",
        json!({"task_id":id,"status":"completed","progress":100}),
    );
    let mut watermarks = BTreeMap::new();
    let mut events = Vec::new();
    let mut creation_sequence = None;
    while let Ok((sequence, event, task)) = receiver.try_recv() {
        if event == "task_created" {
            creation_sequence = Some(sequence);
        }
        if stream_notification_is_current(
            &runtime,
            &mut watermarks,
            &task,
            event == "task_created" && sequence > fence,
        )
        .unwrap()
        {
            events.push(event);
        }
    }
    assert_eq!(
        events,
        [
            "task_created",
            "task_started",
            "task_progress",
            "task_completed"
        ],
        "a task absent from the snapshot must retain its named live lifecycle"
    );
    assert!(creation_sequence.unwrap() > fence);
}

#[test]
fn stream_terminal_bookkeeping_is_bounded_but_retains_active_ordering() {
    let mut watermarks = Default::default();
    advance_stream_watermark(
        &mut watermarks,
        &json!({"task_id":"active","status":"running","progress":80}),
    );
    for n in 0..1000 {
        advance_stream_watermark(
            &mut watermarks,
            &json!({"task_id":format!("terminal-{n}"),"status":"completed","progress":100}),
        );
    }
    assert!(
        watermarks.len() <= 257,
        "terminal watermarks must not grow with task history"
    );
    assert!(!advance_stream_watermark(
        &mut watermarks,
        &json!({"task_id":"active","status":"pending","progress":0})
    ));
}

#[tokio::test(start_paused = true)]
async fn evicted_terminal_watermark_does_not_allow_stale_progress() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    insert_job(
        runtime.service.database(),
        "zz-evicted",
        "analysis",
        "completed",
        &json!({"task_id":"zz-evicted","status":"completed","progress":100}),
    )
    .unwrap();
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let _ = body.frame().await;
    for n in 0..300 {
        let id = format!("terminal-{n}");
        insert_job(
            runtime.service.database(),
            &id,
            "analysis",
            "completed",
            &json!({"status":"completed"}),
        )
        .unwrap();
        runtime.publish(
            "task_completed",
            json!({"task_id":id,"status":"completed","progress":100}),
        );
        let _ = body.frame().await;
    }
    runtime.publish(
        "task_progress",
        json!({"task_id":"zz-evicted","status":"running","progress":10}),
    );
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let frame = String::from_utf8_lossy(&frame);
    assert!(
        frame.contains("event: heartbeat"),
        "evicted terminal regressed: {frame}"
    );
    assert!(!frame.contains("event: task_progress"));
}

#[tokio::test(start_paused = true)]
async fn suppressed_unverifiable_notification_is_recovered_after_transient_storage_failure() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let _ = body.frame().await;
    insert_job(
        runtime.service.database(),
        "unseen-a",
        "analysis",
        "completed",
        &json!({"task_id":"unseen-a","status":"completed","progress":100}),
    )
    .unwrap();
    insert_job(
        runtime.service.database(),
        "blocked-b",
        "analysis",
        "running",
        &json!({"task_id":"blocked-b","status":"running"}),
    )
    .unwrap();
    runtime.service.connection().unwrap().execute_batch(
        "CREATE TRIGGER reject_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.id = 'blocked-b' BEGIN SELECT RAISE(FAIL, 'fixture'); END;"
    ).unwrap();
    runtime.persist_terminal(
        "blocked-b",
        "completed",
        json!({"task_id":"blocked-b","status":"completed"}),
    );
    runtime.publish(
        "task_progress",
        json!({"task_id":"unseen-a","status":"running","progress":10}),
    );
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&frame).contains("event: error"));
    runtime
        .service
        .connection()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_terminal")
        .unwrap();
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let frame = String::from_utf8_lossy(&frame);
    assert!(frame.split("\n\n").any(|event|
        event.starts_with("event: task_completed\n") && event.contains("unseen-a")),
        "suppressed notification must leave authoritative recovery owed: {frame}");
}

#[tokio::test]
async fn lag_replay_is_not_limited_to_compatibility_history_or_watermark_capacity() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let _ = body.frame().await;
    for n in 0..600 {
        let id = format!("lost-{n}");
        insert_job(
            runtime.service.database(),
            &id,
            "analysis",
            "completed",
            &json!({"status":"completed"}),
        )
        .unwrap();
        runtime.publish("task_completed", json!({"task_id":id,"status":"completed"}));
    }
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let frame = String::from_utf8_lossy(&frame);
    let terminals: Vec<Value> = frame
        .split("\n\n")
        .filter_map(|event| event.strip_prefix("event: task_completed\ndata: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();
    assert_eq!(terminals.len(), 600);
    for n in 0..600 {
        assert!(
            terminals
                .iter()
                .any(|task| task["task_id"] == format!("lost-{n}"))
        );
    }
}

#[tokio::test]
async fn lagged_stream_resynchronizes_authoritative_terminal_rows() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let _ = body.frame().await;
    let (status, accepted) = runtime
        .submit_analysis(
            AnalyzeRequest {
                codes: vec!["600519".into()],
                report_type: "detailed".into(),
                language: "en".into(),
                async_mode: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = accepted["task_id"].as_str().unwrap();
    let result = terminal(&runtime, id).await;
    assert_eq!(result["status"], "completed");
    for _ in 0..300 {
        runtime.publish("task_progress", json!({"task_id":id}));
    }
    let resync = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let resync = String::from_utf8_lossy(&resync);
    assert!(resync.contains("event: tasks_resync"));
    assert!(
        resync.contains("event: task_completed"),
        "original lifecycle listeners also need terminal replay after lag"
    );
    assert!(resync.contains("\"status\":\"completed\""));
    assert!(resync.contains(id));
}

#[tokio::test(start_paused = true)]
async fn lagged_stream_retries_failed_snapshot_without_another_lag_or_terminal_write() {
    use http_body_util::BodyExt;
    let runtime = runtime();
    let mut body = tasks_stream(State(state_for_runtime(&runtime)))
        .await
        .unwrap()
        .into_body();
    let _ = body.frame().await;
    // A is already durable; only its notification is lost in the overflow.
    insert_job(
        runtime.service.database(),
        "lost-a",
        "analysis",
        "completed",
        &json!({"task_id":"lost-a","status":"completed","progress":100}),
    )
    .unwrap();
    runtime.publish(
        "task_completed",
        json!({"task_id":"lost-a","status":"completed"}),
    );
    insert_job(
        runtime.service.database(),
        "blocked-b",
        "analysis",
        "running",
        &json!({"task_id":"blocked-b","status":"running"}),
    )
    .unwrap();
    runtime.service.connection().unwrap().execute_batch(
        "CREATE TRIGGER reject_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.id = 'blocked-b' BEGIN SELECT RAISE(FAIL, 'fixture'); END;"
    ).unwrap();
    runtime.persist_terminal(
        "blocked-b",
        "completed",
        json!({"task_id":"blocked-b","status":"completed","progress":100}),
    );
    for _ in 0..300 {
        runtime.publish("task_progress", json!({"task_id":"overflow"}));
    }
    let error = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&error).contains("event: error"));
    // A permanent failure must wait for the heartbeat, not busy-loop errors.
    let before = tokio::time::Instant::now();
    let retry = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(tokio::time::Instant::now() - before >= Duration::from_secs(30));
    assert!(String::from_utf8_lossy(&retry).contains("event: heartbeat"));
    runtime
        .service
        .connection()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_terminal")
        .unwrap();
    // No further A writes or overflow: the same connection must retry its snapshot.
    let mut recovered = false;
    for _ in 0..4 {
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let frame = String::from_utf8_lossy(&frame);
        recovered |= frame
            .split("\n\n")
            .any(|event| event.starts_with("event: task_completed\n") && event.contains("lost-a"));
        if recovered {
            break;
        }
    }
    assert!(
        recovered,
        "lost durable A terminal must be replayed after B recovers"
    );
    drop(body);
    assert_eq!(runtime.events.receiver_count(), 0);
}

#[tokio::test]
async fn snapshot_and_resync_never_replay_older_running_state_after_completion() {
    use http_body_util::BodyExt;
    for lag in [false, true] {
        let runtime = runtime();
        let done = runtime
            .execute("analysis", json!({"task_type":"analysis"}), || {
                Box::pin(async { Ok(json!({"results":[{"record_id":1}]})) })
            })
            .await
            .unwrap();
        let old_id = done["task_id"].as_str().unwrap();
        let mut body = tasks_stream(State(state_for_runtime(&runtime)))
            .await
            .unwrap()
            .into_body();
        let _ = body.frame().await;
        // Simulate notifications buffered while a snapshot reads the later DB
        // state. Notification transport must not regress the durable outcome.
        for _ in 0..if lag { 300 } else { 1 } {
            runtime.publish(
                "task_progress",
                json!({"task_id":old_id,"status":"running","progress":10}),
            );
        }
        if lag {
            let resync = body.frame().await.unwrap().unwrap().into_data().unwrap();
            assert!(String::from_utf8_lossy(&resync).contains("event: tasks_resync"));
        }
        let (_, new) = runtime
            .submit_analysis(
                AnalyzeRequest {
                    codes: vec!["000001".into()],
                    report_type: "detailed".into(),
                    language: "zh".into(),
                    async_mode: true,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let next = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let next = String::from_utf8_lossy(&next);
        assert!(
            next.contains(new["task_id"].as_str().unwrap()),
            "stale notification regressed completed task: {next}"
        );
        assert!(next.contains("event: task_created"));
    }
}

#[tokio::test]
async fn review_admission_releases_on_failure_timeout_and_recovery() {
    for fail in [false, true] {
        let mut runtime = runtime();
        runtime.timeout = Duration::from_millis(10);
        let accepted = runtime
            .submit_background(
                "market_review",
                json!({"task_type":"market_review","status":"pending"}),
                move || {
                    Box::pin(async move {
                        if fail {
                            Err("fixture failure".into())
                        } else {
                            std::future::pending().await
                        }
                    })
                },
            )
            .unwrap();
        assert!(
            runtime
                .submit_background(
                    "market_review",
                    json!({"task_type":"market_review"}),
                    || Box::pin(async { Ok(json!({})) })
                )
                .is_err()
        );
        let terminal = terminal(&runtime, accepted["task_id"].as_str().unwrap()).await;
        assert_eq!(
            terminal["error_code"],
            if fail {
                "execution_failed"
            } else {
                "timed_out"
            }
        );
        let next = runtime
            .submit_background(
                "market_review",
                json!({"task_type":"market_review"}),
                || Box::pin(async { Err("end fixture".into()) }),
            )
            .unwrap();
        assert_ne!(next["task_id"], accepted["task_id"]);
    }
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    insert_job(
        &db,
        "interrupted-review",
        "market_review",
        "running",
        &json!({"task_type":"market_review"}),
    )
    .unwrap();
    let runtime =
        PortfolioAnalysisJobs::new(AnalysisService::new(db.clone()), JobQueue::default()).unwrap();
    assert_eq!(
        load_job(&db, "interrupted-review").unwrap().unwrap().1,
        "failed"
    );
    assert!(
        runtime
            .submit_background(
                "market_review",
                json!({"task_type":"market_review"}),
                || Box::pin(async { Err("end fixture".into()) })
            )
            .is_ok()
    );
}

#[tokio::test]
async fn public_batch_returns_every_accepted_duplicate_and_rejected_entry() {
    let mut runtime = runtime();
    runtime.executor = Arc::new(|_, _, _| Box::pin(std::future::pending()));
    let request = parse_analyze_body(&Bytes::from_static(
        br#"{"stock_codes":["600519","SH.600519","bad!!!","000001"],"async_mode":true}"#,
    ))
    .unwrap();
    let (status, batch) = runtime.submit_analysis(request, None).unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(batch["accepted"].as_array().unwrap().len(), 2);
    assert_eq!(batch["duplicates"].as_array().unwrap().len(), 1);
    assert_eq!(batch["rejected"].as_array().unwrap().len(), 1);
    assert_eq!(
        batch["duplicates"][0]["existing_task_id"],
        batch["accepted"][0]["task_id"]
    );
    for count in [21, 50] {
        let mut request = AnalyzeRequest {
            report_type: "detailed".into(),
            language: "zh".into(),
            async_mode: true,
            ..Default::default()
        };
        request.codes = (0..count).map(|n| format!("{:06}", 601000 + n)).collect();
        let (_, batch) = runtime.submit_analysis(request, None).unwrap();
        assert_eq!(
            batch["accepted"].as_array().unwrap().len()
                + batch["duplicates"].as_array().unwrap().len(),
            count
        );
    }
}

#[tokio::test]
async fn terminal_queue_before_finalizer_registration_is_unavailable_on_every_reader() {
    use axum::response::IntoResponse;
    let runtime = runtime();
    let id = runtime.queue.enqueue("analysis", json!({}));
    insert_job(
        runtime.service.database(),
        &id,
        "analysis",
        "running",
        &json!({"task_type":"analysis"}),
    )
    .unwrap();
    runtime.queue.cancel(&id).unwrap();
    let state = state_for_runtime(&runtime);
    assert_eq!(
        task_status(State(state.clone()), Path(id.clone()))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        task_flow(State(state.clone()), Path(id))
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
        tasks_stream(State(state))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn snapshot_barrier_serializes_terminal_registration_and_rejects_stale_active_rows() {
    use axum::response::IntoResponse;
    let runtime = runtime();
    let id = runtime.queue.enqueue("analysis", json!({}));
    let payload = json!({"task_id":id, "task_type":"analysis"});
    insert_job(
        runtime.service.database(),
        &id,
        "analysis",
        "running",
        &payload,
    )
    .unwrap();
    runtime.service.connection().unwrap().execute_batch("CREATE TRIGGER reject_terminal BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'cancelled' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
    let (start, wait_start) = std::sync::mpsc::channel();
    let (cancelled, wait_cancelled) = std::sync::mpsc::channel();
    let writer = std::thread::spawn({
        let runtime = runtime.clone();
        let id = id.clone();
        move || {
            wait_start.recv_timeout(Duration::from_secs(2)).unwrap();
            runtime.queue.cancel(&id).unwrap();
            cancelled.send(()).unwrap();
            runtime.persist_terminal(&id, "cancelled", json!({"task_id":id,"task_type":"analysis","status":"cancelled","error_code":"cancelled"}));
        }
    });
    // The loader is the exact seam after initial reconciliation and before DB
    // snapshot loading. A terminal registration now races the snapshot mutex.
    let response = runtime.snapshot(|| {
        start.send(()).unwrap();
        wait_cancelled.recv_timeout(Duration::from_secs(2)).unwrap();
        let row = load_job(runtime.service.database(), &id)?;
        Ok((row, vec![id.clone()]))
    });
    assert_eq!(
        response.unwrap_err().into_response().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    writer.join().unwrap();
    assert_eq!(runtime.pending_writes.lock().unwrap().len(), 1);
    assert_eq!(
        load_job(runtime.service.database(), &id)
            .unwrap()
            .unwrap()
            .1,
        "running"
    );
    let state = state_for_runtime(&runtime);
    assert!(
        task_status(State(state.clone()), Path(id.clone()))
            .await
            .is_err()
    );
    assert!(
        task_flow(State(state.clone()), Path(id.clone()))
            .await
            .is_err()
    );
    assert!(
        list_tasks(State(state.clone()), Query(TaskListQuery::default()))
            .await
            .is_err()
    );
    assert!(tasks_stream(State(state.clone())).await.is_err());
    runtime
        .service
        .connection()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_terminal")
        .unwrap();
    assert_eq!(
        task_status(State(state), Path(id)).await.unwrap().0["status"],
        "cancelled"
    );
}

#[test]
fn dropping_runtime_releases_database_and_owner_control_without_a_cycle() {
    let runtime = runtime();
    let database = Arc::downgrade(runtime.service.database());
    let pending = Arc::downgrade(&runtime.pending_writes);
    drop(runtime);
    assert!(database.upgrade().is_none());
    assert!(pending.upgrade().is_none());
}

#[test]
fn separately_constructed_runtimes_share_owner_queue() {
    let first = runtime();
    let second = PortfolioAnalysisJobs::new(first.service.clone(), JobQueue::default()).unwrap();
    let id = first.queue.enqueue("analysis", json!({}));
    assert!(second.queue.get(&id).is_some());
}

#[tokio::test]
async fn succeeded_before_running_write_rejection_retains_terminal_outcome() {
    let runtime = runtime();
    let id = runtime.queue.enqueue("analysis", json!({}));
    runtime
        .queue
        .run(&id, 1, Duration::from_secs(1), |_, _| {
            Box::pin(async { Ok(()) })
        })
        .await
        .unwrap();
    let payload = json!({"task_id":id, "task_type":"analysis", "results":[{"record_id":1}]});
    insert_job(
        runtime.service.database(),
        &id,
        "analysis",
        "completed",
        &payload,
    )
    .unwrap();
    runtime.service.connection().unwrap().execute_batch("CREATE TRIGGER reject_running BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'running' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
    assert!(
        runtime
            .clone()
            .run_task(id.clone(), payload, || panic!("must not redispatch"))
            .await
            .is_err()
    );
    assert_eq!(
        runtime.queue.get(&id).unwrap().state,
        dsa_service_jobs::JobState::Succeeded
    );
    let (_, stored, payload) = load_job(runtime.service.database(), &id).unwrap().unwrap();
    assert_eq!(stored, "completed");
    assert!(payload["error_code"].is_null());
    assert_eq!(payload["results"][0]["record_id"], 1);
}

#[tokio::test]
async fn retained_success_without_result_after_running_write_error_is_unavailable() {
    use axum::response::IntoResponse;
    for kind in ["analysis", "market_review"] {
        let runtime = runtime();
        let id = runtime.queue.enqueue(kind, json!({}));
        runtime
            .queue
            .run(&id, 1, Duration::from_secs(1), |_, _| {
                Box::pin(async { Ok(()) })
            })
            .await
            .unwrap();
        let payload = json!({"task_id":id, "task_type":kind, "status":"pending"});
        insert_job(runtime.service.database(), &id, kind, "pending", &payload).unwrap();
        runtime.service.connection().unwrap().execute_batch("CREATE TRIGGER reject_running BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'running' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
        // An arbitrary caller-supplied result is not evidence of a winning result.
        let mut initial = payload.clone();
        initial["results"] = json!([{"record_id":999}]);
        let error = runtime
            .clone()
            .run_task(id.clone(), initial, || panic!("must not dispatch"))
            .await
            .unwrap_err();
        assert_eq!(
            error.into_response().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            runtime.queue.get(&id).unwrap().state,
            dsa_service_jobs::JobState::Succeeded
        );
        let (_, state, stored) = load_job(runtime.service.database(), &id).unwrap().unwrap();
        assert_eq!(state, "pending");
        assert_eq!(stored, payload);
        assert!(runtime.pending_writes.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn retained_success_reuses_real_completed_payload_without_overwriting_it() {
    for scenario in [
        "finalizer_after_running",
        "reject_running",
        "completed_before_running",
    ] {
        let runtime = runtime();
        let completed = runtime
            .execute("analysis", json!({"task_type":"analysis"}), {
                let service = runtime.service.clone();
                move || {
                    let service = service.clone();
                    Box::pin(async move {
                        let (results, flow) = execute_analysis(
                            service,
                            None,
                            AnalyzeRequest {
                                codes: vec!["600519".into()],
                                report_type: "detailed".into(),
                                language: "zh".into(),
                                ..Default::default()
                            },
                        )
                        .await?;
                        Ok(analysis_result(results, flow))
                    })
                }
            })
            .await
            .unwrap();
        let id = completed["task_id"].as_str().unwrap().to_owned();
        assert!(completed["report"].is_object());
        assert!(completed["record_id"].is_i64());
        if scenario == "reject_running" {
            runtime.service.connection().unwrap().execute_batch("CREATE TRIGGER reject_running BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'running' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
        } else if scenario == "finalizer_after_running" {
            // The running write wins first, then another finalizer's completed
            // payload becomes durable before this supervisor sees NotRunnable.
            update_job(
                runtime.service.database(),
                &id,
                "pending",
                &json!({"task_type":"analysis"}),
            )
            .unwrap();
            let encoded = completed.to_string().replace('\'', "''");
            runtime.service.connection().unwrap().execute_batch(&format!(
                "CREATE TRIGGER winning_result AFTER UPDATE ON dsa_jobs WHEN NEW.state = 'running' BEGIN UPDATE dsa_jobs SET state = 'completed', payload = '{encoded}' WHERE id = NEW.id; END;"
            )).unwrap();
        }
        let result = runtime
            .clone()
            .run_task(
                id.clone(),
                json!({"task_id":id,"task_type":"analysis","results":[{"record_id":999}]}),
                || panic!("must not rerun business work"),
            )
            .await;
        if scenario == "finalizer_after_running" {
            assert_eq!(result.unwrap(), completed);
        } else {
            assert!(
                result.is_err(),
                "rejected running transition retains existing error semantics"
            );
        }
        let (_, state, stored) = load_job(runtime.service.database(), &id).unwrap().unwrap();
        assert_eq!(state, "completed");
        assert_eq!(stored, completed);
        assert_eq!(
            runtime.queue.get(&id).unwrap().state,
            dsa_service_jobs::JobState::Succeeded
        );
        assert_eq!(
            runtime
                .service
                .connection()
                .unwrap()
                .query_row("SELECT count(*) FROM analysis_history", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

#[tokio::test]
async fn cancelled_before_running_write_rejection_retains_cancellation() {
    let runtime = runtime();
    let id = runtime.queue.enqueue("analysis", json!({}));
    let payload = json!({"task_id":id, "task_type":"analysis"});
    insert_job(
        runtime.service.database(),
        &id,
        "analysis",
        "pending",
        &payload,
    )
    .unwrap();
    runtime.queue.cancel(&id).unwrap();
    runtime.service.connection().unwrap().execute_batch("CREATE TRIGGER reject_running BEFORE UPDATE ON dsa_jobs WHEN NEW.state = 'running' BEGIN SELECT RAISE(FAIL, 'fixture'); END;").unwrap();
    assert!(
        runtime
            .clone()
            .run_task(id.clone(), payload, || panic!("must not dispatch"))
            .await
            .is_err()
    );
    assert_eq!(
        runtime.queue.get(&id).unwrap().state,
        dsa_service_jobs::JobState::Cancelled
    );
    let (_, stored, payload) = load_job(runtime.service.database(), &id).unwrap().unwrap();
    assert_eq!(stored, "cancelled");
    assert_eq!(payload["error_code"], "cancelled");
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
        "failed"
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
async fn silently_ignored_insert_is_not_an_acknowledged_portfolio_job() {
    let runtime = runtime();
    runtime.service.connection().unwrap().execute_batch(
        "CREATE TRIGGER ignore_insert BEFORE INSERT ON dsa_jobs BEGIN SELECT RAISE(IGNORE); END;"
    ).unwrap();
    assert!(runtime.submit(request("auto", false), None).is_err());
    assert_eq!(
        runtime.queue.list()[0].state,
        dsa_service_jobs::JobState::Cancelled
    );
}

fn screening_request(report_type: &str) -> ScreeningAnalysisRequest {
    ScreeningAnalysisRequest {
        run_id: "screening-run".into(),
        stock_code: "600519".into(),
        stock_name: "Fixture".into(),
        report_type: report_type.into(),
    }
}

// Acceptance reuses the durable ID even in the queue-to-finalizer gap. Status
// readers still reject known stale active state, rather than invent completion.
#[tokio::test]
async fn screening_duplicate_during_terminal_finalization_reuses_id_without_replay() {
    use axum::response::IntoResponse;
    let mut runtime = runtime();
    let calls = Arc::new(AtomicUsize::new(0));
    runtime.executor = Arc::new({
        let calls = calls.clone();
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok((vec![], vec![])) })
        }
    });
    let state = state_for_runtime(&runtime);
    let first = submit_screening_analysis(&state, vec![screening_request("brief")]).unwrap();
    let id = first[0]["task_id"].as_str().unwrap();
    runtime.queue.cancel(id).unwrap();
    // No await: the detached finalizer cannot have registered its write yet.
    let duplicate = submit_screening_analysis(&state, vec![screening_request("brief")]).unwrap();
    assert_eq!(duplicate[0]["task_id"], id);
    assert_eq!(
        duplicate[0]["status"], "pending",
        "acknowledges the persisted state, not invented completion"
    );
    assert_eq!(
        task_status(State(state.clone()), Path(id.to_owned()))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(terminal(&runtime, id).await["status"], "cancelled");
    let duplicate = submit_screening_analysis(&state, vec![screening_request("brief")]).unwrap();
    assert_eq!(duplicate[0]["task_id"], id);
    assert_eq!(duplicate[0]["status"], "cancelled");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.queue.list().len(), 1);
}

// The controlled executor is the existing seam, not a separate queue/runner.
// This catches bypassing it, forwarding the wrong report/code, and active-only
// dedupe that would redispatch an already terminal screening pick.
#[tokio::test]
async fn screening_forwards_executor_arguments_and_reuses_every_terminal_state() {
    for outcome in ["completed", "failed", "panicked", "cancelled"] {
        let mut runtime = runtime();
        let calls = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(tokio::sync::Notify::new());
        runtime.executor = Arc::new({
            let calls = calls.clone();
            let started = started.clone();
            move |_, _, request| {
                calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(request.codes, ["600519"]);
                assert_eq!(request.report_type, "brief");
                assert_eq!(request.language, "zh");
                started.notify_one();
                Box::pin(async move {
                    match outcome {
                        "panicked" => panic!("screening panic fixture"),
                        "failed" => Err("screening failure fixture".into()),
                        "cancelled" => std::future::pending().await,
                        _ => Ok((
                            vec![json!({"record_id": 23, "report": {"fixture": true}})],
                            vec![],
                        )),
                    }
                })
            }
        });
        let state = state_for_runtime(&runtime);
        let accepted = submit_screening_analysis(&state, vec![screening_request("brief")]).unwrap();
        assert_eq!(accepted[0]["status"], "pending");
        let id = accepted[0]["task_id"].as_str().unwrap();
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .unwrap_or_else(|_| {
                panic!("screening executor did not validate arguments and start for {outcome}")
            });
        if outcome == "cancelled" {
            runtime.queue.cancel(id).unwrap();
        }
        let result = terminal(&runtime, id).await;
        let expected = if outcome == "panicked" {
            "failed"
        } else {
            outcome
        };
        assert_eq!(result["status"], expected, "{result}");
        if outcome == "panicked" {
            assert_eq!(result["error_code"], "executor_panicked");
        }
        let repeated = submit_screening_analysis(&state, vec![screening_request("brief")]).unwrap();
        assert_eq!(repeated[0]["task_id"], id);
        assert_eq!(repeated[0]["status"], expected);
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(runtime.queue.list().len(), 1);
        assert_eq!(
            load_job(runtime.service.database(), id).unwrap().unwrap().2,
            result
        );
    }
}

#[tokio::test(start_paused = true)]
async fn screening_timeout_drops_waiter_and_late_external_success_cannot_overwrite_it() {
    let mut runtime = runtime();
    runtime.timeout = Duration::from_millis(10);
    let started = Arc::new(tokio::sync::Notify::new());
    let late = Arc::new(AtomicUsize::new(0));
    runtime.executor = Arc::new({
        let started = started.clone();
        let late = late.clone();
        move |_, _, _| {
            let late = late.clone();
            let (send, receive) = tokio::sync::oneshot::channel();
            // Models an external operation that outlives the dropped waiter.
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(60)).await;
                late.fetch_add(1, Ordering::SeqCst);
                let _ = send.send((vec![json!({"record_id": 99})], vec![]));
            });
            started.notify_one();
            Box::pin(async move { receive.await.map_err(|error| error.to_string()) })
        }
    });
    let state = state_for_runtime(&runtime);
    let accepted = submit_screening_analysis(&state, vec![screening_request("full")]).unwrap();
    let id = accepted[0]["task_id"].as_str().unwrap();
    // A Tokio timeout also bounds this wait under paused time: if dispatch
    // panics before notifying, auto-advance reaches the deadline and fails here,
    // outside the supervisor's panic-catching worker.
    tokio::time::timeout(Duration::from_secs(1), started.notified())
        .await
        .expect("screening timeout fixture executor did not start");
    tokio::time::advance(Duration::from_millis(11)).await;
    let result = terminal(&runtime, id).await;
    assert_eq!(result["status"], "failed");
    assert_eq!(result["error_code"], "timed_out");
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        late.load(Ordering::SeqCst),
        1,
        "external success really arrived late"
    );
    let queried = task_status(State(state.clone()), Path(id.to_owned()))
        .await
        .unwrap()
        .0;
    assert_eq!(queried["status"], "failed");
    assert_eq!(queried["error_code"], "timed_out");
    assert!(queried["record_id"].is_null());
    let repeated = submit_screening_analysis(&state, vec![screening_request("full")]).unwrap();
    assert_eq!(repeated[0]["task_id"], id);
    assert_eq!(repeated[0]["status"], "failed");
    assert_eq!(runtime.queue.list().len(), 1);
    assert_eq!(
        load_job(runtime.service.database(), id).unwrap().unwrap().2,
        result
    );
}

#[tokio::test]
async fn screening_batch_rolls_back_and_cancels_all_new_entries_on_rejected_or_ignored_insert() {
    for rejection in ["FAIL, 'batch fixture'", "IGNORE"] {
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
            .execute_batch(&format!(
                "CREATE TRIGGER reject_second BEFORE INSERT ON dsa_jobs \
             WHEN (SELECT count(*) FROM dsa_jobs) = 1 BEGIN SELECT RAISE({rejection}); END;"
            ))
            .unwrap();
        let state = state_for_runtime(&runtime);
        assert!(
            submit_screening_analysis(
                &state,
                vec![screening_request("brief"), screening_request("full")]
            )
            .is_err()
        );
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let conn = runtime.service.connection().unwrap();
        for table in ["dsa_jobs", "analysis_history"] {
            assert_eq!(
                conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
        assert_eq!(runtime.queue.list().len(), 2);
        assert!(
            runtime
                .queue
                .list()
                .iter()
                .all(|job| job.state == dsa_service_jobs::JobState::Cancelled)
        );
    }
}

#[tokio::test]
async fn screening_commit_failure_rolls_back_every_row_and_cancels_new_queue_entries() {
    let mut runtime = runtime();
    let calls = Arc::new(AtomicUsize::new(0));
    runtime.executor = Arc::new({
        let calls = calls.clone();
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok((vec![], vec![])) })
        }
    });
    runtime.service.connection().unwrap().execute_batch(
        "PRAGMA foreign_keys = ON; \
         CREATE TABLE fixture_parent(id TEXT PRIMARY KEY); \
         CREATE TABLE fixture_child(parent_id TEXT REFERENCES fixture_parent(id) DEFERRABLE INITIALLY DEFERRED); \
         CREATE TRIGGER reject_commit AFTER INSERT ON dsa_jobs \
         BEGIN INSERT INTO fixture_child(parent_id) VALUES ('missing'); END;"
    ).unwrap();
    let state = state_for_runtime(&runtime);
    assert!(
        submit_screening_analysis(
            &state,
            vec![screening_request("simple"), screening_request("full")]
        )
        .is_err()
    );
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let conn = runtime.service.connection().unwrap();
    for table in ["dsa_jobs", "analysis_history", "fixture_child"] {
        assert_eq!(
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        runtime.queue.list().len(),
        2,
        "both inserts reached the deferred commit check"
    );
    assert!(
        runtime
            .queue
            .list()
            .iter()
            .all(|job| job.state == dsa_service_jobs::JobState::Cancelled)
    );
}

#[tokio::test]
async fn screening_failed_batch_preserves_existing_job_and_cancels_only_new_entries() {
    let mut runtime = runtime();
    runtime.executor = Arc::new(|_, _, _| Box::pin(std::future::pending()));
    let state = state_for_runtime(&runtime);
    let first = submit_screening_analysis(&state, vec![screening_request("brief")]).unwrap();
    let id = first[0]["task_id"].as_str().unwrap();
    runtime
        .service
        .connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_third BEFORE INSERT ON dsa_jobs \
         WHEN (SELECT count(*) FROM dsa_jobs) = 2 BEGIN SELECT RAISE(FAIL, 'fixture'); END;",
        )
        .unwrap();
    assert!(
        submit_screening_analysis(
            &state,
            vec![
                screening_request("brief"),
                screening_request("full"),
                screening_request("simple")
            ]
        )
        .is_err()
    );
    assert_eq!(
        runtime
            .service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM dsa_jobs", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(matches!(
        runtime.queue.get(id).unwrap().state,
        dsa_service_jobs::JobState::Queued | dsa_service_jobs::JobState::Running
    ));
    assert_eq!(runtime.queue.list().len(), 3);
    assert!(
        runtime
            .queue
            .list()
            .iter()
            .filter(|job| job.id != id)
            .all(|job| job.state == dsa_service_jobs::JobState::Cancelled)
    );
    runtime.queue.cancel(id).unwrap();
    assert_eq!(terminal(&runtime, id).await["status"], "cancelled");
}

#[tokio::test]
async fn screening_state_write_rejection_is_queryable_and_reconciles_without_reexecution() {
    use axum::response::IntoResponse;
    for rejected_state in ["running", "completed"] {
        let runtime = runtime();
        runtime
            .service
            .connection()
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER reject_update BEFORE UPDATE ON dsa_jobs \
             WHEN NEW.state = '{rejected_state}' BEGIN SELECT RAISE(FAIL, 'write fixture'); END;"
            ))
            .unwrap();
        let state = state_for_runtime(&runtime);
        let accepted =
            submit_screening_analysis(&state, vec![screening_request("simple")]).unwrap();
        let id = accepted[0]["task_id"].as_str().unwrap();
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
        .expect("write rejection must become queryable");
        if rejected_state == "running" {
            assert_eq!(response.unwrap()["error_code"], "state_persistence_failed");
        } else {
            assert_eq!(
                response.unwrap_err().into_response().status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
            assert_eq!(
                submit_screening_analysis(&state, vec![screening_request("simple")])
                    .unwrap_err()
                    .into_response()
                    .status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
            assert_eq!(
                task_flow(State(state.clone()), Path(id.to_owned()))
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
        }
        runtime
            .service
            .connection()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_update")
            .unwrap();
        let recovered = task_status(State(state.clone()), Path(id.to_owned()))
            .await
            .unwrap()
            .0;
        let expected = if rejected_state == "running" {
            "failed"
        } else {
            "completed"
        };
        assert_eq!(recovered["status"], expected);
        let repeated =
            submit_screening_analysis(&state, vec![screening_request("simple")]).unwrap();
        assert_eq!(repeated[0]["task_id"], id);
        assert_eq!(repeated[0]["status"], expected);
        assert_eq!(runtime.queue.list().len(), 1);
        let reports: i64 = runtime
            .service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM analysis_history", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(reports, if rejected_state == "running" { 0 } else { 1 });
    }
}

#[tokio::test]
async fn screening_typed_contract_rejects_invalid_batches_before_any_enqueue() {
    let runtime = runtime();
    let state = state_for_runtime(&runtime);
    let mut missing_run = screening_request("brief");
    missing_run.run_id = " ".into();
    let mut missing_code = screening_request("brief");
    missing_code.stock_code.clear();
    for requests in [
        vec![screening_request("unchecked")],
        vec![missing_run],
        vec![missing_code],
        (0..11).map(|_| screening_request("brief")).collect(),
    ] {
        assert!(submit_screening_analysis(&state, requests).is_err());
    }
    assert!(runtime.queue.list().is_empty());
    assert_eq!(
        runtime
            .service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM dsa_jobs", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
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
