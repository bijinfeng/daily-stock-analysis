//! Reassessment of a persisted analysis report snapshot into a decision signal
//! (preview or persist), mirroring `decision_signal_reassess_service.py`.

use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::models::*;
use crate::policy::*;
use crate::service::{normalize_decision_profile_filter, ProfileFilter, SignalService};

#[derive(Debug, Clone)]
struct HistoryRow {
    id: i64,
    code: String,
    name: Option<String>,
    report_type: Option<String>,
    sentiment_score: Option<i64>,
    operation_advice: Option<String>,
    analysis_summary: Option<String>,
    raw_result: Option<String>,
    context_snapshot: Option<String>,
    ideal_buy: Option<f64>,
    secondary_buy: Option<f64>,
    stop_loss: Option<f64>,
    take_profit: Option<f64>,
    created_at: Option<String>,
}

pub fn reassess(
    db: &std::sync::Arc<dsa_service_storage::Database>,
    input: &ReassessInput,
) -> Result<ReassessResponse> {
    let profile = match normalize_decision_profile_filter(&input.decision_profile)? {
        ProfileFilter::Profile(name) => name,
        _ => {
            return Err(DecisionSignalError::Validation(
                "decision_profile must be one of: conservative, balanced, aggressive".into(),
            ))
        }
    };
    let record = load_history(db, input.source_report_id)?.ok_or_else(|| {
        DecisionSignalError::SourceReportNotFound(format!(
            "source report not found: {}",
            input.source_report_id
        ))
    })?;
    if record
        .report_type
        .as_deref()
        .map(|t| t.trim().eq_ignore_ascii_case("market_review"))
        .unwrap_or(false)
    {
        return Err(DecisionSignalError::UnsupportedReportType(
            "source report is not a stock analysis report".into(),
        ));
    }
    let raw_result: Value = record
        .raw_result
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_else(|| Value::Object(Map::new()));
    let context_snapshot: Value = record
        .context_snapshot
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_else(|| Value::Object(Map::new()));

    let code = record.code.trim();
    let market = infer_market(code).ok_or_else(|| {
        DecisionSignalError::UnsupportedReportSnapshot(
            "source report has no supported stock identity".into(),
        )
    })?;

    let score = effective_score(&raw_result, record.sentiment_score);
    let history_advice = record.operation_advice.as_deref().map(|s| Value::String(s.to_owned()));
    let operation_advice = first_text(&[raw_result.get("operation_advice"), history_advice.as_ref()]);
    let raw_action = normalize_decision_action(
        raw_result
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )
    .or_else(|| normalize_decision_action(operation_advice.as_deref().unwrap_or("")))
    .or_else(|| {
        raw_result
            .get("decision_type")
            .and_then(Value::as_str)
            .and_then(normalize_decision_action)
    });
    let guardrail_reason = extract_guardrail_reason(&raw_result, score, raw_action);

    let (aligned_action, _) = align_action_with_score(
        raw_action.unwrap_or(""),
        score,
        guardrail_reason.as_deref(),
    );
    if aligned_action.is_empty() || normalize_decision_action(&aligned_action).is_none() {
        return Err(DecisionSignalError::UnsupportedReportSnapshot(
            "source report has no structured decision action".into(),
        ));
    }

    let sniper = extract_sniper_points(&record, &raw_result);
    let (entry_low, entry_high) = entry_range(sniper.ideal_buy, sniper.secondary_buy);
    let market_phase = extract_market_phase(&raw_result, &context_snapshot);
    let horizon = extract_horizon(
        &raw_result,
        &context_snapshot,
        market_phase.as_deref(),
        &aligned_action,
    );
    let data_quality = match first_present(&[
        context_snapshot
            .pointer("/analysis_context_pack_overview/data_quality"),
        context_snapshot.get("data_quality"),
        raw_result.pointer("/analysis_context_pack_overview/data_quality"),
        raw_result.get("data_quality"),
    ]) {
        Some(value) => normalize_data_quality(value),
        None => DataQuality::Unknown,
    };
    let history_summary = record.analysis_summary.as_deref().map(|s| Value::String(s.to_owned()));

    let candidate = Candidate {
        action: aligned_action.to_owned(),
        score,
        confidence: confidence_from_level(raw_result.get("confidence_level")),
        horizon: Some(horizon),
        entry_low,
        entry_high,
        stop_loss: sniper.stop_loss,
        target_price: sniper.take_profit,
        invalidation: extract_invalidation(&raw_result),
        reason: first_text(&[
            raw_result.get("analysis_summary"),
            history_summary.as_ref(),
            raw_result.get("buy_reason"),
            raw_result.get("key_points"),
        ]),
        risk_summary: extract_risk_summary(&raw_result),
        watch_conditions: extract_watch_conditions(&raw_result),
        market_phase: market_phase.clone(),
    };

    let policy = apply_profile_policy(&candidate, &profile, data_quality);
    let metadata = json!({
        "decision_profile": profile,
        "profile_source": "user_selected",
        "profile_policy_version": PROFILE_POLICY_VERSION,
        "signal_generation_version": SIGNAL_GENERATION_VERSION,
        "scoring_version": SCORING_VERSION,
        "scoring_breakdown": policy.scoring_breakdown,
        "data_quality_level": data_quality.as_str(),
        "guardrail_result": policy.guardrail,
    });
    let preview_candidate = &policy.candidate;
    let preview = json!({
        "action": preview_candidate.action,
        "score": preview_candidate.score,
        "confidence": preview_candidate.confidence,
        "horizon": preview_candidate.horizon,
        "entry_low": preview_candidate.entry_low,
        "entry_high": preview_candidate.entry_high,
        "stop_loss": preview_candidate.stop_loss,
        "target_price": preview_candidate.target_price,
        "invalidation": preview_candidate.invalidation,
        "reason": preview_candidate.reason,
        "risk_summary": preview_candidate.risk_summary,
        "watch_conditions": preview_candidate.watch_conditions,
        "metadata": metadata,
    });
    let warnings: Vec<Value> = policy
        .warnings
        .iter()
        .map(|warning| serde_json::to_value(warning).unwrap_or(Value::Null))
        .collect();

    if !input.persist {
        return Ok(ReassessResponse {
            preview: Some(preview),
            item: None,
            created: false,
            persist_status: None,
            warnings,
            blocked_reason: policy.blocked_reason,
        });
    }
    if !policy.guardrail.passed {
        return Err(DecisionSignalError::GuardrailBlocked {
            blocked_reason: policy
                .blocked_reason
                .unwrap_or_else(|| "actionable_signal_blocked_by_guardrail".into()),
            warnings,
        });
    }

    let signal_input = SignalInput {
        stock_code: Some(record.code.clone()),
        stock_name: record.name.clone(),
        market: Some(market.to_owned()),
        source_type: Some("analysis".into()),
        source_report_id: Some(record.id),
        source_agent: Some("decision_profile_reassess".into()),
        trigger_source: Some("web:decision_profile_reassess".into()),
        decision_profile: Some(profile.clone()),
        market_phase: preview_candidate.market_phase.clone(),
        action: Some(preview_candidate.action.clone()),
        score: preview_candidate.score,
        confidence: preview_candidate.confidence,
        horizon: preview_candidate.horizon.clone(),
        entry_low: preview_candidate.entry_low,
        entry_high: preview_candidate.entry_high,
        stop_loss: preview_candidate.stop_loss,
        target_price: preview_candidate.target_price,
        invalidation: preview_candidate
            .invalidation
            .as_ref()
            .map(|value| Value::String(value.clone())),
        reason: preview_candidate
            .reason
            .as_ref()
            .map(|value| Value::String(value.clone())),
        risk_summary: preview_candidate
            .risk_summary
            .as_ref()
            .map(|value| Value::String(value.clone())),
        watch_conditions: preview_candidate
            .watch_conditions
            .as_ref()
            .map(|value| Value::String(value.clone())),
        metadata: Some(metadata),
        report_language: raw_result
            .get("report_language")
            .and_then(Value::as_str)
            .map(str::to_owned),
        ..Default::default()
    };
    let history_created_at = record.created_at.as_deref().and_then(parse_datetime);
    let market_phase_summary = context_snapshot
        .get("market_phase_summary")
        .cloned()
        .filter(|value| value.is_object())
        .or_else(|| {
            raw_result
                .get("market_phase_summary")
                .cloned()
                .filter(|value| value.is_object())
        });
    let signals = SignalService::new(db.clone());
    let outcome = signals.create_history_bound_signal(
        &signal_input,
        history_created_at,
        market_phase_summary,
    )?;
    let persist_status = if outcome.created {
        "created"
    } else if outcome.refreshed {
        "refreshed"
    } else {
        "existing"
    };
    Ok(ReassessResponse {
        preview: None,
        item: Some(outcome.item),
        created: outcome.created,
        persist_status: Some(persist_status.into()),
        warnings,
        blocked_reason: None,
    })
}

fn load_history(
    db: &std::sync::Arc<dsa_service_storage::Database>,
    id: i64,
) -> Result<Option<HistoryRow>> {
    let conn = db
        .connection()
        .map_err(|error| DecisionSignalError::Storage(error.to_string()))?;
    Ok(conn
        .query_row(
            "SELECT id, code, name, report_type, sentiment_score, operation_advice, analysis_summary, \
             raw_result, context_snapshot, ideal_buy, secondary_buy, stop_loss, take_profit, created_at \
             FROM analysis_history WHERE id = ?1",
            params![id],
            map_history_row,
        )
        .optional()?)
}

fn map_history_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        id: row.get(0)?,
        code: row.get(1)?,
        name: row.get(2)?,
        report_type: row.get(3)?,
        sentiment_score: row.get(4)?,
        operation_advice: row.get(5)?,
        analysis_summary: row.get(6)?,
        raw_result: row.get(7)?,
        context_snapshot: row.get(8)?,
        ideal_buy: row.get(9)?,
        secondary_buy: row.get(10)?,
        stop_loss: row.get(11)?,
        take_profit: row.get(12)?,
        created_at: row.get(13)?,
    })
}

fn first_present<'a>(values: &[Option<&'a Value>]) -> Option<&'a Value> {
    values.iter().flatten().copied().find(|value| match value {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    })
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|v| !v.is_empty()),
        Value::Number(number) => Some(number.to_string()),
        Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(value_text)
                .collect::<Vec<_>>()
                .join("；");
            (!joined.is_empty()).then_some(joined)
        }
        _ => None,
    }
}

fn first_text(values: &[Option<&Value>]) -> Option<String> {
    values
        .iter()
        .flatten()
        .find_map(|value| value_text(value))
}

fn effective_score(raw_result: &Value, history_score: Option<i64>) -> Option<i64> {
    let adjusted = raw_result
        .pointer("/dashboard/decision_score_calibration/adjusted_score")
        .and_then(score_from_value);
    adjusted.or_else(|| {
        raw_result
            .get("sentiment_score")
            .and_then(score_from_value)
            .or(history_score.filter(|score| (0..=100).contains(score)))
    })
}

fn score_from_value(value: &Value) -> Option<i64> {
    let number = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !number.is_finite() {
        return None;
    }
    let score = number as i64;
    (0..=100).contains(&score).then_some(score)
}

fn extract_guardrail_reason(raw_result: &Value, score: Option<i64>, raw_action: Option<&str>) -> Option<String> {
    if let Some(reason) = extract_decision_guardrail_reason(raw_result) {
        return Some(reason);
    }
    if score_action_conflicts_without_guardrail(score, raw_action, None) {
        let mut candidates: Vec<&Value> = raw_result
            .get("operation_advice")
            .into_iter()
            .collect();
        if action_for_score(score) == Some("buy") {
            for key in ["analysis_summary", "buy_reason", "risk_warning"] {
                if let Some(value) = raw_result.get(key) {
                    candidates.push(value);
                }
            }
        }
        for candidate in candidates {
            if let Some(text) = value_text(candidate) {
                if contains_guardrail_hint(&text) {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn confidence_from_level(value: Option<&Value>) -> Option<f64> {
    match value?.as_str()?.trim().to_ascii_lowercase().as_str() {
        "高" | "high" => Some(0.8),
        "中" | "medium" | "mid" => Some(0.6),
        "低" | "low" => Some(0.4),
        _ => None,
    }
}

#[derive(Debug, Default)]
struct SniperPoints {
    ideal_buy: Option<f64>,
    secondary_buy: Option<f64>,
    stop_loss: Option<f64>,
    take_profit: Option<f64>,
}

fn parse_price(value: Option<&Value>) -> Option<f64> {
    let raw = value?;
    let number = match raw {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().trim_start_matches(['¥', '$', '￥']).parse::<f64>().ok()?,
        _ => return None,
    };
    (number.is_finite() && number > 0.0).then_some(number)
}

fn extract_sniper_points(record: &HistoryRow, raw_result: &Value) -> SniperPoints {
    let nested = raw_result
        .pointer("/dashboard/battle_plan/sniper_points")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let pick = |name: &str, history: Option<f64>| -> Option<f64> {
        history
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| parse_price(nested.get(name)))
            .or_else(|| parse_price(raw_result.get(name)))
    };
    SniperPoints {
        ideal_buy: pick("ideal_buy", record.ideal_buy),
        secondary_buy: pick("secondary_buy", record.secondary_buy),
        stop_loss: pick("stop_loss", record.stop_loss),
        take_profit: pick("take_profit", record.take_profit),
    }
}

fn entry_range(low: Option<f64>, high: Option<f64>) -> (Option<f64>, Option<f64>) {
    match (low, high) {
        (Some(low), Some(high)) if low > high => (Some(high), Some(low)),
        _ => (low, high),
    }
}

fn nested_string(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer).and_then(value_text)
}

fn extract_market_phase(raw_result: &Value, context_snapshot: &Value) -> Option<String> {
    nested_string(context_snapshot, "/market_phase_summary/phase")
        .or_else(|| nested_string(raw_result, "/market_phase_summary/phase"))
        .or_else(|| nested_string(raw_result, "/dashboard/phase_decision/phase"))
}

fn extract_horizon(
    raw_result: &Value,
    context_snapshot: &Value,
    market_phase: Option<&str>,
    action: &str,
) -> String {
    let explicit = nested_string(raw_result, "/horizon")
        .or_else(|| nested_string(raw_result, "/holding_period"))
        .or_else(|| nested_string(raw_result, "/dashboard/phase_decision/horizon"))
        .or_else(|| nested_string(raw_result, "/dashboard/battle_plan/horizon"));
    if let Some(value) = explicit {
        if HORIZONS.contains(&value.as_str()) {
            return value;
        }
    }
    let phase = market_phase
        .map(str::to_owned)
        .or_else(|| nested_string(context_snapshot, "/market_phase_summary/phase"));
    if action == "alert" || phase.as_deref() == Some("intraday") {
        "intraday".into()
    } else {
        "3d".into()
    }
}

fn extract_invalidation(raw_result: &Value) -> Option<String> {
    nested_string(raw_result, "/invalidation")
        .or_else(|| nested_string(raw_result, "/invalid_condition"))
        .or_else(|| nested_string(raw_result, "/dashboard/phase_decision/invalidation"))
        .or_else(|| nested_string(raw_result, "/dashboard/battle_plan/invalidation"))
}

fn extract_risk_summary(raw_result: &Value) -> Option<String> {
    nested_string(raw_result, "/risk_summary")
        .or_else(|| nested_string(raw_result, "/risk_warning"))
        .or_else(|| nested_string(raw_result, "/dashboard/intelligence/risk_alerts"))
}

fn extract_watch_conditions(raw_result: &Value) -> Option<String> {
    nested_string(raw_result, "/watch_conditions")
        .or_else(|| nested_string(raw_result, "/dashboard/phase_decision/watch_conditions"))
        .or_else(|| nested_string(raw_result, "/dashboard/battle_plan/action_checklist"))
}

fn infer_market(code: &str) -> Option<&'static str> {
    let text = code.trim().to_ascii_uppercase();
    if text.is_empty() {
        return None;
    }
    if text.starts_with("HK") || text.ends_with(".HK") {
        return Some("hk");
    }
    if text.ends_with(".SH") || text.ends_with(".SZ") || text.ends_with(".BJ") {
        return Some("cn");
    }
    if text.len() == 8 && matches!(&text[..2], "SH" | "SZ" | "BJ") && text[2..].chars().all(|c| c.is_ascii_digit()) {
        return Some("cn");
    }
    if text.ends_with(".T") || text.ends_with(".JP") {
        return Some("jp");
    }
    if text.ends_with(".KS") || text.ends_with(".KQ") {
        return Some("kr");
    }
    if text.ends_with(".TW") || text.ends_with(".TWO") {
        return Some("tw");
    }
    if text.len() == 6 && text.chars().all(|c| c.is_ascii_digit()) {
        return Some("cn");
    }
    let letters = text.split('.').next().unwrap_or("");
    if (1..=5).contains(&letters.len()) && letters.chars().all(|c| c.is_ascii_uppercase()) {
        return Some("us");
    }
    None
}

#[allow(dead_code)]
fn normalize_created_at(value: Option<&str>) -> Option<DateTime<Utc>> {
    value.and_then(parse_datetime)
}

