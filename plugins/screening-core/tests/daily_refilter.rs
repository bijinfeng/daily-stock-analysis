use std::sync::Arc;

use dsa_service_storage::Database;
use screening_core::{ScreenRequest, ScreeningService};
use serde_json::{Value, json};

fn eligible(code: &str) -> Value {
    json!({
        "code": code, "name": "Example", "amount": 100_000_000,
        "price": 10, "turnover_rate": 2, "change_pct": 0,
        "ma_bullish": true, "price_above_ma20": true, "signal_score": 65,
        "volume_ratio_20d": 1.5, "pullback_to_ma20_pct": 8,
        "volatility_20d_pct": 45, "max_drawdown_20d_pct": -12, "atr_20_pct": 6.5
    })
}

fn run(rows: Vec<Value>, max_output: i64) -> screening_core::models::ScreenResult {
    let db = Arc::new(Database::in_memory().unwrap());
    ScreeningService::new(db)
        .screen(&ScreenRequest {
            strategy: "shrink_pullback".into(),
            market: "cn".into(),
            max_output: Some(max_output),
            rows,
            selection_seed: String::new(),
            post_analyzers: vec![],
            risk_enabled: false,
            portfolio_diversity_enabled: false,
        })
        .unwrap()
}

// Catches stripping daily conditions and scoring/truncating the coarse survivors.
#[test]
fn supplied_daily_features_are_rechecked_before_scoring_and_truncation() {
    for (field, bad) in [("ma_bullish", json!(false)), ("signal_score", json!(64))] {
        let mut rejected = eligible("600001");
        rejected[field] = bad;
        // Make the invalid candidate attractive to the scorer if the hard gate is skipped.
        rejected["change_60d"] = json!(20);
        let result = run(vec![rejected, eligible("600002")], 1);
        assert_eq!(result.after_filter_count, 1, "{field}");
        assert_eq!(result.picks.len(), 1, "{field}");
        assert_eq!(result.picks[0].code, "600002", "{field}");
        assert_eq!(result.picks[0].signal_score, Some(65.0));
        assert!(!result.daily_enriched); // supplied, not fetched
    }
}

#[test]
fn every_required_daily_feature_fails_closed_when_missing_or_invalid() {
    for field in [
        "ma_bullish",
        "price_above_ma20",
        "signal_score",
        "volume_ratio_20d",
        "pullback_to_ma20_pct",
        "volatility_20d_pct",
        "max_drawdown_20d_pct",
        "atr_20_pct",
    ] {
        for bad in [Value::Null, json!("not-a-feature")] {
            let mut row = eligible("600001");
            row[field] = bad;
            let result = run(vec![row], 5);
            assert!(result.picks.is_empty(), "{field} must fail closed");
            assert_eq!(result.after_filter_count, 0);
        }
        let mut row = eligible("600001");
        row.as_object_mut().unwrap().remove(field);
        assert!(run(vec![row], 5).picks.is_empty(), "absent {field}");
    }
}

#[test]
fn daily_numeric_thresholds_and_boolean_gates_are_all_hard_conditions() {
    // Exact thresholds in eligible() pass; crossing any one must reject.
    assert_eq!(run(vec![eligible("600001")], 1).picks.len(), 1);
    for (field, bad) in [
        ("price_above_ma20", json!(false)),
        ("volume_ratio_20d", json!(1.51)),
        ("pullback_to_ma20_pct", json!(-2.01)),
        ("pullback_to_ma20_pct", json!(8.01)),
        ("volatility_20d_pct", json!(45.01)),
        ("max_drawdown_20d_pct", json!(-12.01)),
        ("atr_20_pct", json!(6.51)),
    ] {
        let mut row = eligible("600001");
        row[field] = bad;
        assert!(run(vec![row], 5).picks.is_empty(), "{field}");
    }
}
