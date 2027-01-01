//! Durable portfolio submissions over the existing cooperative analysis queue.
//!
//! Initialize once per database owner at startup. The queue is not durable: an
//! interrupted task is explicitly failed, never silently replayed on restart.

use super::*;
use dsa_service_jobs::{BoxFuture, JobError};
use std::sync::Mutex;

type AnalysisOutput = (Vec<Value>, Vec<Value>);
type Executor = Arc<
    dyn Fn(
            AnalysisService,
            Option<LlmRegistry>,
            AnalyzeRequest,
        ) -> BoxFuture<Result<AnalysisOutput, String>>
        + Send
        + Sync,
>;

pub struct PortfolioAnalysisRequest {
    pub stock_code: String,
    pub account_id: i64,
    pub analysis_phase: String,
    pub force: bool,
}

#[derive(Clone)]
pub struct PortfolioAnalysisJobs {
    service: AnalysisService,
    queue: JobQueue,
    timeout: Duration,
    executor: Executor,
    pending_writes: Arc<Mutex<BTreeMap<String, (String, Value)>>>,
}

impl PortfolioAnalysisJobs {
    /// Must be called once at startup, before accepting requests (not per request).
    /// Existing pending/running portfolio jobs belonged to a lost in-memory
    /// executor. Mark them failed; resubmission is explicit and gets a new ID.
    pub fn new(service: AnalysisService, queue: JobQueue) -> Result<Self, ApiError> {
        let runtime = Self {
            service,
            queue,
            timeout: Duration::from_secs(30),
            pending_writes: Arc::new(Mutex::new(BTreeMap::new())),
            executor: Arc::new(|service, registry, request| {
                Box::pin(execute_analysis(service, registry, request))
            }),
        };
        let conn = runtime
            .service
            .database()
            .connection()
            .map_err(storage_error)?;
        conn.execute(
            "UPDATE dsa_jobs SET state = 'failed', updated_at = ?1, \
             payload = json_set(payload, '$.status', 'failed', '$.progress', 100, \
             '$.error_code', 'interrupted', '$.error', 'server restarted; resubmit analysis explicitly') \
             WHERE kind = 'analysis' AND state IN ('pending', 'running') \
             AND json_extract(payload, '$.task_type') = 'portfolio_analysis'",
            [chrono::Utc::now().timestamp()],
        ).map_err(storage_error)?;
        drop(conn);
        Ok(runtime)
    }

    // Retry failed terminal writes on query/resubmission. Until storage accepts
    // the true state, callers see 503 rather than a stranded pending/running row.
    pub(super) fn reconcile_task(&self, id: &str) -> Result<(), ApiError> {
        let mut pending = self
            .pending_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((state, payload)) = pending.get(id) {
            update_job(self.service.database(), id, state, payload).map_err(|error| {
                tracing::error!(task_id = %id, ?error, "portfolio analysis state persistence unavailable");
                ApiError::service_unavailable("portfolio analysis state could not be persisted; retry status query")
            })?;
            pending.remove(id);
        }
        Ok(())
    }

    pub(super) fn reconcile_pending(&self) -> Result<(), ApiError> {
        let ids: Vec<String> = self
            .pending_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.reconcile_task(&id)?;
        }
        Ok(())
    }

    fn persist_terminal(&self, id: &str, state: &str, payload: Value) {
        self.pending_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), (state.to_owned(), payload));
        if let Err(error) = self.reconcile_task(id) {
            tracing::error!(task_id = %id, ?error, "terminal portfolio analysis state awaits persistence retry");
        }
    }

    fn submit(
        &self,
        request: PortfolioAnalysisRequest,
        registry: Option<LlmRegistry>,
    ) -> Result<Value, ApiError> {
        self.reconcile_pending()?;
        // The database mutex/transaction serializes duplicate detection with insert.
        // Only active equivalent work is reused; terminal tasks always get a new
        // execution (there is no completed-result cache). Force is retained as
        // context, but never bypasses active-job deduplication.
        let mut conn = self
            .service
            .database()
            .connection()
            .map_err(storage_error)?;
        let tx = conn.transaction().map_err(storage_error)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT payload FROM dsa_jobs WHERE kind = 'analysis' \
             AND state IN ('pending', 'running') \
             AND json_extract(payload, '$.task_type') = 'portfolio_analysis' \
             AND json_extract(payload, '$.portfolio_account_id') = ?1 \
             AND json_extract(payload, '$.stock_code') = ?2 \
             AND json_extract(payload, '$.analysis_phase') = ?3 LIMIT 1",
                rusqlite::params![
                    request.account_id,
                    request.stock_code,
                    request.analysis_phase
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_error)?;
        if let Some(payload) = existing {
            let payload: Value = serde_json::from_str(&payload).map_err(storage_error)?;
            return Ok(acknowledgement(&payload, true));
        }
        let mut payload = json!({
            "task_type": "portfolio_analysis", "stock_code": request.stock_code,
            "stock_codes": [request.stock_code], "portfolio_account_id": request.account_id,
            "analysis_phase": request.analysis_phase, "force": request.force,
            "report_type": "detailed", "language": "zh", "status": "pending",
            "progress": 0, "flow": [],
            "message": format!("{}分析任务已加入队列: {}", if request.force { "强制" } else { "" }, request.stock_code),
        });
        let id = self.queue.enqueue("analysis", payload.clone());
        payload["task_id"] = json!(id);
        payload["trace_id"] = json!(id);
        let now = chrono::Utc::now().timestamp();
        let persisted = tx
            .execute(
                "INSERT INTO dsa_jobs(id, kind, state, attempts, payload, created_at, updated_at) \
             VALUES (?1, 'analysis', 'pending', 0, ?2, ?3, ?3)",
                rusqlite::params![id, payload.to_string(), now],
            )
            .and_then(|_| tx.commit());
        if let Err(error) = persisted {
            // No runner was dispatched; do not acknowledge a phantom durable job.
            let _ = self.queue.cancel(&id);
            return Err(storage_error(error));
        }
        drop(conn);
        let response = acknowledgement(&payload, false);
        let runtime = self.clone();
        tokio::spawn(async move {
            runtime.run(id, payload, registry).await;
        });
        Ok(response)
    }

    async fn run(self, id: String, mut payload: Value, registry: Option<LlmRegistry>) {
        payload["status"] = json!("running");
        payload["progress"] = json!(10);
        if let Err(error) = update_job(self.service.database(), &id, "running", &payload) {
            tracing::error!(task_id = %id, ?error, "cannot persist running portfolio analysis");
            let _ = self.queue.cancel(&id);
            payload["status"] = json!("failed");
            payload["progress"] = json!(100);
            payload["error_code"] = json!("state_persistence_failed");
            payload["error"] = json!(format!("cannot persist running state: {error:?}"));
            self.persist_terminal(&id, "failed", payload);
            return;
        }
        let output = Arc::new(Mutex::new(None));
        let queue = self.queue.clone();
        let service = self.service.clone();
        let executor = self.executor.clone();
        let task_id = id.clone();
        let timeout = self.timeout;
        let request = AnalyzeRequest {
            codes: vec![
                payload["stock_code"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ],
            report_type: "detailed".into(),
            language: "zh".into(),
        };
        let slot = output.clone();
        // Supervise a separate task so even an executor panic becomes a durable
        // terminal failure instead of leaving the acknowledged job running forever.
        let outcome = tokio::spawn(async move {
            queue
                .run(&task_id, 1, timeout, move |_, _| {
                    let future = executor(service.clone(), registry.clone(), request.clone());
                    let slot = slot.clone();
                    Box::pin(async move {
                        let result = future.await?;
                        *slot
                            .lock()
                            .map_err(|_| "analysis result mutex poisoned".to_owned())? =
                            Some(result);
                        Ok(())
                    })
                })
                .await
        })
        .await;
        let (state, error_code, error) = match outcome {
            Ok(Ok(_)) => ("completed", None, None),
            Ok(Err(JobError::Cancelled(_))) => (
                "cancelled",
                Some("cancelled"),
                Some("analysis cancelled".to_owned()),
            ),
            Ok(Err(JobError::Timeout(_))) => (
                "timed_out",
                Some("timed_out"),
                Some("analysis exceeded execution timeout".to_owned()),
            ),
            Ok(Err(error)) => ("failed", Some("execution_failed"), Some(error.to_string())),
            Err(error) => (
                "failed",
                Some("executor_panicked"),
                Some(format!("analysis executor panic/join failure: {error}")),
            ),
        };
        payload["status"] = json!(if state == "timed_out" {
            "failed"
        } else {
            state
        });
        payload["progress"] = json!(100);
        if let Some(error) = error {
            payload["error"] = json!(error);
            payload["error_code"] = json!(error_code);
        } else if let Some((results, flow)) =
            output.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            let first = results.first().cloned().unwrap_or(Value::Null);
            payload["record_id"] = first["record_id"].clone();
            payload["query_id"] = first["query_id"].clone();
            payload["report"] = first["report"].clone();
            payload["message"] = json!(format!("分析完成，共 {} 条", results.len()));
            payload["results"] = json!(results);
            payload["flow"] = json!(flow);
        }
        self.persist_terminal(&id, state, payload);
    }
}

fn acknowledgement(payload: &Value, duplicate: bool) -> Value {
    json!({
        "task_id": payload["task_id"], "trace_id": payload["trace_id"],
        "status": payload["status"], "message": payload["message"],
        "analysis_phase": payload["analysis_phase"], "duplicate": duplicate,
    })
}

/// Called only after the portfolio adapter validates a nonzero, unambiguous
/// position. Missing/disabled analysis infrastructure is an explicit 503.
pub fn submit_position_analysis(
    state: &ApiState,
    request: PortfolioAnalysisRequest,
) -> Result<Value, ApiError> {
    service(state)?;
    let runtime = state.extension::<PortfolioAnalysisJobs>().ok_or_else(|| {
        ApiError::service_unavailable("portfolio analysis executor is not attached")
    })?;
    runtime.submit(request, llm_registry(state))
}

#[cfg(test)]
#[path = "portfolio_jobs_tests.rs"]
mod tests;
