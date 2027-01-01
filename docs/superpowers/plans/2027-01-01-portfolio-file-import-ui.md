# Portfolio file import UI implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement task-by-task.

**Goal:** Complete the holdings transaction-import selection, preview, confirmation and per-row feedback loop.

**Architecture:** Preserve the existing compact ImportTab and JSON import endpoints. Use only confirmed NSH file capabilities; explicitly disable unsupported binary/OCR paths rather than pretending pasted XLSX is valid. Bind commit to the exact successfully previewed bytes and format/broker, invalidate on edits, and require an account and confirmation.

**Tech Stack:** NSH TSX, nsh-ui, existing portfolio API.

**Spec:** User's thread #11 scoped handoff (2027-01-01); no backend semantics changes.

## Global constraints

- Baseline: origin/main `359bfd7ce96b708be03bd96083ec95141eab989f` after fetch; isolated branch `feat/portfolio-file-import-ui`.
- Do not edit settings, portfolio import core, ledger, signals or alert worker; do not read real files or databases.
- Keep compact controls, semantic styles and current layout.
- Only supported formats are actionable; OCR is not offered as implemented.
- Tests use synthetic fixtures and stubbed network/host operations only.
- Commit, push and open PR to main; never bypass hooks or merge.

## Approaches

1. Browser DOM file input: rejected unless NSH exposes a real cross-platform adapter; it must not masquerade as a native capability.
2. Existing NSH picker/read API: preferred if verified in this version, preserving binary bytes as base64.
3. Explicit unavailable picker/binary UI with safe bounded CSV/Flex/text paste path: required fallback if installed NSH lacks the bridge.

## Review focus

- Editing format/broker/content during parse must never make an old preview committable.
- Changing account or cancelling confirmation must not submit; missing or stale account must not commit.
- Empty, oversized, mismatched or unreadable input must not reach parse/commit.
- Partial commit and duplicate results must be visible as such, including all returned row errors.
- Unsupported format metadata must not advertise OCR or binary text paste as working.

## Task 1 — Input and preview safety

**Files:** `src/pages/holdings-page.tsx`; focused holdings import tests and any small pure import helper needed.

- [x] Inspect API contracts and actual NSH file capabilities.
- [x] Add failing tests for missing file/capability path, bounds/type/read errors, format changes and preview invalidation.
- [x] Run focused tests and retain actual RED output before product edits.
- [x] Implement the smallest supported selection or explicit disabled fallback plus safe text path.
- [x] Re-run focused tests to GREEN.

## Task 2 — Confirm and report

**Files:** same import UI/tests; update existing `App.test.tsx` import interactions to confirm explicitly.

- [x] Add failing tests for required account, second confirmation/cancellation, exact preview payload and row-error feedback.
- [x] Run focused tests and retain actual RED output.
- [x] Implement confirmation and complete result feedback without backend modifications.
- [x] Run focused tests to GREEN; then relevant holdings UI tests, `nsh check --offline`, necessary portfolio API tests, and `git diff --check`.
- [x] Independently review the diff against scope and edge cases, fix only verified problems with regressions.
- [x] Record commands, results, limitations and screenshots where available in an acceptance report.
- [ ] Commit and push the branch, open PR, inspect CI; report exact state without merging.
