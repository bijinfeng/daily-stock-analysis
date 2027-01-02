# Custom strategy versioning implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox syntax for tracking.

**Goal:** Close item 7's custom-strategy validation, version updates and execution-registry rebuild loop without changing daily re-filtering or analyze-top consumers.

**Architecture:** Validate a complete candidate registry before publication, persist immutable strategy revision data, and publish a rebuilt execution registry atomically. A run captures the strategy revision it actually executes; subsequent updates cannot change its stored definition or results. Keep existing built-in strategies and route contracts.

**Tech stack:** Existing Rust screening-core and screening API, serde YAML/JSON, SHA-256 and SQLite; no new dependencies.

**Spec:** The scoped thread #47 task supplied with this work; parity evidence: `origin/docs/original-parity-gaps:docs/audit/2027-01-01-original-parity-gaps.md` (7d204c2d966b5e300d63c4eb1a5af529a6d56ca8). Baseline: 0f9b9d03d569e7f5a6b916a39150251d3123df4a.

## Global constraints

- Work only in the isolated `feat/custom-strategy-versioning` worktree.
- Production ownership: screening API `src/lib.rs` and screening-core strategy loading/registry/persistence code; strategy tests and this plan are permitted.
- Do not modify market-provider, UI, jobs/analysis-api, portfolio/notify/bot/alert/auth/import-core or Cargo.lock. Report first if such a change is necessary.
- Strict TDD: observe runtime assertion failures before production changes. Fixtures only; no live market or LLM calls.
- Invalid updates leave the active registry and committed old version unchanged; valid updates rebuild the complete execution registry, not just catalog metadata.
- Old runs retain their executed version/checksum/definition; new runs use the new version.
- Preserve built-in catalog and existing request/response compatibility; additions must remain backward-compatible.

## Review focus

- Invalid later entry during a multi-strategy load must not publish an earlier partial entry.
- Invalid numeric/weight/filter semantics must fail validation rather than becoming permissive executions.
- Editing a custom strategy must preserve old run revision data after reload/restart.
- Concurrent updates/runs must capture a coherent registry generation rather than mixed revisions.
- Custom IDs must not silently overwrite built-ins; failed persistence must not publish an uncommitted registry.

## Baseline evidence and implementation decisions

Source inspection at the fetched baseline shows no custom screening strategy mutation endpoint or live custom execution registry. Saved views are metadata, not strategy definitions. Existing completed runs already preserve `strategy_version` and result JSON; the missing guarantees are immutable definition/checksum snapshots and pinning a registry revision across asynchronous enrichment. RED evidence must describe these actual gaps, not claim that already-persisted result JSON was being overwritten.

Original local evidence at frozen SHA `8f94b807d926e3dad33c87e2d8608a53c8243ac1` (`/tmp/dsa-original-source.QEubhW/src/services/screening/strategy.py`) uses content SHA-256 in its directory-cache signature, but skips invalid files. Atomic apply/update is an enhancement required by this task, not an upstream parity claim. Retain the legacy permissive directory loader if compatibility requires it; introduce a strict candidate-apply boundary for live updates.

Decision: add additive validate/apply/update routes under the existing screening strategies namespace, using full YAML documents and the existing parser. Versions are service-controlled monotonic revisions for custom strategy updates; preserve the YAML declared version separately if needed for compatibility. Disabled custom definitions remain stored but do not execute. Built-in names cannot be overridden. Stage the complete registry, commit revision persistence, then publish under one coherent synchronization boundary. Extend `daily.rs` only to carry the already-resolved snapshot across await; do not redesign enrichment.

### Concrete lifecycle contract

- `POST /api/v1/screening/strategies/validate` and `/apply` accept `{ "sources": ["<full YAML>"] }`; validate is a non-publishing dry run, apply is an atomic upsert batch. `PUT /api/v1/screening/strategies/{name}` accepts `{ "source": "<full YAML>" }` and requires an existing custom ID with the same name. Unknown JSON fields are rejected. Custom IDs use 1–128 ASCII letters/digits/underscores/hyphens; `validate` and `apply` are reserved to avoid static-route collisions.
- Custom `version` is a service-controlled positive integer represented as a string. YAML `version` is retained as `declared_version`. SHA-256 covers the canonical parsed definition before service revision assignment, so comments/formatting do not consume revisions; changing any parsed definition content (including declared version) does. A dry-run version is a preview, not a reservation.
- Use a SQLite-backed registry generation rather than a second process-local cache: an immediate transaction validates the entire existing-plus-incoming candidate and inserts all changed immutable revision rows; COMMIT publishes it. Every read rebuilds from the latest rows in one SELECT. This trades per-read parsing cost for consistency across independent service instances and database handles. Disabled definitions retain revision history but are excluded from execution. The table is created lazily within the apply transaction in owned screening-core code; no shared storage migration is required.
- Each run embeds its exact resolved `Strategy` definition and checksum with the existing version/result JSON. The resolved definition is passed through daily enrichment rather than looked up again after await. Legacy history without the new fields still deserializes; missing historical definitions are not reconstructed from the current catalog.

## Task 1: Versioned atomic custom strategy lifecycle

**Files:** screening API `src/lib.rs`; screening-core `src/strategy.rs`, registry/persistence portions of `src/lib.rs`, revision-bearing models where necessary; focused strategy integration tests. Do not restructure unrelated modules.

**Interfaces:** Keep existing strategy save/update/load, screen/check and run-history entry points. Extend their existing strategy/run representations with backward-compatible version/checksum/revision snapshots; use the repository's actual type names rather than inventing a second registry.

- [x] Add API/local-fixture regressions: save valid custom strategy and execute it immediately; change its hard filter and verify the next run changes results; assert first run's revision remains unchanged.
- [x] Add core regressions: a multi-entry invalid registry load changes nothing; invalid update keeps prior definition/version/checksum/results; a valid update advances revision and changes checksum; built-in conflicts fail without mutation; no-op updates have deterministic revision semantics.
- [x] Observe behavioral RED before production implementation (API lifecycle 404s and missing run definition); additional typed-metadata, await-race and reserved-ID assertion failures are retained in task-local test logs. New internal registry coverage follows the initial lifecycle RED, since no executable custom-strategy mutation seam existed at baseline. Missing-method compile errors are not counted as RED evidence. Semantic cases such as `.inf` have GREEN coverage but not a separate retained runtime RED for every case in the table; do not overstate the evidence.
- [x] Implement minimal semantic validation, deterministic checksum/revision tracking, staged full-registry construction and atomic persistence/publication. Reuse existing schema and migrations locally in owned screening-core code as necessary.
- [x] Ensure execution and persistence capture the same strategy snapshot, including delayed/concurrent runs; do not resolve historical runs against the current catalog.
- [x] Rerun focused tests, `cargo test --locked -p screening-core -p <actual-screening-api-package>`, and `git diff --check`. Record GREEN evidence and remaining gaps.

## Task 2: Independent review and gated delivery

- [x] Independently review the entire branch diff for requirements, validation bypasses, persistence rollback, concurrency and backward compatibility; verified one over-restrictive confidence-name validation defect against actual consumers.
- [x] Add lifecycle RED for legitimate risk points 1.5 and scorecard bonus/penalty above 1 (3 runtime failures); replace substring matching with exact probability keys. Scoped independent re-review: ADDRESSED, no important new breakage. Focused screening tests: 53 passed / 0 failed.
- [x] Run `cargo test --locked --workspace`, relevant server/xtask tests and `git diff --check`; controller independently confirmed 920 passed / 0 failed / 0 ignored after the review fix (240 suite summaries, including server and xtask). Owned-file rustfmt check and unchanged Cargo.lock check also pass; existing compiler warnings remain.
- [ ] Commit with requested attribution, push the feature branch and open a PR to main.
- [ ] Capture raw current head/checks/mergeable evidence. Ordinary merge only when current-head required CI is green and repository gates report CLEAN/MERGEABLE. Never use admin/force/bypass options. On rejection, retain raw reason and stop.
- [ ] Report baseline, modified files, RED/GREEN commands/results, review outcome, implementation/PR/merge SHA and untested areas.
