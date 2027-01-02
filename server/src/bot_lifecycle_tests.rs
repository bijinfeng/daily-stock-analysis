use super::*;

async fn durable_terminal(db: &Database) -> Value {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let (state, raw): (String, String) = db
                .connection()
                .unwrap()
                .query_row("SELECT state, payload FROM dsa_jobs LIMIT 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            if !matches!(state.as_str(), "pending" | "running") {
                return serde_json::from_str(&raw).unwrap();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn unavailable_recovery_never_consumes_a_send_claim() {
    let db = database();
    let platform = Arc::new(LocalPlatform::default());
    let backend = backend(db.clone(), platform.clone(), None);
    let jobs = backend.analysis_jobs.as_ref().unwrap();
    let origin = BotAnalysisOrigin {
        platform: "test".into(),
        user_id: "user-a".into(),
        chat_id: "chat-a".into(),
        chat_type: "group".into(),
        message_id: "recovered".into(),
    };
    jobs.submit_bot_analysis("600519", origin, None).unwrap();
    durable_terminal(&db).await;
    platform.configured.store(false, Ordering::SeqCst);
    backend.resume_deliveries();
    tokio::time::timeout(Duration::from_secs(2), async {
        while platform.configuration_checks.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        jobs.pending_bot_deliveries().unwrap().len(),
        1,
        "unconfigured recovery consumed the send claim without sending"
    );
    assert!(platform.sent.lock().unwrap().is_empty());
    platform.configured.store(true, Ordering::SeqCst);
    backend.recovery_started.store(false, Ordering::SeqCst);
    backend.resume_deliveries();
    wait_send(&platform).await;
    assert_eq!(platform.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn runtime_shutdown_cancels_observers_and_preserves_unsent_terminal() {
    let db = database();
    let platform = Arc::new(LocalPlatform::default());
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Release(gate.clone());
    let started = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let registry = LlmRegistry::default();
    registry.register(Arc::new(HeldProvider {
        gate,
        started: started.clone(),
        calls,
    }));
    let backend = backend(db.clone(), platform.clone(), Some(registry));
    let dispatcher = Arc::new(BotDispatcher::new(db.clone(), backend.clone()));
    let mut runtime = BotRuntime::new(backend.registry.clone(), dispatcher);
    runtime
        .dispatcher
        .dispatch(message("before-shutdown"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    runtime.shutdown().await;
    drop(release);
    durable_terminal(&db).await;
    let late_send = tokio::time::timeout(Duration::from_millis(200), wait_send(&platform)).await;
    assert!(
        late_send.is_err(),
        "Bot sent a terminal reply after runtime shutdown returned"
    );
    let pending = backend
        .analysis_jobs
        .as_ref()
        .unwrap()
        .pending_bot_deliveries()
        .unwrap();
    assert_eq!(
        pending.len(),
        1,
        "shutdown must preserve unsent work for recovery"
    );
    assert!(platform.sent.lock().unwrap().is_empty());
}
