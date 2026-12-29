use analysis_core::action::{
    DecisionAction, build_action_fields, display_action_fields, normalize_decision_action,
};
use analysis_core::report::{build_analysis_report, render_markdown};
use analysis_core::sentiment::{Breadth, PoolSnapshot, extract_narrative_fields, snapshot_view};
use chrono::NaiveDate;
use serde_json::json;
use std::collections::BTreeMap;

fn map(items: &[(&str, u32)]) -> Option<BTreeMap<String, u32>> {
    Some(
        items
            .iter()
            .map(|(code, board)| ((*code).to_owned(), *board))
            .collect(),
    )
}

#[test]
fn decision_action_matches_upstream_display_golden() {
    for (text, expected) in [
        ("观察", None),
        ("等待突破后买入", None),
        ("waiting to buy", None),
        ("买入或卖出", None),
        ("risk alert, avoid buying", None),
        ("风险预警，避免买入", None),
        ("暂不买入", Some(DecisionAction::Avoid)),
        ("不建议加仓", Some(DecisionAction::Hold)),
        ("不建议卖出", Some(DecisionAction::Hold)),
        ("不建议清仓", Some(DecisionAction::Hold)),
        ("avoid selling into weakness", Some(DecisionAction::Hold)),
        ("buy after sell-off", Some(DecisionAction::Buy)),
        ("sell after buy-back rumor", Some(DecisionAction::Sell)),
        (
            "Buy on pullbacks. Never buy on margin.",
            Some(DecisionAction::Buy),
        ),
        ("Not recommended to buy on margin.", None),
        ("Not recommended to buy.", Some(DecisionAction::Avoid)),
    ] {
        assert_eq!(normalize_decision_action(text), expected, "{text}");
    }
    let buy = display_action_fields(
        Some("买入"),
        None,
        None,
        Some("detailed"),
        Some("en"),
        Some(75.0),
        None,
    );
    assert_eq!(buy.action, Some(DecisionAction::Buy));
    assert_eq!(buy.action_label.as_deref(), Some("Buy"));

    let hold = display_action_fields(
        Some("持有"),
        None,
        None,
        Some("detailed"),
        Some("en"),
        Some(50.0),
        None,
    );
    assert_eq!(hold.action, Some(DecisionAction::Hold));
    assert_eq!(hold.action_label.as_deref(), Some("Hold"));

    assert_eq!(
        normalize_decision_action("不建议买入"),
        Some(DecisionAction::Avoid)
    );
    assert_eq!(
        normalize_decision_action("观望"),
        Some(DecisionAction::Watch)
    );
    assert_eq!(normalize_decision_action("buy"), Some(DecisionAction::Buy));
    assert_eq!(normalize_decision_action("不确定"), None);
    let market_review = build_action_fields(
        Some("买入"),
        None,
        Some("market_review"),
        Some("zh"),
        Some(90.0),
        None,
        true,
    );
    assert_eq!(market_review.action, None);
    assert_eq!(market_review.action_label, None);

    let guardrail = build_action_fields(
        Some("持有/观望待回踩"),
        None,
        None,
        Some("zh"),
        Some(72.0),
        Some("等待回踩确认"),
        true,
    );
    assert_eq!(guardrail.action, Some(DecisionAction::Watch));
    assert_eq!(guardrail.action_label.as_deref(), Some("观望"));

    let aligned = build_action_fields(Some("持有"), None, None, Some("zh"), Some(72.0), None, true);
    assert_eq!(aligned.action, Some(DecisionAction::Buy));
    assert_eq!(aligned.action_label.as_deref(), Some("买入"));
}

#[test]
fn report_builder_matches_meta_summary_strategy_and_markdown_golden() {
    let input = json!({
        "meta": {
            "id": 7,
            "query_id": "abc123",
            "stock_code": "600519",
            "stock_name": "贵州茅台",
            "report_type": "detailed",
            "report_language": "en",
            "created_at": "2024-01-01T12:00:00",
            "current_price": 1700.0,
            "change_pct": 1.25,
            "model_used": "deepseek-chat"
        },
        "summary": {
            "analysis_summary": "Technical setup constructive",
            "operation_advice": "买入",
            "action": "buy",
            "action_label": "Buy",
            "trend_prediction": "看多",
            "sentiment_score": 75,
            "sentiment_label": "乐观"
        },
        "strategy": {
            "ideal_buy": "理想买入点：1800.00",
            "secondary_buy": "1750.00",
            "stop_loss": "1700.00",
            "take_profit": "目标位：2000.00"
        },
        "details": {
            "news_content": "news",
            "raw_result": {
                "operation_advice": "买入",
                "sentiment_score": 75,
                "dashboard": {
                    "core_conclusion": {"time_sensitivity": "short"},
                    "battle_plan": {
                        "position_strategy": {
                            "suggested_position": "建议仓位：30%",
                            "entry_plan": "pullback",
                            "risk_control": "stop at 1700"
                        }
                    }
                }
            }
        }
    });
    let report = build_analysis_report(&input, "abc123", "600519", None, None, None, Some(7));
    assert_eq!(report.meta.stock_code, "600519");
    assert_eq!(report.meta.stock_name.as_deref(), Some("贵州茅台"));
    assert_eq!(report.meta.current_price, Some(1700.0));
    assert_eq!(report.meta.change_pct, Some(1.25));
    assert_eq!(report.meta.model_used.as_deref(), Some("deepseek-chat"));
    assert_eq!(report.summary.action.as_deref(), Some("buy"));
    assert_eq!(report.summary.action_label.as_deref(), Some("Buy"));
    assert_eq!(
        report.strategy.as_ref().unwrap().ideal_buy.as_deref(),
        Some("1800.00")
    );
    assert_eq!(
        report.strategy.as_ref().unwrap().stop_loss.as_deref(),
        Some("1700.00")
    );
    assert_eq!(
        report.strategy.as_ref().unwrap().take_profit.as_deref(),
        Some("2000.00")
    );

    let markdown = render_markdown(&report);
    assert!(markdown.starts_with("# 📊 贵州茅台 (600519) Analysis Report"));
    assert!(markdown.contains("| Ideal Entry | 1800.00 |"));
    assert!(markdown.contains("| Stop Loss | 1700.00 |"));
    assert!(markdown.contains("**Suggested Position**: 30%"));
    assert!(markdown.contains("*Generated at:"), "{markdown}");
}

fn complete_pools() -> PoolSnapshot {
    let mut response_dates = BTreeMap::new();
    response_dates.insert("closed".into(), "2026-11-13".into());
    response_dates.insert("broken".into(), "2026-11-13".into());
    response_dates.insert("previous".into(), "2026-11-13".into());
    response_dates.insert("previous_closed".into(), "2026-11-12".into());
    response_dates.insert("down".into(), "2026-11-13".into());
    PoolSnapshot {
        closed: map(&[("000001", 2), ("000003", 1)]),
        broken: map(&[]),
        previous: map(&[("000001", 1), ("000002", 1)]),
        previous_closed: map(&[("000001", 1), ("000002", 1)]),
        down: map(&[]),
        breadth: Some(Breadth {
            advancing_count: Some(4000),
            declining_count: Some(1000),
            unchanged_count: Some(100),
            advancing_ratio: Some(4000.0 / 5100.0),
            turnover_yuan: Some(100_000_000_000.0),
            provider: Some("TencentFetcher".into()),
            status: "available".into(),
            requested_at: Some("2026-11-13T15:01:00+08:00".into()),
            collected_at: Some("2026-11-13T15:01:01+08:00".into()),
            coverage: Some(json!({
                "trade_date": "2026-11-13",
                "closing_quotes_verified": true,
                "received": 5500,
                "expected": 5500
            })),
        }),
        response_dates,
    }
}

#[test]
fn market_sentiment_complete_snapshot_matches_upstream_golden() {
    let trade = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
    let previous = NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
    let snapshot =
        analysis_core::sentiment::compute_snapshot(trade, previous, complete_pools()).unwrap();
    assert_eq!(snapshot.definition_version, "a-share-limit-pool-v1");
    assert_eq!(snapshot.quality_status, "complete");
    assert_eq!(snapshot.metrics["limit_up_count"], 2);
    assert_eq!(snapshot.metrics["limit_down_count"], 0);
    assert_eq!(snapshot.metrics["break_rate"], 0.0);
    assert_eq!(snapshot.metrics["broken_count"], 0);
    assert_eq!(snapshot.metrics["touched_count"], 2);
    assert_eq!(snapshot.metrics["max_consecutive"], 2);
    assert_eq!(snapshot.metrics["limit_up_ladder"], json!({"1": 1, "2": 1}));
    assert_eq!(
        snapshot.metrics["promotions"]["1_to_2"],
        json!({"numerator": 1, "denominator": 2, "rate": 0.5})
    );
    assert_eq!(snapshot.metrics["advancing_count"], 4000);
    assert_eq!(snapshot.metrics["declining_count"], 1000);
    assert_eq!(snapshot.metrics["unchanged_count"], 100);
    assert_eq!(snapshot.metrics["advancing_ratio"], 4000.0 / 5100.0);
    assert_eq!(snapshot.metrics["turnover_yuan"], 100_000_000_000.0);
    assert_eq!(snapshot.completeness["board_verified"], true);
    assert_eq!(snapshot.completeness["previous_closed_date_verified"], true);
    assert_eq!(snapshot.completeness["broken_pool_verified"], true);
    assert_eq!(
        snapshot.provider_trace["market_stats"]["status"],
        "available"
    );
    assert_eq!(
        snapshot.provider_trace["market_stats"]["session_date_verified"],
        true
    );
}

#[test]
fn market_sentiment_partial_and_overlap_examples_match_upstream() {
    let trade = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
    let previous = NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
    let mut pools = complete_pools();
    pools.previous = map(&[("000001", 1)]);
    pools.down = None;
    pools.breadth = Some(Breadth {
        advancing_count: Some(7),
        declining_count: Some(2),
        unchanged_count: Some(1),
        advancing_ratio: Some(0.7),
        turnover_yuan: Some(250_000_000.0),
        provider: Some("fallback".into()),
        status: "available".into(),
        requested_at: Some("2026-11-13T15:01:00+08:00".into()),
        collected_at: Some("2026-11-13T15:01:01+08:00".into()),
        coverage: None,
    });
    let snapshot = analysis_core::sentiment::compute_snapshot(trade, previous, pools).unwrap();
    assert_eq!(snapshot.quality_status, "partial");
    assert_eq!(snapshot.metrics["limit_up_count"], 2);
    assert!(snapshot.metrics["limit_down_count"].is_null());
    assert_eq!(snapshot.metrics["break_rate"], 0.0);
    assert_eq!(snapshot.metrics["advancing_ratio"], 0.7);
    assert_eq!(snapshot.metrics["turnover_yuan"], 250_000_000.0);
    assert!(snapshot.metrics["promotions"].is_null());
    assert_eq!(
        snapshot.provider_trace["market_stats"]["provider"],
        "fallback"
    );

    let mut overlap = complete_pools();
    overlap.broken = map(&[("000001", 2)]);
    let snapshot = analysis_core::sentiment::compute_snapshot(trade, previous, overlap).unwrap();
    assert_eq!(
        snapshot.provider_trace["limit_pools"]["broken"],
        "overlaps_closed"
    );
    assert!(snapshot.metrics["broken_count"].is_null());
    assert!(snapshot.metrics["touched_count"].is_null());
    assert_eq!(snapshot.quality_status, "partial");
}

#[test]
fn market_sentiment_coverage_and_legacy_read_view_are_partial() {
    let trade = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
    let previous = NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
    let mut pools = complete_pools();
    if let Some(breadth) = pools.breadth.as_mut() {
        breadth.coverage = Some(json!({
            "trade_date": "2026-11-13",
            "closing_quotes_verified": true,
            "received": 5412,
            "expected": 5500
        }));
    }
    let snapshot = analysis_core::sentiment::compute_snapshot(trade, previous, pools).unwrap();
    assert_eq!(snapshot.quality_status, "partial");
    assert_eq!(snapshot.provider_trace["market_stats"]["status"], "partial");
    assert_eq!(
        snapshot.provider_trace["market_stats"]["session_date_verified"],
        true
    );

    let payload = json!({
        "definition_version": "a-share-limit-pool-v1",
        "quality_status": "complete",
        "metrics": {
            "advancing_count": 1200,
            "declining_count": 800,
            "unchanged_count": 100,
            "advancing_ratio": 0.5714,
            "turnover_yuan": 250000000.0
        },
        "provider_trace": {
            "market_stats": {"status": "available"},
            "limit_pools": {}
        },
        "completeness": {}
    });
    let view = snapshot_view(&payload.to_string()).unwrap();
    assert_eq!(view.quality_status, "partial");
    assert!(view.metrics["advancing_count"].is_null());
    assert!(view.metrics["turnover_yuan"].is_null());
    assert_eq!(
        view.provider_trace["market_stats"]["status"],
        "freshness_unverified"
    );
}

#[test]
fn strict_narrative_parser_accepts_one_object_and_rejects_adversarial_containers() {
    let good = r#"{"analysis":"连板梯队保持完整，市场短线情绪偏暖。","next_day_watch":"关注 1 进 2 晋级率能否继续修复。","risk_notes":"炸板率若抬升需警惕情绪退潮。"}"#;
    let fields = extract_narrative_fields(Some(good));
    assert_eq!(
        fields.analysis.as_deref(),
        Some("连板梯队保持完整，市场短线情绪偏暖。")
    );
    assert_eq!(
        fields.next_day_watch.as_deref(),
        Some("关注 1 进 2 晋级率能否继续修复。")
    );
    assert_eq!(
        fields.risk_notes.as_deref(),
        Some("炸板率若抬升需警惕情绪退潮。")
    );

    let cases = [
        (format!("```json\n[{good}, {good}]\n```"), false),
        (format!("{good}\n{good}"), false),
        (format!("{good} and {good}"), false),
        (format!("{good}]\n"), false),
        (format!("{good}\nNote: use {{curly}} braces."), true),
        (format!("Here is the narrative:\n{good}"), true),
        (format!("```json\n{good}\n```"), true),
        ("42".into(), false),
        (String::new(), false),
    ];
    for (text, accepted) in cases {
        let fields = extract_narrative_fields(Some(&text));
        assert_eq!(fields.analysis.is_some(), accepted, "case: {text}");
    }
    let partial = extract_narrative_fields(Some(r#"{"next_day_watch":"watch"}"#));
    assert!(partial.analysis.is_none());
    assert_eq!(partial.next_day_watch.as_deref(), Some("watch"));
    assert!(partial.risk_notes.is_none());
}

#[test]
fn invalid_sentiment_payload_is_rejected_explicitly() {
    let err = snapshot_view("not-json").unwrap_err();
    assert!(matches!(
        err,
        analysis_core::error::AnalysisError::Unavailable(_)
    ));
    let trade = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
    let err = analysis_core::sentiment::compute_snapshot(
        trade,
        NaiveDate::from_ymd_opt(2026, 11, 12).unwrap(),
        PoolSnapshot::default(),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        analysis_core::error::AnalysisError::Unavailable(_)
    ));
}

const EXAMPLE_OBJECT: &str = r#"{"analysis": "EXAMPLE (format sample)", "note": "template"}"#;
const FINAL_OBJECT: &str = r#"{"analysis": "FINAL analysis", "next_day_watch": "FINAL watch", "risk_notes": "FINAL risk"}"#;

fn fence(body: &str) -> String {
    format!("```json\n{body}\n```")
}

fn final_rows() -> (&'static str, &'static str) {
    ("FINAL watch", "FINAL risk")
}

fn check_case(name: &str, text: Option<&str>, accept: bool, prefix: &str, other: Option<(&str, &str)>) {
    let fields = extract_narrative_fields(text);
    if !accept {
        assert!(
            fields.analysis.is_none() && fields.next_day_watch.is_none() && fields.risk_notes.is_none(),
            "{name}: expected reject, got {fields:?}"
        );
        return;
    }
    assert!(
        fields.analysis.as_deref().is_some_and(|value| value.starts_with(prefix)),
        "{name}: analysis {:?} does not start with {prefix:?}",
        fields.analysis
    );
    if let Some(watch) = other.and_then(|(watch, _)| (!watch.is_empty()).then_some(watch)) {
        assert_eq!(fields.next_day_watch.as_deref(), Some(watch), "{name}");
    } else if let Some((_, risk)) = other.filter(|(watch, _)| watch.is_empty()) {
        assert_eq!(fields.next_day_watch, None, "{name}");
        assert_eq!(fields.risk_notes.as_deref(), Some(risk), "{name}");
    } else if let Some((watch, risk)) = other {
        assert_eq!(fields.next_day_watch.as_deref(), Some(watch), "{name}");
        assert_eq!(fields.risk_notes.as_deref(), Some(risk), "{name}");
    } else {
        assert_eq!(fields.next_day_watch, None, "{name}");
        assert_eq!(fields.risk_notes, None, "{name}");
    }
}

#[test]
fn narrative_parser_matches_upstream_adversarial_matrix() {
    // (name, text, accept, analysis_prefix, (next_day_watch, risk_notes) or None)
    let cases: Vec<(&str, Option<String>, bool, &str, Option<(&str, &str)>)> = vec![
        ("fenced_array_two_objects", Some(fence(&format!("[{EXAMPLE_OBJECT}, {FINAL_OBJECT}]"))), false, "", None),
        ("fenced_array_single_object", Some(fence(&format!("[{FINAL_OBJECT}]"))), false, "", None),
        ("fenced_two_objects_newline", Some(fence(&format!("{EXAMPLE_OBJECT}\n{FINAL_OBJECT}"))), false, "", None),
        ("fenced_two_objects_comma", Some(fence(&format!("{EXAMPLE_OBJECT},{FINAL_OBJECT}"))), false, "", None),
        ("bare_two_objects", Some(format!("{EXAMPLE_OBJECT}\n{FINAL_OBJECT}")), false, "", None),
        ("fenced_array_of_string_then_object", Some(fence(&format!(r#"["{EXAMPLE_OBJECT}", {FINAL_OBJECT}]"#))), false, "", None),
        ("bare_array_wrapper", Some(format!("[{EXAMPLE_OBJECT}, {FINAL_OBJECT}]")), false, "", None),
        ("two_objects_semicolon_separated", Some(format!("{EXAMPLE_OBJECT}; {FINAL_OBJECT}")), false, "", None),
        ("two_objects_fullwidth_comma", Some(format!("{EXAMPLE_OBJECT}，{FINAL_OBJECT}")), false, "", None),
        ("two_objects_fullwidth_semicolon", Some(format!("{EXAMPLE_OBJECT}；{FINAL_OBJECT}")), false, "", None),
        ("two_objects_fullwidth_enumeration", Some(format!("{EXAMPLE_OBJECT}、{FINAL_OBJECT}")), false, "", None),
        ("two_objects_fullwidth_colon", Some(format!("{EXAMPLE_OBJECT}：{FINAL_OBJECT}")), false, "", None),
        ("two_objects_fullwidth_paren", Some(format!("{EXAMPLE_OBJECT}）{FINAL_OBJECT}")), false, "", None),
        ("fenced_object_then_stray_closing_bracket", Some(fence(&format!("{FINAL_OBJECT}]"))), false, "", None),
        ("object_then_array_sibling", Some(format!("{FINAL_OBJECT} [1, 2]")), false, "", None),
        ("top_level_string_containing_object", Some(serde_json::to_string(FINAL_OBJECT).unwrap()), false, "", None),
        ("double_encoded_string_in_fence", Some(fence(&serde_json::to_string(FINAL_OBJECT).unwrap())), false, "", None),
        ("top_level_number", Some("42".into()), false, "", None),
        ("prose_with_quoted_bracket_conservative_reject", Some(format!("See \"[\" below.\n{FINAL_OBJECT}")), false, "", None),
        ("empty_string", Some(String::new()), false, "", None),
        ("none_input", None, false, "", None),
        ("two_objects_separated_by_prose", Some(format!("{EXAMPLE_OBJECT} and {FINAL_OBJECT}")), false, "", None),
        ("two_objects_separated_by_chinese_label", Some(format!("{EXAMPLE_OBJECT}\n最终答案：\n{FINAL_OBJECT}")), false, "", None),
        ("fenced_two_objects_with_label", Some(fence(&format!("{EXAMPLE_OBJECT}\n最终答案：\n{FINAL_OBJECT}"))), false, "", None),
        ("object_then_json_example_in_prose", Some(format!("{FINAL_OBJECT}\n格式示例：{{\"analysis\": \"x\"}}")), false, "", None),
        ("object_then_unbalanced_bracket_prose", Some(format!("{FINAL_OBJECT}\nSee [note")), true, "FINAL", Some(final_rows())),
        ("object_then_prose_stray_brace_then_json_array", Some(format!("{EXAMPLE_OBJECT}\nsee }} [\"FINAL analysis\"]")), false, "", None),
        ("object_then_non_json_group_hiding_json", Some(format!("{EXAMPLE_OBJECT}\nformat: {{example {{\"analysis\": \"FINAL analysis\"}}}}")), false, "", None),
        ("nested_failing_groups_hiding_json", Some(format!("{EXAMPLE_OBJECT}\n{}{{\"analysis\": \"FINAL analysis\"}}{}", "{".repeat(7), "}".repeat(7))), false, "", None),
        ("stray_closer_then_json_array", Some(format!("{EXAMPLE_OBJECT}\n] [\"x\"]")), false, "", None),
        ("prose_brace_before_object_conservative_reject", Some(format!("\"Output must start with {{\n{FINAL_OBJECT}")), false, "", None),
        ("object_then_trailing_json_scalar", Some(format!("{FINAL_OBJECT} 42")), true, "FINAL", Some(final_rows())),
        ("object_then_trailing_json_bool_and_string", Some(format!("{FINAL_OBJECT} true \"x\"")), true, "FINAL", Some(final_rows())),
        ("decoy_fence_last_without_narrative_keys", Some(format!("{}\n{}", fence(FINAL_OBJECT), fence("{\"example\": 1}"))), true, "FINAL", Some(final_rows())),
        ("bare_object_then_prose_braces", Some(format!("{FINAL_OBJECT}\nNote: use {{curly}} braces.")), true, "FINAL", Some(final_rows())),
        ("fenced_object_then_prose_braces", Some(fence(&format!("{FINAL_OBJECT}\nNote: {{curly}}"))), true, "FINAL", Some(final_rows())),
        ("object_in_fullwidth_parens", Some(format!("（{FINAL_OBJECT}）")), true, "FINAL", Some(final_rows())),
        ("nested_object_field", Some(fence("{\"analysis\": \"FINAL analysis\", \"meta\": {\"x\": 1}}")), true, "FINAL", None),
        ("braces_inside_string_values", Some(fence("{\"analysis\": \"use {x} and } here\", \"risk_notes\": \"r\"}")), true, "use {x", Some(("", "r"))),
        ("unclosed_fence", Some(format!("```json\n{FINAL_OBJECT}\n")), true, "FINAL", Some(final_rows())),
        ("leading_example_fence_then_real_fence", Some(format!("{}\n---\n{}", fence(EXAMPLE_OBJECT), fence(FINAL_OBJECT))), true, "FINAL", Some(final_rows())),
        ("decoy_fence_without_narrative_keys", Some(format!("{}\n{}", fence("{\"example\": 1}"), fence(FINAL_OBJECT))), true, "FINAL", Some(final_rows())),
        ("partial_fields_object", Some(fence("{\"analysis\": \"only analysis\"}")), true, "only", None),
        ("valid_fenced_single_object", Some(fence(FINAL_OBJECT)), true, "FINAL", Some(final_rows())),
        ("good_fence_then_array_fence", Some(format!("{}\n{}", fence(FINAL_OBJECT), fence(&format!("[{EXAMPLE_OBJECT}]")))), true, "FINAL", Some(final_rows())),
        ("prose_then_bare_object", Some(format!("Here is the narrative:\n{FINAL_OBJECT}")), true, "FINAL", Some(final_rows())),
        ("object_then_trailing_comma_prose", Some(format!("{FINAL_OBJECT}, done.")), true, "FINAL", Some(final_rows())),
        ("object_then_fullwidth_stop", Some(format!("{FINAL_OBJECT}。")), true, "FINAL", Some(final_rows())),
        ("bot_prose_then_array_with_closing_bracket_in_string", Some("输出如下：\n[\"区间上界 100%]\", {\"analysis\":\"EXAMPLE\"}, \"仅为格式示例\"]".into()), false, "", None),
        ("fenced_prose_then_array_with_closing_bracket_in_string", Some(fence("输出如下：\n[\"区间上界 100%]\", {\"analysis\":\"EXAMPLE\"}, \"仅为格式示例\"]")), false, "", None),
        ("dropped_array_opener_stray_closer_after_object", Some(format!("\"a\", {EXAMPLE_OBJECT}, \"x\"]")), false, "", None),
        ("prose_closing_bracket_after_object", Some(format!("{FINAL_OBJECT}\nSee note]")), false, "", None),
        ("object_inside_json_string_unescaped_inner_quotes", Some("输出：\"{\"analysis\": \"EXAMPLE\"}\"".into()), false, "", None),
        ("prose_odd_ascii_quote_before_object_conservative_reject", Some(format!("He said 5\" screen:\n{FINAL_OBJECT}")), false, "", None),
        ("prose_brackets_before_object_conservative_reject", Some(format!("See [Note] below.\n{FINAL_OBJECT}")), false, "", None),
        ("prose_quotes_before_object", Some(format!("字段 \"analysis\" 如下：\n{FINAL_OBJECT}")), true, "FINAL", Some(final_rows())),
        ("prose_stray_closer_before_object", Some(format!("参考 ] 记号：\n{FINAL_OBJECT}")), true, "FINAL", Some(final_rows())),
        ("prose_json_string_with_escaped_quote_before_object", Some(format!("\"a \\\" b\" then:\n{FINAL_OBJECT}")), true, "FINAL", Some(final_rows())),
        ("single_quoted_wrapper", Some("输出：'{\"analysis\": \"FINAL analysis\"}'".into()), true, "FINAL", None),
    ];
    let _ = FINAL_OBJECT;
    for (name, text, accept, prefix, other) in cases {
        check_case(name, text.as_deref(), accept, prefix, other);
    }
}

#[test]
fn narrative_parser_scrubs_lone_surrogate_escapes() {
    let poisoned = r#"{"analysis":"情绪\ud800偏暖。","next_day_watch":"关注晋级率。"}"#;
    let fields = extract_narrative_fields(Some(poisoned));
    assert_eq!(fields.analysis.as_deref(), Some("情绪偏暖。"));
    assert_eq!(fields.next_day_watch.as_deref(), Some("关注晋级率。"));
    assert!(fields.risk_notes.is_none());

    // Paired surrogate escapes (emoji) survive.
    let emoji = r#"{"analysis":"情绪\ud83d\udcaa偏暖"}"#;
    let fields = extract_narrative_fields(Some(emoji));
    assert_eq!(fields.analysis.as_deref(), Some("情绪💪偏暖"));
}

#[test]
fn report_builder_cleans_echoed_prefixes_without_touching_native_numbers() {
    let raw_result = json!({
        "operation_advice": "买入",
        "sentiment_score": 82,
        "action": "buy",
        "dashboard": {
            "core_conclusion": {
                "position_advice": {
                    "no_position": "建议仓位：回踩 MA5 分批建仓 30%",
                    "has_position": "继续持有，跌破 MA20 减仓"
                }
            },
            "battle_plan": {
                "sniper_points": {
                    "ideal_buy": "理想买入点：23.30元（回踩MA5支撑）",
                    "secondary_buy": "次优买入点：22.80元（MA10附近）",
                    "stop_loss": "止损位：—",
                    "take_profit": "Target: $30.00"
                },
                "position_strategy": {
                    "suggested_position": "Position Size: 30%-40%"
                }
            }
        }
    });
    let report_data = json!({
        "meta": {"query_id": "q-clean-1", "stock_code": "600519", "report_language": "zh"},
        "summary": {"operation_advice": "买入", "sentiment_score": 82},
        "strategy": {
            "ideal_buy": "理想买入点：23.30元（回踩MA5支撑）",
            "secondary_buy": "Secondary Entry: 22.80元",
            "stop_loss": "止损位：N/A",
            "take_profit": "目标位：28.50元（前高压力）"
        },
        "details": {"raw_result": raw_result},
        "structured_report": {
            "position_advice": "建议仓位：30%",
            "sniper_points": {"ideal_buy": "理想买入点：23.30元"}
        }
    });
    let report = build_analysis_report(&report_data, "q-clean-1", "600519", Some("贵州茅台"), None, None, None);
    let strategy = report.strategy.unwrap();
    assert_eq!(strategy.ideal_buy.as_deref(), Some("23.30元（回踩MA5支撑）"));
    assert_eq!(strategy.secondary_buy.as_deref(), Some("22.80元"));
    assert_eq!(strategy.stop_loss, None);
    assert_eq!(strategy.take_profit.as_deref(), Some("28.50元（前高压力）"));

    let details = report.details.as_ref().unwrap();
    let cleaned_dash = details["raw_result"]["dashboard"].clone();
    assert_eq!(
        cleaned_dash["battle_plan"]["sniper_points"],
        json!({
            "ideal_buy": "23.30元（回踩MA5支撑）",
            "secondary_buy": "22.80元（MA10附近）",
            "stop_loss": null,
            "take_profit": "$30.00"
        })
    );
    assert_eq!(
        cleaned_dash["battle_plan"]["position_strategy"]["suggested_position"],
        "30%-40%"
    );
    assert_eq!(
        cleaned_dash["core_conclusion"]["position_advice"]["no_position"],
        "回踩 MA5 分批建仓 30%"
    );
    let structured = report.structured_report.unwrap();
    assert_eq!(structured["position_advice"], "30%");
    assert_eq!(structured["sniper_points"]["ideal_buy"], "23.30元");
    // Caller input dicts must remain untouched.
    assert_eq!(
        raw_result["dashboard"]["battle_plan"]["sniper_points"]["ideal_buy"],
        "理想买入点：23.30元（回踩MA5支撑）"
    );

    // Native numeric sniper points survive in raw_result/structured_report.
    let numeric_raw = json!({
        "dashboard": {"battle_plan": {"sniper_points": {
            "ideal_buy": 23.3, "secondary_buy": 0, "stop_loss": "止损位：21.00元", "take_profit": 28
        }}}
    });
    let numeric_data = json!({
        "meta": {"query_id": "q-num-1", "stock_code": "600519", "report_language": "zh"},
        "summary": {"operation_advice": "买入", "sentiment_score": 80},
        "strategy": {"ideal_buy": 23.3, "secondary_buy": 0, "stop_loss": "止损位：21.00元", "take_profit": 28},
        "details": {"raw_result": numeric_raw},
        "structured_report": {"sniper_points": {"ideal_buy": 23.3, "secondary_buy": 0, "stop_loss": "止损位：21.00元"}}
    });
    let report = build_analysis_report(&numeric_data, "q-num-1", "600519", None, None, None, None);
    let strategy = report.strategy.unwrap();
    assert_eq!(strategy.ideal_buy.as_deref(), Some("23.3"));
    assert_eq!(strategy.secondary_buy.as_deref(), Some("0"));
    assert_eq!(strategy.stop_loss.as_deref(), Some("21.00元"));
    assert_eq!(strategy.take_profit.as_deref(), Some("28"));
    let details = report.details.unwrap();
    assert_eq!(details["raw_result"]["dashboard"]["battle_plan"]["sniper_points"]["ideal_buy"], json!(23.3));
    assert_eq!(details["raw_result"]["dashboard"]["battle_plan"]["sniper_points"]["secondary_buy"], json!(0));
    assert_eq!(details["raw_result"]["dashboard"]["battle_plan"]["sniper_points"]["take_profit"], json!(28));
    let structured = report.structured_report.unwrap();
    assert_eq!(structured["sniper_points"]["ideal_buy"], json!(23.3));
    assert_eq!(structured["sniper_points"]["secondary_buy"], json!(0));
}

#[test]
fn consensus_projection_matches_upstream_degradation_rules() {
    use analysis_core::report::{extract_strategy_consensus, project_consensus_summary};

    let item = |signal: &str| json!({"skill_id": "s", "signal": signal, "invalid_signal": false});
    let payload = json!({
        "conflict_count": 1,
        "conflict_severity": "medium",
        "supporting_skills": [item("buy"), item("strong_buy")],
        "opposing_skills": [item("sell"), item("hold")],
        "consensus_level": "medium",
        "summary_params": {"opinion_count": 4}
    });
    assert_eq!(
        project_consensus_summary(Some(&payload)).unwrap(),
        json!({
            "bull_count": 2, "bear_count": 1, "neutral_count": 1, "total_count": 4,
            "consensus_level": "medium", "conflict_count": 1, "conflict_severity": "medium"
        })
    );

    // Malformed payloads return None.
    for bad in [json!(null), json!("not-a-dict"), json!({}), json!({"supporting_skills": "oops"})] {
        assert!(project_consensus_summary(Some(&bad)).is_none(), "{bad}");
    }
    // No valid opinions -> None.
    assert!(project_consensus_summary(Some(&json!({"supporting_skills": [], "opposing_skills": []}))).is_none());
    // Malformed items + aliases + invalid_signal.
    let aliases = json!({
        "supporting_skills": [
            "garbage-entry",
            {"skill_id": "a", "signal": "STRONG_BUY"},
            {"skill_id": "b", "signal": "hold", "invalid_signal": true}
        ],
        "opposing_skills": [
            {"skill_id": "c", "signal": "unknown_signal"},
            {"skill_id": "d"}
        ],
        "consensus_level": "high",
        "conflict_count": 0,
        "conflict_severity": "none"
    });
    let projected = project_consensus_summary(Some(&aliases)).unwrap();
    assert_eq!(projected["bull_count"], 1);
    assert_eq!(projected["bear_count"], 0);
    assert_eq!(projected["neutral_count"], 0);
    assert_eq!(projected["total_count"], 1);
    assert_eq!(projected["consensus_level"], "insufficient");

    // Unknown enums degrade; filtered count mismatch degrades aggregates.
    let unknown = json!({
        "supporting_skills": [item("buy")],
        "opposing_skills": [],
        "consensus_level": "pretty-high",
        "conflict_count": 3,
        "conflict_severity": "extreme"
    });
    let projected = project_consensus_summary(Some(&unknown)).unwrap();
    assert_eq!(projected["consensus_level"], "unknown");
    assert_eq!(projected["conflict_severity"], "unknown");
    assert_eq!(projected["conflict_count"], 3);

    let mismatch = json!({
        "supporting_skills": [item("buy"), item("strong_buy")],
        "opposing_skills": [item("sell"), item("hold")],
        "consensus_level": "medium",
        "conflict_severity": "medium",
        "conflict_count": 1,
        "summary_params": {"opinion_count": 5}
    });
    let projected = project_consensus_summary(Some(&mismatch)).unwrap();
    assert_eq!(projected["total_count"], 4);
    assert_eq!(projected["consensus_level"], "unknown");
    assert_eq!(projected["conflict_severity"], "unknown");

    // Single valid opinion -> insufficient.
    let single = json!({
        "supporting_skills": [item("buy")],
        "opposing_skills": [],
        "consensus_level": "high",
        "conflict_count": 0,
        "conflict_severity": "none",
        "summary_params": {"opinion_count": 1}
    });
    assert_eq!(
        project_consensus_summary(Some(&single)).unwrap()["consensus_level"],
        "insufficient"
    );

    // Unhashable/nonfinite values degrade safely.
    let nonfinite = json!({
        "supporting_skills": [item("buy")],
        "opposing_skills": [],
        "consensus_level": ["high"],
        "conflict_severity": {"severity": "high"},
        "conflict_count": "many"
    });
    let projected = project_consensus_summary(Some(&nonfinite)).unwrap();
    assert_eq!(projected["consensus_level"], "unknown");
    assert_eq!(projected["conflict_severity"], "unknown");
    assert_eq!(projected["conflict_count"], 0);

    // Missing conflict fields fall back to 0 + none.
    let defaults = json!({
        "supporting_skills": [item("buy")],
        "opposing_skills": [item("sell")],
        "consensus_level": "low"
    });
    let projected = project_consensus_summary(Some(&defaults)).unwrap();
    assert_eq!(projected["conflict_count"], 0);
    assert_eq!(projected["conflict_severity"], "none");

    // extract_strategy_consensus is fail-open.
    assert!(extract_strategy_consensus(None).is_none());
    assert!(extract_strategy_consensus(Some(&json!("bad"))).is_none());
    assert!(extract_strategy_consensus(Some(&json!({"dashboard": null}))).is_none());
    assert!(extract_strategy_consensus(Some(&json!({"dashboard": {"strategy_synthesis": null}}))).is_none());
    let raw = json!({"dashboard": {"strategy_synthesis": payload}});
    assert_eq!(
        extract_strategy_consensus(Some(&raw)).unwrap()["total_count"],
        4
    );
}
