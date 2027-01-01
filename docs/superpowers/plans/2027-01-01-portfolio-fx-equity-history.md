# Portfolio FX and equity history implementation plan

> **For agentic workers:** Use strict test-driven development; this task is an explicitly delegated implementation, not a new product-design exercise.

**Goal:** Replace misleading FX refresh and single-point drawdown with observable FX capability states and reproducible daily equity history.

**Architecture:** Reuse market registry and SQLite FX metadata; existing adapters must not be declared FX-capable without an implementation. Replay the existing ledger at each date without modifying FIFO/AVG; compute daily history on read to avoid stale persisted snapshot caches. Do not sum mixed account base currencies.

**Tech stack:** Rust, SQLite, Axum, existing market-core and portfolio-core.

**Spec:** The delegated task and root-cause findings: refresh only counts cache; historical_equity_values returns current equity; missing FX is silently 1:1; portfolio totals are always labelled CNY.

## Global constraints

- Isolated worktree, branch fix/portfolio-fx-equity-history, baseline b0a21a114a9d8c4cbdd350c9897c9dd8892b076e.
- No changes to ledger.rs, FIFO/AVG or transaction algorithms.
- No fake production FX providers; unsupported capability must be explicit.
- Success persists finite positive FX rate, actual rate date, source and update timestamp; failures never freshen stale cache.
- Missing conversion and mixed base currencies cannot masquerade as valid CNY totals.
- Historical window is 180 calendar dates ending at as_of, with no future prices/FX/live quote backfill.

## Review focus

- Foreign cash without positions still requires FX; zero amounts do not.
- Old or flagged stale FX retains metadata and cannot become fresh from a refresh count.
- Duplicate refresh upserts one pair/date row; failed/invalid responses preserve old data.
- Historical gaps and nonpositive peaks yield explicit quality/empty states, not fabricated zero drawdown.
- Backdated inserts/deletes and current base changes recalculate history; identity includes account/base/date/method.

### Task 1: FX capability and refresh correctness

Files: market-core/src/lib.rs; dsa-service-portfolio-api/src/lib.rs and focused tests; portfolio-core/service helpers as needed.

- [x] Add behavior tests for enabled refresh with unsupported providers, stale/missing cash FX, successful persistence (test provider only), failed/invalid refresh and duplicate idempotence.
- [x] Run focused tests and record expected assertion failures before production edits.
- [x] Add optional FX capability to existing market contract with safe unsupported default; no existing adapter gets an invented capability. Route refresh through that capability and preserve pair-level status and existing response fields.
- [x] Run market/portfolio tests green.

### Task 2: Safe valuation, daily equity and drawdown

Files: portfolio-core/src/service.rs; focused service/integration tests; portfolio API history route/tests.

- [x] Add failing tests: hand-computed 1000/1200/900 equity implies 25% peak-equity drawdown; 180 ordered dates; missing/stale FX and prices; single USD and mixed CNY/USD; no/zero/negative history; replay before window plus future-event exclusion and backdated edits.
- [x] Run focused tests red and retain output evidence.
- [x] Preserve dated price/FX metadata, report incomplete valuations explicitly, expose ordered per-account/base/date history. Use current base and active-account scope explicitly, without a fake versioned history.
- [x] Risk report consumes history and names denominator as positive running peak equity, not investment return; null on insufficient comparable data. Mixed currencies must not share a concentration denominator or drawdown total.
- [x] Run focused tests green and regression suites.

### Task 3: Verification and gated delivery

- [x] Independent review of all changes and requirements; fix only verified issues, test-first.
- [x] Run cargo test for portfolio/market crates, cargo test workspace, git diff --check. Preserve existing warnings in report.
- [x] Commit with required attribution, push requested branch, open PR to main with red/green evidence and limitations.
- [x] Confirm PR #8 formally merged before ordinary-merging latest origin/main into this isolated branch; no force-push. Integration merge: fae167d065b5567da02b65e0740c9fa6f5c1d493, main parent ad90216feff9684bd5428189723033231686d0a1.
- [x] Add paused-time cross-provider/cross-pair FX deadline tests and preserve market freshness/TypeScript contracts plus migration 14; rerun combined Rust/UI suites.
- [ ] Push the new combined head normally and obtain fresh CI evidence for that exact SHA; old 852bb1f CI is not evidence for the new head.
- [ ] Confirm head CI green and CLEAN/mergeable; ordinary merge only, no admin override or bypass. Report implementation/PR/merge SHA and uncovered external provider integration.
