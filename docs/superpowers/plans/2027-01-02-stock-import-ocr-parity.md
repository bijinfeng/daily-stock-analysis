# Stock import and OCR parity implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Execute strict red/green cycles.

**Goal:** Restore the original stock-list input contract and injectable image OCR, without substituting portfolio import or calling external services.

**Architecture:** Keep HTTP multipart validation in market-api; add focused stock import and vision modules with minimal market-core DTOs. Use strict encoding decoding, bounded ZIP/XML XLSX reading, existing canonical symbol normalization, and an injected Vision provider/registry. No default live OCR call.

**Tech Stack:** Rust, Axum, existing encoding_rs and locked ZIP/XML packages, async_trait, Tokio, Tower HTTP tests.

**Spec:** User's thread #41 implementation brief; audit `origin/docs/original-parity-gaps:docs/audit/2027-01-01-original-parity-gaps.md`; original commit `8f94b807d926e3dad33c87e2d8608a53c8243ac1`, local read-only `/tmp/dsa-original-source.QEubhW/api/v1/endpoints/stocks.py` and `src/services/{import_parser,image_stock_extractor}.py`.

## Global Constraints

- Work only in isolated branch `feat/stock-import-ocr-parity`, baseline `e993bff8bc2672985579120be7eef1b3df5d8059`.
- Own market-api stock parse-import/extract/profile paths, minimal market-core DTOs, stock parser and vision adapter/registry/tests. Do not modify market provider plugins, UI, portfolio, notify, bot, alert, screening or auth.
- No real OCR, network provider, credentials or external service in tests. No legacy-import/portfolio parser substitution.
- Cargo.lock dependency-edge exception reported before change: reuse locked encoding_rs/ZIP/XML versions; stop and report if new packages or version upgrades are necessary.
- Import file limit 2 MiB; JSON text limit 100 KiB UTF-8 bytes; image limit 5 MiB; image MIME JPEG/PNG/WebP/GIF must match magic.
- Import UTF-8-sig, UTF-16 LE/BE BOM, GBK/GB18030, XLSX first worksheet, header code/name aliases. Preserve occurrence order/duplicates, names and rejection reasons; deduplicate only canonical codes.
- Original response confidence is `high|medium|low` string, import default medium. `raw_text` null for import and for OCR unless include_raw=true.
- Provider failure must be structured error, not empty success; valid OCR [] may be empty success. No provider configured is a truthful unavailable error.

## Review Focus

- Chinese header/name decoding must not silently corrupt data while ASCII codes appear correct.
- UTF-32, NUL-containing binary, broken UTF-16 and invalid ZIP must fail closed.
- XLSX relationship order, shared strings, inline strings, sparse/reordered columns and leading-zero stock strings must remain correct.
- Compressed input expansion and oversized multipart uploads must be bounded before unbounded allocation.
- Provider error/invalid response must not be confused with a legitimate no-stocks result or leak raw provider error secrets.

### Task 1: Stock import/OCR contract (integrated deliverable)

**Files:** market-api `src/lib.rs`, focused `src/stock_import.rs` / XLSX helper if appropriate; market-core `src/stock_input.rs` and `src/vision.rs`, module declarations; scoped fixtures/tests; necessary manifests/lock dependency edges.

**Interfaces:** consume existing market-core symbol normalization and host extension injection; produce a stock-input response DTO (`codes`, `items`, `raw_text`, plus occurrence provenance/rejected reason), parser taking filename/MIME/bytes or text, and injectable async Vision provider accepting validated bytes+MIME and returning raw model text or a structured failure. Preserve HTTP route names and response base fields.

- [ ] Add HTTP tests first against existing public routes: encoded GBK, UTF16 LE/BE BOM and UTF8 BOM header/name fixtures produce canonical `["600519", "00700"]`, retain names and duplicate occurrences; verify real behavioral red (not compile errors). BOM/GBK plain digit cases may already pass: assert names/qualified codes too.
- [ ] Add a real first-sheet XLSX fixture with reordered name/code columns and a second sheet that must be ignored; assert names and leading-zero codes. Run and record failure before implementation.
- [ ] Add valid-image mock Vision HTTP tests. First prove current handler unconditionally returns unavailable; then inject the provider contract, prove provider failure does not return empty success. Cover include_raw, confidence, duplicate/rejected items, successful [].
- [ ] Implement strict text decoding and bounded first-sheet XLSX parsing using existing locked dependencies. Header aliases: code/股票代码/代码/stock_code/symbol and name/股票名称/名称/stock_name. Preserve source row/raw_input for rejected and repeated input. Resolve name-only inputs locally (existing stored quote names or explicit injectable resolver) without external lookup; unresolved names remain rejected items rather than invented codes.
- [ ] Implement image MIME/magic/file-size validation and Vision injection; structured no-provider, provider-failed and malformed-output responses. Keep real adapters unconfigured; no fake successful OCR.
- [ ] Add/run edge regressions before their implementation: malformed CSV, truncated encodings, invalid binary, unsupported .xls, MIME/magic mismatch, XLSX expansion limit, oversized files, duplicate raw input traceability and canonical deduplication. Avoid unrelated profile history behavior changes.
- [ ] Run scoped tests (`cargo test --locked -p dsa-service-market-api -p market-core` using actual crate name), full workspace `cargo test --locked`, formatting for scoped files, `git diff --check`. Record failures honestly.
- [ ] Obtain independent review of the full diff and fix verified scope/contract defects with regression red/green evidence. Controller commits, pushes, opens PR; do not commit/push from implementer.

## Delivery

Controller independently checks file scope, lockfile exact diff and test results. Commit with Co-Authored-By attribution, push named branch, open PR to main with baseline/evidence/tests/limitations. Capture raw current head/checks/mergeable evidence. Only ordinary merge if current head required CI green, no conflicts and all enforced gates satisfied; no admin/force/bypass. On denial, retain original error and stop. Do not spawn a CI-wait thread.
