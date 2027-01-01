# Holdings transaction file import UI — acceptance record

## Scope and baseline

- User thread #11: file selection, format/broker selection, validation, parse preview, account requirement, commit confirmation and result feedback.
- Fetched with `git fetch origin main`; baseline `359bfd7ce96b708be03bd96083ec95141eab989f`.
- Isolated branch `feat/portfolio-file-import-ui`, under `.claude/worktrees/portfolio-file-import-ui`; shared checkout is not modified.
- No ledger, backend import semantics, settings, signals or alert-worker changes. Synthetic file bytes and stubbed requests only; no real transaction files or databases.

## Confirmed contracts

- JSON routes: `/api/v1/portfolio/imports/{csv,flex,xlsx,text}/{parse-json,commit-json}`. Content is standard base64 of original bytes. Commit reparses the original input; it does not accept edited preview rows.
- CSV requires a supported broker (`citic`, `cmb`, `huatai`, or backend aliases). Flex uses IBKR Flex XML/Activity CSV and has no broker parameter. XLSX and text support an optional broker; automatic mapping omits it rather than sending literal `generic`.
- Format metadata has `available`; image/OCR is unavailable and has no implemented parse/commit route.
- Parse returns counts, parsed records and `errors: string[]`; commit returns inserted/duplicate/failed counts and `errors: string[]`. Partial success is possible.
- Text parse errors use source `line N`; commit `idx=N` is a **zero-based parsed-record index**, not a source-file line number. No backend per-row inserted/duplicate status list exists.
- Many error lists are capped by the backend at 20 details. CSV/Flex/XLSX skipped rows generally have no per-row reason. The UI must not invent missing information or promise a complete original-row audit.

## NSH capabilities and limitations

- Installed NSH is 0.12.0; locked nsh-ui 0.3.0 includes `FileUpload` / `FileUploadDropzone` and preserves selected bytes as `Uint8Array`.
- Picker filters and application-side validation are both necessary. Application input limit: 1 MiB (1,048,576 bytes), leaving base64 JSON headroom below typical 2 MiB request limits; this is a conservative client policy, not a backend capacity claim.
- URI-only desktop drops carry no bytes/size; they cannot be safely parsed by this UI. The supported recovery is to click the file picker.
- Upstream picker metadata/read failures can be filtered silently with no `onError` callback and cannot reliably be distinguished from cancellation. Do not claim end-to-end detection of actual system read failures. Application-level malformed/missing bytes and URI-only drops can be surfaced explicitly.

## Baseline and TDD evidence

| Command | Observed result |
| --- | --- |
| `nsh test App.test.tsx --filter 'parses and commits' --offline && nsh check --offline` | Exit 0: CSV/Flex baseline 2/2 passed; no TypeScript errors. |
| `nsh test HoldingsImport.test.tsx --offline` before product edits | Exit 1: 0/3 passed. Correct RED: direct commit request count expected 0/got 1; editing content left old preview visible; commit row errors were absent. |

Baseline warnings: existing nsh-ui signal-write warnings and unmatched network-stub log messages. Unmatched test requests are rejected by the test harness rather than sent to a live service.

`CARGO_BUILD_JOBS=2 cargo test -p dsa-service-portfolio-api import --offline` completed with exit 0: **5 passed**, 0 failed (CSV idempotency/JSON base64, Flex dedup, text dedup, XLSX binary base64 parse, supported/blocked formats).

## Implemented flow and focused verification

Modified product files: `src/pages/holdings-page.tsx`, `src/api.ts`; regression files: `HoldingsImport.test.tsx`, the existing CSV/Flex interactions in `App.test.tsx`.

- Compact `FileUploadDropzone` selects original bytes. XLSX has no misleading text-paste input. CSV/Flex/text retain a bounded UTF-8 paste path. URI-only drops explain the picker recovery.
- Format/broker/file/text changes invalidate the old preview and commit result. The commit payload is captured from the successful preview; controls are locked during async operations.
- A valid active target account and nonempty preview are required. Opening the confirmation sends no commit request; cancellation sends none; confirmation is single-flight.
- Preview rows and returned parse/commit errors remain visible, with partial/all-failure-qualified feedback, counts and disclosure where details are missing/truncated. No invented per-row inserted/duplicate states.

| Command / step | Observed result |
| --- | --- |
| `CARGO_BUILD_JOBS=2 nsh test HoldingsImport.test.tsx --offline` | After observed RED for new file/control regressions: final GREEN **20/20**, 0 failed. |
| `CARGO_BUILD_JOBS=2 nsh test App.test.tsx --filter 'parses and commits' --offline` | **2/2** existing CSV/Flex paths passed with explicit confirmation. |
| `CARGO_BUILD_JOBS=2 nsh check --offline` | No TypeScript errors. Existing 19 Rust warnings and missing dependency API-record notices remain. |
| `git diff --check` | Passed after implementation. |
| Temporary synthetic `HoldingsImportVisual.test.tsx`, `--target macos --headless` | **4/4** passed: 1280×820 and 960×640, light/dark, including confirmation. Captures inspected; existing parse button remains 28pt. Temporary fixture was not added to the deliverable. |

Focused coverage includes original XLSX binary base64, optional broker omission / explicit text broker, invalid extension/MIME/empty/oversized files, URI fallback, cancelled picker, input-source replacement, unsupported/OCR format filtering, account requirement, zero-record parse, parse/commit HTTP errors, duplicate preview rows, delayed-operation control lock and single-flight commit, second confirmation/cancellation, old-preview invalidation and all supplied commit error strings.

Fixture limitation: public host picker normalizes events, so malformed-byte/size-mismatch and multiple-file event guards cannot be directly injected via its public UI testing API; these defensive guards are not claimed as runtime-covered.

Full regression: `CARGO_BUILD_JOBS=2 nsh test --offline` completed with exit 0: **358/358 passed, 0 failed** (including native-extension tests, focused import tests and all existing UI/compact-control tests). Headless screenshot tests explicitly report layout-only where no native target is requested; real rendering is covered separately by the four AppKit runs above.

A final controller rerun of `CARGO_BUILD_JOBS=2 nsh check --offline && git diff --check` also completed with exit 0.

Additional development RED evidence: the unavailable/unknown-format regression failed before the object-prototype-safe allowlist fix; an intermediate focused run had 18/19 passed with delayed-controls locking still failing before its fix. The final focused run (20/20) and full run (358/358) cover the corrected code.

## Independent review and fixes

The final state-machine and UI/spec reviews found two implementable issues: Flex/text rejected the common CSV MIME `application/vnd.ms-excel`, and the upstream FileUpload `accept` filter silently suppressed unsupported replacement drops before the application could invalidate the old preview. Both were confirmed against source and fixed without changing nsh-ui or backend code.

Trade-off: FileUpload now uses empty native filters so every replacement drop is observable. The application still enforces the selected format's extension/MIME, size, byte and single-file rules and shows allowed extensions. Native dialog extension filtering convenience is deliberately sacrificed to prevent stale-preview submission after a rejected replacement. Picker cancellation still preserves the current input/preview.

- RED: `CARGO_BUILD_JOBS=2 nsh test HoldingsImport.test.tsx --offline`, **20/24 passed, 4 failed** before fix: old native filter contract, Flex CSV MIME, text CSV MIME and stale preview after unsupported replacement drop.
- GREEN: same command, **24/24 passed**, 0 failed. The changed native-filter assertion is an intentional contract update; the MIME and stale-preview regressions demonstrate the defects.
- Existing CSV/Flex tests: **2/2** passed; `nsh check --offline` and `git diff --check` passed.
- Added coverage also checks oversized pasted UTF-8 and exact XLSX/text commit payload bytes and optional-broker behavior.

Final controller rerun after both fixes: `CARGO_BUILD_JOBS=2 nsh test --offline` **362/362 passed**, 0 failed (exit 0). `CARGO_BUILD_JOBS=2 nsh check --offline` reported no type errors; `git diff --check` passed. The controller inspected final totals and scoped git status; only the four frontend/test files and two task documentation files changed.

Scoped re-review confirmed **both findings ADDRESSED**, with no new breakage found in the fix wave. Compact UI/spec review approved the supplied light/dark native captures. No product edits were made after this re-review or final test run.

Delivery commit/PR identifiers and live CI status are reported in the final handoff rather than frozen into this acceptance record. Integration remains gated on CI; this task does not merge the PR or bypass hooks.

## Not yet verified

- Actual operating-system picker/read failures, real files, real databases and physical devices are deliberately outside this fixture-only task.
- Backend hardening (archive decompression bounds, server-wide request limits, ledger atomicity) is outside the UI-only scope.
