# Screening analyze-top real execution consumer design

## Intent

Close the audit gap where `POST /api/v1/screening/runs/{run_id}/analyze-top` only inserts
unowned `dsa_jobs` rows: the rows have no `task_type`, no queue entry, no executor and no
terminal transition. The handler acknowledges "submitted" while nothing ever runs and the
existing analysis status/history routes keep returning `pending`.

## Baseline evidence (77c63fe17e9924ba53fce9f20507e080eba19b5c)

- `crates/dsa-service-screening-api/src/lib.rs:722-788`: handler validates the run and
  report type, then loops `INSERT INTO dsa_jobs(... kind='analysis', state='pending')` with a
  random UUID, payload `{task_id, stock_code, stock_name, report_type, run_id, query_source}`
  and no `task_type`. No transaction, no queue, no runtime, no analysis service check.
- `crates/dsa-service-analysis-api/src/portfolio_jobs.rs:225-299`: private
  `submit` is portfolio-specific but already proves durable persist-before-dispatch,
  active dedupe, queue cancellation on failed insert, and detached supervision through
  `run_task`.
- `crates/dsa-service-analysis-api/src/portfolio_jobs.rs:473-495`: startup recovery
  covers only `analysis`/`portfolio_analysis` task types and `market_review`, so legacy
  screening pending/running rows are never reconciled.
- `server/src/lib.rs:589-599`: one shared `PortfolioAnalysisJobs` runtime is attached when
  the analysis service is composed. With both analysis and screening services present, the
  runtime and all existing status/list/flow/SSE/history routes are already available.

## Chosen minimal architecture

Extend the existing shared analysis API contract and reuse `PortfolioAnalysisJobs`; do not
create another queue, table, schema migration, registry dependency or request-local fake
async path.

### Public contract additions (analysis API)

In `crates/dsa-service-analysis-api/src/portfolio_jobs.rs`:

```rust
pub struct ScreeningAnalysisRequest {
    pub run_id: String,
    pub stock_code: String,
    pub stock_name: String,
    pub report_type: String,
}

pub fn submit_screening_analysis(
    state: &ApiState,
    requests: Vec<ScreeningAnalysisRequest>,
) -> Result<Vec<Value>, ApiError>;
```

`submit_screening_analysis` calls `service(state)?` (registered/enabled analysis plugin plus
attached `AnalysisService`) and then the shared `job_runtime(state)?` (server-attached
runtime or the same lazy `SyncJobRuntime` owner used by analysis adapters), returning an
explicit 503 when analysis support is missing. It never returns before the row is durable
and the worker is scheduled.

A private `PortfolioAnalysisJobs::submit_screening_batch(requests, registry)` uses the
existing `pending_writes` reconciliation, `queue`, `run_task`, and `executor` seam.

Persisted screening payload adds:

```json
{
  "task_type": "screening_analysis",
  "query_source": "screening",
  "run_id": "...",
  "stock_code": "600001",
  "stock_name": "...",
  "report_type": "detailed",
  "language": "zh",
  "status": "pending",
  "progress": 0,
  "flow": []
}
```

Execution reuses `execute_analysis` with one code, the requested `report_type`, and language
`zh`, producing the normal stored `analysis_history` report and `analysis_result`. Existing
`GET /api/v1/analysis/status/{task_id}`, `/tasks`, `/tasks/{task_id}/flow`, history detail,
and the job row all observe the real lifecycle:

- `pending -> running -> completed` with `record_id`/`report` in status and real history;
- executor error/panic -> `failed` (`error_code=execution_failed`/`executor_panicked`);
- timeout -> durable `timed_out` (`error_code=timed_out`, public status `failed`);
- cancellation -> `cancelled` (`error_code=cancelled`);
- restart of active rows -> `failed` with `error_code=interrupted`, no replay.

### Idempotency and batch atomicity

- Identity key: `(task_type='screening_analysis', run_id, stock_code, report_type)`. One
  durable job per screening run/stock/report type, regardless of `top_n` for later larger
  batches. Repeated/concurrent identical requests, including after a terminal state, return
  the existing task IDs and never enqueue or execute another analysis/history row.
- `submit_screening_batch` runs one SQLite transaction on the database owner connection:
  for each pick, query the key inside the transaction; reuse existing rows (any state),
  otherwise enqueue the in-memory job and insert its pending row with checked `changed == 1`.
  If any insert/commit fails, roll back the transaction and cancel every newly enqueued
  queue entry before returning the storage error. Nothing is spawned until commit succeeds,
  so a later-row failure leaves zero new pending rows, zero history, and zero dispatch.
- Duplicate response entries preserve existing fields `code`, `name`, `task_id`, `status`.
  Newly created entries report `pending`; reused entries report the persisted public status
  (`pending`/`running`/`completed`/`failed`/`cancelled`). Submission never labels a newly
  accepted job `completed`.
- After commit, each newly created job is supervised by a detached `tokio::spawn` calling
  `run_screening` -> existing `run_task`; request cancellation cannot drop finalization.

### Recovery

Extend `recover_jobs`'s `OWNED_ACTIVE` predicate to include:

- `task_type = 'screening_analysis'` rows; and
- legacy orphan `kind='analysis'` rows with `task_type IS NULL` and
  `query_source = 'screening'` (the exact shape written by the old handler).

Recovery still only marks active rows `failed` with `error_code=interrupted`; it never
replays work and leaves unrelated task types/kinds untouched.

### Screening API handler

`analyze_top` keeps its existing request/response shape (`run_id`, `top_n`, `report_type`,
`requested`, `analyzed[{code,name,task_id,status}]`, `message`) and validation. It builds
`ScreeningAnalysisRequest` values from the selected picks and calls
`submit_screening_analysis`; it no longer opens SQLite or fabricates queue state itself.
Missing analysis support returns 503 and writes nothing. Existing public fields remain
compatible; submission acknowledgement is not completion.

### Dependency/wiring scope

- `crates/dsa-service-screening-api/Cargo.toml`: add local path dependency on the
  analysis API crate; Cargo.lock changes only that local package edge (no new registry
  versions/checksums, no schema migration).
- Server composition already attaches one shared runtime when analysis is present; no new
  queue/runtime per request. Normal full server composition therefore needs no new lifecycle
  plumbing; tests must still prove composed HTTP behavior through `build_router_full`.
- Existing screening API unit fixture that currently attaches only screening support will
  be updated in the green step to attach analysis support (or split missing-analysis 503
  coverage) because acknowledge-without-analysis is the removed defect.

## Non-goals and limits

- Do not modify UI, `src/api.ts`, market, portfolio, agent, or alert modules; no new HTTP
  route, no cancel/resume endpoint, no durable queue lease, no automatic replay.
- Timeout stays the existing cooperative 30s timeout; blocking SQLite/provider work is not
  preempted and started history writes are not rolled back.
- Legacy orphan rows are failed as interrupted; resubmitting the same screening batch
  creates new real tasks (dedupe keys only new `screening_analysis` rows).
- No real network/LLM credentials/data in tests; tests use deterministic pipeline output,
  real SQLite triggers for injected failures, and a blocking fixture provider only at the
  external LLM boundary.

## Test-first mapping (red tests in `server/tests/screening_analyze_top.rs`)

| Test | Mutation it catches |
| --- | --- |
| `analyze_top_executes_real_analysis_through_status_and_history` | Handler returns pending-only rows / no dispatch / fake completed; status or history not wired to executor. |
| `concurrent_analyze_top_batch_is_idempotent_and_runs_once` | Duplicate key missing/not atomic; concurrent requests create different task IDs, extra jobs, or extra history. |
| `repeated_analyze_top_after_terminal_reuses_tasks_and_history` | Dedupe limited to active states; terminal resubmission re-executes or adds jobs/history. |
| `legacy_screening_pending_job_is_interrupted_on_restart` | Recovery predicate omits legacy `query_source=screening` rows; orphan stays pending after restart. |
| `analyze_top_insert_failure_leaves_no_pending_rows_or_history` | Handler inserts per row without transaction/rollback; later insert failure leaves orphan pending row; failed batch retry broken. |
| `analyze_top_without_analysis_service_is_unavailable` | Missing analysis support still inserts pending rows and returns success. |
| `analyze_top_pipeline_failure_is_queryable_failed_terminal` | Execution failures are swallowed or left pending instead of durable failed status with error. |
| `analyze_top_timeout_is_terminal_and_not_overwritten` | Screening path bypasses runtime timeout/finalizer; timed-out work stays pending or late success overwrites terminal. |
| `analyze_top_batch_returns_pending_acknowledgement` (asserted inside execution/idempotency tests) | Submit response pretends newly created jobs are already completed. |
