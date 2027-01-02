use super::*;

fn fixture() -> PortfolioAnalysisJobs {
    let db = Arc::new(dsa_service_storage::Database::in_memory().unwrap());
    db.migrate().unwrap();
    PortfolioAnalysisJobs::new(AnalysisService::new(db), JobQueue::default()).unwrap()
}

fn origin() -> BotAnalysisOrigin {
    BotAnalysisOrigin {
        platform: "test".into(),
        user_id: "user-a".into(),
        chat_id: "chat-a".into(),
        chat_type: "group".into(),
        message_id: "message-a".into(),
    }
}

#[tokio::test]
async fn bot_admission_is_durable_normalized_and_duplicate_does_not_steal_origin() {
    let mut runtime = fixture();
    let gate = Arc::new(tokio::sync::Notify::new());
    runtime.executor = Arc::new({
        let gate = gate.clone();
        move |_, _, _| {
            let gate = gate.clone();
            Box::pin(async move {
                gate.notified().await;
                Ok((vec![], vec![]))
            })
        }
    });
    let (status, ack) = runtime
        .submit_bot_analysis("SH.600519", origin(), None)
        .unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = ack["task_id"].as_str().unwrap();
    assert_eq!(ack["status"], "pending");
    let (_, _, payload) = runtime.read_task(id).unwrap().unwrap();
    assert_eq!(payload["stock_code"], "600519");
    assert_eq!(payload["bot_origin"]["message_id"], "message-a");
    assert_eq!(payload["bot_origin"]["platform"], "test");
    assert_eq!(payload["bot_origin"]["user_id"], "user-a");
    assert_eq!(payload["bot_origin"]["chat_id"], "chat-a");
    assert_eq!(payload["bot_origin"]["chat_type"], "group");
    let mut another = origin();
    another.chat_id = "other-chat".into();
    let (status, duplicate) = runtime
        .submit_bot_analysis("600519", another, None)
        .unwrap();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(duplicate["existing_task_id"], id);
    assert_eq!(
        runtime
            .service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM dsa_jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    gate.notify_one();
    let terminal = tokio::time::timeout(
        Duration::from_secs(2),
        runtime.wait_bot_terminal(id, &origin()),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(terminal["status"], "completed");
    assert_eq!(terminal["bot_origin"]["chat_id"], "chat-a");
    assert!(
        runtime
            .wait_bot_terminal(id, &origin())
            .await
            .unwrap()
            .is_none()
    );
    let (status, replay) = runtime
        .submit_bot_analysis("600519", origin(), None)
        .unwrap();
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "same source message must not rerun a terminal task"
    );
    assert_eq!(replay["existing_task_id"], id);
    let mut fresh = origin();
    fresh.message_id = "fresh-command".into();
    let (status, _) = runtime.submit_bot_analysis("600519", fresh, None).unwrap();
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "a genuinely new command may rerun a completed stock"
    );
    gate.notify_one();
}

#[tokio::test]
async fn bot_failure_is_claimed_once_across_adapters_and_wrong_origin_cannot_claim() {
    let mut runtime = fixture();
    runtime.executor = Arc::new(|_, _, _| Box::pin(async { Err("local fixture failure".into()) }));
    let (_, ack) = runtime
        .submit_bot_analysis("600519", origin(), None)
        .unwrap();
    let id = ack["task_id"].as_str().unwrap();
    let second = PortfolioAnalysisJobs::new(runtime.service.clone(), JobQueue::default()).unwrap();
    let mut wrong = origin();
    wrong.user_id = "another-user".into();
    assert!(runtime.wait_bot_terminal(id, &wrong).await.is_err());
    let source = origin();
    let (one, two) = tokio::join!(
        runtime.wait_bot_terminal(id, &source),
        second.wait_bot_terminal(id, &source)
    );
    let received: Vec<_> = [one.unwrap(), two.unwrap()].into_iter().flatten().collect();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0]["status"], "failed");
    assert!(
        received[0]["error"]
            .as_str()
            .unwrap()
            .contains("local fixture failure")
    );
    assert!(
        second
            .wait_bot_terminal(id, &origin())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn invalid_bot_input_and_failed_insert_never_dispatch_execution() {
    let mut runtime = fixture();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    runtime.executor = Arc::new({
        let calls = calls.clone();
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok((vec![], vec![])) })
        }
    });
    for invalid in ["", "bad!!!", "600519 000001"] {
        assert!(
            runtime
                .submit_bot_analysis(invalid, origin(), None)
                .is_err(),
            "{invalid}"
        );
    }
    runtime.service.connection().unwrap().execute_batch("CREATE TRIGGER reject_bot BEFORE INSERT ON dsa_jobs BEGIN SELECT RAISE(ABORT, 'fixture rejected'); END;").unwrap();
    assert!(
        runtime
            .submit_bot_analysis("600519", origin(), None)
            .is_err()
    );
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
