# Portfolio FX refresh and daily equity history

## Scope and baseline

- Branch: `fix/portfolio-fx-equity-history` in an isolated Claude worktree; shared checkout untouched.
- `git fetch origin main` baseline: `b0a21a114a9d8c4cbdd350c9897c9dd8892b076e`.
- FIFO/AVG and `ledger.rs` are unchanged.

## Confirmed prior behavior

- Enabled FX refresh only counted cached same-day `is_stale=0` rows as updates; it did not fetch or persist anything. Cash-only currency requirements were omitted.
- The 180-day historical-equity helper returned only the current equity. Drawdown therefore returned a misleading zero.
- Missing FX silently acted as a 1:1 rate; FX/price dates were discarded. Different account base currencies were summed and labelled CNY.
- Existing market providers have stock quote/history contracts, but none declares or implements a dedicated FX capability. No production adapter is fabricated or implicitly opted in by this change.

## Implementation design

- Optional explicit FX methods on the existing market provider/registry contract, unsupported by default. Enabled refresh reports pair-level disabled/unsupported/failure/update states, not cache counts presented as refresh success.
- Successful validated responses are upserted in the existing FX table with actual rate date, source and update timestamp; reverse pairs are supported. Failures do not overwrite/freshen old cache.
- Missing valuation inputs yield nullable monetary values. Mixed account bases have no portfolio aggregate and use `MIXED`; no shared concentration denominator is invented.
- Read-time `/api/v1/portfolio/equity-history` replays each account/date with existing ledger algorithms over 180 calendar dates ending at `as_of`. Identity includes account, current base currency, date and cost method. Current quotes and future events/prices/FX are not backfilled into history.
- Risk uses the same history. Drawdown denominator is positive running peak equity; missing/stale/incomparable or insufficient data is explicit and numeric drawdown is null. It is an equity peak-to-trough measure including external cash flows, not investment return.

## Executed baseline checks

- Initial package command using `dsa-plugin-market-core` failed because that package does not exist. Correct package names are `market-core` and `portfolio-core`.
- `cargo test -p portfolio-core -p market-core -p dsa-service-portfolio-api -p dsa-service-market-api`: 43 passed, 0 failed.
- `cargo test`: 568 passed, 0 failed, 0 ignored across 227 test result blocks.
- GitNexus query could not be used because only unrelated repositories were indexed; source and executable tests were used instead.

## Observed red tests before implementation

1. `cargo test -p portfolio-core --test equity_history`: 0 passed, six expected assertion failures. Missing FX returned 100 instead of null; single USD base was CNY; drawdown was 0 instead of 25; empty history returned numeric drawdown; stale inverse FX looked fresh; a Dec 29 cached price was labelled Dec 31.
2. `cargo test -p dsa-service-portfolio-api enabled_fx_refresh_cannot_count_cache_as_success_and_includes_external_cash`: failed with pair count 0 instead of 1.
3. `cargo test -p dsa-service-portfolio-api equity_history_route_replays_180_dates_and_backdated_edits_without_future_events`: failed with HTTP 404 instead of 200.

Additional observed red/green cycles:

- `cargo test -p dsa-service-portfolio-api fx_success_is_persisted`: inverse-only provider was unsupported with zero updates; passed after explicit inverse capability lookup.
- `cargo test -p dsa-service-portfolio-api live_price_preserves_actual`: quote date was replaced with the request date; passed after actual metadata propagation.
- `cargo test -p portfolio-core --test equity_history freshest_inverse`: stale direct FX produced 700 instead of fresh inverse 800; passed after dated input selection.
- `cargo test -p portfolio-core --test equity_history negative_equity_before`: non-comparable negative/positive history returned numeric drawdown; passed after the comparability guard.
- `cargo test -p portfolio-core --test equity_history stale_inverse_fx_keeps_real_metadata`: original inverse quoted-pair metadata was absent; passed after preservation.

Failed/invalid/disabled/duplicate-refresh supplementary cases first ran green; they are regression coverage, not claimed as independently observed red cycles. One transient unresolved `rusqlite::params!` compile error was fixed and is not counted as a behavioral red. Existing missing-price expectations were updated from fabricated numeric P&L to null, and the foreign live-price fixture now supplies actual FX instead of relying on implicit 1:1.

## First implementation verification

- `cargo test -p portfolio-core -p market-core -p dsa-service-portfolio-api -p dsa-service-market-api`: 60 passed, 0 failed.
- `cargo test --workspace`: 585 passed, 0 failed, 0 ignored across 228 result blocks.
- Touched Rust files formatted with `cargo fmt` / `rustfmt`, with child-module traversal limited to avoid unrelated formatting churn.
- `git diff --check`: passed.
- Existing warnings remain in llm-core, agent-core, screening-core, search-searxng, dsa-service-notify-api, dsa-service-market-api, market-futu and market-baostock; no unrelated warning cleanup is included.

## Independent review and follow-up

Independent read-only review found four concrete issues before commit:

1. Lazy nullable cash summation skipped later currency discovery after a missing rate.
2. Frontend reducers coerced nullable totals to zero and continued aggregating mixed bases; API TypeScript types needed matching changes.
3. Refresh-relative stale flags could poison an otherwise valid earlier historical FX observation.
4. Unsuffixed CN trade symbols did not match canonical suffixed stock cache symbols.

All four findings were repaired and independently rechecked. No additional concrete regression was found in the follow-up backend/frontend review.

### Follow-up red/green evidence

- `cargo test -p dsa-service-portfolio-api fx_refresh_discovers_cash_pairs_after_an_unsupported_currency -- --nocapture`: RED pair_count 1 rather than 2; GREEN one passed. The supported USD pair is persisted even when EUR is unsupported; equity stays null until both are convertible.
- `cargo test -p dsa-service-portfolio-api late_fx_refresh_does_not_poison_the_actual_observation_date -- --nocapture`: RED historical Dec29 quality stale rather than ok; GREEN one passed. Both insert and overwrite cases retain observation-date freshness while Dec31 remains stale.
- `cargo test -p portfolio-core --test equity_history exchange_qualified_history_matches_bare_trades_without_future_prices -- --nocapture`: RED bare 600519 did not match 600519.SH; GREEN one passed. SH/SZ/BJ/HK and dotted US cases exclude future data.
- `cargo test -p dsa-service-portfolio-api equity_history_reads_the_real_normalized_history_store_for_cn_hk_and_us -- --nocapture`: RED exchange-qualified trade did not find the actual bare normalized SqliteHistoryStore row; GREEN one passed. No provider mock replaces the history store.
- `nsh test` on `HoldingsFxEquity.test.tsx`: RED six failed. Missing cash FX and position FX displayed 0.00 rather than —; mixed bases displayed 300.00; stale/unsupported/failed refreshes lacked pair details and used generic success. GREEN all six passed after nullable contracts/consumers were aligned.
- Focused frontend new cases plus existing FX refresh/loading regressions: eight passed; independent reviewer repeated those eight and `nsh check` successfully.

### Final local verification

- `cargo test -p portfolio-core -p market-core -p dsa-service-portfolio-api -p dsa-service-market-api && cargo test`: exit 0; scoped 64 passed, workspace 589 passed, zero failed/ignored (653 combined).
- `git diff --check`: passed.
- `git diff -- plugins/portfolio-core/src/ledger.rs`: empty; FIFO/AVG code unchanged.
- `git fetch origin main`: formal main still b0a21a1 at final cargo verification.
- Final parent-session `nsh check && nsh test --reporter json`: exit 0, no type errors, 404 passed, 0 failed/skipped/todo/flaky. Native/runtime warnings remain.
- NSH regenerated `ext/dsa-native/Cargo.lock` with unrelated pre-existing dependency drift; inspected and restored that generated file after verification so it is not included.
- Initially market PR #8 was green/CLEAN but its own session reported a permission-blocked merge. This thread did not perform that blocked action or include unmerged code. After renewed explicit user authorization, #16 formally merged #8; the subsequent authorized integration is recorded below.
- Final PR/CI status is reported in the delivery reply and PR; no merge is claimed in this source report.

## Known limitations / not checked

- No production provider currently opts into dedicated FX. Such refreshes explicitly report unsupported until a real adapter implements the contract. Test-only providers exercise persistence and failure behavior; no live external FX service was tested.
- Calendar-date-old inputs are stale. History conservatively avoids a numeric drawdown across stale/missing observations; weekends may therefore make a sparse dataset partial.
- Historical account membership/base configuration is not versioned: the current active accounts and current base currencies are intentionally replayed.
- No performance benchmark for repeated read-time SQLite replay; no persistent daily cache/migration was added.
- Full external-provider interoperability and investment-return/time-weighted drawdown are outside this task.
- Initial implementation commit: `852bb1f18dc94e7fcb18838ed0536934c561df56`, pushed as PR #9. Its initial Rust/UI CI succeeded, but that evidence is not reused for a later head.

## Authorized integration after market PR #8

The user renewed explicit authorization for ordinary merge without discretionary human Approve, conditional on fresh head CI and all mandatory repository gates. They required #16 to merge #8 first, then this branch to merge formal main normally, preserve both contracts and revalidate the combined head without force-push.

- Verified PR #8 MERGED at formal main `ad90216feff9684bd5428189723033231686d0a1`.
- `git fetch origin main` followed by `git merge --no-ff origin/main`: clean automatic merge of `plugins/market-core/src/lib.rs` and `src/api.ts`; integration commit `fae167d065b5567da02b65e0740c9fa6f5c1d493` has both original portfolio head and formal main as parents.
- Compared storage and ledger to formal main: no additional changes. Migration 14 remains uniquely `market_history_fetched_at`, adding nullable `stock_daily.fetched_at`; no FX migration or renumbering.
- Both optional FX unsupported contract and stock Freshness/MarketData/HistoryStore acquisition-time contracts survive. TypeScript retains both market freshness and nullable portfolio/FX shapes. Stock acquisition time and FX observation date/update timestamp are independent and not substituted for one another.

### FX cross-contract deadline TDD

The pre-integration FX code had per-provider timeouts but no shared provider/pair budget. This was not claimed to inherit market quote/history deadlines.

- RED `cargo test -p market-core fx_direct_and_inverse_providers_share_one_total_budget -- --nocapture`: elapsed 33 virtual seconds, exceeding 16 seconds.
- RED `cargo test -p dsa-service-portfolio-api fx_refresh_pairs_share_one_network_budget_without_freshening_expired_pairs -- --nocapture`: elapsed 24 virtual seconds and incorrectly updated all four pairs.
- Minimal repair: direct/inverse/provider fallback shares a 16-second deadline; `lookup_fx_pairs` passes one common deadline through every pair, each attempt capped at min(8 seconds, remaining). Expired/unattempted pairs return explicit failed timeout. Lookup phase completes before synchronous persistence, and failed pairs cannot freshen stale rows.
- GREEN: both targeted paused-Tokio-time tests passed. Route assertions cover two updates, one timed-out attempt, one uncalled pair, timeout status and unchanged stale cache source/date/time.
- Additional cross-contract coverage verifies disabled refresh/provider non-invocation and independence of stock and FX metadata.
- Independent read-only reviewer repeated both targeted tests and scoped suites (89 passed), checked the merged TypeScript contract, migration 14 uniqueness and empty ledger/storage diff; no concrete actionable issue found.

The 16-second budget bounds cooperative asynchronous provider lookup work, not synchronous SQLite, CPU-blocking provider implementations or the entire request including replay/database work.

### Combined verification

Implementation-agent verification on combined source, subsequently repeated in the parent session before commit with identical counts:

- `cargo test -p portfolio-core -p market-core -p dsa-service-portfolio-api -p dsa-service-market-api`: 89 passed, 0 failed/ignored.
- `cargo test`: 614 passed, 0 failed/ignored across 228 result groups, including stock acquisition-time persistence regression.
- `nsh check`: exit 0, no type errors.
- `nsh test --reporter json`: 404 passed, 0 failed/skipped/todo/flaky.
- `git diff --check`: passed; existing compiler/native/runtime warnings remain.

### Preserved cleanup permission denial

NSH regenerated unrelated dependency drift in `ext/dsa-native/Cargo.lock` (market-core adds tracing; portfolio API adds analysis-api/removes uuid). The attempted cleanup was blocked, with original reason:

> Permission for this action was denied by the Claude Code auto mode classifier. Reason: [Irreversible Local Destruction] `git restore -- ext/dsa-native/Cargo.lock` may discard pre-existing uncommitted work; explicit user approval to discard changes in that exact file would clear this block.

No alternate command/tool was used to discard it. The generated diff is preserved unstaged and excluded from the PR. This does not block source validation or normal PR delivery. Final pushed head CI/merge outcome is reported in the delivery reply and PR, never inferred from old-head CI.

## Latest-main advancement during CI

- Combined head `07a943cf6576676710bb6f0ad812262f92bb2404` obtained its own Rust/UI SUCCESS results and CLEAN/MERGEABLE status. A watcher request encountered a transient GitHub TLS handshake timeout; a fresh read confirmed both completed checks.
- Before merge, formal main had advanced to `c13d9e3aa5fae1e6ee82145b9aa4286eb86e2885` through logo PR #10 and jobs terminal-state PR #11. To verify current integration, ordinary `git merge --no-ff origin/main` formed `adb2553d200fe120f445f66aac7b4ef41211ab6c` without conflicts, preserving the unstaged generated native lockfile drift. No force-push.
- Re-ran `cargo test -p portfolio-core -p market-core -p dsa-service-portfolio-api -p dsa-service-market-api`: 89 passed, no failures.
- Re-ran `cargo test`: 655 passed, no failures (includes the newly integrated jobs tests).
- Re-ran `nsh check`: no type errors; 17 existing native warnings and API-record notices remain.
- Re-ran `nsh test --reporter json`: 404 passed, zero failed/skipped/todo/flaky.
- `git diff --check`: passed. Storage migration 14 still uniquely belongs to market history; ledger remains unchanged relative to formal main.
- The previous `07a943c` CI is not reused as evidence for this later merged head. Delivery requires fresh CI for the final pushed SHA.
