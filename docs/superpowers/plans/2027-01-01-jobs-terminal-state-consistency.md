# Jobs terminal state consistency implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox syntax for tracking.

**Goal:** Close the P1 gap where execution timeout, cancellation or failed persistence strands acknowledged analysis jobs in running or returns contradictory status.

**Architecture:** Preserve the existing single-process cooperative queue. Claim queue jobs once and preserve terminal state. Move durable analysis finalization outside the timed/cancellable execution future, sharing the portfolio runtime's pending-terminal-write reconciliation pattern. Readers return explicit unavailability while a known terminal result cannot be persisted. No distributed scheduler or new state enum.

**Tech stack:** Rust, Tokio, Axum, SQLite/rusqlite.

**Spec:** User task supplied to thread 15: latest origin/main, isolated fix/jobs-terminal-state-consistency, strict red/green, jobs/analysis/portfolio coverage, commit/push/PR and gated ordinary merge.

## Global constraints

- Baseline: b0a21a114a9d8c4cbdd350c9897c9dd8892b076e, fetched origin/main before worktree creation.
- Work only in this isolated worktree; do not modify the shared checkout.
- Existing queue states: queued/running/succeeded/failed/cancelled/timed_out.
- Existing durable state spelling: pending/running/completed/failed/cancelled/timed_out; interrupted is an error code on failed, not a new state.
- Keep API normalization of completed and failed compatible. No new distributed queue, lease or mandatory schema migration.
- Queue cancellation remains cooperative: no preemption of blocking code or rollback of completed side effects.
- Every behavioral fix starts with a regression test that fails by assertion before production edits. Preserve red and green commands/results.
- Commit/push/PR only after review and verification. Ordinary merge only after head CI green and CLEAN/mergeable; no bypasses.

## Actual baseline state machine

| Store/entry | Writes | Readers |
| --- | --- | --- |
| JobQueue::enqueue/run | queued -> running -> succeeded/failed/timed_out/cancelled; retry running -> queued; current run has no atomic initial-state check | JobQueue::get/list |
| analyze handler | pending -> running -> completed/failed inside timed runner; outer failure returns 500 without persistence | status/list/flow/SSE read dsa_jobs |
| market_review handler | same as analyze | same readers |
| portfolio submit/supervisor | insert pending, checked running write, supervised final completed/failed/cancelled/timed_out; pending_writes retries failure | same readers reconcile first |
| portfolio startup recovery | portfolio pending/running -> failed, error_code interrupted | DB readers; no replay |

Schema dsa_jobs stores state as unrestricted text plus attempts, payload and timestamps. job_status normalizes pending/queued -> pending; completed/succeeded -> completed; timeout/timed_out/failed -> failed. SSE is a one-shot DB snapshot followed by done, not a subscription.

Source anchors at baseline: crates/dsa-service-jobs/src/lib.rs:78-213; crates/dsa-service-analysis-api/src/lib.rs:870-1001,1198-1548,1557-1679; crates/dsa-service-analysis-api/src/portfolio_jobs.rs:38-267; crates/dsa-service-storage/src/lib.rs:56-68.

## Approaches

1. **Chosen:** retain current stores and supervise terminal finalization outside execution; reconcile failed writes before reporting status. Matches portfolio's already-merged behavior and bounds this PR.
2. Queue reads overriding SQLite would conceal persistence errors and give different answers after restart; rejected.
3. Durable distributed workers/leases would solve a broader ownership problem but violate this PR's scope; rejected.

## Review focus

- Same-ID concurrent or repeated run must not dispatch twice or turn timed_out into cancelled.
- A cancel racing success or retry must not be overwritten by a later state transition.
- Panic or dropping/aborting a queue run must not leave its in-memory snapshot running.
- Completion/failure/running SQLite write rejection must not produce fake completed responses or stale running reads.
- Startup must recover nonterminal analysis and market-review tasks while preserving terminal and unrelated kinds; no replay.

### Task 1: Queue and durable analysis terminal consistency

**Files:**
- Modify: crates/dsa-service-jobs/src/lib.rs (claim, terminal transitions and queue tests).
- Modify: crates/dsa-service-analysis-api/src/lib.rs (synchronous analysis/market review, readers, checked storage).
- Modify: crates/dsa-service-analysis-api/src/portfolio_jobs.rs (shared finalization/reconciliation and recovery).
- Modify: crates/dsa-service-storage/src/lib.rs (finance-agnostic Database-owner-local control initialization, added after verified shared-adapter recovery finding; no schema change or strong runtime/DB cycle).
- Test: crates/dsa-service-analysis-api/src/portfolio_jobs_tests.rs and focused sibling lifecycle tests if needed.
- Test: crates/dsa-service-analysis-api/tests/analysis_api.rs and server/tests/portfolio_analysis_job.rs as warranted by HTTP contracts.

**Interfaces:** Keep JobQueue::run/get/list/cancel signatures and existing job state spellings. Use an explicit error for already running/non-runnable tasks if necessary without expanding JobState. Preserve portfolio submission API/deduplication and analysis response shape. Any shared durable helper must be attached once per ApiState/database owner, not constructed with recovery per request; tests must cover adapters constructed without a portfolio extension.

- [x] Write queue regressions for repeated terminal states, concurrent claim, panic/drop and cancellation racing retry/success. Assert invocation counts and returned/get state agree.
- [x] Run cargo test -p dsa-service-jobs; observe assertion failures on baseline before production edits (4 expected assertion failures; queue-red.log).
- [x] Implement the smallest atomic claim, terminal-preserving transitions and cleanup required; retain cooperative cancellation and retry semantics. Run queue tests green (8/8; queue-green.log; later whole-suite verification still required).
- [x] Write durable regressions exercising real SQLite and actual handlers/common runner: analysis and market-review timeout, cancellation, business error, panic, insert/running/completed/failed write rejection, restart and status/list/flow/SSE agreement. Use short controllable execution without real provider/network calls; do not add test-only methods to production classes.
- [x] Run focused tests and record failures (running vs terminal / false completed / stale read) before durable production edits. Controller read the original red logs, including zero-row write/insert, adapter gating and interrupted token regressions.
- [x] Implement outer durable finalization with checked writes and shared reconciliation; guarantee request cancellation cannot strand acknowledged work. Preserve completed side effects; never claim durability when storage rejects a terminal write. Recovery covers current process-owned analysis/market_review jobs and never automatically executes them.
- [x] Run jobs/analysis/storage/portfolio tests green; existing normal completion, active duplicate and terminal resubmission tests must stay green. Controller final post-review-fix scoped run: 130 passed; full workspace: 630 passed after integration with origin/main ad90216 (609 before integration).
- [x] Review the diff against the requested scope. Record TDD evidence and limitations in docs/reports/2027-01-01-jobs-terminal-state-consistency.md. Self/scope review done; independent whole-branch gate tracked below.

### Task 2: Independent review, verification and gated delivery

**Files:** entire Task 1 diff, report and plan.

- [x] Independent whole-branch review, six-finding scoped re-review and focused result-guard re-review completed. All actionable Important findings addressed with assertion-red regressions; final focused review found no new Important regression.
- [x] Run cargo test --workspace (630 passed after merging current main ad90216), scoped jobs/analysis/storage/portfolio (130 passed), composed server/portfolio (1), exact server CI command (43), xtask (2), scoped formatting of six changed Rust source files, git diff --check. All exit 0. UI: nsh check passed; nsh test 398/398. Workspace-wide rustfmt still reports pre-existing drift in unchanged files, explicitly recorded in the report.
- [ ] Commit with Co-Authored-By: Claude Code <noreply@anthropic.com>; push fix/jobs-terminal-state-consistency and open PR to main, with required generated-by footer.
- [ ] Wait for current-head Rust/UI CI to succeed and CLEAN/mergeable. Ordinary merge via GitHub only, never override. If blocked, report exact blocker.
- [ ] Report state machine, red/green, actual commands/results, commits/PR/merge SHA and untested limitations to lead.
