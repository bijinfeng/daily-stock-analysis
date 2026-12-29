//! Golden regression tests against the upstream Python implementation.
//!
//! The expected values live in `tests/fixtures/upstream_golden.json`, exported
//! by `xtask/oracles/screening_golden.py` (run through
//! `just upstream-golden screening`) from upstream commit 8f94b807. The inputs
//! are rebuilt here exactly as the oracle builds them.

use serde_json::{json, Map, Value};

const GOLDEN: &str = include_str!("fixtures/upstream_golden.json");

fn golden() -> Value {
    serde_json::from_str(GOLDEN).expect("golden fixture is valid JSON")
}

fn snapshot_row(overrides: Value) -> Value {
    let mut row = Map::new();
    for (key, value) in [
        ("code", json!("600000")),
        ("name", json!("Example")),
        ("amount", json!(100000000)),
        ("price", json!(10)),
        ("total_mv", json!(10000000000u64)),
        ("pe_ratio", json!(8)),
        ("pb_ratio", json!(1)),
        ("change_pct", json!(0)),
    ] {
        row.insert(key.into(), value);
    }
    if let Value::Object(extra) = overrides {
        for (key, value) in extra {
            row.insert(key, value);
        }
    }
    Value::Object(row)
}

fn close(actual: f64, expected: f64, tolerance: f64, context: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: expected {expected}, got {actual} (tolerance {tolerance})"
    );
}

#[test]
fn builtin_catalog_matches_upstream_names() {
    let strategies = screening_core::strategy::load_builtin_strategies();
    let mut names: Vec<String> = strategies.keys().cloned().collect();
    names.sort();
    let expected: Vec<String> = golden()["strategy_names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, expected);
    assert_eq!(names.len(), 12);
}

#[test]
fn strategy_infos_match_upstream() {
    let strategies = screening_core::strategy::load_builtin_strategies();
    let infos = screening_core::strategy::list_strategies(&strategies);
    let golden = golden();
    let expected = golden["strategy_infos"].as_array().unwrap();
    assert_eq!(infos.len(), expected.len());
    for (actual, expected) in infos.iter().zip(expected) {
        let name = expected["name"].as_str().unwrap();
        assert_eq!(actual.name, name, "strategy order/name");
        assert_eq!(actual.version, expected["version"].as_str().unwrap());
        assert_eq!(actual.category, expected["category"].as_str().unwrap());
        assert_eq!(actual.display_name, expected["display_name"].as_str().unwrap());
        assert_eq!(
            actual.requires_daily_features,
            expected["requires_daily_features"].as_bool().unwrap()
        );
        assert_eq!(
            actual.market_scope,
            json_strings(&expected["market_scope"]),
            "{name} market_scope"
        );
        assert_eq!(actual.tags, json_strings(&expected["tags"]), "{name} tags");
        assert_eq!(
            actual.analysis_skills,
            json_strings(&expected["analysis_skills"]),
            "{name} analysis_skills"
        );
        assert_eq!(
            actual.data_requirements,
            json_strings(&expected["data_requirements"]),
            "{name} data_requirements"
        );
    }
}

fn json_strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.to_owned()))
                .collect()
        })
        .unwrap_or_default()
}

fn strategy(name: &str) -> screening_core::models::Strategy {
    let strategies = screening_core::strategy::load_builtin_strategies();
    strategies
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("strategy {name} is built in"))
}

#[test]
fn dual_low_hard_filters_match_upstream_checks() {
    let dual_low = strategy("dual_low");
    let filters = &dual_low.screening.hard_filters;
    let golden = golden();

    let cases = [
        ("dual_low_checks_pass", snapshot_row(json!({}))),
        (
            "dual_low_checks_fail_minimal",
            json!({"name": "ST Example"}),
        ),
        (
            "dual_low_checks_missing_price",
            snapshot_row(json!({"price": null})),
        ),
        (
            "dual_low_checks_invalid_price",
            snapshot_row(json!({"price": "bad"})),
        ),
        (
            "dual_low_checks_edge",
            snapshot_row(json!({
                "price": 3, "total_mv": 300000000000u64, "pe_ratio": 15,
                "pb_ratio": 2.0, "change_pct": 4.5, "amount": 50000000,
            })),
        ),
    ];
    for (key, snapshot) in cases {
        let actual = screening_core::filter::check_hard_filters(&snapshot, filters).unwrap();
        let expected = golden[key].as_array().unwrap();
        assert_eq!(actual.len(), expected.len(), "{key} check count");
        for (index, (item, want)) in actual.iter().zip(expected).enumerate() {
            let context = format!("{key}[{index}] filter={}", item.filter);
            assert_eq!(item.filter, want["filter"].as_str().unwrap(), "{context} filter");
            assert_eq!(
                item.status,
                want["status"].as_str().unwrap(),
                "{context} status"
            );
            assert_eq!(
                item.passed,
                want["passed"].as_bool(),
                "{context} passed"
            );
            assert_eq!(
                item.missing_reason.as_deref(),
                want["missing_reason"].as_str(),
                "{context} missing_reason"
            );
            assert_eq!(
                item.source_field.as_deref(),
                want["source_field"].as_str(),
                "{context} source_field"
            );
        }
    }
}

#[test]
fn dual_low_filtered_codes_match_upstream() {
    let dual_low = strategy("dual_low");
    let rows = vec![
        snapshot_row(json!({"code": "600001", "amount": 1000000000})),
        snapshot_row(json!({"code": "600002", "name": "ST Bad"})),
        snapshot_row(json!({"code": "600003", "pe_ratio": 20})),
        snapshot_row(json!({"code": "600004", "price": 1})),
    ];
    let matched = screening_core::filter::matching_indices(&rows, &dual_low.screening.hard_filters);
    let codes: Vec<String> = matched
        .iter()
        .filter_map(|index| rows[*index]["code"].as_str().map(|code| code.to_owned()))
        .collect();
    let expected: Vec<String> = golden()["dual_low_filtered_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(codes, expected);
}

#[test]
fn normalized_factor_weights_match_upstream() {
    use screening_core::models::ScreeningConfig;
    use screening_core::scorer::normalized_factor_weights;

    let weights = golden()["weights"].clone();
    let default = normalized_factor_weights(&ScreeningConfig::default());
    assert_pairs_close(&default, &pairs(&weights["default"]), "weights default");

    let mut tech = ScreeningConfig::default();
    tech.tech_weight = 0.2;
    assert_pairs_close(&normalized_factor_weights(&tech), &pairs(&weights["tech_0.2"]), "weights tech_0.2");

    let mut zero = ScreeningConfig::default();
    zero.factor_weights = vec![("value".into(), 0.0), ("stability".into(), 0.0)];
    assert_pairs_close(&normalized_factor_weights(&zero), &pairs(&weights["all_zero"]), "weights all_zero");

    let mut tiny = ScreeningConfig::default();
    tiny.factor_weights = vec![("value".into(), 0.00004), ("momentum".into(), 0.00006)];
    assert_pairs_close(&normalized_factor_weights(&tiny), &pairs(&weights["tiny"]), "weights tiny");

    let mut negative = ScreeningConfig::default();
    negative.factor_weights = vec![("value".into(), -1.0), ("momentum".into(), 2.0)];
    assert_pairs_close(
        &normalized_factor_weights(&negative),
        &pairs(&weights["negative_dropped"]),
        "weights negative_dropped",
    );

    let dual_low = strategy("dual_low");
    assert_pairs_close(
        &normalized_factor_weights(&dual_low.screening),
        &pairs(&weights["dual_low"]),
        "weights dual_low",
    );
}

fn assert_pairs_close(actual: &[(String, f64)], expected: &[(String, f64)], context: &str) {
    let actual_sorted: Vec<(String, f64)> = {
        let mut rows = actual.to_vec();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    };
    let expected_sorted: Vec<(String, f64)> = {
        let mut rows = expected.to_vec();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    };
    assert_eq!(
        actual_sorted.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
        expected_sorted.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
        "{context} keys"
    );
    for ((key, got), (_, want)) in actual_sorted.iter().zip(expected_sorted.iter()) {
        assert!(
            (got - want).abs() <= 1e-12,
            "{context} {key}: expected {want}, got {got}"
        );
    }
}

fn pairs(value: &Value) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = value
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.as_f64().unwrap_or(0.0)))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn rich_rows() -> Vec<Value> {
    vec![
        json!({
            "code": "600001", "name": "A", "price": 10.0, "amount": 500_000_000,
            "total_mv": 60_000_000_000u64, "pe_ratio": 6.0, "pb_ratio": 0.8,
            "turnover_rate": 2.5, "volume_ratio": 1.3, "change_pct": 1.5,
            "change_60d": 8.0, "signal_score": 62.0, "macd_status": "bullish",
            "rsi_status": "neutral", "ma_bullish": true, "price_above_ma20": true,
            "breakout_20d_pct": 2.0, "range_20d_pct": 12.0, "volume_ratio_20d": 1.1,
            "body_pct": 0.9, "pullback_to_ma20_pct": 1.5, "consolidation_days_20d": 10,
            "volatility_20d_pct": 22.0, "max_drawdown_20d_pct": -5.0, "atr_20_pct": 2.8,
            "daily_quality_score": 92.0, "daily_quality_flags": "",
            "industry": "银行", "concepts": "金融科技", "board_heat_score": 71.0,
            "board_heat_trend_score": 3.0, "board_heat_observations": 4,
            "board_heat_persistence_score": 68.0, "board_heat_cooling_score": 2.0,
            "board_heat_summary": "银行:rank:3",
        }),
        json!({
            "code": "000002", "name": "B", "price": 25.0, "amount": 120_000_000,
            "total_mv": 20_000_000_000u64, "pe_ratio": 12.0, "pb_ratio": 1.4,
            "turnover_rate": 4.5, "volume_ratio": 2.4, "change_pct": 5.8,
            "change_60d": 28.0, "signal_score": 55.0, "macd_status": "bullish",
            "rsi_status": "overbought", "ma_bullish": true, "price_above_ma20": true,
            "breakout_20d_pct": 6.0, "range_20d_pct": 20.0, "volume_ratio_20d": 1.8,
            "body_pct": 1.6, "pullback_to_ma20_pct": 6.2, "consolidation_days_20d": 5,
            "volatility_20d_pct": 38.0, "max_drawdown_20d_pct": -11.0, "atr_20_pct": 5.4,
            "daily_quality_score": 78.0, "daily_quality_flags": "stale_cache",
            "industry": "半导体", "concepts": "AI算力", "board_heat_score": 88.0,
            "board_heat_trend_score": -2.0, "board_heat_observations": 3,
            "board_heat_persistence_score": 55.0, "board_heat_cooling_score": 5.0,
            "board_heat_summary": "半导体:rank:1",
        }),
        json!({
            "code": "300003", "name": "C", "price": 8.0, "amount": 90_000_000,
            "total_mv": 9_000_000_000u64, "pe_ratio": -12.0, "pb_ratio": 3.2,
            "turnover_rate": 0.0, "volume_ratio": 0.7, "change_pct": -3.2,
            "change_60d": -22.0, "signal_score": 42.0, "macd_status": "bearish",
            "rsi_status": "oversold", "ma_bullish": false, "price_above_ma20": false,
            "breakout_20d_pct": -6.0, "range_20d_pct": 30.0, "volume_ratio_20d": 0.9,
            "body_pct": 0.3, "pullback_to_ma20_pct": -3.5, "consolidation_days_20d": 14,
            "volatility_20d_pct": 48.0, "max_drawdown_20d_pct": -15.0, "atr_20_pct": 7.0,
            "daily_quality_score": 62.0, "daily_quality_flags": "fetch_failed;stale_cache",
            "industry": "房地产", "concepts": "地产链", "board_heat_score": 45.0,
            "board_heat_trend_score": 1.0, "board_heat_observations": 1,
            "board_heat_persistence_score": 40.0, "board_heat_cooling_score": 9.0,
            "board_heat_summary": "房地产:rank:7",
        }),
    ]
}

#[test]
fn screen_scores_match_upstream_for_each_strategy() {
    let rows = rich_rows();
    let golden = golden();
    for name in [
        "dual_low",
        "capital_heat",
        "oversold_reversal",
        "low_volatility_quality",
        "us_momentum_quality",
        "balanced_alpha",
    ] {
        let strategy = strategy(name);
        let scored = screening_core::scorer::compute_screen_scores(&rows, &strategy.screening);
        let expected = golden["scores"][name].as_object().unwrap();
        assert_eq!(scored.len(), rows.len(), "{name} row count");
        for (index, row) in rows.iter().enumerate() {
            let code = row["code"].as_str().unwrap();
            let want = expected.get(code).unwrap_or_else(|| panic!("{name} golden for {code}"));
            close(
                scored[index].screen_score,
                want["screen_score"].as_f64().unwrap(),
                1e-6,
                &format!("{name}/{code} screen_score"),
            );
            if let Some(map) = want.as_object() {
                for (column, value) in map {
                    if column == "screen_score" {
                        continue;
                    }
                    let actual = scored[index]
                        .factor_scores
                        .get(column)
                        .unwrap_or_else(|| panic!("{name}/{code} missing {column}"));
                    // 4-decimal factor scores: a difference in the last digit
                    // can come from a tie-boundary rounding (85.37125 rounds
                    // either way depending on accumulation order), so allow
                    // one unit in the last place rather than exact equality.
                    close(
                        actual,
                        value.as_f64().unwrap(),
                        1.5e-4,
                        &format!("{name}/{code} {column}"),
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Risk, portfolio, scorecard and selection variant goldens
// ---------------------------------------------------------------------------

fn risk_picks() -> Vec<screening_core::models::Pick> {
    use screening_core::models::Pick;
    vec![
        Pick {
            rank: 1, code: "600001".into(), name: "Chase".into(),
            final_score: 80.0, screen_score: 80.0,
            change_pct: 9.5, volume_ratio: Some(7.5), turnover_rate: Some(18.0),
            pe_ratio: Some(-3.0), pb_ratio: Some(9.5), signal_score: Some(40.0),
            macd_status: "bearish".into(), rsi_status: "overbought".into(),
            industry: "银行".into(), llm_sector: "银行".into(),
            llm_risks: vec!["story risk".into(), "valuation risk".into()],
            daily_quality_score: Some(60.0),
            daily_quality_flags: "fetch_failed;stale_cache".into(),
            ..Pick::default()
        },
        Pick {
            rank: 2, code: "600002".into(), name: "Calm".into(),
            final_score: 80.0, screen_score: 80.0,
            change_pct: 1.0, volume_ratio: Some(1.5), turnover_rate: Some(2.0),
            pe_ratio: Some(10.0), pb_ratio: Some(1.2), signal_score: Some(70.0),
            macd_status: "bullish".into(), rsi_status: "neutral".into(),
            industry: "银行".into(), llm_sector: "银行".into(),
            ..Pick::default()
        },
        Pick {
            rank: 3, code: "600003".into(), name: "Other".into(),
            final_score: 79.0, screen_score: 79.0,
            change_pct: -8.0, volume_ratio: Some(1.0), turnover_rate: Some(1.0),
            pe_ratio: Some(20.0), pb_ratio: Some(2.0), signal_score: Some(60.0),
            macd_status: "neutral".into(), rsi_status: "neutral".into(),
            industry: "电力".into(), llm_sector: "电力".into(),
            ..Pick::default()
        },
        Pick {
            rank: 4, code: "600004".into(), name: "Bank2".into(),
            final_score: 78.0, screen_score: 78.0,
            change_pct: 0.5, volume_ratio: Some(1.0), turnover_rate: Some(1.0),
            pe_ratio: Some(8.0), pb_ratio: Some(0.9), signal_score: Some(65.0),
            macd_status: "bullish".into(), rsi_status: "neutral".into(),
            industry: "券商".into(), llm_sector: "券商".into(),
            ..Pick::default()
        },
    ]
}

#[test]
fn risk_assessment_and_overlay_match_upstream() {
    use screening_core::risk::{apply_risk_overlay, assess_pick_risk};
    let golden = golden();
    let picks = risk_picks();

    let (points, flags) = assess_pick_risk(&picks[0], &screening_core::risk::RiskProfile::from_map(None));
    close(
        points,
        golden["risk_assess_chase"]["points"].as_f64().unwrap(),
        1e-6,
        "risk_assess_chase points",
    );
    assert_eq!(
        flags,
        json_strings(&golden["risk_assess_chase"]["flags"]),
        "risk_assess_chase flags"
    );

    let (picked, degradation) = apply_risk_overlay(picks.clone(), 12.0, false, None);
    assert_eq!(
        degradation,
        json_strings(&golden["risk_overlay"]["degradation"]),
        "risk overlay degradation"
    );
    let expected = golden["risk_overlay"]["picks"].as_array().unwrap();
    assert_eq!(picked.len(), expected.len(), "risk overlay pick count");
    for (actual, want) in picked.iter().zip(expected) {
        let code = want["code"].as_str().unwrap();
        assert_eq!(actual.code, code, "risk overlay order");
        assert_eq!(actual.rank, want["rank"].as_i64().unwrap(), "{code} rank");
        close(actual.final_score, want["final_score"].as_f64().unwrap(), 1e-6, &format!("{code} final_score"));
        close(actual.risk_penalty, want["risk_penalty"].as_f64().unwrap(), 1e-6, &format!("{code} risk_penalty"));
        assert_eq!(actual.risk_level, want["risk_level"].as_str().unwrap(), "{code} risk_level");
        assert_eq!(actual.risk_flags, json_strings(&want["risk_flags"]), "{code} risk_flags");
        let want_score = want["risk_score"].as_f64().unwrap();
        close(actual.risk_score.unwrap_or(0.0), want_score, 1e-2, &format!("{code} risk_score"));
    }

    let (vetoed, veto_deg) = apply_risk_overlay(picks, 12.0, true, None);
    let kept: Vec<String> = vetoed.iter().map(|pick| pick.code.clone()).collect();
    assert_eq!(kept, json_strings(&golden["risk_overlay_veto"]["kept"]), "veto kept");
    assert_eq!(
        veto_deg,
        json_strings(&golden["risk_overlay_veto"]["degradation"]),
        "veto degradation"
    );
}

fn portfolio_picks(industries: [&str; 4]) -> Vec<screening_core::models::Pick> {
    use screening_core::models::Pick;
    industries
        .iter()
        .enumerate()
        .map(|(index, industry)| Pick {
            rank: index as i64 + 1,
            code: format!("60000{}", index + 1),
            name: format!("P{}", index + 1),
            final_score: 90.0 - index as f64,
            screen_score: 90.0 - index as f64,
            industry: (*industry).into(),
            llm_sector: (*industry).into(),
            ..Pick::default()
        })
        .collect()
}

#[test]
fn portfolio_overlay_matches_upstream() {
    use screening_core::risk::apply_portfolio_overlay;
    let golden = golden();
    let dual_low = strategy("dual_low");

    let (overlaid, notes) = apply_portfolio_overlay(
        portfolio_picks(["银行", "券商", "白酒", "电力"]),
        1,
        4.0,
        Some(&dual_low.screening.portfolio_profile),
    );
    assert_eq!(notes, json_strings(&golden["portfolio_overlay"]["notes"]), "portfolio notes");
    let expected = golden["portfolio_overlay"]["picks"].as_array().unwrap();
    for (actual, want) in overlaid.iter().zip(expected) {
        let code = want["code"].as_str().unwrap();
        assert_eq!(actual.code, code, "portfolio order");
        assert_eq!(actual.final_score, want["final_score"].as_f64().unwrap(), "{code} final_score");
        assert_eq!(actual.portfolio_penalty, want["portfolio_penalty"].as_f64().unwrap(), "{code} portfolio_penalty");
        assert_eq!(actual.portfolio_flags, json_strings(&want["portfolio_flags"]), "{code} portfolio_flags");
        assert_eq!(actual.risk_flags, json_strings(&want["risk_flags"]), "{code} risk_flags");
        assert_eq!(actual.rank, want["rank"].as_i64().unwrap(), "{code} rank");
    }

    let (crowded, crowded_notes) = apply_portfolio_overlay(
        portfolio_picks(["银行", "券商", "保险", "白酒"]),
        1,
        4.0,
        Some(&dual_low.screening.portfolio_profile),
    );
    assert_eq!(
        crowded_notes,
        json_strings(&golden["portfolio_overlay_crowded"]["notes"]),
        "crowded notes"
    );
    let expected_crowded = golden["portfolio_overlay_crowded"]["picks"].as_array().unwrap();
    for (actual, want) in crowded.iter().zip(expected_crowded) {
        assert_eq!(actual.code, want["code"].as_str().unwrap(), "crowded order");
        assert_eq!(actual.final_score, want["final_score"].as_f64().unwrap(), "crowded final_score");
    }

    let us = strategy("us_momentum_quality");
    let (hard_cap, hard_cap_notes) = apply_portfolio_overlay(
        portfolio_picks(["银行", "券商", "保险", "白酒"]),
        1,
        4.0,
        Some(&us.screening.portfolio_profile),
    );
    assert_eq!(
        hard_cap_notes,
        json_strings(&golden["portfolio_overlay_hard_cap"]["notes"]),
        "hard cap notes"
    );
    let hard_cap_codes: Vec<String> = hard_cap.iter().map(|pick| pick.code.clone()).collect();
    assert_eq!(
        hard_cap_codes,
        json_strings(&golden["portfolio_overlay_hard_cap"]["codes"]),
        "hard cap codes"
    );
}

#[test]
fn scorecard_delta_matches_upstream() {
    use screening_core::models::{FactorScores, Pick};
    use screening_core::post_analysis::{scorecard_delta, ScorecardProfile};
    let golden = golden();
    let dual_low = strategy("dual_low");

    let pick = Pick {
        code: "600001".into(),
        name: "S".into(),
        factor_scores: FactorScores(vec![
            ("value".into(), 78.0),
            ("stability".into(), 72.0),
            ("momentum".into(), 75.0),
            ("activity".into(), 70.0),
            ("reversal".into(), 76.0),
        ]),
        change_pct: -1.5,
        volume_ratio: Some(5.2),
        llm_confidence: Some(0.8),
        llm_catalysts: vec!["催化1".into(), "催化2".into()],
        llm_risks: vec!["风险1".into()],
        ..Pick::default()
    };
    let profile = ScorecardProfile::from_map(Some(&dual_low.screening.scorecard_profile));
    let (delta, flags, tags, summary) = scorecard_delta(&pick, &profile);
    let want = &golden["scorecard"];
    close(delta, want["delta"].as_f64().unwrap(), 1e-6, "scorecard delta");
    assert_eq!(flags, json_strings(&want["flags"]), "scorecard flags");
    assert_eq!(tags, json_strings(&want["tags"]), "scorecard tags");
    assert_eq!(summary, want["summary"].as_str().unwrap(), "scorecard summary");
}

#[test]
fn selection_variant_matches_upstream() {
    use screening_core::models::Pick;
    use screening_core::selection_variant::apply_seeded_selection_variant;
    let golden = golden();
    let want = &golden["selection_variant"];

    let make_picks = || -> Vec<Pick> {
        [90.0, 86.0, 84.0, 83.7, 83.3, 82.0, 80.0]
            .iter()
            .enumerate()
            .map(|(index, score)| Pick {
                rank: index as i64 + 1,
                code: format!("00000{}", index + 1),
                name: format!("Stock {}", index + 1),
                screen_score: *score,
                final_score: *score,
                risk_flags: if index == 4 { vec!["kept-risk".into()] } else { vec![] },
                ..Pick::default()
            })
            .collect()
    };

    let no_seed = apply_seeded_selection_variant(make_picks(), 3, "", "2026-08-01", 1.5, 1.0, None);
    let no_seed_codes: Vec<String> = no_seed.picks.iter().map(|pick| pick.code.clone()).collect();
    assert_eq!(no_seed_codes, json_strings(&want["no_seed_codes"]), "no seed codes");
    assert_eq!(no_seed.applied, want["no_seed_applied"].as_bool().unwrap(), "no seed applied");

    for i in 0..6 {
        let key = format!("browser-{i}");
        let seed = format!("browser-{i}");
        let variant = apply_seeded_selection_variant(make_picks(), 3, &seed, "2026-08-01", 1.5, 1.0, None);
        let codes: Vec<String> = variant.picks.iter().map(|pick| pick.code.clone()).collect();
        let expected = &want["seeded"][&key];
        assert_eq!(codes, json_strings(&expected["codes"]), "seeded {key} codes");
        assert_eq!(variant.applied, expected["applied"].as_bool().unwrap(), "seeded {key} applied");
    }
}


// ---------------------------------------------------------------------------
// Service: screening run persists to `screening_runs`
// ---------------------------------------------------------------------------

fn service() -> screening_core::ScreeningService {
    let database = std::sync::Arc::new(dsa_service_storage::Database::in_memory().unwrap());
    database.migrate().unwrap();
    screening_core::ScreeningService::new(database)
}

#[test]
fn screening_runs_over_supplied_rows_and_persists() {
    let service = service();
    let rows = rich_rows();
    let request = screening_core::ScreenRequest {
        strategy: "dual_low".into(),
        market: "cn".into(),
        max_output: Some(2),
        rows: rows.clone(),
        selection_seed: String::new(),
        post_analyzers: vec!["scorecard".into()],
        risk_enabled: true,
        portfolio_diversity_enabled: true,
    };
    let result = service.screen(&request).unwrap();
    assert_eq!(result.strategy, "dual_low");
    assert_eq!(result.market, "cn");
    assert_eq!(result.snapshot_count, 3);
    assert!(result.after_filter_count <= 3);
    assert!(result.picks.len() <= 2);
    assert!(result.picks.iter().all(|pick| pick.rank >= 1));
    assert!(result.picks.windows(2).all(|pair| pair[0].final_score >= pair[1].final_score));

    let run_id = screening_core::persist_run(&service, &result).unwrap();
    assert!(run_id.starts_with("run-"));
    let stored = screening_core::get_run(&service, &run_id).unwrap().unwrap();
    assert_eq!(stored.strategy, "dual_low");
    assert_eq!(stored.candidate_count, result.picks.len() as i64);
    assert_eq!(stored.result.unwrap().picks.len(), result.picks.len());

    let runs = screening_core::list_runs(&service, 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, run_id);
}

#[test]
fn screening_rejects_unknown_strategy_and_wrong_market() {
    let service = service();
    let mut request = screening_core::ScreenRequest {
        strategy: "does_not_exist".into(),
        market: "cn".into(),
        max_output: None,
        rows: rich_rows(),
        selection_seed: String::new(),
        post_analyzers: Vec::new(),
        risk_enabled: false,
        portfolio_diversity_enabled: false,
    };
    let error = service.screen(&request).unwrap_err();
    assert!(matches!(error, screening_core::ScreeningError::NotFound(_)), "{error}");

    request.strategy = "dual_low".into();
    request.market = "us".into();
    let error = service.screen(&request).unwrap_err();
    assert!(matches!(error, screening_core::ScreeningError::Validation(_)), "{error}");
}

#[test]
fn screening_returns_empty_picks_when_no_row_passes_the_hard_filter() {
    let service = service();
    let request = screening_core::ScreenRequest {
        strategy: "dual_low".into(),
        market: "cn".into(),
        max_output: None,
        rows: vec![snapshot_row(json!({"name": "ST Bad"}))],
        selection_seed: String::new(),
        post_analyzers: Vec::new(),
        risk_enabled: false,
        portfolio_diversity_enabled: false,
    };
    let result = service.screen(&request).unwrap();
    assert_eq!(result.after_filter_count, 0);
    assert!(result.picks.is_empty());
    assert!(result.degradation.iter().any(|note| note.contains("No candidates after hard filter")));
}

#[test]
fn core_plugin_manifest_declares_storage_capability() {
    use dsa_plugin_api::Plugin;
    let database = std::sync::Arc::new(dsa_service_storage::Database::in_memory().unwrap());
    let plugin = screening_core::ScreeningCore::new(database);
    let manifest = plugin.manifest();
    assert_eq!(manifest.id, "screening-core");
    assert!(manifest.capabilities.contains("storage.sqlite:screening"));
    assert!(manifest.validate().is_ok());
}
