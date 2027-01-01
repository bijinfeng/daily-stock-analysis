# Alert Worker Pagination Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Evaluate enabled alert rules beyond the first 100 using the existing numbered-page contract.

**Architecture:** Load numbered pages before awaiting market context or notification delivery, then run the existing evaluation loop unchanged. Track rule IDs to prevent repeat evaluation and terminate explicitly on exhausted/empty pages, invalid page metadata, nonprogress, service errors, or a maximum-page bound. Expose incomplete loading as an optional diagnostic in WorkerStats, without changing existing counters' meaning.

**Tech Stack:** Rust, SQLite, Tokio, existing AlertService.

**Spec:** Thread #11 task in the conversation: latest origin/main, isolated fix/alert-worker-pagination worktree, strict >100-rule TDD, preserve scope/dedup/cooldown/delivery semantics, commit/push/PR but no merge.

## Global Constraints

- Baseline: `359bfd7ce96b708be03bd96083ec95141eab989f` after `git fetch origin main`.
- Use `page` / `page_size`, not a fabricated cursor API; service clamps page size to 100 and orders by id descending.
- Do not modify settings, imports, portfolio, signals, or non-single-symbol evaluation semantics.
- Use only in-memory databases and fake providers/notifiers; do not read real credentials or send notifications.
- Do not bypass hooks or merge the PR.

## Review Focus

- A full final page and an empty dataset terminate without looping.
- Repeated page metadata or repeated rule IDs must not cause duplicate evaluation.
- Service failure after a successful page preserves already-loaded work and reports incomplete loading.
- The maximum-page guard terminates a perpetually growing source and reports incomplete loading.
- Paginated runs preserve dedup, cooldown, disabled filtering, and skipped scope behavior.

### Task 1: Paginate enabled rule loading

**Files:** Modify and test `plugins/alert-core/src/worker.rs`; record evidence in this file.

**Interfaces:** Consume `AlertService::list_rules(&RuleFilter) -> Result<RulePage>`; preserve `AlertWorker::run_once() -> WorkerStats` and all existing per-rule processing. Add an optional rule-loading diagnostic field and a private bounded pagination helper used by run_once.

- [x] Run baseline `cargo test -p alert-core`: 5 passed.
- [x] Add `worker_evaluates_all_enabled_rule_pages_and_preserves_cooldown`: 205 enabled rules plus a disabled rule; assert loaded/evaluated/triggered/notified counts, oldest/newest trigger history, disabled exclusion, second-cycle dedup/cooldown and channel history.
- [x] Run the exact regression test before implementation: FAIL, loaded 100 vs expected 205.
- [x] Implement page traversal using a page size of 100, an explicit maximum of 1000 pages, response metadata validation and seen-ID tracking; retain the existing evaluation loop.
- [x] Add focused termination tests before implementing the guards: empty, exact-full-page, repeated metadata/IDs, service error, maximum bound. Use a private page-loader closure seam for malformed/error responses that the real SQLite service cannot ordinarily produce.
- [x] Run regression and all `alert-core` tests: PASS.
- [x] Run `cargo test -p dsa-server alert_worker`, `cargo test -p dsa-service-alert-api`, and `cargo test --workspace`; record failures and limits faithfully.
- [ ] Run independent diff review and `git diff --check`.
- [ ] Commit, push, open PR to main and inspect CI; do not merge.

## TDD / verification evidence

Evidence logs: `/tmp/alert-worker-pagination-evidence/` (local, not credentials).

- `cargo test -p alert-core`: baseline exit 0, 5 passed, 0 failed; `baseline-alert-core.log`.
- First exact-filter attempt omitted the module path and ran 0 tests; not counted as red evidence (`red-attempt.log`).
- `cargo test -p alert-core worker::tests::worker_evaluates_all_enabled_rule_pages_and_preserves_cooldown -- --exact --nocapture`: exit 101, 1 failed; assertion `loaded` left 100, right 205 (`red-pagination.log`). No production code had been changed. The relevant raw failure is preserved below:

  ```text
  assertion `left == right` failed: rules beyond the first 100 must be loaded
    left: 100
   right: 205
  test worker::tests::worker_evaluates_all_enabled_rule_pages_and_preserves_cooldown ... FAILED
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out
  ```
- After minimal traversal, `cargo test -p alert-core`: exit 0, 6 passed (`green-pagination.log`).
- `cargo test -p alert-core worker::tests::worker_reports_rule_loading_failure_without_evaluating -- --exact --nocapture`: exit 101; absent diagnostic (`null`) vs `list_rules_failed` (`red-load-error.log`). After adding the optional diagnostic, `cargo test -p alert-core`: exit 0, 7 passed (`green-load-error.log`).
- `cargo test -p alert-core worker::tests::loading_ -- --nocapture`: exit 101, 5 failed / 2 passed (`red-pagination-guards.log`). Failures: duplicate IDs `[3,2,2,1]` vs `[3,2,1]`; repeated metadata accepted 2 rules vs 1; repeated IDs loaded 4 vs 2; early empty page reported no diagnostic; unbounded traversal called 1002 vs 1000 times. Finite fixture fallbacks ensured failing guards did not hang.
- After guards, `cargo test -p alert-core`: exit 0, 14 passed (`green-pagination-guards.log`). An initial compile attempt required parentheses around a Rust numeric cast before `<`; corrected before the green run, not counted as red evidence.
- Added a preservation test with a watchlist rule on the second page and no-channel delivery: scope remains skipped, triggers dedup, no cooldown starts, and failed synthetic channel history remains recorded. `cargo test -p alert-core`: exit 0, 15 passed (`green-alert-core-final.log`).
- `cargo test -p dsa-server alert_worker`: exit 0, 5 passed (`server-worker.log`). Existing warnings in unrelated crates, no new worker warnings.
- `cargo test -p dsa-service-alert-api`: exit 0, 8 passed (`alert-api.log`).
- `cargo test --workspace`: exit 0, 538 passed, 0 failed, 0 ignored across 226 successful unit/integration/doc-test groups (`workspace.log`). Existing warnings in screening-core, llm-core, agent-core, search-searxng, market-baostock, market-futu, dsa-service-market-api and a dsa-service-notify-api test; no unrelated cleanup performed.
- `rustfmt --edition 2024 plugins/alert-core/src/worker.rs` initially unavailable for pinned 1.97.1 (also unavailable in stable). Installed the missing formatter using `rustup component add rustfmt --toolchain 1.97.1`, then formatted only the modified worker. `rustfmt --edition 2024 --check plugins/alert-core/src/worker.rs` and `git diff --check`: exit 0.

## Decisions and limits

- Healthy WorkerStats JSON stays unchanged. Optional `rule_load_error` is emitted only on incomplete loading; old payloads deserialize through its serde default. Existing evaluation/status counters are not repurposed for pagination errors.
- Pages are collected before any provider/notifier await, reducing offset drift caused by callbacks. This is not a cross-page SQLite snapshot: concurrent external rule inserts/deletes/enabled changes can still move offsets; newly changed rules may wait for the next polling cycle. Snapshot/cursor API changes are outside this pagination-only patch.
- The maximum is 1000 pages (up to 100,000 enabled rules at the existing page size). Incomplete runs report `rule_page_limit_reached`; remaining rules are not silently claimed as processed.
- Malformed/repeated pages and mid-load failures use a closure fixture around the real pagination helper; the concrete local service has no HTTP cursor or remote error transport. The main 205-rule regression uses real migrated in-memory SQLite CRUD, history and cooldowns.
- No real notifications, live market requests or real credentials were used by the added tests. UI tests and real-channel end-to-end tests are not part of the local verification; UI CI remains required before any merge.
