# Alert rule scopes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Evaluate portfolio-holdings alert rules against their real active positions while preserving explicit unavailable states for scopes whose data is not exposed, and retain existing trigger, cooldown, deduplication, and notification semantics.

**Architecture:** Extend the alert worker context contract from one rule context to a list of target/context pairs, with a backward-compatible default for single-symbol providers. The server provider will enumerate persisted watchlist symbols and active portfolio positions through existing config/portfolio contracts and reuse the existing market registry adapter per symbol; the alert service will evaluate each target through the existing single-symbol evaluator without changing portfolio or market business logic. Market-light and portfolio-account rules remain explicit skipped/error results because their owning data is not exposed to the worker.

**Tech Stack:** Rust 2024 workspace, `alert-core`, `dsa-service-alert-api`, `server`, Tokio tests, rusqlite fixtures.

**Spec:** User task in the conversation: fix `AlertWorker` non-single-stock scope audit gaps, strict TDD, preserve semantics, no notification sending, no pagination/portfolio-market business/UI changes, and no dependency upgrades. The server reuses the existing workspace config crate; it does not change any dependency version.

## Global Constraints

- Base branch is fetched `origin/main` at `77c63fe17e9924ba53fce9f20507e080eba19b5c`.
- Work only in isolated branch `feat/alert-rule-scopes`; do not modify the shared checkout.
- Do not change numbered rule pagination/loading, portfolio or market business implementations, settings UI, or dependency versions; the server may reference the existing workspace config crate for persisted watchlist reads.
- Do not send real notifications; notifier fakes only.
- Do not invent data: empty/unavailable watchlist, market-light, or portfolio-account inputs must remain explicit `skipped`/`error` results; populated watchlists use the persisted config source.
- Preserve enabled-rule deduplication, trigger same-data deduplication, cooldown, disposition/status, and single-symbol behavior.

## Review Focus

- A holdings scope with multiple positions must produce one correctly targeted result per position, including both hit and miss; test in the worker regression task.
- A holdings scope with no active positions must not default to triggered; test as an explicit unavailable/empty result in the worker regression task.
- Missing quote/history for one holding must be represented as an error/skipped result without suppressing other holdings; test in the worker regression task.
- Disabled rules must not enumerate or evaluate holdings; retain and extend existing worker disabled-rule coverage.
- Existing single-symbol cooldown and same-data trigger dedup must remain unchanged; retain the existing worker cooldown/pagination tests and run the full package suite.

---

### Task 1: Worker target-context contract and regression tests

**Files:**
- Modify: `plugins/alert-core/src/worker.rs`
- Modify: `plugins/alert-core/src/service.rs`

**Interfaces:**
- Produces: `AlertTargetContext { target: String, context: TestContext }` and a backward-compatible `AlertContextProvider::contexts_for` default that wraps `context_for`.
- Produces: `AlertService::evaluate_rule_for_target(&AlertRule, &str, &TestContext) -> TargetResult` for worker-only multi-target evaluation.

- [ ] **Step 1: Write failing tests**
  - Add a provider returning two portfolio-holdings target contexts for one rule, with one quote above threshold and one below; assert both targets are evaluated, one trigger is recorded/notified, and no non-single result is silently skipped.
  - Add empty-target and one-target-error cases; assert no false trigger, explicit status/message, and that a valid sibling target still evaluates.
  - Add a mixed-scope worker test covering a single-symbol rule regression plus watchlist/market unavailable statuses.

- [ ] **Step 2: Run the focused alert-core tests and verify RED**

  Run: `cargo test -p alert-core worker::tests -- --nocapture`

  Expected: the new holdings test fails because the current provider contract only returns one context and `evaluate_rule` unconditionally skips non-single scopes; existing tests should compile/run far enough to show the behavioral failure rather than a test typo.

- [ ] **Step 3: Implement the minimal contract and worker loop**
  - Add the target/context pair and default list method without breaking existing provider implementations.
  - Make the worker evaluate every returned target independently, clone only the target identity needed for trigger/cooldown/notifier records, and synthesize an explicit unavailable result if a provider returns an empty list.
  - Keep rule-level `evaluated` accounting, per-target trigger/record/notification accounting, and current cooldown/dedup behavior.
  - Add `evaluate_rule_for_target` that enables symbol-rule evaluation for `watchlist`/`portfolio_holdings` only by evaluating a target clone as `single_symbol`; leave market-light and portfolio-account ownership checks explicit and non-triggering.

- [ ] **Step 4: Run focused tests and verify GREEN**

  Run: `cargo test -p alert-core worker::tests -- --nocapture`

  Expected: new multi-target, empty, unavailable, and existing cooldown/pagination tests pass.

- [ ] **Step 5: Commit the task**

  ```bash
  git add plugins/alert-core/src/worker.rs plugins/alert-core/src/service.rs
  git commit -m "fix: evaluate alert rules across target contexts\n\nCo-Authored-By: Claude Code <noreply@anthropic.com>"
  ```

### Task 2: Real portfolio-holdings context provider

**Files:**
- Modify: `server/src/alert_worker.rs`
- Modify: `server/src/lib.rs`
- Modify: `server/Cargo.toml` (reference existing workspace config crate; no version upgrade)
- Test: `server/src/alert_worker.rs`

**Interfaces:**
- Consumes: `AlertContextProvider::contexts_for`, `PortfolioService::snapshot`, and the existing `dsa_service_alert_api::market_context_for` adapter.
- Produces: `MarketAlertContextProvider::new(registry, portfolio, database)` that enumerates persisted watchlist symbols and `portfolio_holdings` targets (`all` or the normalized account id) from real data, then fetches each symbol's existing quote/history context.

- [ ] **Step 1: Write failing provider tests**
  - Assert an unavailable portfolio service yields an explicit error context, not a default pass.
  - Assert an empty portfolio yields an explicit empty-scope error context.
  - Assert a holdings rule enumerates only positive-quantity positions from the requested account/all scope and preserves each symbol as a target.
  - Assert a populated persisted watchlist expands into its normalized symbol targets and an empty watchlist is explicit unavailable data.

- [ ] **Step 2: Run focused server tests and verify RED**

  Run: `cargo test -p dsa-server alert_worker::tests -- --nocapture`

  Expected: the new tests fail because the provider currently has no portfolio service and returns `TestContext::default()` for every non-single scope.

- [ ] **Step 3: Implement the minimal provider/composition wiring**
  - Store the existing database and optional cloned `PortfolioService` in the provider; use the existing config crate to load persisted watchlist symbols.
  - For `watchlist`, expand the persisted normalized list; for `portfolio_holdings`, call the existing snapshot path with `today()` and `fifo`, filter to positive quantities and requested account, deduplicate normalized symbols, and delegate each symbol to the existing market context adapter using a single-symbol clone.
  - Return explicit error contexts for unavailable service, snapshot failure, empty holdings, or per-symbol data failure; do not invent prices or use default success.
  - Preserve existing single-symbol provider behavior and leave watchlist/market/portfolio-account scopes explicitly unavailable/skipped.
  - Pass the existing runtime portfolio service and alert database into `build_alert_worker` from `api_state`; do not alter portfolio-core logic or dependency versions.

- [ ] **Step 4: Run focused tests and verify GREEN**

  Run: `cargo test -p dsa-server alert_worker::tests -- --nocapture`

  Expected: provider tests and existing notifier/scheduler/single-symbol tests pass.

- [ ] **Step 5: Commit the task**

  ```bash
  git add server/src/alert_worker.rs server/src/lib.rs
  git commit -m "feat: source alert holdings from portfolio snapshots\n\nCo-Authored-By: Claude Code <noreply@anthropic.com>"
  ```

### Task 3: API contract coverage and full verification

**Files:**
- Modify: `crates/dsa-service-alert-api/src/lib.rs`
- Modify: `plugins/alert-core/src/worker.rs` or `server/src/alert_worker.rs` only if a test assertion needs the already-defined contract.

- [ ] **Step 1: Add API regression coverage**
  - Verify a non-single rule with no owning data source returns an explicit unavailable result and never writes trigger history during dry-run.
  - Verify single-symbol explicit-context dry-run remains triggered as before.

- [ ] **Step 2: Run scoped package tests**

  Run: `cargo test -p alert-core -p dsa-service-alert-api -p dsa-server`

  Expected: all scoped tests pass with no real notification delivery.

- [ ] **Step 3: Run necessary workspace verification**

  Run: `cargo test --workspace` and `git diff --check`.

  Expected: workspace tests pass; diff check emits no whitespace errors. If unrelated pre-existing failures occur, record their exact package/test names and do not hide them.

- [ ] **Step 4: Review the final diff for forbidden changes**

  Run: `git diff origin/main...HEAD --stat` and inspect the full diff. Confirm no pagination, portfolio-core, market-core, settings UI, or dependency changes.

- [ ] **Step 5: Commit, push, and open the PR**

  ```bash
  git add crates/dsa-service-alert-api/src/lib.rs
  git commit -m "test: cover alert rule scope availability\n\nCo-Authored-By: Claude Code <noreply@anthropic.com>"
  git push -u origin feat/alert-rule-scopes
  gh pr create --base main --head feat/alert-rule-scopes --title "fix: evaluate alert rules across supported scopes" --body "...\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)"
  ```

  Use the project delivery gate: inspect raw PR head/check/mergeable evidence, wait for required CI to be green, and only then perform an ordinary merge without bypass flags or forced pushes. If the gate rejects, stop and report the raw evidence.
