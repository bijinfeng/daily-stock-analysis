# Agent Background Restart Recovery Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ensure persisted agent background runs have an explicit terminal state after process restart or interrupted finalization, and never report success when the stream ended without a terminal event.

**Architecture:** Keep the fix inside `agent-api` plus the server's existing API-state composition. On API-state startup, transactionally mark persisted `queued`/`running` agent runs as failed with an interruption message; do not replay them. Move background terminal persistence into an agent-owned transaction with conditional status updates so late finalizers cannot overwrite terminal rows, and require `RUN_FINISHED` before success. No shared jobs/storage-core changes, schema migration, UI changes, or external services are needed.

**Tech Stack:** Rust, Axum, Tokio, rusqlite, existing in-memory/mock agent-core test model.

**Spec:** `docs/superpowers/specs/2027-01-01-agent-background-restart-recovery-design.md` (the handoff requirements and investigation evidence are the governing design for this scoped fix).

## Global Constraints

- Modify only agent-related source/tests and necessary server composition/docs; do not change jobs/storage shared core, `Cargo.lock`, UI, or other domains.
- Do not call a real LLM or external service; use existing local stubs and SQLite fixtures.
- Recover `queued`/`running` rows to `failed` with an interruption error and `finished_at`; never replay work.
- A background run is `succeeded` only after observing `RUN_FINISHED` and successfully persisting its assistant result.
- Conditional terminal writes must preserve an already-terminal row against late or duplicate finalizers.
- Do not add a new duplicate-POST/idempotency contract without an explicit request key; document that it remains outside this minimal restart fix.

## Review Focus

- A process restart after the durable insert must produce `failed`/interrupted, not an indefinitely pollable `running` row — covered by `recover_agent_runs_marks_active_rows_interrupted`.
- A stream receiver closing without `RUN_FINISHED` or `RUN_ERROR` must fail, not succeed — covered by the background finalizer terminal-event test.
- A late finalizer must not revert a recovered/terminal row — covered by `finalize_agent_run_preserves_terminal_state`.
- Assistant persistence and run-state persistence must be one terminal transaction, and failed terminal writes must be retained/reconciled rather than exposed as `running` — covered by no-op-update, partial-recovery, and pending-reconciliation tests.
- Existing normal completion must still persist content and assistant message — retained by `background_run_lifecycle_persists_messages_and_state`.

---

### Task 1: Add failing agent-api recovery and terminal-state tests

**Files:**
- Modify: `crates/dsa-service-agent-api/src/lib.rs` test module near the existing background-run tests

**Interfaces:**
- Consumes: the existing `Database::in_memory`, migrations, JSON helpers, and local mock agent model.
- Produces: executable tests that define `recover_agent_runs` and `finalize_agent_run` behavior before implementation.

- [ ] **Step 1: Write the failing tests**
  - Seed `agent_runs` rows in `queued`, `running`, and already-terminal states.
  - Call the planned `recover_agent_runs(&db)` helper and assert only active rows become `failed`, their error contains `interrupted`, and `finished_at` is set; assert terminal rows and content remain unchanged.
  - Call the planned terminal-finalizer helper against a recovered row and assert it reports no transition and leaves `failed` unchanged.
  - Add a stream/finalizer regression test whose event sequence ends without `RUN_FINISHED` or `RUN_ERROR`, asserting the run becomes `failed` with `agent stream ended without a terminal event` and no assistant success message.
  - Keep the existing happy-path lifecycle test unchanged as the normal-completion contract.

- [ ] **Step 2: Run the focused tests to verify they fail for the missing behavior**

Run: `cargo test -p 'dsa-service-agent-api' --lib recover_agent_runs_marks_active_rows_interrupted finalize_agent_run_preserves_terminal_state --features agent-core/test-utils`

Expected: compile/test failure because the recovery/finalizer interfaces and required behavior do not yet exist; do not proceed on a setup or assertion typo.

- [ ] **Step 3: Commit the red tests**

```bash
git add crates/dsa-service-agent-api/src/lib.rs
git commit -m "test: specify agent run restart recovery"
```

### Task 2: Implement agent-owned recovery and guarded terminal persistence

**Files:**
- Modify: `crates/dsa-service-agent-api/src/lib.rs` around run helpers and `create_run`
- Test: `crates/dsa-service-agent-api/src/lib.rs`

**Interfaces:**
- Produces: `pub fn recover_agent_runs(db: &Database) -> Result<usize, String>` for server startup composition.
- Produces: an agent-api-internal terminal finalizer that accepts the database, run id, session id, content, and terminal outcome, and conditionally transitions only `queued`/`running` rows.

- [ ] **Step 1: Implement `recover_agent_runs`**
  - Open one database transaction.
  - Execute one conditional update for `status IN ('queued', 'running')`, setting `status = 'failed'`, `error = 'agent run interrupted by process restart'`, and `finished_at = Utc::now().to_rfc3339()`.
  - Commit and return the affected-row count; convert storage/SQLite errors into a string suitable for startup logging.
  - Do not replay or spawn any recovered run.

- [ ] **Step 2: Implement the conditional terminal finalizer**
  - For success, require a caller-provided `observed_finished` boolean; if false, finalize as failed with `agent stream ended without a terminal event`.
  - In one transaction, update the run with `WHERE run_id = ? AND status IN ('queued', 'running')` and check affected rows.
  - Read the current status first: an already-terminal row returns no transition, but an active row whose UPDATE affects zero rows is an error, not a successful no-op.
  - For a successful transition, insert the assistant message and update its session in the same transaction; commit only if all writes succeed.
  - For failure, store content/error/finished time with the same conditional status guard.

- [ ] **Step 3: Replace detached-task best-effort writes**
  - Track whether `RUN_FINISHED` was observed separately from `RUN_ERROR`.
  - Treat receiver EOF without either terminal event as failure.
  - Call the guarded finalizer; on persistence failure, retain the terminal outcome in a per-database pending queue and retry it during GET/list reconciliation. While the outcome is not durable, return service-unavailable instead of exposing stale `running`; never use an unconditional `succeeded` update or an unguarded `persist_assistant` call.

- [ ] **Step 4: Run focused tests to verify they pass**

Run: `cargo test -p 'dsa-service-agent-api' --lib recover_agent_runs_marks_active_rows_interrupted finalize_agent_run_preserves_terminal_state background_run_lifecycle_persists_messages_and_state --features agent-core/test-utils`

Expected: all named recovery, interruption, late-finalizer, abnormal-EOF, and happy-path tests pass.

- [ ] **Step 5: Commit the implementation**

```bash
git add crates/dsa-service-agent-api/src/lib.rs
git commit -m "fix: recover interrupted agent background runs"
```

### Task 3: Run recovery during server API-state startup

**Files:**
- Modify: `server/src/lib.rs` in `api_state` immediately after the database extension is attached
- Test: `server/src/lib.rs` server composition tests, if an existing API-state fixture can assert the database state

**Interfaces:**
- Consumes: `dsa_service_agent_api::recover_agent_runs(&database)` from Task 2.
- Produces: every normal server/router composition performs the once-per-database recovery pass before serving requests; recovery errors abort startup rather than silently serving ambiguous state.

- [ ] **Step 1: Add a failing composition test**
  - Seed an active `agent_runs` row, construct the normal API state/router with that database, and assert the row is failed/interrupted before any run endpoint is called.
  - Use only in-memory SQLite and existing server fixtures.

- [ ] **Step 2: Run the composition test to verify it fails**

Run: `cargo test -p dsa-server --lib agent_runs_recover_before_serving`

Expected: the seeded row remains `running` because `api_state` has no recovery call yet.

- [ ] **Step 3: Wire the recovery call**
  - Call `dsa_service_agent_api::recover_agent_runs(&database)` immediately after inserting the database extension.
  - Call `dsa_service_agent_api::recover_agent_runs_once(&database)` immediately after inserting the database extension, log the recovered count, and abort startup if recovery fails; do not alter jobs/storage code or change API routes.

- [ ] **Step 4: Run the composition test to verify it passes**

Run: `cargo test -p dsa-server --lib agent_runs_recover_before_serving`

Expected: the row is failed/interrupted before the router is returned.

- [ ] **Step 5: Commit the composition change**

```bash
git add server/src/lib.rs
git commit -m "fix: recover agent runs during server startup"
```

### Task 4: Full verification and independent review

**Files:**
- No new production files; inspect the complete branch diff.

- [ ] **Step 1: Run agent-core and agent-api tests**

Run: `cargo test -p agent-core --features test-utils --lib` and `cargo test -p 'dsa-service-agent-api' --lib`

Expected: all tests pass with no real LLM or external service calls.

- [ ] **Step 2: Run the necessary workspace server tests**

Run: `cargo test -p dsa-server --lib`

Expected: all server library tests pass.

- [ ] **Step 3: Check formatting and diff hygiene**

Run: `cargo fmt --all -- --check` and `git diff --check`

Expected: both commands exit zero.

- [ ] **Step 4: Perform an independent review**
  - Have a fresh reviewer inspect the final diff for restart recovery, terminal immutability, abnormal EOF, transaction failure, scope ownership, and missing tests.
  - Resolve all confirmed findings before push.

- [ ] **Step 5: Commit any review fixes, push, and open the PR**
  - Push `fix/agent-background-restart-recovery` without force.
  - Open a PR targeting `main`, including baseline SHA, changed files, red/green test evidence, and the explicit remaining duplicate-POST/idempotency limitation.

- [ ] **Step 6: Check merge gates and merge only when authorized conditions are met**
  - Display the current head SHA, raw checks, mergeable/conflict state, and required branch protections.
  - If current head is conflict-free/mergeable and all required CI checks are green, perform an ordinary merge only; never bypass gates, use admin privileges, or force-push.
  - Report commit SHA, PR number/URL, CI evidence, merge SHA, and any uncovered limitations.
