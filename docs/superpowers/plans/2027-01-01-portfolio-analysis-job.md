# Portfolio analysis job implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Replace the portfolio analysis UUID-only acknowledgement with a durable, executed, queryable task.

**Architecture:** Reuse the existing analysis pipeline, `dsa_jobs` table, task query API, and cooperative `JobQueue`. The portfolio handler validates the holding then submits through the analysis API adapter. Persist before dispatch; retain account/symbol/phase context, publish terminal outcomes, and explicitly fail interrupted jobs on initialization rather than pretend that an in-memory queue resumes after restart.

**Tech Stack:** Rust, Axum, Tokio, SQLite; no new registry dependencies or migrations.

**Spec:** Task brief supplied by the lead (thread 11): isolated `fix/portfolio-analysis-job`, latest `origin/main`, strict TDD, compatible acknowledgement fields, real execution, duplicate/failure/timeout/cancellation/recovery coverage, no real data; commit/push/PR without merge.

## Global constraints

- Baseline `origin/main`: `359bfd7ce96b708be03bd96083ec95141eab989f`.
- Do not touch settings, alerts, signals, or import behavior.
- Keep `task_id`, `trace_id`, `status`, `message`, `analysis_phase`; return explicit unavailable/error when execution cannot be attached.
- No dependency downgrades; Cargo.lock may change only for local crate dependency edges if needed.
- Do not claim durable queue recovery or hard cancellation of blocking provider calls.

## Review focus

- Concurrent duplicate requests must not dispatch two active equivalent tasks.
- Failure/timeout/cancellation must update durable state, not just an in-memory snapshot.
- Restart must not leave abandoned pending/running jobs indefinitely pending.
- Disabled/missing analysis support must not return a fabricated 202.
- Completed jobs must refer to actual stored analysis history, not a fabricated report.

## Task 1: Reproduce the missing durable task

**Files:** `crates/dsa-service-portfolio-api/src/lib.rs` tests.

- [x] Extend the existing held-symbol test to query the temporary database for the acknowledged task ID.
- [x] Run `cargo test --locked -p dsa-service-portfolio-api position_analysis_accepts_held_symbol_and_rejects_unknown -- --nocapture`; observe count 0 versus expected 1.

## Task 2: Durable dispatch and real execution

**Files:** analysis API job adapter module, portfolio API handler/dependencies, server composition, relevant tests.

**Interfaces:** Portfolio submission consumes validated symbol/account/phase/force. The analysis adapter returns an acknowledgement only after a durable row exists and a worker is scheduled. Existing `/api/v1/analysis/status/{task_id}`, task-flow and task-list routes consume that durable row.

- [x] Add tests for actual saved history and existing task query routes, unavailable analysis service, equivalent active submissions, failed executor, timeout, queued/running cancellation, terminal cancellation boundary, and reopened-database interruption reconciliation.
- [x] Run regressions first and record red evidence for the missing durable task/executor, then for post-acknowledgement state-write failure and missing timeout diagnostics before fixing those paths.
- [x] Implement the minimal adapter using existing pipeline and cooperative queue. Keep persistence errors visible; reconcile interruption at startup as failed with an explicit restart reason. Do not replay interrupted external operations.
- [x] Wire the runtime once in server composition; do not construct/recover a runtime per HTTP request.
- [x] Run the related tests to green.

## Task 3: Review and delivery

- [x] Independently review the entire diff for job lifecycle and API compatibility defects; fix verified findings with regression tests.
- [x] Run relevant portfolio/jobs/analysis tests, `cargo test --locked`, and `git diff --check`; record existing warnings/failures faithfully.
- [x] Record TDD red/green evidence and unsupported boundaries in a scoped notes document.
- [ ] Commit with required attribution, push `fix/portfolio-analysis-job`, create PR to main, inspect CI status; do not merge. Delivery evidence is recorded in the PR and final report.
