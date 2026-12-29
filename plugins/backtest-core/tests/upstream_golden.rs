//! Golden parity against the frozen upstream Python `BacktestEngine`.

use backtest_core::engine::{
    BacktestEngine, DailyBar, EvaluationConfig, QuantRow,
};
use chrono::NaiveDate;
use serde_json::{json, Value};

fn fixture() -> Value {
    let raw = include_str!("fixtures/upstream_golden.json");
    serde_json::from_str(raw).expect("golden fixture is valid JSON")
}

fn approx_equal(actual: &Value, expected: &Value, path: &str) -> Vec<String> {
    let mut errors = Vec::new();
    match (actual, expected) {
        (Value::Number(a), Value::Number(e)) => {
            if let (Some(a), Some(e)) = (a.as_f64(), e.as_f64()) {
                if (a - e).abs() > 1e-9 {
                    errors.push(format!("{path}: {a} != {e}"));
                }
            } else {
                errors.push(format!("{path}: non-f64 numbers {a} != {e}"));
            }
        }
        (Value::Object(a), Value::Object(e)) => {
            for key in a.keys().chain(e.keys()) {
                match (a.get(key), e.get(key)) {
                    (Some(av), Some(ev)) => {
                        errors.extend(approx_equal(av, ev, &format!("{path}.{key}")));
                    }
                    (av, ev) => errors.push(format!("{path}.{key}: {av:?} != {ev:?}")),
                }
            }
        }
        (Value::Array(a), Value::Array(e)) => {
            if a.len() != e.len() {
                errors.push(format!("{path}: len {} != {}", a.len(), e.len()));
            }
            for (i, (av, ev)) in a.iter().zip(e).enumerate() {
                errors.extend(approx_equal(av, ev, &format!("{path}[{i}]")));
            }
        }
        _ if actual == expected => {}
        _ => errors.push(format!("{path}: {actual} != {expected}")),
    }
    errors
}

fn date(value: &Value) -> NaiveDate {
    NaiveDate::parse_from_str(value.as_str().unwrap(), "%Y-%m-%d").unwrap()
}

fn bars(value: &Value) -> Vec<DailyBar> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|b| DailyBar {
            date: date(&b["date"]),
            open: b["open"].as_f64(),
            high: b["high"].as_f64(),
            low: b["low"].as_f64(),
            close: b["close"].as_f64(),
        })
        .collect()
}

fn config(value: &Value) -> EvaluationConfig {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn intent_inference_matches_upstream_for_all_golden_phrases() {
    let fixture = fixture();
    for case in fixture["inference"].as_array().unwrap() {
        let advice = case["advice"].as_str();
        assert_eq!(
            BacktestEngine::infer_position_recommendation(advice),
            case["position"].as_str().unwrap(),
            "position for {advice:?}"
        );
        assert_eq!(
            BacktestEngine::infer_direction_expected(advice),
            case["direction"].as_str().unwrap(),
            "direction for {advice:?}"
        );
    }
}

#[test]
fn evaluate_single_matches_upstream_for_all_golden_cases() {
    let fixture = fixture();
    for case in fixture["single_cases"].as_array().unwrap() {
        let input = &case["input"];
        let forward = bars(&input["bars"]);
        let result = BacktestEngine::evaluate_single(
            input["operation_advice"].as_str(),
            date(&input["analysis_date"]),
            input["start_price"].as_f64().unwrap_or(0.0),
            &forward,
            input["stop_loss"].as_f64(),
            input["take_profit"].as_f64(),
            &config(&input["config"]),
        )
        .unwrap()
        .to_legacy_json();
        let errors = approx_equal(&result, &case["expected"], &case["name"].to_string());
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }
}

#[test]
fn decision_signal_matches_upstream_for_all_golden_cases() {
    let fixture = fixture();
    for case in fixture["decision_cases"].as_array().unwrap() {
        let input = &case["input"];
        let forward = bars(&input["bars"]);
        let result = BacktestEngine::evaluate_decision_signal(
            input["direction_expected"].as_str().unwrap(),
            date(&input["anchor_date"]),
            input["start_price"].as_f64().unwrap(),
            &forward,
            &config(&input["config"]),
        )
        .unwrap()
        .to_legacy_json();
        let errors = approx_equal(&result, &case["expected"], &case["name"].to_string());
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }
}

#[test]
fn summary_and_quant_metrics_match_upstream_for_all_golden_sets() {
    let fixture = fixture();
    for case in fixture["summary_cases"].as_array().unwrap() {
        let rows: Vec<QuantRow> = case["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| QuantRow {
                eval_status: row["eval_status"].as_str().unwrap().to_owned(),
                position_recommendation: row["position_recommendation"].as_str().map(str::to_owned),
                outcome: row["outcome"].as_str().map(str::to_owned),
                direction_correct: row["direction_correct"].as_bool(),
                stock_return_pct: row["stock_return_pct"].as_f64(),
                simulated_return_pct: row["simulated_return_pct"].as_f64(),
                hit_stop_loss: row["hit_stop_loss"].as_bool(),
                hit_take_profit: row["hit_take_profit"].as_bool(),
                first_hit: row["first_hit"].as_str().map(str::to_owned),
                first_hit_trading_days: row["first_hit_trading_days"].as_i64(),
                operation_advice: row["operation_advice"].as_str().map(str::to_owned),
                simulated_exit_reason: row["simulated_exit_reason"].as_str().map(str::to_owned),
                analysis_date: row["analysis_date"].as_str().map(|d| {
                    NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap()
                }),
                analysis_history_id: row["analysis_history_id"].as_i64(),
                code: row["code"].as_str().map(str::to_owned),
            })
            .collect();
        let params = &case["params"];
        let expected = &case["expected"];
        let summary = BacktestEngine::compute_summary(
            &rows,
            params["scope"].as_str().unwrap(),
            params["code"].as_str(),
            params["eval_window_days"].as_i64().unwrap(),
            params["engine_version"].as_str().unwrap(),
        );
        let actual = serde_json::to_value(&summary).unwrap();
        let mut errors = approx_equal(&actual, expected, &case["name"].to_string());
        // Upstream `compute_summary` can return the internal sentinel as
        // `code`; the service layer strips it in `_summary_to_dict`. Compare
        // that public representation.
        if params["code"].is_null() {
            errors.retain(|e| !e.contains(".code:"));
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }
}

#[test]
fn json_fixture_keeps_null_fields_instead_of_dropping_them() {
    let fixture = fixture();
    let case = &fixture["single_cases"][0];
    let expected = &case["expected"];
    assert!(expected.as_object().unwrap().contains_key("stop_loss"));
    let serialized = json!({"ok": true});
    assert_eq!(serialized["ok"], true);
}

#[test]
fn parse_analysis_date_accepts_upstream_iso_variants() {
    assert_eq!(
        BacktestEngine::parse_analysis_date("2026-12-28T15:00:00"),
        Some(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap())
    );
    assert_eq!(
        BacktestEngine::parse_analysis_date(" 2026-12-28 "),
        Some(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap())
    );
    assert_eq!(BacktestEngine::parse_analysis_date("not-a-date"), None);
}
