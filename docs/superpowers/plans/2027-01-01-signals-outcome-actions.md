# Decision signals outcome actions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a compact decision-signal detail Actions menu that runs posterior outcomes and previews/persists reassessment through the verified APIs, with confirmation, busy/error/retry behavior and post-success refreshes.

**Architecture:** Keep the existing `SignalDetailSheet` and `SignalsPage` resource architecture. Add typed API wrappers in `src/api.ts`; keep action/dialog state local to the detail sheet, pass a page refresh callback for stats/list refresh, and use existing `DropdownMenu`, `AlertDialog`, `Dialog`, toast, and resource refresh patterns. The UI sends only the selected signal ID for outcomes and uses the saved report ID plus an explicit profile for reassessment.

**Tech Stack:** TypeScript/TSX, nsh UI runtime and test harness, `nsh-ui`, existing `src/api.ts` request helpers, Rust contract tests where needed.

**Spec:** `docs/superpowers/specs/2027-01-01-signals-outcome-actions-design.md`

## Global Constraints

- Use the compact detail Actions menu; do not enlarge normal controls or add a new wizard/panel.
- Do not change Rust routes, request/response models, persistence, guardrails, or outcome/reassessment algorithms.
- Send `POST /api/v1/decision-signals/outcomes/run` with `{ signal_id }`; do not expose bulk filters or force recomputation.
- Send reassessment `{ source_report_id, decision_profile, persist }` with profile exactly `conservative`, `balanced`, or `aggressive`.
- Show reassessment only for a positive `source_report_id`; describe it as using the existing saved report snapshot, never as re-fetching or re-analyzing.
- Preview uses `persist=false`; persistence is a separate explicit confirmed action using `persist=true`.
- Preserve server error messages, cover 400/401/409/422/503 and ordinary errors with retry, and never retry automatically.
- Successful actions refresh selected detail outcomes and page stats; persisted reassessment also refreshes the signal list/detail state.
- Do not run real providers or LLMs; finish with focused UI tests, TypeScript checks, needed contract tests, and `git diff --check`.

## Review Focus

- Cancel/escape from either confirmation must not issue a POST — test in Task 1 with request counters.
- A second submit while a request is pending must not duplicate the mutation — test busy/disabled behavior in Task 1.
- Preview must never persist and persist must be a separate request — test request bodies and sequence in Task 1.
- Missing/invalid `source_report_id` must not expose or call reassessment — test a signal without the ID in Task 1.
- A successful mutation must refresh both detail outcomes and stats, while persisted reassessment must refresh the selected signal — test GET counts and updated response text in Task 1.

## File map

- Modify `App.test.tsx` to add red/green end-to-end UI tests and route fixtures for the two POST endpoints plus refresh responses.
- Modify `src/api.ts` to add `OutcomeRunResult`, `ReassessResponse`, and typed `runDecisionSignalOutcomes`/`reassessDecisionSignal` wrappers.
- Modify `src/pages/signals-page.tsx` to add the compact menu, dialog state, validation, mutation flows, status-aware error copy/retry, result display, and shared refresh callback.
- Keep backend files unchanged; only run their existing contract tests as verification.
- Keep `docs/superpowers/specs/2027-01-01-signals-outcome-actions-design.md` as the approved design record.

---

### Task 1: Add failing signals action-loop tests

**Files:**
- Modify: `App.test.tsx:637-758` (signals fixtures and tests)
- Test: `App.test.tsx`

**Interfaces:**
- Consumes: existing `signalRoutes`, `decisionSignal`, `signalOutcome`, `open`, `app.press`, `app.waitFor`, and request handler conventions.
- Produces: executable red tests pinning labels, request bodies, confirmation/cancel, preview/persist separation, error retry, and refresh behavior for Tasks 2–3.

- [ ] **Step 1: Extend `signalRoutes` with action-specific response fixtures**

Add default handlers/overrides for `POST ${API}/api/v1/decision-signals/outcomes/run` and `POST ${API}/api/v1/decision-signals/reassess` only in tests that need them. Return the verified result shapes: outcome run counts/items/engine version; reassess preview with warnings and, on persist, item/created/persist status. Add counters or response queues for repeated GET outcomes/stats and signal-list calls so post-success refreshes are observable.

- [ ] **Step 2: Write the failing outcome action test**

Add a test named `runs outcomes for the selected signal after confirmation and refreshes detail and stats` that opens Signals, opens the detail, opens the compact menu via `label:打开信号操作菜单`, selects `label:运行后验评估`, asserts the confirmation text, verifies cancel leaves the POST count at zero, confirms, asserts the POST body is exactly `{ signal_id: 11 }`, waits for a success result summary, and asserts the detail outcomes GET and stats GET counts increased after success. Against the current page this must fail because the menu/entry does not exist.

- [ ] **Step 3: Write the failing reassessment preview/persist test**

Add a test named `previews reassessment and persists only after explicit confirmation` that selects `label:重评估现有报告`, chooses/uses `balanced`, asserts copy mentions the existing saved report and preview, confirms preview, asserts the first body is `{ source_report_id: 3, decision_profile: "balanced", persist: false }`, then selects the explicit persist action, confirms, asserts the second body changes only `persist` to `true`, and waits for persisted success plus refreshed outcomes/stats/list. This must fail against the current page.

- [ ] **Step 4: Add cancellation, validation, busy, and retry assertions**

Extend the focused tests or add small tests to assert: canceling both confirmation dialogs sends no POST; a signal with `source_report_id: null` has no reassess menu item; repeated confirmation while the POST handler is pending sends only one request; a 400/401/409/422/503 and a generic failure preserve the server message/status guidance and expose a retry action that resends the same body. Keep route stubs local and do not call real services.

- [ ] **Step 5: Run the focused test file to prove red**

Run `CARGO_BUILD_JOBS=2 nsh test App.test.tsx --target macos --headless --filter 'decision signal|outcome|reassess'` (use the repository's supported filter syntax if the harness requires a narrower title). Expected: existing signals tests pass, newly added action tests fail for missing menu/labels and missing POST behavior. Record the red output in the final report.

- [ ] **Step 6: Commit the red tests only**

Do not commit product implementation in this task. Use a temporary WIP commit only if needed to preserve the required red-test checkpoint; otherwise keep the test changes in the worktree for Task 2.

### Task 2: Add typed API wrappers

**Files:**
- Modify: `src/api.ts:987-1083`
- Test: `App.test.tsx` (the route-backed tests from Task 1)

**Interfaces:**
- Consumes: `postJson<T>` and existing `DecisionSignal`/`SignalOutcome` types.
- Produces:
  - `OutcomeRunResult { items: SignalOutcome[]; evaluated: number; created: number; updated: number; skipped: number; engine_version: string }`
  - `ReassessResponse { preview: Record<string, unknown> | null; item: DecisionSignal | null; created: boolean; persist_status: string | null; warnings: unknown[]; blocked_reason: string | null }`
  - `runDecisionSignalOutcomes(signalId: number): Promise<OutcomeRunResult>` posting to `/api/v1/decision-signals/outcomes/run` with `{ signal_id: signalId }`.
  - `reassessDecisionSignal(input: { source_report_id: number; decision_profile: "conservative" | "balanced" | "aggressive"; persist: boolean }): Promise<ReassessResponse>` posting to `/api/v1/decision-signals/reassess`.

- [ ] **Step 1: Implement the exact result/input types and wrappers**

Place them beside the existing decision-signal types and wrappers. Do not add client-side defaults for horizons, limit, force, or bulk filters; the selected-signal wrapper sends only the contractually required ID.

- [ ] **Step 2: Run the focused red tests**

Run the same filtered `nsh test App.test.tsx` command. Expected: failures move from missing API symbols only if they are imported by the page; the UI tests remain red until the page entry and flows are implemented.

### Task 3: Implement the compact detail Actions flow

**Files:**
- Modify: `src/pages/signals-page.tsx:1-57,561-795,820-903`
- Test: `App.test.tsx`

**Interfaces:**
- Consumes: Task 2 API wrappers; existing `SignalDetailSheet` `props.signal/onClose/onChanged`; existing `SignalsPage` `refreshTick`; `DropdownMenu`/`DropdownMenuItem` and current AlertDialog/Dialog patterns.
- Produces: `SignalDetailSheet` action behavior with a compact `label:打开信号操作菜单` trigger; run-outcomes confirmation/result; reassess profile/preview/persist dialogs; `onChanged` callback that refreshes list/stats and detail outcomes.

- [ ] **Step 1: Add local action state and a shared success refresh callback**

Track run busy/error/result, reassess profile/preview/persist busy/error/result, and the selected detail's outcome refresh tick without changing the existing resource keys. Extend the sheet props with an explicit `onChanged` callback use for page refresh; after success increment outcomes and invoke `onChanged`, while persisted reassessment also refreshes the selected signal object/list through the existing page callback.

- [ ] **Step 2: Add the compact Actions menu and visibility guards**

Import the existing dropdown primitives and render one compact trigger in the detail sheet. Add Run outcomes for a valid active detail. Add Reassess existing report only when `source_report_id` is an integer greater than zero. Keep the menu trigger and items accessible by the labels used in Task 1.

- [ ] **Step 3: Implement outcome confirmation/mutation/result**

Use the existing `AlertDialog` pattern. Cancel closes without calling the wrapper. Confirm calls `runDecisionSignalOutcomes(activeId())` once, shows loading/disabled state, reports returned evaluated/created/updated/skipped counts on success, increments the detail outcome tick, calls `onChanged`, and leaves a retryable failure state with preserved action context. Error text must preserve `ApiError.message`; map 400/401/409/422/503 to concise status guidance and use a generic retry message for other failures.

- [ ] **Step 4: Implement reassessment preview and explicit persistence**

Use a dialog with a supported profile Select and copy stating the operation uses the existing saved report snapshot. Preview calls `reassessDecisionSignal({ source_report_id, decision_profile, persist: false })`; display preview/warnings and a separate Persist reassessment action. Persistence opens a high-risk AlertDialog and calls the same wrapper with `persist: true` only after confirmation. On persistence success show `persist_status`, refresh detail outcomes, stats/list/detail, and retain retryable state on failure. Never describe either request as fetching or analyzing new provider data.

- [ ] **Step 5: Run the focused tests to prove green**

Run `CARGO_BUILD_JOBS=2 nsh test App.test.tsx --target macos --headless --filter 'decision signal|outcome|reassess'`. Expected: all existing signals tests and new action-loop tests pass.

### Task 4: Static, contract, and diff verification

**Files:**
- Modify: none unless verification finds a test-only correction.

- [ ] **Step 1: Run the full UI static check**

Run `nsh check`. Expected: TypeScript/TSX checks pass with no errors.

- [ ] **Step 2: Run the full relevant UI suite**

Run `CARGO_BUILD_JOBS=2 nsh test App.test.tsx --target macos --headless`. Expected: the complete App UI suite passes.

- [ ] **Step 3: Run necessary backend contract tests without real providers/LLMs**

Run `CARGO_BUILD_JOBS=2 cargo test -p dsa-service-decision-signals-api --test http`. Expected: existing outcomes/reassess contract tests pass; no backend files change.

- [ ] **Step 4: Run formatting/diff hygiene checks**

Run `git diff --check` and inspect `git diff --stat` plus the full diff. Expected: no whitespace errors; only the approved design/plan and signals UI/API/test files changed.

### Task 5: Commit, push, PR, and CI handoff

**Files:**
- Modify: none beyond the verified implementation.

- [ ] **Step 1: Verify branch and worktree state**

Run `git status --short --branch`, confirm the isolated feature branch contains only scoped files, and confirm the baseline remains `359bfd7ce96b708be03bd96083ec95141eab989f` in history.

- [ ] **Step 2: Create the feature commit**

Run `git add src/api.ts src/pages/signals-page.tsx App.test.tsx docs/superpowers/specs/2027-01-01-signals-outcome-actions-design.md docs/superpowers/plans/2027-01-01-signals-outcome-actions.md && git commit -m "feat: add decision signal outcome actions"` with the required final attribution line `Co-Authored-By: Claude Code <noreply@anthropic.com>`.

- [ ] **Step 3: Push the feature branch**

Push the current branch to origin and verify the remote branch points at the new commit. Do not force-push and do not alter `main`.

- [ ] **Step 4: Open a PR targeting `main`**

Create the PR with a concise summary, test commands/results, explicit no-real-provider statement, baseline SHA, and the required final description line `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.

- [ ] **Step 5: Report CI without merging**

Inspect the PR checks and report each status. If CI is not fully green, leave the PR open and do not merge or bypass hooks. If checks are still pending, report pending rather than claiming success.
