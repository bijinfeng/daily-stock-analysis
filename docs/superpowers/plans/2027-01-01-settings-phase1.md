# Settings phase one implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Harden existing settings interactions without changing compact geometry or unrelated domains.
**Architecture:** Keep the existing settings panels and API contracts; isolate pure config-safety transformations for direct tests. Reuse existing AlertDialog, feedback, typed controls and Scroll ref.
**Tech Stack:** NSH TSX, nsh-ui, existing Rust/Axum APIs. No dependency changes.
**Spec:** User's scoped handoff; read-only FEATURE_INVENTORY.md F19/F20/F23/F24/F26.

## Global constraints
- Worktree based on fetched origin/main 359bfd7ce96b708be03bd96083ec95141eab989f.
- Do not change shared checkout, baseline documents, dependencies or unrelated domains; do not commit/push/merge.
- Preserve compact controls and existing navigation widths.
- Do not invent missing enum choices, backend capabilities or successful outcomes.

## Review focus
- A secret field without an is_masked flag must not prefill a real value or default.
- Export may contain unknown secrets; no raw export values may render.
- Schema load failure must not silently cause untyped writes.
- Legacy import confirmation must describe actual kinds and partial-write/identity risks.
- HTTP 200 with rejected/failed scheduler result must not show success; connection invalid JSON must not show healthy.

### Task 1: Config safety
**Files:** src/settings-config.ts; tests/settings-config.node.mts; SettingsPhaseOne.test.tsx; src/pages/settings-page.tsx.
- [x] Write direct safety transformation tests and UI regressions first; run them to capture failures or exact environment blockers.
- [x] Mask secrets on initial render, preserve untouched secrets, prevent raw export display, gate schema-dependent writes, coordinate busy state and provide safe retry paths.
- [x] Run direct tests and focused NSH checks/tests (logic green; NSH blocked before execution, not marked passed).

### Task 2: Confirmations and operation outcomes
**Files:** SettingsPhaseOne.test.tsx; src/pages/settings-page.tsx.
- [x] Add regressions for legacy scope/confirmation, false scheduler success, invalid health responses and section-scroll behavior (UI tests written/typechecked; runtime blocked).
- [x] Keep confirmations, fix scope/risk copy and consumed validation, coordinate actions, display accurate operation/error/503/retry outcomes (runtime acceptance remains open).
- [x] Verify contracts independently while implementation proceeds; record missing capabilities as TODOs, not fake endpoints.

### Task 3: Verification and review
- [x] Run nsh check, focused settings/compact tests and git diff --check; preserve exact failures without dependency workarounds.
- [x] Run pure logic regression tests with available local Node tooling.
- [x] Independent review of modified settings code and regressions; address verified Important findings; record deferred minor.
- [x] Prepare handoff of base SHA, branch/path, changed files, behavior, commands/results and unverified items. No commits, push or merge.

Initial UI runtime acceptance was blocked by NSH 0.11.1. Follow-up on installed NSH 0.12.0: the requested four-file macOS native headless suite passes 68/68 after the test-contract repair recorded below. This is not a claim of full-workspace or live-service acceptance.

## Execution ledger
- Direct safety tests: first ran against extracted incumbent behavior, 5 assertion failures; initial implementation passed 5/5. Final run after review fixes and modal/support changes: 8/8 passed, 0 failures with `node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON --test tests/settings-config.node.mts`.
- Final cached TypeScript 7.1.2 strict check after the minimum-height modal/support edits passed: `/Users/admin/Library/Caches/nsh/typescript-7.1.2-darwin-arm64/package/lib/tsc --project tsconfig.json --incremental false`.
- Final `nsh check`, `nsh test SettingsPhaseOne.test.tsx SettingsUiFixes.test.tsx VisualSettingsPages.test.tsx CompactControls.test.tsx --target macos --headless`, and full `nsh test --target macos --headless` each exited 1 before execution with the NSH version mismatch below. No UI test, screenshot, native build, or actual dialog reachability pass is claimed.
- Final offline Rust contract recheck passed 4/4, 0 failures; the same two existing warnings remain.
- Final: fixed assignment-shaped multiline export continuation exposure — multiline export logic test RED→GREEN, suite 6/6 at that step; final suite 8/8.
- Final: fixed replacement-secret prefix reset — replacement prefix logic test RED→GREEN; UI regression added; final logic suite 8/8.
- Final: fixed definitive configuration rejection recovery — status/error-message logic test RED→GREEN; explicit 401 login recovery and UI regression added; final logic suite 8/8.
- Legacy confirmation body now uses a shrinkable Scroll between header/footer; a 1280x640 footer-clipping regression was added. Static typing passes, runtime geometry is unverified.
- Final: minor (deferred): pre-existing switch-to-embedded action remains available during a remote connection test; its pending result may publish after the mode changes. No fix or runtime pass is claimed (src/pages/settings-page.tsx:2617,2823).
- Final: Ruling: refresh/rebase interleavings were not exercised at runtime — retain optimistic config_version conflicts and manual refresh/reconfirmation rather than claim atomic draft rebasing — cost if wrong: a concurrent refresh may still require the person to re-enter/review changes.
- Final: Ruling: retained/partial schema refresh states were not exercised at runtime — initial rendering/writes require usable metadata; keep incumbent resource caching rather than invent revision coupling — cost if wrong: changed server metadata may require a fresh page before every field representation is current.
- Final: Ruling: legacy source contents can change after validation — pin returned source_path and revalidate after each apply attempt, but do not claim an immutable snapshot absent a backend fingerprint contract — cost if wrong: applied content can differ from the preview.
- Standard `nsh check` and focused settings/compact tests stop before execution: `error dsa-native: Cargo.toml: nsh-core requires nsh 0.12.0; this is nsh 0.11.1: update nsh`.
- Additional strict type check: cached TypeScript 7.1.2 `tsc --project tsconfig.json --incremental false` passes, using a copy of the existing generated `.nsh/types` snapshot inside this worktree. This does not replace fresh generation or UI runtime tests.
- `CARGO_BUILD_JOBS=2 cargo test -p dsa-service-system-api --lib --offline`: 4/4 passed on existing rustc 1.97.1. Two pre-existing llm-core dead-code warnings (`streaming`, `protocol_name`).
- `git diff --check` and separate new-file trailing-whitespace check pass.
- Ruling: no invented enum options; text compatibility remains because the backend has no choices contract. Cost: no enum picker until the contract exists.
- Ruling: raw export is replaced with a fully value-hidden preview, explicitly not a backup. Cost: sensitive backup download remains unavailable until a safe export/download path exists.
- Ruling: do not silently retry writes; retain drafts and require state inspection/reconfirmation. Cost: extra user action after uncertain network outcomes.
- Ruling: native rendering and interactive UI acceptance remain unverified because the installed NSH CLI is incompatible. No dependencies or toolchains were upgraded/downgraded. (Historical result; superseded for the focused suite by the follow-up below.)

## Follow-up: native save-message contract repair
- Environment verified: `nsh 0.12.0 (7b4d3a7)`, branch `worktree-settings-phase1`, HEAD/base `359bfd7ce96b708be03bd96083ec95141eab989f`. No dependency/toolchain edits were made in this follow-up.
- Reproduced the reported four-file result: 65/68, with exactly three outdated exact waits for the shortened saved-count message. Full native output showed the complete success text.
- Contract decision: preserve `已保存 N 项配置。服务商及通知等配置可能需要重启服务端后生效。`. Backend `reloaded` reflects the reload request/scheduler wake-up, not proof that all provider/notification services adopted configuration. Do not replace the warning with a hot-reload guarantee.
- Updated four waits across `SettingsUiFixes.test.tsx` (two), `SettingsPhaseOne.test.tsx` (one), and the related `App.test.tsx` case (one) to match the complete literal. All subsequent version, item count/type/value, mask filtering, export and import assertions remain.
- First post-wait run: 67/68. The newly reached prefix payload assertion failed. Safe diagnostics showed length 1 after both the first and second selector-driven native secure-field type calls (expected lengths 1 and 2); no credential text was logged.
- Final prefix regression focuses the native secure editor once with `app.type(selector, "")`, then uses `app.keyboard.press(char)` for real incremental edits. It adds a boolean-only equality assertion for every full prefix, including the original saved value, and keeps the exact final serialized payload assertion. Repeated refocusing is no longer confused with app truncation. Temporary diagnostics were removed.
- The extra App case initially failed before reaching settings because native embedded-server resolution differed from its fixture URL. Added only `storage: { [SERVER_BASE_KEY]: API }` to that case, binding all operations to the intended stub endpoint. The combined focused App/prefix run passed 2/2. The App run still emitted unrelated homepage missing-stub diagnostics for history/watchlist/task requests; these are not live API acceptance and were not expanded into other-domain changes.
- Final `nsh test SettingsPhaseOne.test.tsx SettingsUiFixes.test.tsx VisualSettingsPages.test.tsx CompactControls.test.tsx --target macos --headless`: 68/68 passed, 0 failed, 3m30s. This includes the final single-focus keyboard test, minimum-height confirmation reachability, compact light/dark bounds, and scroll-reset assertions. Log: `.nsh/test/settings-save-contract-ui-final.log`.
- Final `node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON --test tests/settings-config.node.mts`: 8/8 passed, 0 failed.
- Final `CARGO_BUILD_JOBS=2 cargo test -p dsa-service-system-api --lib --offline`: 4/4 passed, 0 failed. Existing `streaming` and `protocol_name` dead-code warnings remain.
- Final `nsh check`: passed, no type errors; reports 19 native warnings and missing API records for nsh-icon, nsh-icon-lucide and nsh-ui. The native UI run emits existing reactive-write warnings (539 warning lines), not test failures.
- Final `/Users/admin/Library/Caches/nsh/typescript-7.1.2-darwin-arm64/package/lib/tsc --project tsconfig.json --incremental false`: passed against freshly generated NSH declarations.
- Final `git diff --check`: passed; supplemental untracked-file whitespace check is included in the final handoff verification.
- Native capture tests regenerate screenshot PNGs under the existing fixes/full-ui directories; no expectation, golden comparison, timeout or retry threshold was loosened to pass.
- No production implementation changed in this follow-up. No commit, push, merge, dependency change, shared-checkout edit or live provider/notification/import action.

## Authorized commit and PR handoff
- The subsequent user instruction authorizes committing this scoped change set, pushing `worktree-settings-phase1` to `origin`, and creating a PR targeting `main`; it supersedes the original no-commit/no-push constraint only. Merge remains prohibited. Stop on hook, permission or CI blockers; no bypasses.
- Fresh `git fetch origin main` confirmed both HEAD and origin/main still equal `359bfd7ce96b708be03bd96083ec95141eab989f` before commit.
- Read-only scope gate passed: exactly 42 files, consisting of 8 settings-related implementation/test/evidence files and 34 already-tracked PNG captures (6 confirmation/schema, 28 settings-panel/scroll). No dependency/toolchain, baseline-document or unrelated-domain implementation changes.
- Fresh precommit native command: `nsh test SettingsPhaseOne.test.tsx SettingsUiFixes.test.tsx VisualSettingsPages.test.tsx CompactControls.test.tsx --target macos --headless` passed 68/68, 0 failures, 3m31s on NSH 0.12.0. Per file: CompactControls 2, SettingsPhaseOne 11, SettingsUiFixes 10, VisualSettingsPages 45. Local ignored log: `.nsh/test/settings-phase1-precommit.log`.
- Fresh precommit Node 8/8, offline Rust contract tests 4/4, `nsh check`, TypeScript 7.1.2 `tsc --project tsconfig.json --incremental false`, and `git diff --check` all passed. Warnings and live-service limitations above remain and must be disclosed in the PR.
