# Screening analyze-top execution consumer implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make `POST /api/v1/screening/runs/{run_id}/analyze-top` submit a durable, executed,
queryable batch of analysis tasks through the existing shared analysis job supervisor.

**Architecture:** Extend the shared analysis API contract with a screening batch request and
controlled submission over `PortfolioAnalysisJobs` (`dsa_jobs` + `JobQueue` + `run_task` +
existing `execute_analysis`). One transaction deduplicates by `(task_type='screening_analysis',
run_id, stock_code, report_type)`, persists all new pending rows and only then detaches
workers; failures roll back/cancel all new queue entries. Recovery also fails legacy orphan
screening rows as `interrupted` without replay.

**Tech stack:** Rust, Axum, Tokio, SQLite/rusqlite; no schema migration, no new registry
dependencies, no new queue.

**Spec:** `docs/superpowers/specs/2027-01-01-screening-analyze-top-consumer-design.md`.

## Global constraints

- Baseline: `77c63fe17e9924ba53fce9f20507e080eba19b5c` on
  `feat/screening-analyze-top-consumer`; prior locked screening tests: 22 passed.
- Work only in this isolated worktree. Do not touch UI, `src/api.ts`, market, portfolio,
  agent, or alert modules. Do not modify `dsa-jobs`/`storage` unless a verified necessity
  appears (design expects none).
- Strict TDD: red behavior tests must compile against current production code and fail on
  behavior before production edits; record exact commands/exit/output. No production
  behavior changes in the RED task.
- Keep public analyze-top request/response fields and analysis status/list/flow/history
  compatibility. Persist before dispatch; never report submit acknowledgement as completion.
- No fake async, no new queue, no durable replay, no request-local runtime construction.
- Commit/push/PR/merge only after all green, review, workspace/server/xtask tests and
  `git diff --check`; ordinary merge only with current head CI green and mergeable.

## Task 1 (RED ONLY, completed baseline): design, plan, executable failing proof

**Files:**
- Create: `docs/superpowers/specs/2027-01-01-screening-analyze-top-consumer-design.md`
- Create: `docs/superpowers/plans/2027-01-01-screening-analyze-top-consumer.md`
- Create: `server/tests/screening_analyze_top.rs`

**Test seam:** server integration tests build the production composed router via
`dsa_server::build_router_full` with real `screening-core`/`analysis-core` plugins and
services over a real SQLite `Database`; all requests go through existing public HTTP
endpoints (`/api/v1/screening/screen`, `/screening/runs/{run_id}/analyze-top`,
`/api/v1/analysis/status/{id}`, `/tasks/{id}/flow`, `/history/{record_id}`, `/analysis/tasks`).
Failures use SQLite triggers; timeout uses a blocking fixture `LlmProvider` at the external
LLM boundary plus `tokio::time::advance(31s)` under paused time. No network and no test-only
production methods are added. No dependency or Cargo.lock change is needed for server tests.

- [x] Inspect current analyze-top handler, shared analysis supervisor, recovery query,
  server composition and existing test fixtures; record baseline design/signatures.
- [x] Add server integration regression tests covering:
  - [x] `analyze_top_executes_real_analysis_through_status_and_history` (real terminal
        progression, saved history, pending submit acknowledgement, stable repeated reads).
  - [x] `concurrent_analyze_top_batch_is_idempotent_and_runs_once` (same task IDs for
        concurrent identical batches, one job/history per pick).
  - [x] `repeated_analyze_top_after_terminal_reuses_tasks_and_history` (terminal dedupe, no
        extra execution/history).
  - [x] `legacy_screening_pending_job_is_interrupted_on_restart` (file DB reopen, legacy
        `query_source=screening` pending row becomes `failed` + `error_code=interrupted`).
  - [x] `analyze_top_insert_failure_leaves_no_pending_rows_or_history` (row-count trigger
        rejects second insert; zero new pending rows/history; retry after removing trigger
        creates the full batch).
  - [x] `analyze_top_without_analysis_service_is_unavailable` (explicit 503, zero rows).
  - [x] `analyze_top_pipeline_failure_is_queryable_failed_terminal` (drop `stock_daily`;
        durable failed status with error, no history).
  - [x] `analyze_top_timeout_is_terminal_and_not_overwritten` (blocking provider; advance
        timeout; status failed/timed_out, late release does not overwrite terminal).
- [x] Run the selected red command, confirm every test compiles and fails behaviorally
  (no compile errors), and record actual exit/output in the plan/report.
- [x] Confirm `git status` shows only spec/plan/test files (no production edits), and
  `git diff --check` clean.

### RED evidence (actual)

Command:

```text
cargo test --locked -p dsa-server --test screening_analyze_top -- --nocapture
```

Result: compiled (`Finished test profile ... in 6.67s`), exited `101`, and ran 8 tests:
`test result: FAILED. 0 passed; 8 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.15s`. Failures were behavioral:

- `analyze_top_executes_real_analysis_through_status_and_history`: task stayed
  `status=pending`, `task_type=analysis`, `record_id=null` until the 3s terminal wait expired.
- `concurrent_analyze_top_batch_is_idempotent_and_runs_once`: two concurrent identical
  requests returned different task ID maps / duplicate pending rows.
- `repeated_analyze_top_after_terminal_reuses_tasks_and_history`: first batch never left
  pending, so terminal reuse could not occur.
- `legacy_screening_pending_job_is_interrupted_on_restart`: reopened DB status returned
  `status=pending`, `error_code=null`; expected `failed`/`interrupted`.
- `analyze_top_insert_failure_leaves_no_pending_rows_or_history`: after injected second
  insert failure response was 500, but `dsa_jobs` analysis row count was `1`, expected `0`.
- `analyze_top_without_analysis_service_is_unavailable`: returned `200 OK` with two pending
  task entries and persisted rows; expected `503` and zero rows.
- `analyze_top_pipeline_failure_is_queryable_failed_terminal`: job stayed pending; expected
  durable failed terminal with queryable error.
- `analyze_top_timeout_is_terminal_and_not_overwritten`: analyze-top never dispatched the
  blocking provider; status remained pending instead of reaching timed_out/failed.

Baseline regression check: `cargo test --locked -p dsa-service-screening-api`
passed 7/7 + 0 doc tests (no production behavior changed). `git diff --check` exited 0 and
`git status --short` showed only the two docs and `server/tests/screening_analyze_top.rs`.
No Cargo.toml/Cargo.lock or production source file was changed in this RED task.

## Task 2 (implementation verified; controller review/release pending): minimal shared contract and consumer

**Files:**
- Modify: `crates/dsa-service-analysis-api/src/portfolio_jobs.rs`
- Modify: `crates/dsa-service-screening-api/src/lib.rs`
- Modify: `crates/dsa-service-screening-api/Cargo.toml`
- Modify: `Cargo.lock` (local screening-api -> analysis-api package edge only)
- Modify: `crates/dsa-service-screening-api/src/lib.rs` existing `analyze_top` unit
  test fixture to attach real analysis support (or explicitly assert 503 without it).
- Test: analysis-api module tests for supervised batch execution/failure/timeout/dedupe and
  recovery using existing runtime fixture + controlled `executor`.

**Interfaces:**
- `pub struct ScreeningAnalysisRequest { pub run_id: String, pub stock_code: String, pub stock_name: String, pub report_type: String }`
- `pub fn submit_screening_analysis(state: &ApiState, requests: Vec<ScreeningAnalysisRequest>) -> Result<Vec<Value>, ApiError>`
- Private `PortfolioAnalysisJobs::submit_screening_batch` reuses existing `run` with
  payload report type (no duplicated `run_screening`); reuse `run_task`, `pending_writes`,
  queue retry behavior, `job_runtime`, and `execute_analysis`.
- Payload `task_type="screening_analysis"`, `query_source="screening"`, `run_id`,
  `stock_code`, `stock_name`, `report_type`, `language="zh"`, `status="pending"`, `progress=0`,
  `flow=[]`.

- [x] Extend `recover_jobs` predicate to include `screening_analysis` and legacy
  `task_type IS NULL AND query_source='screening'` rows; keep unrelated tasks untouched.
- [x] Add screening batch submission: reconcile pending writes, one SQLite transaction,
  in-transaction key lookup any-state, enqueue-before-insert with checked row count, cancel
  all newly enqueued ids + rollback on any error, commit, then detached spawn per new job.
  Return existing task IDs/statuses for duplicates (including terminal), newly created
  entries as `pending`; no extra history/queue entries after terminal.
- [x] Execute new jobs with existing executor seam, requested `report_type`, one stock code;
  preserve terminal handling (failure/panic/timeout/cancel) already implemented by
  `run_task`, including late-success and terminal-write guards.
- [x] Replace screening `analyze_top` direct INSERT loop with `submit_screening_analysis`;
  require analysis service/runtime (`service(state)?`, `job_runtime(state)?`) so missing
  support is explicit 503; keep response fields and validation compatible; do not report
  completion on submit.
- [x] Add screening-api local path dependency on analysis-api and update Cargo.lock local
  package edge only; verify `cargo test --locked`/`--offline` behavior and no registry
  version changes.
- [x] Run red tests to green; add focused analysis-api module regression for screening
  batch timeout/late success/terminal duplicate/controlled executor and recovery new-format
  rows. Related packages also verified together with `--locked --offline`:
  - [x] `cargo test --locked -p dsa-service-screening-api`
  - [x] `cargo test --locked -p dsa-service-analysis-api`
  - [x] `cargo test --locked -p dsa-server --test screening_analyze_top`
  - [x] `cargo test --locked -p dsa-service-jobs`
  - [x] `cargo test --locked --workspace`,
        `cargo test --locked --manifest-path server/Cargo.toml`, and
        `cargo test --locked --manifest-path xtask/Cargo.toml`: controller rerun, all exit 0.
- [x] Independent task and whole-branch reviews completed with no Critical/Important defects.
  Final fix wave corrected shared-runner diagnostics, bounded two test startup waits
  (verified by temporary pre-notify panic mutations), and added a real HTTP `top_n=1 -> 2`
  expansion regression. Scoped re-review: all three addressed, no new breakage.
  `git diff --check` passed.
- [ ] Commit (with required attribution), push branch, open PR to `main` with raw
  head/checks/mergeable evidence; ordinary merge only when required CI green and CLEAN.

## Explicit RED-phase open items for green follow-up

- Existing `crates/dsa-service-screening-api/src/lib.rs` test
  `screen_tasks_hotspots_promote_and_analyze_top` builds state with only screening support
  and expects analyze-top 200; once analyze-top requires real analysis support, that fixture
  must attach analysis service/runtime (and preserve route/status assertions) or assert the
  new 503 case. RED task leaves existing tests untouched.
- Timeout regression in RED uses the real composed HTTP runtime and a fixture LLM provider
  that blocks; baseline RED never reached the provider and only proved missing dispatch.
  Actual 30s timeout proof awaits GREEN with paused time. A controlled-runner test should additionally verify screening batch
  timeout and late success without real provider code, matching portfolio job tests.
- No tests added in RED for storage rejection of running/completed terminal writes on the
  screening path; design relies on unchanged shared `run_task`, with a green module
  regression recommended for terminal-write failure/reconciliation before/after review.

## Task 2 scoped evidence (actual)

Before production changes, strengthened the concurrency test to use separately spawned
requests plus a barrier on the multithread runtime; added file-backed new-format
pending/running recovery with terminal/unrelated preservation, and distinct/stable task
identity plus real report metadata for all four supported report types. Re-ran:

`cargo test --locked -p dsa-server --test screening_analyze_top -- --nocapture`

Compiled in 2.19s, exit 101: `FAILED. 0 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.14s`.
Exact output is in this plan's `.superpowers/sdd/2027-01-01-screening-analyze-top-consumer/red-review.log`.
Typed input validation and finalizer-gap duplicate identity each also had focused compiling
behavioral RED runs (one failed test each) before their corresponding changes; exact logs
are `typed-validation-red.log` and `finalization-gap-red.log` in that workspace.

Final GREEN commands, both exit 0:

- `cargo test --locked --offline -p dsa-service-analysis-api -p dsa-service-screening-api -p dsa-service-jobs`:
  analysis-api **49 unit + 12 integration**, screening-api **7**, jobs **12**; three doc-test
  targets with zero tests. Exact output: `final-related.log` in the same workspace.
- `cargo test --locked --offline -p dsa-server --test screening_analyze_top`: **10 passed**,
  zero failed, 0.20s. Exact output: `final-http.log` in the same workspace.
- `git diff --check`: exit 0.

**90 scoped tests passed; zero failed.** Actual held-provider timeout now reaches the
supervisor; late release preserves timed_out and zero history. Eight additional analysis
module tests cover the controlled executor, terminal-state identity, late external success,
insert rejection/IGNORE, deferred commit rollback, preservation of existing jobs, typed
validation, terminal-write failure/reconciliation and duplicate acceptance during finalization.
The screening-only unit fixture now asserts explicit 503 and zero analysis rows; all its
other route assertions remain. Shared `run` forwards the payload's validated report type
instead of duplicating a screening runner. No jobs/storage/server production edits required.
Cargo.lock adds only the local screening-api -> analysis-api edge; no registry bumps.

Controller completed task-level and whole-branch independent reviews. No Critical/Important
findings remained; both minor findings were corrected and a scoped re-review verified them.
The final fix also adds direct successful `top_n=1 -> 2` expansion coverage, bringing the HTTP
target to 11 passing tests. Temporary pre-notify executor panic mutations failed promptly
instead of hanging, then were removed. Full workspace/server/xtask suites passed before the
fix and are rerun on the final source before committing. Existing dependency warnings remain;
no failures were hidden. Release gates remain unchecked until performed. Ledger and full
logs are in this plan's ignored SDD workspace (`progress.md` and `task-2-report.txt`).

## Final-source controller verification (2027-01-02)

All commands exited 0 after the final reviewed fix wave:

- `cargo test --locked --workspace`: 709 passed, 0 failed, 0 ignored.
- `cargo test --locked --manifest-path server/Cargo.toml`: 67 passed, 0 failed.
- `cargo test --locked --manifest-path xtask/Cargo.toml`: 2 passed, 0 failed.
- `git diff --check` and `git diff --cached --check`: clean.

Counts overlap across workspace and package runs. Logs: `release-workspace.log`,
`release-server.log`, `release-xtask.log` in the ignored SDD workspace. No UI or live-provider
manual verification was performed; required Rust/UI CI is still a release gate.
