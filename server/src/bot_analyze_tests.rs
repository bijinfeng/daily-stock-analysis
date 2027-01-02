use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::{Condvar, Mutex};

#[path = "bot_lifecycle_tests.rs"]
mod lifecycle_tests;

struct LocalPlatform {
    sent: Mutex<Vec<BotReply>>,
    fail: bool,
    configured: AtomicBool,
    configuration_checks: AtomicUsize,
}
impl Default for LocalPlatform {
    fn default() -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            fail: false,
            configured: AtomicBool::new(true),
            configuration_checks: AtomicUsize::new(0),
        }
    }
}
#[async_trait]
impl bot_core::BotPlatform for LocalPlatform {
    fn id(&self) -> &str {
        "test"
    }
    fn manifest_id(&self) -> &str {
        "bot.test"
    }
    fn display_name(&self) -> &str {
        "Local fixture"
    }
    fn is_configured(&self) -> bool {
        self.configuration_checks.fetch_add(1, Ordering::SeqCst);
        self.configured.load(Ordering::SeqCst)
    }
    async fn connect(&self) -> Result<Box<dyn bot_core::BotConnection>, BotError> {
        unreachable!()
    }
    fn parse_event(&self, _: &Value) -> Result<Option<BotMessage>, BotError> {
        unreachable!()
    }
    async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
        self.sent.lock().unwrap().push(reply.clone());
        if self.fail {
            Err(BotError::Unavailable("local send failure".into()))
        } else {
            Ok(())
        }
    }
}

fn backend(
    db: Arc<Database>,
    platform: Arc<LocalPlatform>,
    llm: Option<LlmRegistry>,
) -> Arc<ServerBotBackend> {
    let registry = BotRegistry::default();
    registry.register(platform);
    Arc::new(ServerBotBackend {
        market: None,
        analysis_jobs: Some(
            PortfolioAnalysisJobs::new(
                analysis_core::service::AnalysisService::new(db.clone()),
                dsa_service_jobs::JobQueue::default(),
            )
            .unwrap(),
        ),
        llm,
        registry,
        sessions: BotSessionStore::new(db),
        analysis_enabled: Arc::new(AtomicBool::new(true)),
        llm_enabled: Arc::new(AtomicBool::new(true)),
        recovery_started: AtomicBool::new(false),
        deliveries: BotDeliveries::default(),
        #[cfg(feature = "agent-core")]
        agent: None,
        platform_count: 1,
    })
}
fn database() -> Arc<Database> {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    db
}
fn message(id: &str) -> BotMessage {
    BotMessage::new("test", "chat-a", "/analyze 600519")
        .with_user("user-a")
        .with_chat_type("group")
        .with_message_id(id)
}
async fn wait_send(platform: &LocalPlatform) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while platform.sent.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("terminal reply must be delivered");
}

#[tokio::test]
async fn analyze_without_old_report_accepts_a_new_durable_task() {
    let db = database();
    let platform = Arc::new(LocalPlatform::default());
    let backend = backend(db.clone(), platform.clone(), None);
    let dispatcher = BotDispatcher::new(db.clone(), backend);
    let reply = dispatcher
        .dispatch(message("message-a"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        reply.text.contains("task_id"),
        "expected task acknowledgement, got: {}",
        reply.text
    );
    assert!(
        reply.text.contains("accepted"),
        "missing acceptance: {}",
        reply.text
    );
    let count: i64 = db
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM dsa_jobs WHERE kind = 'analysis'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        count, 1,
        "analyze must create a task without a previous report"
    );
    wait_send(&platform).await;
    let sent = platform.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("completed"));
    assert_eq!(sent[0].chat_id, "chat-a");
    assert_eq!(sent[0].reply_to.as_deref(), Some("message-a"));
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
    calls: Arc<AtomicUsize>,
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        let mut released = self.gate.0.lock().unwrap();
        while !*released {
            released = self.gate.1.wait(released).unwrap();
        }
        Ok(llm_core::ChatResponse {
            content: "new local narrative".into(),
            model: "fixture-model".into(),
            provider: "fixture".into(),
            usage: Default::default(),
            finish_reason: None,
            latency_ms: 0,
        })
    }
}

#[tokio::test]
async fn slow_analysis_acknowledges_duplicates_do_not_execute_and_only_origin_gets_terminal() {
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
        calls: calls.clone(),
    }));
    let backend = backend(db.clone(), platform.clone(), Some(registry));
    let dispatcher = BotDispatcher::new(db.clone(), backend.clone());
    let accepted = tokio::time::timeout(
        Duration::from_millis(250),
        dispatcher.dispatch(message("original")),
    )
    .await
    .expect("ACK must not await the slow job")
    .unwrap()
    .unwrap();
    assert!(accepted.text.contains("accepted"));
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    let duplicate = dispatcher
        .dispatch(message("repeat"))
        .await
        .unwrap()
        .unwrap();
    assert!(duplicate.text.contains("duplicate (409)"));
    let other = message("other").with_user("other-user");
    assert!(
        dispatcher
            .dispatch(other)
            .await
            .unwrap()
            .unwrap()
            .text
            .contains("duplicate")
    );
    assert!(
        dispatcher
            .dispatch(message("original"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(platform.sent.lock().unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(release);
    wait_send(&platform).await;
    let source = BotAnalysisOrigin {
        platform: "test".into(),
        user_id: "user-a".into(),
        chat_id: "chat-a".into(),
        chat_type: "group".into(),
        message_id: "original".into(),
    };
    let jobs = backend.analysis_jobs.as_ref().unwrap();
    let id: String = db
        .connection()
        .unwrap()
        .query_row("SELECT id FROM dsa_jobs", [], |r| r.get(0))
        .unwrap();
    // Simulate a second observer/recovery pass, not a second network receipt.
    assert!(
        jobs.wait_bot_terminal(&id, &source)
            .await
            .unwrap()
            .is_none()
    );
    let sent = platform.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].chat_id, "chat-a");
    assert_eq!(sent[0].reply_to.as_deref(), Some("original"));
    assert!(sent[0].text.contains("completed"));
    assert!(sent[0].text.contains("new local narrative"));
    let origin: String = db
        .connection()
        .unwrap()
        .query_row(
            "SELECT json_extract(payload, '$.bot_origin.user_id') FROM dsa_jobs",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        origin, "user-a",
        "duplicate must never steal notification ownership"
    );
}

#[tokio::test]
async fn failed_analysis_sends_one_failed_terminal_and_send_error_is_not_retried() {
    for fail_send in [false, true] {
        let db = database();
        db.connection()
            .unwrap()
            .execute_batch("DROP TABLE stock_daily")
            .unwrap();
        let platform = Arc::new(LocalPlatform {
            fail: fail_send,
            ..Default::default()
        });
        let backend = backend(db.clone(), platform.clone(), None);
        let dispatcher = BotDispatcher::new(db, backend.clone());
        assert!(
            dispatcher
                .dispatch(message("failed"))
                .await
                .unwrap()
                .unwrap()
                .text
                .contains("accepted")
        );
        wait_send(&platform).await;
        backend.recovery_started.store(false, Ordering::SeqCst);
        backend.resume_deliveries();
        tokio::task::yield_now().await;
        let sent = platform.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].text.contains("分析失败 failed"));
        assert_eq!(sent[0].reply_to.as_deref(), Some("failed"));
    }
}

#[tokio::test]
async fn disabled_analysis_or_platform_does_not_create_a_task() {
    let db = database();
    let backend = backend(db.clone(), Arc::new(LocalPlatform::default()), None);
    backend.analysis_enabled.store(false, Ordering::SeqCst);
    assert!(
        backend
            .submit_analysis("600519", &message("disabled"))
            .await
            .is_err()
    );
    backend.analysis_enabled.store(true, Ordering::SeqCst);
    backend.registry.set_enabled("test", false);
    assert!(
        backend
            .submit_analysis("600519", &message("disabled-platform"))
            .await
            .is_err()
    );
    assert_eq!(
        db.connection()
            .unwrap()
            .query_row("SELECT count(*) FROM dsa_jobs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
