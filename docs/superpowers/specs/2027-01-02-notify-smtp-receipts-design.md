# SMTP notification receipts design

## Intent

Close the original-parity notification gap identified by F16/N05: the Email channel must send through SMTP rather than an HTTP bridge, and notification results must distinguish channel acceptance from confirmed recipient delivery. Failed sends must remain retryable even when idempotency deduplication is enabled.

## Goals

- Implement a real `notify-email` SMTP sender using `lettre`'s Tokio + rustls transport.
- Support explicit `none`, `starttls`, and `implicit TLS` modes; host, port, username, password, sender, multiple recipients, and bounded timeout.
- Build MIME messages from title/content, preserving markdown as HTML where requested and plain text otherwise.
- Expose the SMTP fields through the Email plugin manifest `config_schema`; construct the sender from environment variables in `server/src/notify.rs` without logging or returning secrets.
- Add conservative receipt semantics: a successful SMTP `250` or HTTP business-success response means channel accepted but recipient delivery is unconfirmed. HTTP 2xx with a known sender-specific business failure is a failed attempt, not success.
- Prevent failed dispatches from permanently occupying the dedupe set; accepted sends remain deduplicated.
- Add local-only SMTP and HTTP stub tests for success, authentication failure, connection failure, timeout, empty recipients, MIME shape, business-code failures, redaction, and failed-then-retried idempotency keys.

## Non-goals

- No real SMTP delivery, real credentials, external service calls, or production-provider integration.
- No claim that SMTP `250`, webhook `2xx`, or provider business `ok` means an end recipient read or received the message.
- No redesign of the UI, portfolio, alert, agent, import, or market modules.
- No broad rewrite of the 15 notification payload formats; only the shared response classification needed to stop known HTTP business failures being marked successful.
- No persistent dedupe store or delivery-tracking database in this change; current in-memory lifecycle remains the boundary.

## Constraints

- Work is isolated on `feat/notify-smtp-receipts` from the fetched `origin/main` baseline.
- Cargo changes are limited to the minimal `lettre` dependency/features and the notify-email/server wiring required to compile and test it.
- Passwords, tokens, SMTP credentials, and authorization headers must not appear in diagnostics, manifest responses, test output, or assertions.
- Existing `ChannelOutcome.success` and `DispatchResult.delivered` consumers should remain source-compatible; their documented meaning becomes “accepted by the channel,” while a new receipt field carries confirmation state.

## Approaches considered

1. **`lettre` Tokio + rustls transport — selected.** Mature SMTP protocol/TLS/auth handling with a small dependency and a local TCP stub test surface. It avoids hand-rolling STARTTLS, authentication, MIME, and error handling.
2. **Hand-written Tokio SMTP plus low-level TLS.** Avoids a high-level dependency, but duplicates protocol and TLS correctness work and expands the security-sensitive test surface.
3. **Keep the HTTP bridge and only repair receipt/dedupe.** Does not close the original SMTP capability gap and is therefore rejected.

## Design

### SMTP channel

`notify-email` owns an `SmtpConfig` with host, port, TLS mode, optional username/password, from address, recipient list, and timeout. Configuration validates non-empty host/from/recipients, a valid port, and paired credentials. `EmailChannel::send` constructs a MIME message with `lettre`, selects the configured transport mode, sends asynchronously, and maps errors to stable, non-secret codes (`smtp_validation`, `smtp_authentication`, `smtp_connection`, `smtp_timeout`, or `smtp_send`). A successful SMTP submission returns `success: true` with receipt `accepted_unconfirmed`.

The manifest adds an object `config_schema` with secret flags for password and username where applicable. `server/src/notify.rs` reads `EMAIL_SMTP_HOST`, `EMAIL_SMTP_PORT`, `EMAIL_SMTP_TLS`, `EMAIL_SMTP_USERNAME`, `EMAIL_SMTP_PASSWORD` (with the original `EMAIL_PASSWORD` compatibility alias), `EMAIL_SMTP_TIMEOUT_SECONDS`, `EMAIL_SENDER`, and comma-separated `EMAIL_RECEIVERS`; the old HTTP bridge is removed from the Email registration path. The registry still registers the Email channel even when unconfigured, so discovery can report `configured: false` without attempting delivery.

### HTTP receipt classification

The shared HTTP channel keeps transport status and retry classification, but parses known response bodies before declaring success:

- DingTalk, WeCom, and WeChat require their zero-success business code.
- Telegram requires `ok: true`.
- Pushover requires `status == 1`.
- PushPlus requires `code == 200`.
- ServerChan requires its zero-success code/errno.
- Other webhook-style channels retain transport acceptance but report `accepted_unconfirmed` and never claim recipient delivery.

A 2xx response with a known business failure becomes `success: false`, carries a bounded diagnostic with no secret material, and uses a conservative retry decision. Valid success responses still remain unconfirmed at the recipient level.

### Receipt and dedupe semantics

Add a serializable receipt status to `ChannelOutcome` and `ChannelAttempt`, with at least `accepted_unconfirmed`, `confirmed`, and `failed`. Existing `success` remains the acceptance boolean for compatibility. `NotifyService` marks a dedupe key only after at least one channel is accepted; if every target fails, it removes the provisional key before returning. Thus a failed dispatch can be retried with the same idempotency key, while an accepted SMTP submission or HTTP channel acceptance remains suppressed on a later duplicate call.

### Tests

- Red-first tests are added before implementation and must demonstrate the missing SMTP sender/configuration, incorrect HTTP business-success handling, and failed-send dedupe suppression.
- `notify-email` tests run a loopback SMTP stub with no external network: successful MIME submission, 535 auth failure, refused connection, a non-responding timeout, and empty-recipient validation. Assertions check headers/body shape and only stable non-secret error codes.
- `notify-core` HTTP fixture tests cover representative known business-code failures and accepted/unconfirmed results.
- `notify-core` service tests cover a failed dispatch followed by a same-key retry and verify accepted sends remain deduplicated.
- Run package tests, notification/server registry tests, necessary workspace tests, `git diff --check`, and an independent review before commit.

## Remaining builder decisions

Use the smallest compatible `lettre` feature set, choose exact environment aliases only where the existing project contract requires them, and keep error mapping conservative when the library does not expose a stable error category. Any provider-specific receipt not explicitly guaranteed by the existing sender contract must remain unconfirmed.
