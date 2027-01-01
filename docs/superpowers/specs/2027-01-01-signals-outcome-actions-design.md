# Decision signals outcome actions design

## Intent

Complete the user operation loop on the decision-signal detail view for posterior outcome execution and reassessment. Users should be able to start the verified backend operations, understand when an operation is only a preview versus persisted, see busy/success/error states, retry failed operations, and see refreshed detail outcomes and page statistics after success.

## Goals

- Add a compact detail-view Actions menu without enlarging normal controls or changing the backend algorithm.
- Add typed API wrappers for the existing `POST /api/v1/decision-signals/outcomes/run` and `POST /api/v1/decision-signals/reassess` contracts.
- Run outcomes for the selected signal by sending `{ signal_id }` and relying on the backend defaults (`force=false`, default horizons/limit).
- Offer reassessment only when the selected signal has a usable `source_report_id`; require one of `conservative`, `balanced`, or `aggressive`.
- Make reassessment mode explicit: preview uses `persist=false`; persistence is a separate confirmed action using `persist=true`, and copy says it re-evaluates the existing saved report rather than fetching or analyzing again.
- Validate required identifiers/profile before sending, confirm high-risk operations, prevent duplicate submits while busy, preserve server error messages, and offer retry without losing the selected operation inputs.
- After successful outcome execution or persisted reassessment, refresh the selected detail's outcomes and the page outcome statistics; persisted reassessment also refreshes the signal list/detail state as needed.
- Add UI tests first that fail against the current page, then implement the smallest passing behavior. Keep existing backend contract tests unchanged unless a frontend contract gap is found.

## Non-goals and anti-goals

- Do not change Rust routes, request/response models, persistence, guardrails, or outcome/reassessment algorithms.
- Do not expose bulk outcome filters or force recomputation in this UI slice; the operation is targeted to the selected signal and uses backend defaults.
- Do not describe reassessment as re-fetching, re-scraping, or re-analyzing provider data.
- Do not introduce a new panel/wizard or expand the normal page density.
- Do not touch settings, imports, portfolio, or alert-worker functionality.
- Do not run real providers or LLMs.

## Constraints and verified contracts

- Outcomes endpoint: `POST /api/v1/decision-signals/outcomes/run`, body `OutcomeRunInput`; this UI sends only `{ signal_id: number }`. Success returns `items`, `evaluated`, `created`, `updated`, `skipped`, and `engine_version`.
- Reassessment endpoint: `POST /api/v1/decision-signals/reassess`, body `{ source_report_id: number, decision_profile: 'conservative' | 'balanced' | 'aggressive', persist: boolean }`; preview returns `preview`/warnings and no persisted item, while persistence returns item/created/persist status.
- Existing `src/api.ts` request handling carries credentials and maps non-2xx responses to `ApiError(status, code, message)`.
- Backend evidence shows 400/404/500/503 and outer-auth 401 for these operations; no endpoint-specific 409/422 branch exists. The UI will preserve any server response and map 400/401/409/422/503 plus ordinary errors to actionable generic messages, without claiming unsupported endpoint-specific semantics.
- Existing detail status confirmation and `ErrorAlert`/retry patterns are the interaction primitives to reuse.

## Approach alternatives

### A — Compact Actions menu (chosen)

Add one compact Actions menu to the selected signal detail. Menu items open existing-style confirmation/dialog content for Run outcomes and Reassess. Reassessment keeps profile and preview/persist state visible, and persistence requires an explicit confirmation. This keeps the detail layout dense and limits the new state to the selected detail.

### B — Two secondary buttons

Place separate Run outcomes and Reassess buttons in the detail footer. This is simpler to discover and test but consumes permanent space and risks violating the current compact density.

### C — New multi-step action panel

Create a dedicated panel for all parameters, preview, persistence, retry, and result details. It is extensible but unnecessarily broad for the two existing contracts and would create a new interaction surface.

The chosen A approach best satisfies the compact-layout constraint while retaining clear confirmation for the two mutation paths.

## Interaction design

- The Actions menu appears in the selected detail header/footer using existing compact menu/button primitives.
- **Run outcomes** opens a confirmation. Confirm sends the selected signal ID, disables the action while pending, and shows a result summary using returned counts. Cancel sends no request. Failure keeps the inputs and exposes retry; retry sends the same request.
- **Reassess existing report** is shown only when `source_report_id` is present and valid. The dialog requires a supported profile (default to the signal's valid current profile when available, otherwise `balanced`). Copy explicitly says the operation uses the existing saved report snapshot.
- The first reassessment submit is preview (`persist=false`). Preview success shows warnings/result and offers a separate explicit **Persist reassessment** confirmation. Persist success shows the returned persistence status and refreshes list/detail/outcomes/stats. Preview cancellation or failure does not persist.
- Busy state is scoped to the relevant action/dialog and prevents duplicate submits. Existing dialogs remain dismissible only where the current AlertDialog pattern permits it; high-risk persistence confirmation is explicit.
- Error presentation preserves `ApiError.message`, includes status-specific guidance for 400 validation/guardrail, 401 authentication, 409 conflict, 422 validation, 503 unavailable, and a general retry path for other failures. No operation is retried automatically.
- Successful mutation invokes a shared refresh path that updates the selected signal detail, GET outcomes, and outcome stats; persisted reassessment also refreshes the signal list so the selected object is not stale.

## Test-first and verification plan

1. Add failing `App.test.tsx` cases for menu entry, request bodies, cancel/no-request, busy/confirmation, preview versus persist, error/retry, and post-success detail/outcome/stats refresh.
2. Add API wrapper unit coverage if the existing test structure supports it; otherwise verify wrappers through the UI route stubs and request assertions.
3. Implement the minimum API and page state/components to satisfy the tests.
4. Run focused signals UI tests, TypeScript/static checks, necessary decision-signals contract tests without real providers/LLMs, and `git diff --check`.
5. Before reporting completion, verify the final diff, commit, push, open a PR to `main`, and report CI status without merging.

## Builder calls

- Hide reassessment when `source_report_id` is absent or non-positive; do not invent a report ID.
- Use the signal's current profile only when it exactly matches a supported profile; otherwise default to `balanced`.
- Keep preview and persistence as separate requests so the user can inspect warnings before committing persistence.
- Use the current detail refresh callback plus a shared page refresh tick rather than replacing the existing data-loading architecture.
