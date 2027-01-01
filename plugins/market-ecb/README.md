# ECB reference exchange rates

`market.ecb` is a daily reference-rate provider, not a live trading feed or an
execution-price source. It is included in the server's default `standard` and
`full` presets through `market-ecb`; `lite` does not include it. It does not serve
stock quotes or stock history. Disabling `market.ecb` uses the same registry
controls as other market providers.

## Official source and permitted use

Source: **European Central Bank (ECB)**.

- [Reference-rate documentation and current currency coverage](https://www.ecb.europa.eu/stats/policy_and_exchange_rates/euro_reference_exchange_rates/html/index.en.html)
- [Daily XML](https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml)
- [Full historical XML (documented, not downloaded by this adapter)](https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist.xml)
- [90-day historical XML used by this adapter](https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml)
- [ECB copyright, reuse conditions and disclaimer](https://www.ecb.europa.eu/services/disclaimer/html/index.en.html)

ECB permits free reuse subject to accurate reproduction and ECB attribution.
Changes must be disclosed. The transformations below are made by this adapter,
not by ECB; no endorsement is implied. If this information is distributed through
a paid document or service, the distributor must meet ECB's additional notice
requirements that the underlying information is available free on the ECB website.
ECB disclaims liability and does not guarantee uninterrupted service. Reference
rates are published for information only; transaction use is strongly discouraged.

The official page states that rates usually update around 16:00 CET on working
days, excluding TARGET closing days. This is a general schedule, **not** a
timestamp supplied in each response. No numeric download quota or unlimited
availability guarantee was found in these official pages. The adapter makes no
such claim, does not automatically retry non-success HTTP responses, and treats
HTTP errors (including 429/503) conservatively without freshening cached rates.

## Protocol, derivation and coverage

The public historical XML requires no account, credential or paid subscription.
This adapter deliberately requests **only the latest 90-day XML**, not the full
since-1999 history, which can exceed the shared transport's 4 MiB response cap.
Requests outside the dates actually present in that 90-day response are unavailable;
this is not remote backfill of arbitrary historical dates or the portfolio's
180-day equity history. No larger global HTTP limit is introduced.
Its envelope contains dated `Cube time="YYYY-MM-DD"` observations and nested
`Cube currency="XXX" rate="N"` entries. EUR is the implicit base: **1 EUR = N units
of the listed currency**. Only same-observation-date values can be combined:

- EUR to X: `N_X` (direct reference observation).
- X to EUR: `1 / N_X` (adapter-derived inverse).
- X to Y: `N_Y / N_X` (adapter-derived cross rate through EUR).

Inverse and cross rates are mathematical transformations of the ECB reference
observations, not separately published ECB transaction quotes. The persisted
source is `market.ecb`; these documented transformations apply to that source.
There is no fallback to a securities price or implicit parity. EUR's algebraic
base value of one is used only while deriving a rate with a real positive ECB
currency observation, never as a missing-data replacement.

Current supported currencies are EUR plus USD, JPY, CZK, DKK, GBP, HUF, PLN,
RON, SEK, CHF, ISK, NOK, TRY, AUD, BRL, CAD, CNY, HKD, IDR, ILS, INR, KRW, MXN,
MYR, NZD, PHP, SGD, THB and ZAR. This is **not all ISO currencies**. The ECB has
suspended EUR/RUB publication; RUB remains unsupported even though older historical
files can contain it. Historical/obsolete currencies are not advertised as current
capabilities. For a supported pair, a usable observation must actually contain both
currencies (except the implicit EUR base).

The adapter requires the requested observation date exactly. Missing weekends,
TARGET holidays, missing dates/currencies and future requests do not create a
new observation, are not interpolated, and are not silently carried forward. An
older persisted portfolio rate can still be read by the existing portfolio policy
and is marked stale relative to a later request; a failed refresh does not relabel
or freshen it.

## Timestamp and budget contract

`rate_date` is the XML's observation date. The XML has no intraday as-of or
publication timestamp. This adapter does **not** invent either. For this source,
the existing FX `updated_at` field records adapter acquisition time in RFC3339,
not quote time; cache reuse must retain that original acquisition timestamp.
The portfolio FX schema has no separate `fetched_at` field; stock-history freshness
and its acquisition metadata are not substituted for FX observation dates.

The existing registry shares one 16-second cooperative lookup deadline across
pairs, directions and providers, with at most 8 seconds per provider attempt.
Synchronous transport runs behind the existing blocking-task boundary and has
its own transport timeout; cancelling an async lookup does not forcibly terminate
an already-running blocking HTTP call. No claim is made that SQLite persistence
or replay is covered by the network deadline.

## Verification boundaries

Tests use deterministic XML fixtures and injected HTTP transports, with in-memory
SQLite for production-composition refresh tests. Official documentation/XML was
read to establish the protocol, but no real account, production database, credential,
paid call, or live end-to-end provider acceptance test was used. Fixture results do
not establish current upstream availability or live interoperability.
