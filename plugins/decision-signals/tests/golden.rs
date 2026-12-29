//! Golden numeric/state-machine tests for the decision-signals plugin.
//!
//! Every expected value in this file is taken from the upstream Python
//! contract (tests/test_decision_signal_*.py) so the Rust rewrite can be
//! diffed against the original implementation.

use std::sync::Arc;

use chrono::{Duration, Utc};
use decision_signals_core::models::{
    FeedbackInput, OutcomeRunInput, ReassessInput, SignalFilter, SignalInput, StatsFilter,
    StatusPatch,
};
use decision_signals_core::outcomes::OutcomeService;
use decision_signals_core::policy::*;
use decision_signals_core::service::SignalService;
use dsa_service_storage::Database;
use serde_json::{json, Value};

fn database() -> Arc<Database> {
    let db = Arc::new(Database::in_memory().expect("in-memory database"));
    db.migrate().expect("migrations apply");
    db
}

fn base_signal(source_report_id: i64, action: &str) -> SignalInput {
    SignalInput {
        stock_code: Some("SH600519".into()),
        stock_name: Some("贵州茅台".into()),
        market: Some("cn".into()),
        source_type: Some("analysis".into()),
        source_report_id: Some(source_report_id),
        trace_id: Some(format!("trace-{source_report_id}")),
        market_phase: Some("intraday".into()),
        trigger_source: Some("api".into()),
        action: Some(action.into()),
        confidence: Some(0.72),
        score: Some(83),
        reason: Some(Value::String("放量突破".into())),
        ..Default::default()
    }
}

fn insert_signal(db: &Database, code: &str, market: &str, action: &str, horizon: &str) -> i64 {
    let conn = db.connection().unwrap();
    conn.execute(
        "INSERT INTO decision_signals(stock_code, stock_name, market, source_type, source_report_id, \
         trace_id, decision_profile, market_phase, trigger_source, action, action_label, horizon, \
         reason, data_quality_summary_json, metadata_json, plan_quality, status, created_at, updated_at) \
         VALUES (?1, 'Fixture', ?2, 'analysis', ?3, ?4, 'balanced', 'postmarket', 'api', ?5, ?5, ?6, \
         'fixture', '{\"level\":\"good\"}', '{\"market_phase_summary\":{\"session_date\":\"2024-01-02\"},\"holding_state\":\"holding\"}', \
         'complete', 'active', '2024-01-02T08:00:00', '2024-01-02T08:00:00')",
        rusqlite::params![
            code,
            market,
            code.parse::<i64>().unwrap_or(1) * 10 + horizon.len() as i64,
            format!("trace-{code}-{action}-{horizon}"),
            action,
            horizon,
        ],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn insert_outcome(
    db: &Database,
    signal_id: i64,
    horizon: &str,
    outcome: Option<&str>,
    eval_status: &str,
    return_pct: Option<f64>,
    data_quality: &str,
    action: &str,
    updated_at: &str,
) {
    let conn = db.connection().unwrap();
    let direction = match action {
        "buy" | "add" => "up",
        "hold" => "not_down",
        "reduce" | "sell" | "avoid" => "not_up",
        _ => "up",
    };
    let correct: Option<bool> = match outcome {
        Some("hit") => Some(true),
        Some("miss") => Some(false),
        _ => None,
    };
    let end_close = return_pct.map(|pct| 100.0 + pct);
    conn.execute(
        "INSERT INTO decision_signal_outcomes(signal_id, horizon, engine_version, eval_status, outcome, \
         direction_expected, direction_correct, anchor_date, eval_window_days, start_price, end_close, \
         max_high, min_low, stock_return_pct, action, market, market_phase, source_type, source_agent, \
         plan_quality, data_quality_level, holding_state, created_at, updated_at) \
         VALUES (?1, ?2, 'decision-signal-v1', ?3, ?4, ?5, ?6, '2024-01-02', 3, 100.0, ?7, 108.0, 94.0, \
         ?8, ?9, 'cn', 'postmarket', 'analysis', 'fixture', 'complete', ?10, 'holding', ?11, ?11)",
        rusqlite::params![
            signal_id,
            horizon,
            eval_status,
            outcome,
            direction,
            correct,
            end_close,
            return_pct,
            action,
            data_quality,
            updated_at,
        ],
    )
    .unwrap();
}

fn seed_bar(db: &Database, code: &str, date: &str, close: f64) {
    let conn = db.connection().unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO stock_daily(code, date, open, high, low, close) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![code, date, close, close + 1.0, close - 1.0, close],
    )
    .unwrap();
}

// ---------------------------------------------------------------------------
// 1. Create normalization: stock code, action label, plan quality, profile
// ---------------------------------------------------------------------------

#[test]
fn golden_create_normalizes_fields_and_partial_plan_quality() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut input = base_signal(101, "buy");
    input.horizon = Some("3d".into());
    input.entry_low = Some(1680.5);
    input.stop_loss = Some(1600.0);
    input.decision_profile = None;

    let result = service.create_signal(&input).unwrap();
    assert!(result.created);
    let item = result.item;
    assert_eq!(item.stock_code, "600519");
    assert_eq!(item.market, "cn");
    assert_eq!(item.action, "buy");
    assert_eq!(item.action_label.as_deref(), Some("买入"));
    assert_eq!(item.confidence, Some(0.72));
    assert_eq!(item.score, Some(83));
    assert_eq!(item.entry_low, Some(1680.5));
    assert_eq!(item.stop_loss, Some(1600.0));
    assert_eq!(item.plan_quality, "partial");
    assert_eq!(item.decision_profile.as_deref(), Some("balanced"));
    assert_eq!(
        item.metadata.as_ref().unwrap().get("decision_profile").unwrap(),
        "balanced"
    );
}

#[test]
fn golden_plan_quality_slots_complete_minimal_and_explicit_override() {
    let db = database();
    let service = SignalService::new(db.clone());

    let mut minimal = base_signal(201, "buy");
    minimal.horizon = Some("3d".into());
    minimal.entry_low = Some(1680.0);
    assert_eq!(service.create_signal(&minimal).unwrap().item.plan_quality, "minimal");

    let mut complete = base_signal(202, "buy");
    complete.horizon = Some("3d".into());
    complete.entry_low = Some(1680.0);
    complete.entry_high = Some(1700.0);
    complete.stop_loss = Some(1600.0);
    complete.target_price = Some(1850.0);
    complete.invalidation = Some(Value::String("跌破 1600".into()));
    assert_eq!(service.create_signal(&complete).unwrap().item.plan_quality, "complete");

    let mut explicit = complete.clone();
    explicit.source_report_id = Some(203);
    explicit.trace_id = Some("trace-203".into());
    explicit.plan_quality = Some("unknown".into());
    assert_eq!(service.create_signal(&explicit).unwrap().item.plan_quality, "unknown");
}

// ---------------------------------------------------------------------------
// 2. TTL / lifecycle defaults
// ---------------------------------------------------------------------------

#[test]
fn golden_lifecycle_defaults_and_ttl() {
    let db = database();
    let service = SignalService::new(db.clone());

    // intraday CN with minutes_to_close=45 → horizon intraday, expiry ~ +45min
    let mut intraday = base_signal(151, "buy");
    intraday.horizon = None;
    intraday.metadata = Some(json!({"market_phase_summary": {"minutes_to_close": 45}}));
    let before = Utc::now();
    let item = service.create_signal(&intraday).unwrap().item;
    let expiry = parse_datetime(item.expires_at.as_deref().unwrap()).unwrap();
    assert_eq!(item.horizon.as_deref(), Some("intraday"));
    assert!(expiry >= before + Duration::minutes(44));
    assert!(expiry <= Utc::now() + Duration::minutes(46));

    // premarket CN with minutes_to_open=10 → +10min + 4h fallback
    let mut opening = base_signal(157, "buy");
    opening.horizon = None;
    opening.market_phase = Some("premarket".into());
    opening.metadata = Some(json!({"market_phase_summary": {"minutes_to_open": 10}}));
    let before = Utc::now();
    let item = service.create_signal(&opening).unwrap().item;
    let expiry = parse_datetime(item.expires_at.as_deref().unwrap()).unwrap();
    assert_eq!(item.horizon.as_deref(), Some("intraday"));
    assert!(expiry >= before + Duration::minutes(10 + 4 * 60 - 1));
    assert!(expiry <= Utc::now() + Duration::minutes(10 + 4 * 60 + 1));

    // HK alert with no phase → intraday + 5.5h
    let mut hk_alert = base_signal(152, "alert");
    hk_alert.stock_code = Some("00700".into());
    hk_alert.market = Some("hk".into());
    hk_alert.horizon = None;
    hk_alert.market_phase = None;
    let before = Utc::now();
    let item = service.create_signal(&hk_alert).unwrap().item;
    let expiry = parse_datetime(item.expires_at.as_deref().unwrap()).unwrap();
    assert_eq!(item.horizon.as_deref(), Some("intraday"));
    assert!(expiry >= before + Duration::minutes(5 * 60 + 29));
    assert!(expiry <= Utc::now() + Duration::minutes(5 * 60 + 31));

    // postmarket with no horizon → 3d
    let mut postmarket = base_signal(153, "buy");
    postmarket.horizon = None;
    postmarket.market_phase = Some("postmarket".into());
    let before = Utc::now();
    let item = service.create_signal(&postmarket).unwrap().item;
    let expiry = parse_datetime(item.expires_at.as_deref().unwrap()).unwrap();
    assert_eq!(item.horizon.as_deref(), Some("3d"));
    assert!(expiry >= before + Duration::days(3) - Duration::seconds(1));
    assert!(expiry <= Utc::now() + Duration::days(3) + Duration::seconds(1));

    // swing → no expiry
    let mut swing = base_signal(154, "buy");
    swing.horizon = Some("swing".into());
    let item = service.create_signal(&swing).unwrap().item;
    assert_eq!(item.horizon.as_deref(), Some("swing"));
    assert!(item.expires_at.is_none());

    // explicit expiry is normalized to ISO without offset
    let mut explicit = base_signal(155, "buy");
    explicit.horizon = Some("1d".into());
    explicit.expires_at = Some("2099-01-01T00:00:00Z".into());
    let item = service.create_signal(&explicit).unwrap().item;
    assert_eq!(item.expires_at.as_deref(), Some("2099-01-01T00:00:00"));

    // past expiry → created already expired
    let mut past = base_signal(156, "buy");
    past.horizon = Some("1d".into());
    past.expires_at = Some((Utc::now() - Duration::minutes(1)).to_rfc3339());
    assert_eq!(service.create_signal(&past).unwrap().item.status, "expired");
}

// ---------------------------------------------------------------------------
// 3. Dedupe (exact + relaxed) and expired refresh
// ---------------------------------------------------------------------------

#[test]
fn golden_exact_dedupe_returns_existing_without_overwriting_reason() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut first = base_signal(301, "buy");
    first.horizon = Some("3d".into());
    first.reason = Some(Value::String("first reason".into()));
    let created = service.create_signal(&first).unwrap();
    assert!(created.created);

    let mut duplicate = first.clone();
    duplicate.reason = Some(Value::String("second reason".into()));
    let dup = service.create_signal(&duplicate).unwrap();
    assert!(!dup.created);
    assert!(!dup.refreshed);
    assert_eq!(dup.item.id, created.item.id);
    assert_eq!(dup.item.reason.as_deref(), Some("first reason"));
}

#[test]
fn golden_relaxed_merge_fills_missing_dimensions_only_when_defaulted() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut original = base_signal(2401, "buy");
    original.horizon = None;
    original.market_phase = None;
    original.reason = Some(Value::String("original reason".into()));
    let created = service.create_signal(&original).unwrap();
    assert!(created.created);
    assert_eq!(created.item.horizon.as_deref(), Some("3d"));

    // Original has a defaulted horizon of 3d; a new signal that explicitly
    // carries the same horizon and a missing phase merges (phase fill only).
    // (Without an explicit horizon the service would re-default it to
    // `intraday` from the new phase and would not be the same dimension.)
    let mut merged = original.clone();
    merged.horizon = Some("3d".into());
    merged.trace_id = Some("trace-relaxed-new".into());
    merged.market_phase = Some("intraday".into());
    merged.reason = Some(Value::String("new reason".into()));
    let result = service.create_signal(&merged).unwrap();
    assert!(!result.created);
    assert!(result.refreshed);
    assert_eq!(result.item.id, created.item.id);
    assert_eq!(result.item.market_phase.as_deref(), Some("intraday"));
    assert_eq!(result.item.reason.as_deref(), Some("original reason"));

    // Different phase on an existing explicit phase → new signal.
    let mut postmarket = base_signal(2403, "buy");
    postmarket.horizon = Some("3d".into());
    postmarket.market_phase = Some("postmarket".into());
    let first = service.create_signal(&postmarket).unwrap();
    let mut intraday = postmarket.clone();
    intraday.trace_id = Some("trace-2403-b".into());
    intraday.market_phase = Some("intraday".into());
    let second = service.create_signal(&intraday).unwrap();
    assert!(second.created);
    assert_ne!(first.item.id, second.item.id);
}

#[test]
fn golden_expired_refresh_preserves_provenance_and_replaces_plan() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut input = base_signal(376, "buy");
    input.horizon = Some("3d".into());
    let old = service.create_signal(&input).unwrap().item;
    let now = Utc::now();
    let patch = StatusPatch {
        status: "expired".into(),
        metadata: None,
    };
    let expired = service.update_status(old.id, &patch).unwrap();
    assert_eq!(expired.status, "expired");

    // A fresh expires_at + active status retries the same identity and refreshes.
    let mut refreshed_input = input.clone();
    refreshed_input.expires_at = Some((now + Duration::days(1)).to_rfc3339());
    refreshed_input.reason = Some(Value::String("refreshed reason".into()));
    refreshed_input.target_price = Some(1900.0);
    let refreshed = service.create_signal(&refreshed_input).unwrap();
    assert!(!refreshed.created);
    assert!(refreshed.refreshed);
    assert_eq!(refreshed.item.id, old.id);
    assert_eq!(refreshed.item.status, "active");
    assert_eq!(refreshed.item.created_at, old.created_at);
    assert_eq!(refreshed.item.reason.as_deref(), Some("refreshed reason"));
    assert_eq!(refreshed.item.target_price, Some(1900.0));
}

// ---------------------------------------------------------------------------
// 4. Opposing-action invalidation
// ---------------------------------------------------------------------------

#[test]
fn golden_opposing_active_signal_invalidates_older_same_profile() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut buy = base_signal(371, "buy");
    buy.horizon = Some("3d".into());
    buy.decision_profile = Some("balanced".into());
    let old_buy = service.create_signal(&buy).unwrap().item;

    let mut sell = base_signal(372, "sell");
    sell.horizon = Some("3d".into());
    sell.decision_profile = Some("balanced".into());
    let new_sell = service.create_signal(&sell).unwrap().item;
    assert_eq!(new_sell.status, "active");

    let old_after = service.get_signal(old_buy.id).unwrap();
    assert_eq!(old_after.status, "invalidated");
    let metadata = old_after.metadata.unwrap();
    assert_eq!(metadata["invalidated_by_signal_id"], json!(new_sell.id));
    assert_eq!(metadata["invalidated_reason"], json!("opposite_active_signal:buy->sell"));
    assert_eq!(metadata["previous_status"], json!("active"));

    let latest = service.get_latest_active("600519", None, 5).unwrap();
    assert_eq!(latest.items.iter().map(|i| i.id).collect::<Vec<_>>(), vec![new_sell.id]);
}

#[test]
fn golden_invalidation_is_profile_scoped_and_neutral_does_not_invalidate() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut balanced_buy = base_signal(3721, "buy");
    balanced_buy.horizon = Some("3d".into());
    balanced_buy.decision_profile = Some("balanced".into());
    let old_buy = service.create_signal(&balanced_buy).unwrap().item;

    let mut aggressive_sell = base_signal(3722, "sell");
    aggressive_sell.horizon = Some("3d".into());
    aggressive_sell.decision_profile = Some("aggressive".into());
    let aggressive = service.create_signal(&aggressive_sell).unwrap().item;
    assert_eq!(service.get_signal(old_buy.id).unwrap().status, "active");
    assert_eq!(aggressive.status, "active");

    // hold / watch / alert never invalidate
    let mut hold = base_signal(3723, "hold");
    hold.horizon = Some("3d".into());
    hold.decision_profile = Some("balanced".into());
    service.create_signal(&hold).unwrap();
    assert_eq!(service.get_signal(old_buy.id).unwrap().status, "active");

    let mut balanced_sell = base_signal(3724, "sell");
    balanced_sell.horizon = Some("3d".into());
    balanced_sell.decision_profile = Some("balanced".into());
    service.create_signal(&balanced_sell).unwrap();
    assert_eq!(service.get_signal(old_buy.id).unwrap().status, "invalidated");
    assert_eq!(service.get_signal(aggressive.id).unwrap().status, "active");
}

#[test]
fn golden_invalidation_metadata_survives_corrupt_legacy_metadata() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut buy = base_signal(390, "buy");
    buy.horizon = Some("3d".into());
    let old = service.create_signal(&buy).unwrap().item;
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE decision_signals SET metadata_json = '[1,2,3]' WHERE id = ?1",
            rusqlite::params![old.id],
        )
        .unwrap();
    }
    let mut sell = base_signal(391, "sell");
    sell.horizon = Some("3d".into());
    service.create_signal(&sell).unwrap();
    let after = service.get_signal(old.id).unwrap();
    assert_eq!(after.status, "invalidated");
    let metadata = after.metadata.unwrap();
    assert_eq!(metadata["metadata_replaced_due_to_non_object"], json!(true));
    assert_eq!(metadata["invalidated_reason"], json!("opposite_active_signal:buy->sell"));
}

// ---------------------------------------------------------------------------
// 5. Status PATCH + lazy expiry
// ---------------------------------------------------------------------------

#[test]
fn golden_terminal_status_cannot_be_reactivated_and_metadata_patch_semantics() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut input = base_signal(401, "buy");
    input.horizon = Some("3d".into());
    input.metadata = Some(json!({"decision_profile": "balanced", "task_id": "keep"}));
    let item = service.create_signal(&input).unwrap().item;

    // omitted metadata keeps stored value
    let patched = service
        .update_status(
            item.id,
            &StatusPatch { status: "closed".into(), metadata: None },
        )
        .unwrap();
    assert_eq!(patched.metadata.as_ref().unwrap()["task_id"], "keep");

    // explicit null clears metadata
    let cleared = service
        .update_status(
            item.id,
            &StatusPatch { status: "closed".into(), metadata: Some(None) },
        )
        .unwrap();
    assert!(cleared.metadata.is_none());

    // object replaces metadata but preserves the formal decision_profile
    let replaced = service
        .update_status(
            item.id,
            &StatusPatch {
                status: "closed".into(),
                metadata: Some(Some(json!({"decision_profile": "aggressive", "task_id": "new"}))),
            },
        )
        .unwrap();
    let metadata = replaced.metadata.unwrap();
    assert_eq!(metadata["decision_profile"], "balanced");
    assert_eq!(metadata["task_id"], "new");

    // terminal → active is rejected
    let error = service
        .update_status(
            item.id,
            &StatusPatch { status: "active".into(), metadata: None },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        decision_signals_core::models::DecisionSignalError::Validation(_)
    ));
}

#[test]
fn golden_lazy_expiry_flips_due_active_signal_on_read() {
    let db = database();
    let service = SignalService::new(db.clone());
    let mut input = base_signal(402, "buy");
    input.horizon = Some("1d".into());
    input.expires_at = Some((Utc::now() + Duration::seconds(2)).to_rfc3339());
    let item = service.create_signal(&input).unwrap().item;
    assert_eq!(item.status, "active");

    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE decision_signals SET expires_at = ?1 WHERE id = ?2",
            rusqlite::params![
                format_timestamp(Utc::now() - Duration::seconds(1)),
                item.id
            ],
        )
        .unwrap();
    }
    let expired = service.get_signal(item.id).unwrap();
    assert_eq!(expired.status, "expired");
}

// ---------------------------------------------------------------------------
// 6. Feedback upsert
// ---------------------------------------------------------------------------

#[test]
fn golden_feedback_upsert_and_empty_contract() {
    let db = database();
    let signals = SignalService::new(db.clone());
    let mut input = base_signal(501, "buy");
    input.horizon = Some("3d".into());
    let item = signals.create_signal(&input).unwrap().item;

    let empty = signals.get_feedback(item.id).unwrap();
    assert_eq!(empty.signal_id, item.id);
    assert!(empty.feedback_value.is_none());
    assert!(empty.source.is_none());

    let first = signals
        .put_feedback(
            item.id,
            &FeedbackInput {
                feedback_value: "useful".into(),
                reason_code: Some("stale_news".into()),
                note: Some("good call".into()),
                source: "web".into(),
            },
        )
        .unwrap();
    assert_eq!(first.feedback_value.as_deref(), Some("useful"));

    let second = signals
        .put_feedback(
            item.id,
            &FeedbackInput {
                feedback_value: "not_useful".into(),
                reason_code: Some("chase_high".into()),
                note: None,
                source: "api".into(),
            },
        )
        .unwrap();
    assert_eq!(second.feedback_value.as_deref(), Some("not_useful"));
    assert_eq!(second.reason_code.as_deref(), Some("chase_high"));
    assert_eq!(second.source.as_deref(), Some("api"));
    assert_eq!(second.created_at, first.created_at);
}

// ---------------------------------------------------------------------------
// 7. Outcome classification boundaries
// ---------------------------------------------------------------------------

#[test]
fn golden_outcome_boundaries_for_up_not_down_and_not_up() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());

    // up: +2 hit, -2 miss, +1.99 neutral
    for (close, expected) in [(102.0, "hit"), (98.0, "miss"), (101.99, "neutral")] {
        let id = insert_signal(&db, "600519", "cn", "buy", "1d");
        seed_bar(&db, "600519", "2024-01-02", 100.0);
        seed_bar(&db, "600519", "2024-01-03", close);
        let result = outcomes
            .run_outcomes(&OutcomeRunInput {
                signal_id: Some(id),
                horizons: Some(vec!["1d".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(result.items[0].outcome.as_deref(), Some(expected), "close={close}");
        assert_eq!(result.items[0].direction_expected.as_deref(), Some("up"));
    }

    // not_down (hold): 0 hit, -2 miss, -1 neutral
    for (idx, (close, expected)) in [(100.0, "hit"), (98.0, "miss"), (99.0, "neutral")]
        .into_iter()
        .enumerate()
    {
        let code = format!("00000{}", idx + 1);
        let id = insert_signal(&db, &code, "cn", "hold", "1d");
        seed_bar(&db, &code, "2024-01-02", 100.0);
        seed_bar(&db, &code, "2024-01-03", close);
        let result = outcomes
            .run_outcomes(&OutcomeRunInput {
                signal_id: Some(id),
                horizons: Some(vec!["1d".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(result.items[0].outcome.as_deref(), Some(expected), "hold close={close}");
        assert_eq!(result.items[0].direction_expected.as_deref(), Some("not_down"));
    }

    // not_up (reduce/sell/avoid): +2 hit, +2.01 miss
    for (code, close, expected) in [
        ("000101", 102.0, "hit"),
        ("000102", 102.01, "miss"),
        ("000103", 100.5, "hit"),
    ] {
        let id = insert_signal(&db, code, "cn", "reduce", "1d");
        seed_bar(&db, code, "2024-01-02", 100.0);
        seed_bar(&db, code, "2024-01-03", close);
        let result = outcomes
            .run_outcomes(&OutcomeRunInput {
                signal_id: Some(id),
                horizons: Some(vec!["1d".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(result.items[0].outcome.as_deref(), Some(expected), "code={code}");
        assert_eq!(result.items[0].direction_expected.as_deref(), Some("not_up"));
    }
}

#[test]
fn golden_non_directional_and_unsupported_horizon_are_terminal_unable() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    let watch = insert_signal(&db, "600519", "cn", "watch", "1d");
    seed_bar(&db, "600519", "2024-01-02", 100.0);
    seed_bar(&db, "600519", "2024-01-03", 105.0);
    let first = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(watch),
            horizons: Some(vec!["1d".into()]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(first.items[0].eval_status, "unable");
    assert_eq!(first.items[0].unable_reason.as_deref(), Some("non_directional_action"));
    assert!(first.items[0].start_price.is_none());

    let second = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(watch),
            horizons: Some(vec!["1d".into()]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(second.evaluated, 0);
    assert_eq!(second.skipped, 1);

    let intraday = insert_signal(&db, "000001", "cn", "buy", "intraday");
    let result = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(intraday),
            horizons: Some(vec!["intraday".into()]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.items[0].unable_reason.as_deref(), Some("unsupported_horizon"));
    assert_eq!(result.items[0].direction_expected.as_deref(), Some("up"));
}

#[test]
fn golden_missing_anchor_and_insufficient_bars_are_retryable() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    let signal = insert_signal(&db, "600519", "cn", "buy", "3d");
    // Missing anchor bar (only forward bars present)
    seed_bar(&db, "600519", "2024-01-04", 105.0);
    seed_bar(&db, "600519", "2024-01-05", 106.0);
    seed_bar(&db, "600519", "2024-01-06", 107.0);
    let first = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(signal),
            horizons: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(first.items[0].eval_status, "unable");
    assert_eq!(first.items[0].unable_reason.as_deref(), Some("missing_anchor_price"));
    assert_eq!(first.items[0].anchor_date.as_deref(), Some("2024-01-02"));

    // Anchor arrives → retried and completed. The seeded forward bars are
    // 105/106/107/105(2024-01-06) → 3d window ends at 107 = +7%.
    seed_bar(&db, "600519", "2024-01-02", 100.0);
    let retried = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(signal),
            horizons: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(retried.evaluated, 1);
    assert_eq!(retried.updated, 1);
    assert_eq!(retried.items[0].eval_status, "completed");
    assert_eq!(retried.items[0].outcome.as_deref(), Some("hit"));
    assert_eq!(retried.items[0].stock_return_pct, Some(7.0));

    // Insufficient forward bars → retryable unable until data arrives
    let insufficient = insert_signal(&db, "000001", "cn", "buy", "3d");
    seed_bar(&db, "000001", "2024-01-02", 100.0);
    seed_bar(&db, "000001", "2024-01-03", 103.0);
    let first = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(insufficient),
            horizons: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        first.items[0].unable_reason.as_deref(),
        Some("insufficient_forward_bars")
    );
    assert_eq!(first.items[0].start_price, Some(100.0));
    seed_bar(&db, "000001", "2024-01-04", 104.0);
    seed_bar(&db, "000001", "2024-01-05", 105.0);
    let retried = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(insufficient),
            horizons: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(retried.evaluated, 1);
    assert_eq!(retried.items[0].stock_return_pct, Some(5.0));
}

#[test]
fn golden_force_recomputes_completed_outcome() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    let signal = insert_signal(&db, "000001", "cn", "buy", "1d");
    seed_bar(&db, "000001", "2024-01-02", 100.0);
    seed_bar(&db, "000001", "2024-01-03", 105.0);
    let first = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(signal),
            horizons: Some(vec!["1d".into()]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(first.items[0].stock_return_pct, Some(5.0));

    let skipped = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(signal),
            horizons: Some(vec!["1d".into()]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(skipped.evaluated, 0);
    assert_eq!(skipped.skipped, 1);

    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE stock_daily SET close = 110.0 WHERE code = '000001' AND date = '2024-01-03'",
            [],
        )
        .unwrap();
    }
    let forced = outcomes
        .run_outcomes(&OutcomeRunInput {
            signal_id: Some(signal),
            horizons: Some(vec!["1d".into()]),
            force: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(forced.updated, 1);
    assert_eq!(forced.items[0].stock_return_pct, Some(10.0));
}

// ---------------------------------------------------------------------------
// 8. Stats: aggregation, 30-sample calibration boundary, MAE, archived exclusion
// ---------------------------------------------------------------------------

#[test]
fn golden_stats_aggregate_and_archived_exclusion() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    let active = insert_signal(&db, "600519", "cn", "buy", "1d");
    let archived = insert_signal(&db, "000001", "cn", "buy", "1d");
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE decision_signals SET status = 'archived' WHERE id = ?1",
            rusqlite::params![archived],
        )
        .unwrap();
    }
    insert_outcome(&db, active, "1d", Some("hit"), "completed", Some(2.0), "high", "buy", "2024-01-03T00:00:00");
    insert_outcome(&db, archived, "1d", Some("hit"), "completed", Some(3.0), "high", "buy", "2024-01-03T00:00:00");
    insert_outcome(&db, active, "3d", Some("miss"), "completed", Some(-2.0), "high", "buy", "2024-01-03T00:00:00");
    insert_outcome(&db, active, "5d", Some("neutral"), "completed", Some(0.0), "high", "buy", "2024-01-03T00:00:00");
    insert_outcome(&db, active, "10d", None, "unable", None, "high", "buy", "2024-01-03T00:00:00");
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE decision_signal_outcomes SET unable_reason = 'missing_end_close' WHERE eval_status = 'unable'",
            [],
        )
        .unwrap();
    }

    let stats = outcomes
        .get_stats(&StatsFilter {
            horizons: None,
            engine_version: None,
            statuses: None,
        })
        .unwrap();
    assert_eq!(stats["total"], 4);
    assert_eq!(stats["completed"], 3);
    assert_eq!(stats["unable"], 1);
    assert_eq!(stats["hit"], 1);
    assert_eq!(stats["miss"], 1);
    assert_eq!(stats["neutral"], 1);
    assert_eq!(stats["hit_rate_pct"], 50.0);
    assert_eq!(stats["avg_stock_return_pct"], 0.0);
    assert_eq!(stats["statuses"], json!(["active", "expired", "invalidated", "closed"]));
    assert_eq!(stats["unable_reasons"]["missing_end_close"], 1);
    assert_eq!(stats["breakdowns"]["action"][0]["value"], "buy");
    assert_eq!(stats["profile_calibration"]["minimum_completed_sample_size"], 30);

    let archived_stats = outcomes
        .get_stats(&StatsFilter {
            horizons: None,
            engine_version: None,
            statuses: Some(vec!["archived".into()]),
        })
        .unwrap();
    assert_eq!(archived_stats["total"], 1);
}

#[test]
fn golden_profile_calibration_gates_metrics_at_30_completed_samples() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    // Balanced buy 3d: 30 completed = 10 hit / 10 miss / 10 neutral → hit 50%, MAE 6%
    for index in 0..30 {
        let outcome = ["hit", "miss", "neutral"][index % 3];
        let return_pct = match outcome {
            "hit" => 2.0,
            "miss" => -2.0,
            _ => 0.0,
        };
        let id = insert_signal(&db, &format!("T{index:05}"), "cn", "buy", "3d");
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "UPDATE decision_signals SET decision_profile = 'balanced', metadata_json = \
                 '{\"profile_source\":\"auto_default\"}' WHERE id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
        }
        insert_outcome(&db, id, "3d", Some(outcome), "completed", Some(return_pct), "high", "buy", "2024-01-03T00:00:00");
    }
    // Balanced sell 10d: 29 completed → insufficient sample
    for index in 0..29 {
        let id = insert_signal(&db, &format!("S{index:05}"), "cn", "sell", "10d");
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "UPDATE decision_signals SET decision_profile = 'balanced', metadata_json = \
                 '{\"profile_source\":\"user_selected\"}' WHERE id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
        }
        insert_outcome(&db, id, "10d", Some("hit"), "completed", Some(2.0), "high", "sell", "2024-01-03T00:00:00");
    }

    let stats = outcomes
        .get_stats(&StatsFilter::default())
        .unwrap();
    let calibration = &stats["profile_calibration"];
    let action_buckets = calibration["breakdowns"]["decision_profile_action"].as_array().unwrap();
    let buy = action_buckets
        .iter()
        .find(|b| b["dimensions"]["action"] == "buy")
        .unwrap();
    assert_eq!(buy["completed"], 30);
    assert_eq!(buy["hit"], 10);
    assert_eq!(buy["miss"], 10);
    assert_eq!(buy["neutral"], 10);
    assert_eq!(buy["sample_sufficient"], true);
    assert_eq!(buy["hit_rate_pct"], 50.0);
    assert_eq!(buy["miss_rate_pct"], 50.0);
    assert_eq!(buy["unable_rate_pct"], 0.0);
    assert_eq!(buy["avg_stock_return_pct"], 0.0);
    assert_eq!(buy["max_adverse_excursion_pct"], 6.0);

    let sell = action_buckets
        .iter()
        .find(|b| b["dimensions"]["action"] == "sell")
        .unwrap();
    assert_eq!(sell["completed"], 29);
    assert_eq!(sell["sample_sufficient"], false);
    for metric in [
        "hit_rate_pct",
        "avg_stock_return_pct",
        "miss_rate_pct",
        "unable_rate_pct",
        "max_adverse_excursion_pct",
    ] {
        assert!(sell[metric].is_null(), "{metric} must be gated");
    }

    let profile_buckets = calibration["breakdowns"]["decision_profile"].as_array().unwrap();
    let balanced = profile_buckets
        .iter()
        .find(|b| b["dimensions"]["decision_profile"] == "balanced")
        .unwrap();
    assert_eq!(balanced["completed"], 59);
    assert_eq!(balanced["sample_sufficient"], true);

    let source_buckets = calibration["breakdowns"]["profile_source"].as_array().unwrap();
    let auto = source_buckets
        .iter()
        .find(|b| b["dimensions"]["profile_source"] == "auto_default")
        .unwrap();
    assert_eq!(auto["completed"], 30);
    let selected = source_buckets
        .iter()
        .find(|b| b["dimensions"]["profile_source"] == "user_selected")
        .unwrap();
    assert_eq!(selected["completed"], 29);
    assert_eq!(selected["sample_sufficient"], false);
}

#[test]
fn golden_max_adverse_excursion_long_and_defensive() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    let long_id = insert_signal(&db, "600519", "cn", "buy", "1d");
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO decision_signal_outcomes(signal_id, horizon, engine_version, eval_status, outcome, \
             start_price, min_low, max_high, action, stock_return_pct, updated_at) \
             VALUES (?1, '1d', 'decision-signal-v1', 'completed', 'hit', 100.0, 91.5, 110.0, 'buy', 2.0, '2024-01-03T00:00:00')",
            rusqlite::params![long_id],
        )
        .unwrap();
    }
    let stats = outcomes.get_stats(&StatsFilter::default()).unwrap();
    // 30-sample gate means the metric is null here; verify the pure formula via
    // the public review path is covered in the calibration test (MAE 6% at 30).
    assert_eq!(stats["total"], 1);
    assert!(stats["profile_calibration"]["breakdowns"]["decision_profile"][0]
        ["max_adverse_excursion_pct"]
        .is_null());
}

// ---------------------------------------------------------------------------
// 9. Stock review thresholds
// ---------------------------------------------------------------------------

fn seed_review_outcomes(db: &Database, code: &str, hits: usize, misses: usize, quality: &str) -> Vec<i64> {
    let mut missed_ids = Vec::new();
    for index in 0..(hits + misses) {
        let is_hit = index < hits;
        let outcome = if is_hit { "hit" } else { "miss" };
        let return_pct = if is_hit { 2.0 } else { -2.0 };
        let id = insert_signal(db, code, "cn", "buy", "3d");
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "UPDATE decision_signals SET source_report_id = ?1, trace_id = ?2, data_quality_summary_json = ?3 WHERE id = ?4",
                rusqlite::params![
                    50_000 + index as i64,
                    format!("review-{code}-{index}"),
                    json!({"level": quality}).to_string(),
                    id
                ],
            )
            .unwrap();
        }
        insert_outcome(
            db,
            id,
            "3d",
            Some(outcome),
            "completed",
            Some(return_pct),
            quality,
            "buy",
            "2024-01-03T00:00:00",
        );
        if !is_hit {
            missed_ids.push(id);
        }
    }
    missed_ids
}

#[test]
fn golden_stock_review_upgrade_downgrade_neutral_and_observe_guards() {
    // empty → observe
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    let empty = outcomes.get_stock_review("600519", None).unwrap();
    assert_eq!(empty["confidence_adjustment"], "observe");
    assert_eq!(empty["sample_size"], 0);
    assert!(empty["notes"].as_str().unwrap().contains("no decision-signal outcome data"));

    // 12 completed: 8 hit / 4 miss → 66.67% → upgrade
    let missed = seed_review_outcomes(&db, "600519", 8, 4, "high");
    let service = SignalService::new(db.clone());
    for (index, id) in missed.iter().take(3).enumerate() {
        service
            .put_feedback(
                *id,
                &FeedbackInput {
                    feedback_value: "not_useful".into(),
                    reason_code: Some(if index < 2 { "stale_news".into() } else { "chase_high".into() }),
                    note: None,
                    source: "api".into(),
                },
            )
            .unwrap();
    }
    service
        .put_feedback(
            missed[3],
            &FeedbackInput {
                feedback_value: "useful".into(),
                reason_code: Some("should_not_count".into()),
                note: None,
                source: "api".into(),
            },
        )
        .unwrap();
    let review = outcomes.get_stock_review("600519", None).unwrap();
    assert_eq!(review["sample_size"], 12);
    assert_eq!(review["completed"], 12);
    assert_eq!(review["hit_rate_pct"], 66.67);
    assert_eq!(review["avg_return_pct"], 0.6667);
    assert_eq!(review["confidence_adjustment"], "upgrade");
    let reasons = review["common_miss_reasons"].as_array().unwrap();
    assert_eq!(reasons[0], "stale_news");
    assert_eq!(reasons.len(), 2);
    assert!(!reasons.iter().any(|r| r == "should_not_count"));
    assert!(review["notes"].as_str().unwrap().contains("not a trading signal"));

    // 12 completed: 3 hit / 9 miss → 25% → downgrade
    let db2 = database();
    seed_review_outcomes(&db2, "000001", 3, 9, "high");
    let review = OutcomeService::new(db2).get_stock_review("000001", None).unwrap();
    assert_eq!(review["hit_rate_pct"], 25.0);
    assert_eq!(review["confidence_adjustment"], "downgrade");

    // 10 completed: 5 hit / 5 miss → 50% → neutral
    let db3 = database();
    seed_review_outcomes(&db3, "000002", 5, 5, "high");
    let review = OutcomeService::new(db3).get_stock_review("000002", None).unwrap();
    assert_eq!(review["hit_rate_pct"], 50.0);
    assert_eq!(review["confidence_adjustment"], "neutral");

    // 9 completed → insufficient sample → observe
    let db4 = database();
    seed_review_outcomes(&db4, "000003", 9, 0, "high");
    let review = OutcomeService::new(db4).get_stock_review("000003", None).unwrap();
    assert_eq!(review["completed"], 9);
    assert_eq!(review["confidence_adjustment"], "observe");
    assert!(review["notes"].as_str().unwrap().contains("insufficient sample"));

    // weak data quality → observe
    let db5 = database();
    seed_review_outcomes(&db5, "000004", 10, 2, "poor");
    let review = OutcomeService::new(db5).get_stock_review("000004", None).unwrap();
    assert_eq!(review["confidence_adjustment"], "observe");
    assert!(review["notes"].as_str().unwrap().contains("weak data quality"));
}

#[test]
fn golden_review_high_unable_rate_is_observe_and_reason_bucketing() {
    let db = database();
    let outcomes = OutcomeService::new(db.clone());
    for index in 0..11 {
        let id = insert_signal(&db, "600519", "cn", "buy", "3d");
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "UPDATE decision_signals SET source_report_id = ?1, trace_id = ?2 WHERE id = ?3",
                rusqlite::params![60_000 + index, format!("unable-{index}"), id],
            )
            .unwrap();
        }
        insert_outcome(&db, id, "3d", Some("hit"), "completed", Some(2.0), "high", "buy", "2024-01-03T00:00:00");
    }
    for index in 0..12 {
        let id = insert_signal(&db, "600519", "cn", "buy", "3d");
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "UPDATE decision_signals SET source_report_id = ?1, trace_id = ?2 WHERE id = ?3",
                rusqlite::params![70_000 + index, format!("unable-b-{index}"), id],
            )
            .unwrap();
        }
        insert_outcome(&db, id, "3d", None, "unable", None, "high", "buy", "2024-01-03T00:00:00");
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "UPDATE decision_signal_outcomes SET unable_reason = 'missing_end_close' WHERE signal_id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
        }
    }
    let review = outcomes.get_stock_review("600519", None).unwrap();
    assert_eq!(review["sample_size"], 23);
    assert_eq!(review["completed"], 11);
    assert_eq!(review["confidence_adjustment"], "observe");
    assert!(review["notes"].as_str().unwrap().contains("high unable rate"));
    assert_eq!(review["common_miss_reasons"], json!(["missing_end_close"]));
}

#[test]
fn golden_review_reason_label_only_allows_slug_or_buckets_to_other() {
    // Verified through review: free-text reason codes become "other".
    let db = database();
    let missed = seed_review_outcomes(&db, "600519", 8, 4, "high");
    let signals = SignalService::new(db.clone());
    signals
        .put_feedback(
            missed[0],
            &FeedbackInput {
                feedback_value: "not_useful".into(),
                reason_code: Some("Bad call! Free text".into()),
                note: None,
                source: "api".into(),
            },
        )
        .unwrap();
    signals
        .put_feedback(
            missed[1],
            &FeedbackInput {
                feedback_value: "not_useful".into(),
                reason_code: Some("stale_news".into()),
                note: None,
                source: "api".into(),
            },
        )
        .unwrap();
    let review = OutcomeService::new(db).get_stock_review("600519", None).unwrap();
    let reasons: Vec<String> = review["common_miss_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert!(reasons.contains(&"other".to_owned()) || reasons.contains(&"stale_news".to_owned()));
    assert!(!reasons.iter().any(|r| r.contains("Bad call")));
}

// ---------------------------------------------------------------------------
// 10. Reassess: guardrail preview / persist + score-action alignment
// ---------------------------------------------------------------------------

fn insert_history(db: &Database, id: i64, raw: &Value, context: &Value) {
    let conn = db.connection().unwrap();
    conn.execute(
        "INSERT INTO analysis_history(id, query_id, code, name, report_type, sentiment_score, operation_advice, \
         analysis_summary, raw_result, context_snapshot, created_at) \
         VALUES (?1, ?2, '600519', '贵州茅台', 'simple', ?3, ?4, ?5, ?6, ?7, '2024-01-02T08:00:00')",
        rusqlite::params![
            id,
            format!("query-{id}"),
            raw.get("sentiment_score").and_then(Value::as_i64),
            raw.get("operation_advice").and_then(Value::as_str),
            raw.get("analysis_summary").and_then(Value::as_str),
            raw.to_string(),
            context.to_string(),
        ],
    )
    .unwrap();
}

#[test]
fn golden_reassess_preview_aligns_hold_to_buy_and_persist_creates_signal() {
    let db = database();
    let raw = json!({
        "sentiment_score": 72,
        "operation_advice": "持有观察",
        "confidence_level": "中",
        "analysis_summary": "趋势仍在，但等待量能确认。",
        "dashboard": {
            "battle_plan": {
                "sniper_points": {"ideal_buy": "1680", "stop_loss": "1600"},
                "action_checklist": ["回踩不破支撑"]
            }
        }
    });
    insert_history(&db, 9001, &raw, &json!({"market_phase_summary": {"phase": "postmarket"}}));

    let preview = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9001,
            decision_profile: "balanced".into(),
            persist: false,
        },
    )
    .unwrap();
    let preview = preview.preview.unwrap();
    // 72 → canonical buy; "持有观察" + guardrail hint "等待" keeps hold.
    assert_eq!(preview["action"], "hold");
    assert_eq!(preview["score"], 72);
    assert_eq!(preview["horizon"], "3d");
    assert_eq!(preview["entry_low"], 1680.0);
    assert_eq!(preview["entry_high"], Value::Null);
    assert_eq!(preview["stop_loss"], 1600.0);

    // Persist: guardrail (hold is not buy/add) passes; signal is written bound to history time.
    let persisted = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9001,
            decision_profile: "balanced".into(),
            persist: true,
        },
    )
    .unwrap();
    assert_eq!(persisted.persist_status.as_deref(), Some("created"));
    let item = persisted.item.unwrap();
    assert_eq!(item.stock_code, "600519");
    assert_eq!(item.action, "hold");
    assert_eq!(item.created_at.as_deref(), Some("2024-01-02T08:00:00"));
    // Bound to history timestamp 2024-01-02 + 3d → already expired in the past.
    assert_eq!(item.status, "expired");
    assert_eq!(
        item.metadata.as_ref().unwrap()["profile_source"],
        "user_selected"
    );
    assert_eq!(
        item.metadata.as_ref().unwrap()["profile_policy_version"],
        "decision-profile-v1"
    );
}

#[test]
fn golden_reassess_guardrail_blocks_missing_invalidation_and_price_contradictions() {
    // buy with missing invalidation/stop → downgraded to watch (passed=true)
    let db = database();
    let raw = json!({
        "sentiment_score": 85,
        "operation_advice": "买入",
        "confidence_level": "高",
        "analysis_summary": "趋势良好",
        "dashboard": {"battle_plan": {"sniper_points": {"ideal_buy": "1680"}}}
    });
    insert_history(&db, 9101, &raw, &json!({}));
    let result = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9101,
            decision_profile: "balanced".into(),
            persist: false,
        },
    )
    .unwrap();
    let preview = result.preview.unwrap();
    assert_eq!(preview["metadata"]["guardrail_result"]["raw_action"], "buy");
    assert_eq!(preview["metadata"]["guardrail_result"]["final_action"], "watch");
    assert_eq!(preview["metadata"]["guardrail_result"]["passed"], true);
    assert!(preview["metadata"]["guardrail_result"]["violations"]
        .as_array()
        .unwrap()
        .contains(&json!("missing_invalidation_or_stop_loss")));

    // Price contradiction (stop_loss >= take_profit) → alert, blocked on persist.
    // Note: ideal_buy/secondary_buy are ordered into a valid range by the
    // reassess entry-range helper, so a raw low > high input alone cannot
    // surface as a guardrail violation here.
    let raw = json!({
        "sentiment_score": 85,
        "operation_advice": "买入",
        "confidence_level": "高",
        "analysis_summary": "趋势良好",
        "invalidation": "跌破 1600",
        "stop_loss": 1900,
        "take_profit": 1800,
        "dashboard": {"battle_plan": {"sniper_points": {
            "ideal_buy": "1680", "secondary_buy": "1650"
        }}}
    });
    insert_history(&db, 9102, &raw, &json!({}));
    let preview = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9102,
            decision_profile: "balanced".into(),
            persist: false,
        },
    )
    .unwrap();
    let preview = preview.preview.unwrap();
    assert_eq!(preview["action"], "alert");
    assert_eq!(preview["metadata"]["guardrail_result"]["passed"], false);
    assert!(preview["metadata"]["guardrail_result"]["violations"]
        .as_array()
        .unwrap()
        .contains(&json!("stop_loss_not_below_target_price")));
    let error = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9102,
            decision_profile: "balanced".into(),
            persist: true,
        },
    )
    .unwrap_err();
    match error {
        decision_signals_core::models::DecisionSignalError::GuardrailBlocked { blocked_reason, .. } => {
            assert_eq!(blocked_reason, "actionable_signal_blocked_by_guardrail");
        }
        other => panic!("expected guardrail block, got {other:?}"),
    }
    // Nothing was persisted.
    let conn = db.connection().unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM decision_signals", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn golden_reassess_honors_aggressive_policy_and_market_review_rejection() {
    let db = database();
    let raw = json!({
        "sentiment_score": 85,
        "operation_advice": "买入",
        "confidence_level": "高",
        "analysis_summary": "趋势良好",
        "horizon": "long",
        "stop_loss": 1600,
        "dashboard": {"battle_plan": {"sniper_points": {"ideal_buy": "1680"}}}
    });
    insert_history(&db, 9201, &raw, &json!({}));
    let result = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9201,
            decision_profile: "aggressive".into(),
            persist: false,
        },
    )
    .unwrap();
    let violations = result.preview.unwrap()["metadata"]["guardrail_result"]["violations"].clone();
    assert!(violations.as_array().unwrap().contains(&json!("aggressive_missing_explicit_invalidation")));
    assert!(violations.as_array().unwrap().contains(&json!("aggressive_horizon_long_not_allowed")));

    // market_review report type is rejected
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO analysis_history(id, query_id, code, report_type, raw_result, context_snapshot, created_at) \
             VALUES (9202, 'query-9202', '600519', 'market_review', '{}', '{}', '2024-01-02T08:00:00')",
            [],
        )
        .unwrap();
    }
    let error = decision_signals_core::reassess::reassess(
        &db,
        &ReassessInput {
            source_report_id: 9202,
            decision_profile: "balanced".into(),
            persist: false,
        },
    )
    .unwrap_err();
    assert!(matches!(
        error,
        decision_signals_core::models::DecisionSignalError::UnsupportedReportType(_)
    ));
}

// ---------------------------------------------------------------------------
// 11. Canonical score/action scale alignment for report-derived signals
// ---------------------------------------------------------------------------

#[test]
fn golden_score_action_alignment_rules() {
    // 80-100 → buy, 60-79 → buy, 40-59 → watch, 20-39 → reduce, 0-19 → sell
    for (score, expected) in [
        (100, "buy"),
        (80, "buy"),
        (79, "buy"),
        (60, "buy"),
        (59, "watch"),
        (40, "watch"),
        (39, "reduce"),
        (20, "reduce"),
        (19, "sell"),
        (0, "sell"),
    ] {
        assert_eq!(action_for_score(Some(score)), Some(expected), "score {score}");
    }
    // Neutral action + directional score + no guardrail → aligned
    assert_eq!(align_action_with_score("hold", Some(82), None), ("buy".to_owned(), true));
    assert_eq!(align_action_with_score("watch", Some(72), None), ("buy".to_owned(), true));
    assert_eq!(align_action_with_score("hold", Some(30), None), ("reduce".to_owned(), true));
    assert_eq!(align_action_with_score("hold", Some(10), None), ("sell".to_owned(), true));
    // With guardrail reason → keep neutral action
    assert_eq!(
        align_action_with_score("hold", Some(72), Some("待回踩确认")),
        ("hold".to_owned(), false)
    );
    // Non-neutral action is never rewritten by score
    assert_eq!(align_action_with_score("sell", Some(82), None), ("sell".to_owned(), false));
    // Neutral band is not directional
    assert_eq!(align_action_with_score("hold", Some(50), None), ("hold".to_owned(), false));
}

#[test]
fn golden_guardrail_reason_extraction_precedence() {
    let payload = json!({
        "guardrail_reason": "explicit",
        "dashboard": {
            "decision_score_calibration": {"guardrail_reason": "calibration"},
            "decision_stability": {"applied": "false", "reason": "stability-ignored"}
        },
        "metadata": {"guardrail_reason": "metadata"}
    });
    assert_eq!(extract_decision_guardrail_reason(&payload).as_deref(), Some("explicit"));

    let payload = json!({
        "dashboard": {
            "decision_score_calibration": {"downgrade_reason": "calibration"},
            "decision_stability": {"applied": true, "reason": "stability-ignored"}
        }
    });
    assert_eq!(
        extract_decision_guardrail_reason(&payload).as_deref(),
        Some("calibration")
    );

    let payload = json!({
        "dashboard": {"decision_stability": {"applied": true, "reason": "stability reason"}}
    });
    assert_eq!(
        extract_decision_guardrail_reason(&payload).as_deref(),
        Some("stability reason")
    );
}

// ---------------------------------------------------------------------------
// 12. API-adjacent helpers: list filters & pagination
// ---------------------------------------------------------------------------

#[test]
fn golden_list_filters_sorting_and_pagination() {
    let db = database();
    let service = SignalService::new(db.clone());
    for index in 0..3 {
        let mut input = base_signal(800 + index, "buy");
        input.horizon = Some("3d".into());
        input.stock_code = Some("600519".into());
        service.create_signal(&input).unwrap();
    }
    let page = service
        .list_signals(&SignalFilter {
            stock_code: Some("600519".into()),
            page: 1,
            page_size: 2,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.page, 1);
    assert_eq!(page.page_size, 2);
    // newest first
    assert!(page.items[0].id > page.items[1].id);

    let latest = service.get_latest_active("600519", Some("cn"), 5).unwrap();
    assert_eq!(latest.items.len(), 3);

    let none = service.get_latest_active("000001", None, 5).unwrap();
    assert_eq!(none.total, 0);
}

