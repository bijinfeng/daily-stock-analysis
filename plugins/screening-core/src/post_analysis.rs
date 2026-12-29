//! Optional L3 post-ranking analyzers.
//!
//! Only the deterministic local `scorecard` analyzer lives in the core. The
//! remote `dsa` and `external_http` analyzers are provider ports supplied by
//! later plugins; this phase exposes those as trait hooks so the pipeline can
//! still run without any external service.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::models::Pick;
use crate::normalize::{py_round, unique_strings};

pub const SUPPORTED_POST_ANALYZERS: [&str; 3] = ["dsa", "scorecard", "external_http"];

#[derive(Debug, Clone)]
pub struct ScorecardProfile {
    pub value_quality_value_min: f64,
    pub value_quality_stability_min: f64,
    pub value_quality_bonus: f64,
    pub capital_confirmed_momentum_min: f64,
    pub capital_confirmed_activity_min: f64,
    pub capital_confirmed_bonus: f64,
    pub controlled_reversal_min: f64,
    pub controlled_reversal_bonus: f64,
    pub hot_money_activity_min: f64,
    pub hot_money_stability_max: f64,
    pub hot_money_penalty: f64,
    pub volume_spike_ratio: f64,
    pub volume_spike_penalty: f64,
    pub high_llm_confidence: f64,
    pub high_llm_confidence_bonus: f64,
    pub low_llm_confidence: f64,
    pub low_llm_confidence_penalty: f64,
    pub catalyst_bonus: f64,
    pub catalyst_bonus_cap: f64,
    pub llm_risk_penalty: f64,
    pub llm_risk_penalty_cap: f64,
    pub score_delta_cap: f64,
}

impl Default for ScorecardProfile {
    fn default() -> Self {
        Self {
            value_quality_value_min: 75.0,
            value_quality_stability_min: 65.0,
            value_quality_bonus: 2.4,
            capital_confirmed_momentum_min: 72.0,
            capital_confirmed_activity_min: 65.0,
            capital_confirmed_bonus: 1.8,
            controlled_reversal_min: 75.0,
            controlled_reversal_bonus: 1.2,
            hot_money_activity_min: 90.0,
            hot_money_stability_max: 45.0,
            hot_money_penalty: 2.5,
            volume_spike_ratio: 5.0,
            volume_spike_penalty: 1.2,
            high_llm_confidence: 0.75,
            high_llm_confidence_bonus: 0.8,
            low_llm_confidence: 0.40,
            low_llm_confidence_penalty: 1.0,
            catalyst_bonus: 0.5,
            catalyst_bonus_cap: 1.5,
            llm_risk_penalty: 0.8,
            llm_risk_penalty_cap: 2.4,
            score_delta_cap: 8.0,
        }
    }
}

impl ScorecardProfile {
    pub fn from_map(profile: Option<&Map<String, Value>>) -> Self {
        let mut out = ScorecardProfile::default();
        let Some(map) = profile else {
            return out;
        };
        let mut set = |key: &str, slot: &mut f64| {
            if let Some(value) = map.get(key).and_then(Value::as_f64) {
                *slot = value;
            }
        };
        set("value_quality_value_min", &mut out.value_quality_value_min);
        set(
            "value_quality_stability_min",
            &mut out.value_quality_stability_min,
        );
        set("value_quality_bonus", &mut out.value_quality_bonus);
        set(
            "capital_confirmed_momentum_min",
            &mut out.capital_confirmed_momentum_min,
        );
        set(
            "capital_confirmed_activity_min",
            &mut out.capital_confirmed_activity_min,
        );
        set(
            "capital_confirmed_bonus",
            &mut out.capital_confirmed_bonus,
        );
        set(
            "controlled_reversal_min",
            &mut out.controlled_reversal_min,
        );
        set(
            "controlled_reversal_bonus",
            &mut out.controlled_reversal_bonus,
        );
        set("hot_money_activity_min", &mut out.hot_money_activity_min);
        set(
            "hot_money_stability_max",
            &mut out.hot_money_stability_max,
        );
        set("hot_money_penalty", &mut out.hot_money_penalty);
        set("volume_spike_ratio", &mut out.volume_spike_ratio);
        set("volume_spike_penalty", &mut out.volume_spike_penalty);
        set("high_llm_confidence", &mut out.high_llm_confidence);
        set(
            "high_llm_confidence_bonus",
            &mut out.high_llm_confidence_bonus,
        );
        set("low_llm_confidence", &mut out.low_llm_confidence);
        set(
            "low_llm_confidence_penalty",
            &mut out.low_llm_confidence_penalty,
        );
        set("catalyst_bonus", &mut out.catalyst_bonus);
        set("catalyst_bonus_cap", &mut out.catalyst_bonus_cap);
        set("llm_risk_penalty", &mut out.llm_risk_penalty);
        set("llm_risk_penalty_cap", &mut out.llm_risk_penalty_cap);
        set("score_delta_cap", &mut out.score_delta_cap);
        out
    }
}

/// Normalize comma-separated/repeated analyzer names.
///
/// Unknown names produce `Err` like upstream.
pub fn normalize_post_analyzers(analyzers: &[String]) -> Result<Vec<String>, String> {
    let mut result: Vec<String> = Vec::new();
    for raw in analyzers {
        for item in raw.split(',') {
            let name = item.trim().to_lowercase();
            if name.is_empty() || result.iter().any(|existing| existing == &name) {
                continue;
            }
            if !SUPPORTED_POST_ANALYZERS.contains(&name.as_str()) {
                return Err(format!(
                    "Unknown post analyzer '{name}'. Supported: dsa, external_http, scorecard"
                ));
            }
            result.push(name);
        }
    }
    Ok(result)
}

/// Compute the local scorecard delta for one pick.
///
/// Returns `(delta, flags, tags, summary)`.
pub fn scorecard_delta(
    pick: &Pick,
    profile: &ScorecardProfile,
) -> (f64, Vec<String>, Vec<String>, String) {
    let factor = |name: &str| pick.factor_scores.get(name).unwrap_or(50.0);
    let value = factor("value");
    let stability = factor("stability");
    let momentum = factor("momentum");
    let activity = factor("activity");
    let reversal = factor("reversal");

    let mut delta = 0.0f64;
    let mut flags: Vec<String> = Vec::new();
    let mut tags: Vec<String> = Vec::new();

    if value >= profile.value_quality_value_min
        && stability >= profile.value_quality_stability_min
    {
        delta += profile.value_quality_bonus;
        tags.push("value_quality".into());
    }
    if momentum >= profile.capital_confirmed_momentum_min
        && activity >= profile.capital_confirmed_activity_min
    {
        delta += profile.capital_confirmed_bonus;
        tags.push("capital_confirmed".into());
    }
    if reversal >= profile.controlled_reversal_min && pick.change_pct < 0.0 {
        delta += profile.controlled_reversal_bonus;
        tags.push("controlled_reversal".into());
    }
    if activity >= profile.hot_money_activity_min && stability < profile.hot_money_stability_max {
        delta -= profile.hot_money_penalty;
        flags.push("hot_money_instability".into());
    }
    if let Some(volume_ratio) = pick.volume_ratio {
        if volume_ratio >= profile.volume_spike_ratio {
            delta -= profile.volume_spike_penalty;
            flags.push("volume_spike".into());
        }
    }
    if let Some(confidence) = pick.llm_confidence {
        if confidence >= profile.high_llm_confidence {
            delta += profile.high_llm_confidence_bonus;
        } else if confidence < profile.low_llm_confidence {
            delta -= profile.low_llm_confidence_penalty;
            flags.push("low_llm_confidence".into());
        }
    }
    if !pick.llm_catalysts.is_empty() {
        delta += ((pick.llm_catalysts.len() as f64) * profile.catalyst_bonus)
            .min(profile.catalyst_bonus_cap);
    }
    if !pick.llm_risks.is_empty() {
        delta -= ((pick.llm_risks.len() as f64) * profile.llm_risk_penalty)
            .min(profile.llm_risk_penalty_cap);
        flags.extend(pick.llm_risks.iter().cloned());
    }
    let cap = profile.score_delta_cap.max(0.0);
    let delta = py_round(delta.min(cap).max(-cap), 4);
    let tag_text = if tags.is_empty() {
        "未发现额外加分项".to_owned()
    } else {
        tags.join("、")
    };
    let mut summary = format!("本地后置评分: {tag_text}");
    if !flags.is_empty() {
        summary.push_str(&format!("；风险: {}", flags.iter().take(3).cloned().collect::<Vec<_>>().join("、")));
    }
    (
        delta,
        unique_strings(flags),
        unique_strings(tags),
        summary,
    )
}

fn record_post_result(
    pick: &mut Pick,
    analyzer: &str,
    status: &str,
    summary: &str,
    score_delta: f64,
    risk_flags: &[String],
    tags: &[String],
) {
    pick.post_analysis_status
        .insert(analyzer.to_owned(), status.to_owned());
    pick.post_analysis_summaries
        .insert(analyzer.to_owned(), summary.to_owned());
    pick.post_analysis_score_deltas
        .insert(analyzer.to_owned(), py_round(score_delta, 4));
    if !risk_flags.is_empty() {
        let mut merged = pick.risk_flags.clone();
        merged.extend(risk_flags.iter().cloned());
        pick.risk_flags = unique_strings(merged);
    }
    if !tags.is_empty() {
        let mut merged = pick.post_analysis_tags.clone();
        merged.extend(tags.iter().cloned());
        pick.post_analysis_tags = unique_strings(merged);
    }
}

/// Run the deterministic local scorecard across the whole shortlisted pool.
pub fn run_scorecard(
    picks: &mut [Pick],
    profile: Option<&Map<String, Value>>,
) -> Vec<String> {
    let profile = ScorecardProfile::from_map(profile);
    for pick in picks.iter_mut() {
        let (delta, flags, tags, summary) = scorecard_delta(pick, &profile);
        pick.final_score = py_round(pick.final_score + delta, 4);
        let mut merged = pick.risk_flags.clone();
        merged.extend(flags.iter().cloned());
        pick.risk_flags = unique_strings(merged);
        record_post_result(
            pick,
            "scorecard",
            "completed",
            &summary,
            delta,
            &flags,
            &tags,
        );
    }
    Vec::new()
}

/// Re-rank by `final_score` descending (stable) and renumber.
pub fn rerank(picks: &mut [Pick]) {
    picks.sort_by(|a, b| {
        b.final_score
            .partial_cmp(&a.final_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (index, pick) in picks.iter_mut().enumerate() {
        pick.rank = index as i64 + 1;
    }
}

/// Build the default status maps for a pick that bypassed L3 analyzers.
pub fn blank_status() -> BTreeMap<String, String> {
    BTreeMap::new()
}
