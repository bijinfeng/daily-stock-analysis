//! Durable analysis supervision and portfolio submissions over the cooperative queue.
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

/// One screening pick, keyed durably by run, stock and report type.
pub struct ScreeningAnalysisRequest {
    pub run_id: String,
    pub stock_code: String,
    pub stock_name: String,
    pub report_type: String,
}

// Only finance-agnostic control data lives with the Database owner: no service,
// executor, or Database reference can form an owner/runtime reference cycle.
struct AnalysisJobOwner {
    queue: JobQueue,
    pending_writes: Arc<Mutex<BTreeMap<String, (String, Value)>>>,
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
    /// Construct an adapter over this Database owner's shared control state.
    /// Only the first successful initialization recovers abandoned active rows;
    /// later adapters reuse live ownership and pending writes. Failed recovery
    /// is retryable. Recovery never replays execution; resubmission gets a new ID.
    pub fn new(service: AnalysisService, queue: JobQueue) -> Result<Self, ApiError> {
        let owner = service.database().owner_local(|| {
            recover_jobs(service.database()).map_err(|error| {
                tracing::error!(?error, "analysis recovery unavailable");
                ApiError::service_unavailable(
                    "analysis startup recovery unavailable; retry request",
                )
            })?;
            Ok::<_, ApiError>(AnalysisJobOwner {
                queue,
                pending_writes: Arc::new(Mutex::new(BTreeMap::new())),
            })
        })?;
        Ok(Self {
            service,
            queue: owner.queue.clone(),
            timeout: Duration::from_secs(30),
            pending_writes: owner.pending_writes.clone(),
            executor: Arc::new(|service, registry, request| {
                Box::pin(execute_analysis(service, registry, request))
            }),
        })
    }

    fn retained_outcome(
        &self,
        id: &str,
        fallback: (&'static str, Option<&'static str>, Option<String>),
    ) -> (&'static str, Option<&'static str>, Option<String>) {
        use dsa_service_jobs::JobState;
        match self.queue.get(id) {
            Some(job) if job.state == JobState::Succeeded => ("completed", None, None),
            Some(job) if job.state == JobState::Failed && fallback.0 != "failed" => {
                ("failed", Some("execution_failed"), Some(job.message))
            }
            Some(job) if job.state == JobState::Cancelled => (
                "cancelled",
                Some("cancelled"),
                Some("analysis cancelled".into()),
            ),
            Some(job) if job.state == JobState::TimedOut => (
                "timed_out",
                Some("timed_out"),
                Some("analysis exceeded execution timeout".into()),
            ),
            _ => fallback,
        }
    }

    // Queue success carries no analysis output. Only a durable completed result
    // or this supervisor's worker output can authorize analysis completion.
    fn stored_completed_result(&self, id: &str) -> Result<Option<Value>, ApiError> {
        let row = load_job(self.service.database(), id).map_err(|error| {
            tracing::error!(task_id = %id, ?error, "completed analysis result unavailable");
            Self::result_unavailable()
        })?;
        Ok(row.and_then(|(_, state, payload)| {
            let has_result = payload["results"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
                || payload
                    .get("report")
                    .is_some_and(|report| !report.is_null());
            (state == "completed" && has_result).then_some(payload)
        }))
    }

    fn result_unavailable() -> ApiError {
        ApiError::service_unavailable("winning analysis result unavailable; retry status query")
    }

    // Retry failed terminal writes on query/resubmission. Until storage accepts
    // the true state, callers see 503 rather than a stranded pending/running row.
    pub(super) fn reconcile_task(&self, id: &str) -> Result<(), ApiError> {
        let mut pending = self
            .pending_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.reconcile_locked(&mut pending, id)
    }

    fn reconcile_locked(
        &self,
        pending: &mut BTreeMap<String, (String, Value)>,
        id: &str,
    ) -> Result<(), ApiError> {
        if let Some((state, payload)) = pending.get(id) {
            update_job(self.service.database(), id, state, payload).map_err(|error| {
                tracing::error!(task_id = %id, ?error, "analysis state persistence unavailable");
                ApiError::service_unavailable(
                    "analysis state could not be persisted; retry status query",
                )
            })?;
            pending.remove(id);
        }
        Ok(())
    }

    // Lock order: pending writes -> SQLite -> queue (SQLite is released before
    // inspecting the queue). Finalizers never hold a queue lock while registering
    // a write. Everything here is synchronous; no guard crosses an await.
    fn snapshot<T>(
        &self,
        load: impl FnOnce() -> Result<(T, Vec<String>), ApiError>,
    ) -> Result<T, ApiError> {
        let mut pending = self
            .pending_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for id in pending.keys().cloned().collect::<Vec<_>>() {
            self.reconcile_locked(&mut pending, &id)?;
        }
        let (result, active_ids) = load()?;
        for id in active_ids {
            if self.queue.get(&id).is_some_and(|job| {
                !matches!(
                    job.state,
                    dsa_service_jobs::JobState::Queued | dsa_service_jobs::JobState::Running
                )
            }) {
                // The queue may terminate before its finalizer acquires pending.
                // Do not expose that known stale active DB row in the meantime.
                return Err(ApiError::service_unavailable(
                    "analysis terminal state awaits finalization; retry status query",
                ));
            }
        }
        Ok(result)
    }

    pub(super) fn read_task(&self, id: &str) -> Result<Option<(String, String, Value)>, ApiError> {
        self.snapshot(|| {
            let row = load_job(self.service.database(), id)?;
            let active = row
                .as_ref()
                .is_some_and(|(_, state, _)| matches!(state.as_str(), "pending" | "running"));
            Ok((row, if active { vec![id.to_owned()] } else { vec![] }))
        })
    }

    pub(super) fn read_tasks(&self, limit: i64) -> Result<Vec<Value>, ApiError> {
        self.snapshot(|| {
            let rows = list_task_rows(self.service.database(), limit)?;
            let active = rows
                .iter()
                .filter(|row| matches!(row["status"].as_str(), Some("pending" | "running")))
                .filter_map(|row| row["task_id"].as_str().map(str::to_owned))
                .collect();
            Ok((rows, active))
        })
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
            tracing::error!(task_id = %id, ?error, "terminal analysis state awaits persistence retry");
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
            .and_then(|changed| {
                if changed == 1 {
                    tx.commit()
                } else {
                    Err(rusqlite::Error::QueryReturnedNoRows)
                }
            });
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

    fn submit_screening_batch(
        &self,
        requests: Vec<ScreeningAnalysisRequest>,
        registry: Option<LlmRegistry>,
    ) -> Result<Vec<Value>, ApiError> {
        // Non-HTTP callers must obey the same report policy and batch bound.
        // Validate the entire batch before creating queue or database entries.
        if requests.len() > 10
            || requests.iter().any(|request| {
                request.run_id.trim().is_empty()
                    || request.stock_code.trim().is_empty()
                    || !matches!(
                        request.report_type.as_str(),
                        "simple" | "detailed" | "full" | "brief"
                    )
            })
        {
            return Err(ApiError::bad_request_code(
                "screening_invalid_request",
                "screening analysis requires run_id, stock_code, at most 10 picks and a supported report_type",
            ));
        }
        // Same ownership barrier as snapshot: no finalizer can register a write
        // between reconciliation and duplicate lookup. Order is pending -> DB ->
        // queue; queue operations release their own lock before returning.
        let mut pending = self
            .pending_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for id in pending.keys().cloned().collect::<Vec<_>>() {
            self.reconcile_locked(&mut pending, &id)?;
        }
        let mut created: Vec<(String, Value)> = Vec::new();
        let persisted = (|| {
            let mut conn = self
                .service
                .database()
                .connection()
                .map_err(storage_error)?;
            let tx = conn.transaction().map_err(storage_error)?;
            let mut responses = Vec::new();
            for request in requests {
                let existing: Option<(String, String)> = tx
                    .query_row(
                        "SELECT id, state FROM dsa_jobs WHERE kind = 'analysis' \
                     AND json_extract(payload, '$.task_type') = 'screening_analysis' \
                     AND json_extract(payload, '$.run_id') = ?1 \
                     AND json_extract(payload, '$.stock_code') = ?2 \
                     AND json_extract(payload, '$.report_type') = ?3 LIMIT 1",
                        rusqlite::params![request.run_id, request.stock_code, request.report_type],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(storage_error)?;
                let (id, status) = if let Some((id, state)) = existing {
                    // This is acceptance, not a result query: reuse the durable
                    // identity even if queue termination precedes finalization.
                    // Query readers still guard that gap; registered failed
                    // writes were reconciled (or returned 503) above.
                    (id, job_status(&state))
                } else {
                    let mut payload = json!({
                        "task_type": "screening_analysis", "query_source": "screening",
                        "run_id": request.run_id, "stock_code": request.stock_code,
                        "stock_name": request.stock_name, "report_type": request.report_type,
                        "language": "zh", "status": "pending", "progress": 0, "flow": [],
                    });
                    let id = self.queue.enqueue("analysis", payload.clone());
                    payload["task_id"] = json!(id);
                    payload["trace_id"] = json!(id);
                    // Register cancellation before any fallible storage operation.
                    created.push((id.clone(), payload.clone()));
                    let now = chrono::Utc::now().timestamp();
                    let changed = tx.execute(
                        "INSERT INTO dsa_jobs(id, kind, state, attempts, payload, created_at, updated_at) \
                         VALUES (?1, 'analysis', 'pending', 0, ?2, ?3, ?3)",
                        rusqlite::params![id, payload.to_string(), now],
                    ).map_err(storage_error)?;
                    if changed != 1 {
                        return Err(storage_error("job insert did not persist a row"));
                    }
                    (id, "pending")
                };
                responses.push(json!({
                    "code": request.stock_code, "name": request.stock_name,
                    "task_id": id, "status": status,
                }));
            }
            tx.commit().map_err(storage_error)?;
            Ok(responses)
        })();
        let responses = match persisted {
            Ok(responses) => responses,
            Err(error) => {
                // The transaction has rolled back; nothing was dispatched.
                for (id, _) in created {
                    let _ = self.queue.cancel(&id);
                }
                return Err(error);
            }
        };
        drop(pending);
        for (id, payload) in created {
            let runtime = self.clone();
            let registry = registry.clone();
            tokio::spawn(async move { runtime.run(id, payload, registry).await });
        }
        Ok(responses)
    }

    async fn run(self, id: String, payload: Value, registry: Option<LlmRegistry>) {
        let service = self.service.clone();
        let executor = self.executor.clone();
        let request = AnalyzeRequest {
            codes: vec![
                payload["stock_code"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ],
            report_type: payload["report_type"]
                .as_str()
                .unwrap_or("detailed")
                .to_owned(),
            language: "zh".into(),
        };
        let task_type = payload["task_type"]
            .as_str()
            .unwrap_or("analysis")
            .to_owned();
        let result = self
            .run_task(id.clone(), payload, move || {
                let future = executor(service.clone(), registry.clone(), request.clone());
                Box::pin(async move {
                    let (results, flow) = future.await?;
                    Ok(analysis_result(results, flow))
                })
            })
            .await;
        if let Err(error) = result {
            tracing::debug!(task_id = %id, %task_type, ?error, "analysis finished with an error");
        }
    }

    /// Persist acceptance before dispatch, then detach supervision from the HTTP
    /// future. Dropping a request must not drop the acknowledged job's finalizer.
    pub(super) async fn execute<F>(
        &self,
        kind: &str,
        mut payload: Value,
        executor: F,
    ) -> Result<Value, ApiError>
    where
        F: Fn() -> BoxFuture<Result<Value, String>> + Send + Sync + 'static,
    {
        self.reconcile_pending()?;
        let id = self.queue.enqueue(kind, payload.clone());
        payload["task_id"] = json!(id);
        if let Err(error) = insert_job(self.service.database(), &id, kind, "pending", &payload) {
            let _ = self.queue.cancel(&id);
            return Err(error);
        }
        let runtime = self.clone();
        tokio::spawn(async move { runtime.run_task(id, payload, executor).await })
            .await
            .map_err(|error| ApiError::internal_error(format!("job supervisor failed: {error}")))?
    }

    async fn run_task<F>(
        self,
        id: String,
        mut payload: Value,
        executor: F,
    ) -> Result<Value, ApiError>
    where
        F: Fn() -> BoxFuture<Result<Value, String>> + Send + Sync + 'static,
    {
        payload["status"] = json!("running");
        payload["progress"] = json!(10);
        if let Err(error) = update_job(self.service.database(), &id, "running", &payload) {
            let _ = self
                .queue
                .fail(&id, "cannot persist running analysis state");
            let (state, code, message) = self.retained_outcome(
                &id,
                (
                    "failed",
                    Some("state_persistence_failed"),
                    Some(format!("cannot persist running state: {error:?}")),
                ),
            );
            if state == "completed" {
                // Do not overwrite a stored winner with the unexecuted initial
                // payload, or invent one when the queue has no analysis result.
                if self.stored_completed_result(&id)?.is_none() {
                    return Err(Self::result_unavailable());
                }
                return Err(ApiError::internal_error(
                    "cannot persist running analysis state",
                ));
            }
            payload["status"] = json!(job_status(state));
            payload["progress"] = json!(100);
            payload["error_code"] = json!(code);
            payload["error"] = json!(message);
            self.persist_terminal(&id, state, payload);
            self.reconcile_task(&id)?;
            return Err(ApiError::internal_error(
                "cannot persist running analysis state",
            ));
        }
        let output = Arc::new(Mutex::new(None));
        let queue = self.queue.clone();
        let task_id = id.clone();
        let timeout = self.timeout;
        let slot = output.clone();
        // The separate worker converts panics (including executor construction)
        // into terminal failures. No database write lives in the timed future.
        let outcome = tokio::spawn(async move {
            queue
                .run(&task_id, 1, timeout, move |_, _| {
                    let future = executor();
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
        let (state, error_code, error) = self.retained_outcome(&id, (state, error_code, error));
        let result = output.lock().unwrap_or_else(|e| e.into_inner()).take();
        if state == "completed" {
            if let Some(stored) = self.stored_completed_result(&id)? {
                return Ok(stored);
            }
            if result.is_none() {
                // Retain queue Succeeded, but leave the active durable row for
                // valid finalization/restart recovery. Snapshot readers reject it.
                return Err(Self::result_unavailable());
            }
        }
        payload["status"] = json!(job_status(state));
        payload["progress"] = json!(100);
        if let Some(error) = error {
            payload["error"] = json!(error);
            payload["error_code"] = json!(error_code);
        } else if let Some(result) = result {
            if let (Some(payload), Some(result)) = (payload.as_object_mut(), result.as_object()) {
                payload.extend(result.clone());
            }
        }
        self.persist_terminal(&id, state, payload.clone());
        self.reconcile_task(&id)?;
        if state == "completed" {
            Ok(payload)
        } else {
            Err(ApiError::internal_error(format!(
                "analysis task failed: {}",
                payload["error"]
            )))
        }
    }
}

fn recover_jobs(db: &dsa_service_storage::Database) -> Result<(), ApiError> {
    const OWNED_ACTIVE: &str = "state IN ('pending', 'running') AND (\
        (kind = 'analysis' AND (json_extract(payload, '$.task_type') IN ('analysis', 'portfolio_analysis', 'screening_analysis') \
         OR (json_extract(payload, '$.task_type') IS NULL AND json_extract(payload, '$.query_source') = 'screening'))) \
        OR (kind = 'market_review' AND json_extract(payload, '$.task_type') = 'market_review'))";
    let mut conn = db.connection().map_err(storage_error)?;
    let tx = conn.transaction().map_err(storage_error)?;
    tx.execute(&format!(
        "UPDATE dsa_jobs SET state = 'failed', updated_at = ?1, \
         payload = json_set(payload, '$.status', 'failed', '$.progress', 100, \
         '$.error_code', 'interrupted', '$.error', 'server restarted; resubmit analysis explicitly') \
         WHERE {OWNED_ACTIVE}"), [chrono::Utc::now().timestamp()]).map_err(storage_error)?;
    let remaining: i64 = tx
        .query_row(
            &format!("SELECT count(*) FROM dsa_jobs WHERE {OWNED_ACTIVE}"),
            [],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if remaining != 0 {
        return Err(storage_error("analysis recovery left active rows"));
    }
    tx.commit().map_err(storage_error)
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

/// Submit durable screening picks using the same owner/runtime as analysis
/// queries. Missing or disabled analysis support is an explicit 503.
pub fn submit_screening_analysis(
    state: &ApiState,
    requests: Vec<ScreeningAnalysisRequest>,
) -> Result<Vec<Value>, ApiError> {
    service(state)?;
    job_runtime(state)?.submit_screening_batch(requests, llm_registry(state))
}

#[cfg(test)]
#[path = "portfolio_jobs_tests.rs"]
mod tests;
