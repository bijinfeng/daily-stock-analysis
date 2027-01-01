# Agent Background Restart Recovery

## Intent

Agent background runs currently persist a `running` row before spawning a detached task, but the server has no startup recovery. A process exit can therefore leave a run pollable as `running` forever, and a receiver close without a terminal event can be recorded as success. The goal is truthful, durable terminal semantics after restart and interruption.

## Goals

- Mark persisted `queued`/`running` agent runs as `failed` with an interruption error and `finished_at` during server API-state startup.
- Never replay an interrupted run automatically.
- Require an observed `RUN_FINISHED` before recording success.
- Use conditional, transactionally checked terminal writes so late finalizers cannot overwrite a terminal row or split assistant/result persistence.
- Preserve the existing normal completion behavior with local mock-agent tests.

## Non-goals

- No changes to shared jobs/storage core or database migrations.
- No UI or frontend contract changes.
- No real LLM, network, or external service calls.
- No new duplicate-POST/idempotency contract: the current request body has no durable request key, so preventing repeated client submissions requires a separate API decision. This fix does prevent late/duplicate terminal finalizers from changing a terminal row.
- No new cancellation or wall-clock timeout API; that requires an agent-core cancellation interface and is separate from restart recovery.

## Constraints

Only agent-related source/tests, server composition, and necessary design/plan documentation may change. Existing `agent_runs` columns are sufficient: `status='failed'`, an interruption `error`, and `finished_at` represent recovery without a shared schema change. Recovery must be conditional on `status IN ('queued', 'running')` and must not spawn work.

## Approaches

1. **Startup recovery in server composition plus guarded agent-api finalization (chosen).** Run an agent-owned SQL recovery pass immediately after attaching the database in `api_state`, and centralize background terminal writes in an agent-api transaction with a status guard. This is the smallest change that covers restart and late callbacks without shared-core changes.
2. **Modify shared storage/jobs supervisors.** This would reuse existing job abstractions but violates the ownership boundary and would couple agent runs to unrelated domain semantics.
3. **Replay or resume active agent tasks after restart.** This would require durable request/model state, idempotency, and external side-effect reconciliation; it risks double execution and is explicitly outside this audit fix.

## Design

`dsa_service_agent_api::recover_agent_runs(&Database)` performs one transaction that changes only active agent rows to failed/interrupted and verifies no active rows remain. `recover_agent_runs_once` stores the result in `Database::owner_local`, so repeated API-state construction does not interrupt live work; startup failure panics rather than serving ambiguous state. The background task tracks `RUN_FINISHED` and `RUN_ERROR` separately; receiver EOF without either is failed. A guarded terminal finalizer checks the current status, rejects active-row no-op writes, and, for success, inserts the assistant message and session timestamp in the same transaction. If a terminal write fails, the outcome is retained in a per-database pending queue; run GET/list retries reconciliation and returns service-unavailable while durability is unavailable. If a row was already failed by recovery, a late finalizer makes no changes.

## Verification

Use existing local mock models and in-memory SQLite. Run focused red/green agent-api tests, server composition tests, full `agent-core`, agent-api, and server library suites, `cargo fmt --all -- --check`, `git diff --check`, and an independent final diff review.
