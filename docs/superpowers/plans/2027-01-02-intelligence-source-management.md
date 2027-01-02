# Intelligence Source Management Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete the intelligence source management loop with validate/preview/apply endpoints, enabled-source filtering, isolated template overrides, per-source batch-fetch failures, and canonical publication dates.

**Architecture:** Keep the existing `dsa-intelligence-api` single-crate implementation and its `FixtureTransport`/`SearchProvider` test doubles. Add a normalized draft resolver shared by direct and template-backed management routes; validate is local and non-persistent, preview fetches samples without persistence, and apply validates then inserts one source. Keep existing source-create/test/template routes backward compatible. Make fetch-enabled operate only on the SQL `enabled = 1` set and turn each source outcome into an independent result; normalize all adapter dates before storage.

**Tech Stack:** Rust 2024, Axum, serde/serde_json, chrono, rusqlite, Tokio, existing `FixtureTransport` and `SearchRegistry` stubs.

**Spec:** User task: 资讯源管理闭环（validate/preview/apply、enabled、模板 override、逐源失败隔离、日期归一化）.

## Global Constraints

- Scope is `dsa-intelligence-api` and related source registry/RSS/search adapter tests only.
- Do not modify screening custom strategy registry, UI, market/portfolio/notify/bot/alert/auth code, or `Cargo.lock`.
- Use local RSS/search stubs only; do not access real networks or credentials.
- Preserve existing routes and response behavior unless the new contract explicitly extends it.
- Apply changes with strict TDD: failing regression tests first, then the minimum implementation.

## Review Focus

- A template draft with only one override must not inherit or mutate overrides from a different template; test two template applications with distinct `scope_value`/`enabled` values in Task 2.
- A disabled source with a failing URL must not call its adapter or appear in `fetch-enabled`; test adapter call count/result set in Task 3.
- A failing search source must not prevent a later RSS source from succeeding, and missing search registry must be an individual source error rather than a batch 503; test both outcomes in Task 3.
- RFC 2822, date-only, numeric seconds, and numeric milliseconds must become the same canonical UTC representation while malformed dates become absent; test all forms in Task 4.
- Preview must not write a source or item, and apply must persist only the normalized resolved draft; test database counts around both operations in Task 1.

---

### Task 1: Add direct and template-backed validate/preview/apply contract

**Files:**
- Modify: `crates/dsa-intelligence-api/src/lib.rs` around `SourceInput`, template helpers, routes, and tests.
- Test: inline `#[cfg(test)]` module in `crates/dsa-intelligence-api/src/lib.rs`.

**Interfaces:**
- Consumes: existing `SourceInput`, `TemplateOverrides`, `normalize_source`, `fetch_entries_for_source`, and `insert_source`.
- Produces: `POST /api/v1/intelligence/sources/validate`, `POST /api/v1/intelligence/sources/preview`, and `POST /api/v1/intelligence/sources/apply`; each accepts `{source: {...}}` for a new source or `{template_id, overrides}` for a template draft.
- Validate returns `{valid: true, source: normalized_source}` without DB/network writes; invalid drafts retain the existing `400 validation_error` contract.
- Preview returns `{ok: true, source: normalized_source, fetched_count, sample_items}` without DB/source/item writes.
- Apply returns the persisted source object and uses the resolved template override only for the requested template.

- [ ] **Step 1: Write failing tests** named `source_management_validate_preview_apply_new_source` and `source_management_template_override_isolated`.
  - Use `FixtureTransport` for the preview RSS response.
  - Assert validate succeeds with trimmed/canonical fields and leaves source/item counts unchanged.
  - Assert preview returns one sample item and leaves source/item counts unchanged.
  - Assert apply creates exactly one source with the normalized fields.
  - Apply two different templates with different overrides and assert each stored row keeps only its own `scope_value`, `enabled`, `market`, and name.
  - Assert an unknown template returns `404` and malformed direct/template drafts return `400`.

- [ ] **Step 2: Run the focused tests to confirm RED**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" source_management_ -- --nocapture`

Expected: FAIL because the three routes and template-backed draft resolver do not yet exist.

- [ ] **Step 3: Implement the minimum shared draft resolver and handlers**
  - Add request types with optional `source` and `template_id/overrides` branches; reject a request that supplies neither or both.
  - Resolve a template into a fresh `SourceInput`, then apply only that request's override values; never store mutable template state.
  - Add local validate, non-persisting preview, and persist-only-after-validation apply handlers.
  - Register the three routes before the parameterized `/{source_id}` route.

- [ ] **Step 4: Run the focused tests to confirm GREEN**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" source_management_ -- --nocapture`

Expected: PASS with all new management tests passing.

- [ ] **Step 5: Commit**

```bash
git add crates/*intelligence-api/src/lib.rs
git commit -m "feat: add intelligence source management loop"
```

### Task 2: Lock enabled filtering and per-source failure isolation

**Files:**
- Modify: `crates/dsa-intelligence-api/src/lib.rs` in `fetch_enabled` and tests.

**Interfaces:**
- Consumes: existing `fetch_entries_for_source`, source status persistence, and local transport/search stubs.
- Produces: `fetch-enabled` always returns HTTP 200 with `ok: true`, `source_count` equal to enabled sources considered, and one result per enabled source; each result is either `{ok:true,...}` or `{ok:false, source_id, error}`.

- [ ] **Step 1: Write failing tests** named `fetch_enabled_skips_disabled_sources` and `fetch_enabled_isolates_source_failures`.
  - Register a disabled source whose URL returns 500 and an enabled RSS source whose fixture succeeds; assert only the enabled source appears/calls the fixture and succeeds.
  - Register a failing search source plus a succeeding RSS source with a configured stub registry; assert both results are returned, the failing row is marked failed, and the RSS row is marked successful.
  - Repeat with no search registry attached; assert the RSS source still runs and the search source receives an individual error result rather than aborting the batch.

- [ ] **Step 2: Run the focused tests to confirm RED**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" fetch_enabled_ -- --nocapture`

Expected: The disabled-source case or missing-registry isolation case fails against the current implementation.

- [ ] **Step 3: Implement the minimum batch isolation change**
  - Remove the batch-level search-registry preflight.
  - Keep the SQL `WHERE enabled = 1` selection as the sole fetch set.
  - Let `fetch_entries_for_source` produce a per-source error and continue the loop; persist each source status independently.
  - Preserve successful results and aggregate counts even when another source fails.

- [ ] **Step 4: Run the focused tests to confirm GREEN**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" fetch_enabled_ -- --nocapture`

Expected: PASS with disabled sources skipped and failures isolated.

- [ ] **Step 5: Commit**

```bash
git add crates/*intelligence-api/src/lib.rs
git commit -m "fix: isolate enabled intelligence source fetches"
```

### Task 3: Normalize publication dates at adapter boundaries

**Files:**
- Modify: `crates/dsa-intelligence-api/src/lib.rs` in feed/search parsing and item persistence tests.

**Interfaces:**
- Consumes: RSS/Atom XML text, NewsNow JSON values, and `SearchResult.published_at` strings.
- Produces: `FeedEntry.published_at` as either canonical `YYYY-MM-DDTHH:MM:SSZ` UTC text or `None`; all item/news-intel writes use that normalized value.

- [ ] **Step 1: Write failing tests** named `normalizes_rss_atom_newsnow_and_search_dates` and `malformed_dates_are_not_persisted`.
  - Feed fixture entries use RFC3339, RFC2822, date-only, epoch seconds, and epoch milliseconds; assert list-items and `news_intel` expose canonical UTC values.
  - Include an invalid date and assert `published_at` is null rather than the original unparseable string.

- [ ] **Step 2: Run the focused tests to confirm RED**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" date -- --nocapture`

Expected: FAIL because current parsers retain raw date strings and numeric timestamps.

- [ ] **Step 3: Implement `normalize_published_at(value: &str) -> Option<String>`**
  - Trim empty values to `None`.
  - Parse RFC3339 and RFC2822 into UTC.
  - Parse `YYYY-MM-DD` at `00:00:00Z`.
  - Parse integer seconds and millisecond epochs using magnitude-safe conversion.
  - Format canonical UTC with seconds and `Z`; return `None` on invalid/out-of-range input.
  - Call the helper from XML, NewsNow, and search-result conversion before persistence.

- [ ] **Step 4: Run the focused tests to confirm GREEN**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" date -- --nocapture`

Expected: PASS with canonical dates and null malformed dates.

- [ ] **Step 5: Commit**

```bash
git add crates/*intelligence-api/src/lib.rs
git commit -m "fix: normalize intelligence publication dates"
```

### Task 4: Full verification and independent review

**Files:**
- Modify: none unless review finds a verified defect.

- [ ] **Step 1: Run intelligence API tests**

Run: `cargo test --manifest-path "$(printf '%s\n' crates/*intelligence-api)/Cargo.toml" --offline`

Expected: PASS.

- [ ] **Step 2: Run necessary workspace tests without changing Cargo.lock**

Run: `cargo test --workspace --offline`

Expected: PASS; if the workspace is resource-constrained, record the exact failure and run the relevant dependent crates separately.

- [ ] **Step 3: Check the diff**

Run: `git diff --check && git diff --stat && git status --short`

Expected: no whitespace errors; only the intelligence crate source/tests and this plan document are changed; no `Cargo.lock` change.

- [ ] **Step 4: Request an independent review**

Review the final diff for route ordering, request-shape compatibility, persistence side effects, disabled-source calls, batch continuation, date parsing boundaries, and scope violations. Fix only verified findings, rerun focused and full tests, then commit any fixes.

- [ ] **Step 5: Push and open the PR**

```bash
git push -u origin feat/intelligence-source-management
gh pr create --base main --head feat/intelligence-source-management --title "feat: complete intelligence source management" --body-file <generated-body>
```

Do not merge until current-head CI is green, the PR is conflict-free/mergeable, and mandatory gates pass; then ordinary merge is authorized by the user without `--admin`, force-push, or gate bypass.
