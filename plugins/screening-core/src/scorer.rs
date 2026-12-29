//! `screen_score` calculation — port of upstream
//! `src/services/screening/scorer.py`.
//!
//! Input rows are JSON objects (the snapshot/feature rows a provider port
//! yields). Column-existence semantics match pandas: a column "exists" when at
//! least one row carries that key.

use serde_json::{Map, Value};

use crate::models::{factor_score_column, FactorScores, ScreeningConfig, FACTOR_ORDER};
use crate::normalize::{coerce_number, py_round};

const FACTOR_COUNT: usize = 9;
const F_VALUE: usize = 0;
const F_LIQUIDITY: usize = 1;
const F_MOMENTUM: usize = 2;
const F_REVERSAL: usize = 3;
const F_ACTIVITY: usize = 4;
const F_STABILITY: usize = 5;
const F_SIZE: usize = 6;
const F_THEME_HEAT: usize = 7;
const F_TOPIC_ALIGNMENT: usize = 8;

#[derive(Debug, Clone)]
pub struct ScoredRow {
    /// Rounded factor columns (`factor_*_score`), in `FACTOR_ORDER`.
    pub factor_scores: FactorScores,
    pub screen_score: f64,
}

fn has_column(rows: &[Value], column: &str) -> bool {
    rows.iter()
        .any(|row| row.as_object().is_some_and(|obj| obj.contains_key(column)))
}

fn row_object(row: &Value) -> Option<&Map<String, Value>> {
    row.as_object()
}

/// `pd.to_numeric(df[col], errors="coerce")` for one row.
fn numeric_cell(row: &Value, column: &str) -> Option<f64> {
    let object = row_object(row)?;
    object.get(column).and_then(coerce_number)
}

/// `pd.to_numeric(df[col], errors="coerce").fillna(default)`.
fn numeric_cell_or(row: &Value, column: &str, default: f64) -> f64 {
    numeric_cell(row, column).unwrap_or(default)
}

/// pandas `Series.rank(ascending=..., na_option="keep", pct=True) * 100`
/// followed by `.fillna(na_score).clip(0, 100)`.
///
/// Ties receive the average rank; `None` values receive `na_score`.
pub fn rank_score(values: &[Option<f64>], lower_is_better: bool, na_score: f64) -> Vec<f64> {
    let present: Vec<f64> = values.iter().filter_map(|v| *v).collect();
    if present.is_empty() {
        return vec![na_score; values.len()];
    }
    let n = present.len() as f64;
    let mut ranked = Vec::with_capacity(values.len());
    for value in values {
        match value {
            None => ranked.push(na_score),
            Some(v) => {
                let better = present
                    .iter()
                    .filter(|other| {
                        if lower_is_better {
                            **other > *v
                        } else {
                            **other < *v
                        }
                    })
                    .count();
                let equal = present.iter().filter(|other| **other == *v).count();
                // Average 1-based rank for ties.
                let average_rank = better as f64 + (equal as f64 + 1.0) / 2.0;
                let pct = average_rank / n * 100.0;
                ranked.push(pct.clamp(0.0, 100.0));
            }
        }
    }
    ranked
}

/// Effective weights used by the scorer (`normalized_factor_weights`).
///
/// Returns `(factor, weight)` pairs in insertion order so weighted sums match
/// Python's dict-order floating point accumulation.
pub fn normalized_factor_weights(config: &ScreeningConfig) -> Vec<(String, f64)> {
    let raw: Vec<(String, f64)> = if config.factor_weights.is_empty() {
        let tech = config.tech_weight;
        vec![
            ("value".to_owned(), (1.0 - tech) * 0.50),
            ("liquidity".to_owned(), (1.0 - tech) * 0.25),
            ("stability".to_owned(), (1.0 - tech) * 0.25),
            ("momentum".to_owned(), tech * 0.55),
            ("activity".to_owned(), tech * 0.45),
        ]
    } else {
        config.factor_weights.clone()
    };
    let mut weights: Vec<(String, f64)> = raw
        .into_iter()
        .filter(|(factor, _)| FACTOR_ORDER.contains(&factor.as_str()))
        .map(|(factor, weight)| (factor, weight.max(0.0)))
        .collect();
    let total: f64 = weights.iter().map(|(_, weight)| *weight).sum();
    if total <= 0.0 {
        weights.clear();
        return [
            ("value", 0.4),
            ("liquidity", 0.2),
            ("momentum", 0.2),
            ("activity", 0.2),
        ]
        .into_iter()
        .map(|(factor, weight)| (factor.to_owned(), weight))
        .collect();
    }
    weights
        .into_iter()
        .map(|(factor, weight)| (factor, weight / total))
        .collect()
}

#[derive(Debug, Clone)]
struct ScoringProfile {
    momentum_base: f64,
    momentum_intraday_slope: f64,
    momentum_chase_start_pct: f64,
    momentum_chase_penalty_slope: f64,
    momentum_downside_start_pct: f64,
    momentum_downside_penalty_slope: f64,
    momentum_60d_base: f64,
    momentum_60d_slope: f64,
    momentum_60d_overheat_pct: f64,
    momentum_60d_overheat_penalty_slope: f64,
    momentum_60d_breakdown_pct: f64,
    momentum_60d_breakdown_penalty_slope: f64,
    macd_bullish_bonus: f64,
    macd_bearish_penalty: f64,
    reversal_ideal_change_pct: f64,
    reversal_distance_penalty_slope: f64,
    reversal_collapse_start_pct: f64,
    reversal_collapse_penalty_slope: f64,
    reversal_chase_start_pct: f64,
    reversal_chase_penalty_slope: f64,
    rsi_oversold_bonus: f64,
    rsi_overbought_penalty: f64,
    activity_ideal_volume_ratio: f64,
    activity_volume_ratio_distance_slope: f64,
    activity_high_volume_ratio: f64,
    activity_high_volume_ratio_penalty_slope: f64,
    activity_ideal_turnover_rate: f64,
    activity_turnover_distance_slope: f64,
    activity_high_turnover_rate: f64,
    activity_high_turnover_penalty_slope: f64,
    stability_base: f64,
    stability_change_abs_penalty_slope: f64,
    stability_hot_change_pct: f64,
    stability_hot_change_penalty_slope: f64,
    stability_high_turnover_rate: f64,
    stability_high_turnover_penalty_slope: f64,
    stability_high_volume_ratio: f64,
    stability_high_volume_ratio_penalty_slope: f64,
    stability_invalid_pe_penalty: f64,
    stability_high_volatility_pct: f64,
    stability_high_volatility_penalty_slope: f64,
    stability_max_drawdown_floor_pct: f64,
    stability_drawdown_penalty_slope: f64,
    stability_high_atr_pct: f64,
    stability_high_atr_penalty_slope: f64,
    stability_low_daily_quality_score: f64,
    stability_low_daily_quality_penalty_slope: f64,
    stability_bad_daily_quality_flag_penalty: f64,
    theme_heat_unknown_score: f64,
    theme_heat_change_slope: f64,
    theme_heat_rank_bonus: f64,
    theme_heat_trend_min_observations: f64,
    theme_heat_trend_slope: f64,
    theme_heat_trend_bonus_cap: f64,
    theme_heat_cooling_penalty_slope: f64,
    theme_heat_cooling_penalty_cap: f64,
    theme_heat_persistence_min_score: f64,
    theme_heat_persistence_slope: f64,
    theme_heat_persistence_bonus_cap: f64,
    theme_heat_cooling_score_penalty_slope: f64,
    theme_heat_cooling_score_penalty_cap: f64,
    theme_heat_overheat_score: f64,
    theme_heat_overheat_penalty_slope: f64,
    topic_alignment_unknown_score: f64,
    topic_alignment_match_bonus: f64,
    topic_alignment_heat_weight: f64,
    topic_alignment_unmatched_penalty: f64,
}

impl Default for ScoringProfile {
    fn default() -> Self {
        Self {
            momentum_base: 60.0,
            momentum_intraday_slope: 5.0,
            momentum_chase_start_pct: 5.0,
            momentum_chase_penalty_slope: 10.0,
            momentum_downside_start_pct: -2.0,
            momentum_downside_penalty_slope: 3.0,
            momentum_60d_base: 55.0,
            momentum_60d_slope: 0.9,
            momentum_60d_overheat_pct: 45.0,
            momentum_60d_overheat_penalty_slope: 0.8,
            momentum_60d_breakdown_pct: -20.0,
            momentum_60d_breakdown_penalty_slope: 0.7,
            macd_bullish_bonus: 6.0,
            macd_bearish_penalty: 8.0,
            reversal_ideal_change_pct: -3.0,
            reversal_distance_penalty_slope: 13.0,
            reversal_collapse_start_pct: -8.0,
            reversal_collapse_penalty_slope: 10.0,
            reversal_chase_start_pct: 1.0,
            reversal_chase_penalty_slope: 8.0,
            rsi_oversold_bonus: 10.0,
            rsi_overbought_penalty: 14.0,
            activity_ideal_volume_ratio: 2.0,
            activity_volume_ratio_distance_slope: 15.0,
            activity_high_volume_ratio: 5.0,
            activity_high_volume_ratio_penalty_slope: 8.0,
            activity_ideal_turnover_rate: 4.0,
            activity_turnover_distance_slope: 8.0,
            activity_high_turnover_rate: 12.0,
            activity_high_turnover_penalty_slope: 5.0,
            stability_base: 78.0,
            stability_change_abs_penalty_slope: 3.0,
            stability_hot_change_pct: 7.0,
            stability_hot_change_penalty_slope: 5.0,
            stability_high_turnover_rate: 10.0,
            stability_high_turnover_penalty_slope: 2.0,
            stability_high_volume_ratio: 5.0,
            stability_high_volume_ratio_penalty_slope: 4.0,
            stability_invalid_pe_penalty: 18.0,
            stability_high_volatility_pct: 45.0,
            stability_high_volatility_penalty_slope: 0.45,
            stability_max_drawdown_floor_pct: -12.0,
            stability_drawdown_penalty_slope: 1.2,
            stability_high_atr_pct: 6.0,
            stability_high_atr_penalty_slope: 2.0,
            stability_low_daily_quality_score: 80.0,
            stability_low_daily_quality_penalty_slope: 0.35,
            stability_bad_daily_quality_flag_penalty: 8.0,
            theme_heat_unknown_score: 50.0,
            theme_heat_change_slope: 6.0,
            theme_heat_rank_bonus: 10.0,
            theme_heat_trend_min_observations: 2.0,
            theme_heat_trend_slope: 0.8,
            theme_heat_trend_bonus_cap: 10.0,
            theme_heat_cooling_penalty_slope: 0.8,
            theme_heat_cooling_penalty_cap: 12.0,
            theme_heat_persistence_min_score: 60.0,
            theme_heat_persistence_slope: 0.08,
            theme_heat_persistence_bonus_cap: 6.0,
            theme_heat_cooling_score_penalty_slope: 0.6,
            theme_heat_cooling_score_penalty_cap: 10.0,
            theme_heat_overheat_score: 88.0,
            theme_heat_overheat_penalty_slope: 0.5,
            topic_alignment_unknown_score: 50.0,
            topic_alignment_match_bonus: 25.0,
            topic_alignment_heat_weight: 0.25,
            topic_alignment_unmatched_penalty: 12.0,
        }
    }
}

impl ScoringProfile {
    fn from_config(config: &ScreeningConfig) -> Self {
        let mut profile = ScoringProfile::default();
        let get = |key: &str, slot: &mut f64| {
            if let Some(value) = config.scoring_profile.get(key).and_then(Value::as_f64) {
                *slot = value;
            }
        };
        get("momentum_base", &mut profile.momentum_base);
        get(
            "momentum_intraday_slope",
            &mut profile.momentum_intraday_slope,
        );
        get(
            "momentum_chase_start_pct",
            &mut profile.momentum_chase_start_pct,
        );
        get(
            "momentum_chase_penalty_slope",
            &mut profile.momentum_chase_penalty_slope,
        );
        get(
            "momentum_downside_start_pct",
            &mut profile.momentum_downside_start_pct,
        );
        get(
            "momentum_downside_penalty_slope",
            &mut profile.momentum_downside_penalty_slope,
        );
        get("momentum_60d_base", &mut profile.momentum_60d_base);
        get("momentum_60d_slope", &mut profile.momentum_60d_slope);
        get(
            "momentum_60d_overheat_pct",
            &mut profile.momentum_60d_overheat_pct,
        );
        get(
            "momentum_60d_overheat_penalty_slope",
            &mut profile.momentum_60d_overheat_penalty_slope,
        );
        get(
            "momentum_60d_breakdown_pct",
            &mut profile.momentum_60d_breakdown_pct,
        );
        get(
            "momentum_60d_breakdown_penalty_slope",
            &mut profile.momentum_60d_breakdown_penalty_slope,
        );
        get("macd_bullish_bonus", &mut profile.macd_bullish_bonus);
        get("macd_bearish_penalty", &mut profile.macd_bearish_penalty);
        get(
            "reversal_ideal_change_pct",
            &mut profile.reversal_ideal_change_pct,
        );
        get(
            "reversal_distance_penalty_slope",
            &mut profile.reversal_distance_penalty_slope,
        );
        get(
            "reversal_collapse_start_pct",
            &mut profile.reversal_collapse_start_pct,
        );
        get(
            "reversal_collapse_penalty_slope",
            &mut profile.reversal_collapse_penalty_slope,
        );
        get(
            "reversal_chase_start_pct",
            &mut profile.reversal_chase_start_pct,
        );
        get(
            "reversal_chase_penalty_slope",
            &mut profile.reversal_chase_penalty_slope,
        );
        get("rsi_oversold_bonus", &mut profile.rsi_oversold_bonus);
        get("rsi_overbought_penalty", &mut profile.rsi_overbought_penalty);
        get(
            "activity_ideal_volume_ratio",
            &mut profile.activity_ideal_volume_ratio,
        );
        get(
            "activity_volume_ratio_distance_slope",
            &mut profile.activity_volume_ratio_distance_slope,
        );
        get(
            "activity_high_volume_ratio",
            &mut profile.activity_high_volume_ratio,
        );
        get(
            "activity_high_volume_ratio_penalty_slope",
            &mut profile.activity_high_volume_ratio_penalty_slope,
        );
        get(
            "activity_ideal_turnover_rate",
            &mut profile.activity_ideal_turnover_rate,
        );
        get(
            "activity_turnover_distance_slope",
            &mut profile.activity_turnover_distance_slope,
        );
        get(
            "activity_high_turnover_rate",
            &mut profile.activity_high_turnover_rate,
        );
        get(
            "activity_high_turnover_penalty_slope",
            &mut profile.activity_high_turnover_penalty_slope,
        );
        get("stability_base", &mut profile.stability_base);
        get(
            "stability_change_abs_penalty_slope",
            &mut profile.stability_change_abs_penalty_slope,
        );
        get(
            "stability_hot_change_pct",
            &mut profile.stability_hot_change_pct,
        );
        get(
            "stability_hot_change_penalty_slope",
            &mut profile.stability_hot_change_penalty_slope,
        );
        get(
            "stability_high_turnover_rate",
            &mut profile.stability_high_turnover_rate,
        );
        get(
            "stability_high_turnover_penalty_slope",
            &mut profile.stability_high_turnover_penalty_slope,
        );
        get(
            "stability_high_volume_ratio",
            &mut profile.stability_high_volume_ratio,
        );
        get(
            "stability_high_volume_ratio_penalty_slope",
            &mut profile.stability_high_volume_ratio_penalty_slope,
        );
        get(
            "stability_invalid_pe_penalty",
            &mut profile.stability_invalid_pe_penalty,
        );
        get(
            "stability_high_volatility_pct",
            &mut profile.stability_high_volatility_pct,
        );
        get(
            "stability_high_volatility_penalty_slope",
            &mut profile.stability_high_volatility_penalty_slope,
        );
        get(
            "stability_max_drawdown_floor_pct",
            &mut profile.stability_max_drawdown_floor_pct,
        );
        get(
            "stability_drawdown_penalty_slope",
            &mut profile.stability_drawdown_penalty_slope,
        );
        get("stability_high_atr_pct", &mut profile.stability_high_atr_pct);
        get(
            "stability_high_atr_penalty_slope",
            &mut profile.stability_high_atr_penalty_slope,
        );
        get(
            "stability_low_daily_quality_score",
            &mut profile.stability_low_daily_quality_score,
        );
        get(
            "stability_low_daily_quality_penalty_slope",
            &mut profile.stability_low_daily_quality_penalty_slope,
        );
        get(
            "stability_bad_daily_quality_flag_penalty",
            &mut profile.stability_bad_daily_quality_flag_penalty,
        );
        get(
            "theme_heat_unknown_score",
            &mut profile.theme_heat_unknown_score,
        );
        get("theme_heat_change_slope", &mut profile.theme_heat_change_slope);
        get("theme_heat_rank_bonus", &mut profile.theme_heat_rank_bonus);
        get(
            "theme_heat_trend_min_observations",
            &mut profile.theme_heat_trend_min_observations,
        );
        get("theme_heat_trend_slope", &mut profile.theme_heat_trend_slope);
        get(
            "theme_heat_trend_bonus_cap",
            &mut profile.theme_heat_trend_bonus_cap,
        );
        get(
            "theme_heat_cooling_penalty_slope",
            &mut profile.theme_heat_cooling_penalty_slope,
        );
        get(
            "theme_heat_cooling_penalty_cap",
            &mut profile.theme_heat_cooling_penalty_cap,
        );
        get(
            "theme_heat_persistence_min_score",
            &mut profile.theme_heat_persistence_min_score,
        );
        get(
            "theme_heat_persistence_slope",
            &mut profile.theme_heat_persistence_slope,
        );
        get(
            "theme_heat_persistence_bonus_cap",
            &mut profile.theme_heat_persistence_bonus_cap,
        );
        get(
            "theme_heat_cooling_score_penalty_slope",
            &mut profile.theme_heat_cooling_score_penalty_slope,
        );
        get(
            "theme_heat_cooling_score_penalty_cap",
            &mut profile.theme_heat_cooling_score_penalty_cap,
        );
        get(
            "theme_heat_overheat_score",
            &mut profile.theme_heat_overheat_score,
        );
        get(
            "theme_heat_overheat_penalty_slope",
            &mut profile.theme_heat_overheat_penalty_slope,
        );
        get(
            "topic_alignment_unknown_score",
            &mut profile.topic_alignment_unknown_score,
        );
        get(
            "topic_alignment_match_bonus",
            &mut profile.topic_alignment_match_bonus,
        );
        get(
            "topic_alignment_heat_weight",
            &mut profile.topic_alignment_heat_weight,
        );
        get(
            "topic_alignment_unmatched_penalty",
            &mut profile.topic_alignment_unmatched_penalty,
        );
        profile
    }
}

fn value_score(rows: &[Value]) -> Vec<Option<f64>> {
    let n = rows.len();
    let mut score: Vec<f64> = vec![50.0; n];
    if has_column(rows, "pe_ratio") {
        let pe: Vec<Option<f64>> = rows
            .iter()
            .map(|row| {
                numeric_cell(row, "pe_ratio").filter(|v| *v > 0.0 && *v < 500.0)
            })
            .collect();
        let pe_score = rank_score(&pe, true, 25.0);
        for i in 0..n {
            score[i] = score[i] * 0.35 + pe_score[i] * 0.65;
        }
    }
    if has_column(rows, "pb_ratio") {
        let pb: Vec<Option<f64>> = rows
            .iter()
            .map(|row| {
                numeric_cell(row, "pb_ratio").filter(|v| *v > 0.0 && *v < 50.0)
            })
            .collect();
        let pb_score = rank_score(&pb, true, 25.0);
        for i in 0..n {
            score[i] = score[i] * 0.55 + pb_score[i] * 0.45;
        }
    }
    score
        .into_iter()
        .map(|value| Some(value.clamp(0.0, 100.0)))
        .collect()
}

fn liquidity_score(rows: &[Value]) -> Vec<Option<f64>> {
    if !has_column(rows, "amount") {
        return vec![Some(50.0); rows.len()];
    }
    let log_amount: Vec<Option<f64>> = rows
        .iter()
        .map(|row| {
            numeric_cell(row, "amount").and_then(|amount| {
                if amount > 0.0 {
                    Some(amount.max(1.0).log10())
                } else {
                    None
                }
            })
        })
        .collect();
    rank_score(&log_amount, false, 20.0)
        .into_iter()
        .map(Some)
        .collect()
}

fn momentum_score(rows: &[Value], profile: &ScoringProfile) -> Vec<Option<f64>> {
    let n = rows.len();
    let mut score: Vec<f64> = vec![50.0; n];
    if has_column(rows, "change_pct") {
        for (i, row) in rows.iter().enumerate() {
            let change = numeric_cell_or(row, "change_pct", 0.0);
            let mut intraday = profile.momentum_base + change * profile.momentum_intraday_slope;
            intraday -= (change - profile.momentum_chase_start_pct).max(0.0)
                * profile.momentum_chase_penalty_slope;
            intraday -= (-change + profile.momentum_downside_start_pct).max(0.0)
                * profile.momentum_downside_penalty_slope;
            score[i] = score[i] * 0.35 + intraday.clamp(5.0, 100.0) * 0.65;
        }
    }
    if has_column(rows, "change_60d") {
        for (i, row) in rows.iter().enumerate() {
            let change_60d = numeric_cell_or(row, "change_60d", 0.0);
            let mut trend = profile.momentum_60d_base + change_60d * profile.momentum_60d_slope;
            trend -= (change_60d - profile.momentum_60d_overheat_pct).max(0.0)
                * profile.momentum_60d_overheat_penalty_slope;
            trend -= (-change_60d + profile.momentum_60d_breakdown_pct).max(0.0)
                * profile.momentum_60d_breakdown_penalty_slope;
            score[i] = score[i] * 0.60 + trend.clamp(5.0, 100.0) * 0.40;
        }
    }
    if has_column(rows, "signal_score") {
        for (i, row) in rows.iter().enumerate() {
            let signal = numeric_cell_or(row, "signal_score", 50.0);
            score[i] = score[i] * 0.70 + signal.clamp(0.0, 100.0) * 0.30;
        }
    }
    if has_column(rows, "macd_status") {
        for (i, row) in rows.iter().enumerate() {
            let status = row
                .as_object()
                .and_then(|obj| obj.get("macd_status"))
                .map(value_as_str)
                .unwrap_or_default();
            let delta = match status.as_str() {
                "bullish" => profile.macd_bullish_bonus,
                "bearish" => -profile.macd_bearish_penalty,
                _ => 0.0,
            };
            score[i] += delta;
        }
    }
    score
        .into_iter()
        .map(|value| Some(value.clamp(5.0, 100.0)))
        .collect()
}

/// pandas `Series.astype(str)` for one scalar (used by status lookups).
fn value_as_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        Value::Number(number) => {
            if let Some(v) = number.as_f64() {
                if v.fract() == 0.0 && v.abs() < 1e15 {
                    return format!("{}", v as i64);
                }
            }
            number.to_string()
        }
        other => other.to_string(),
    }
}

fn reversal_score(rows: &[Value], profile: &ScoringProfile) -> Vec<Option<f64>> {
    let n = rows.len();
    if !has_column(rows, "change_pct") {
        return vec![Some(50.0); n];
    }
    let mut out = Vec::with_capacity(n);
    for row in rows {
        let change = numeric_cell_or(row, "change_pct", 0.0);
        let mut score =
            100.0 - (change - profile.reversal_ideal_change_pct).abs() * profile.reversal_distance_penalty_slope;
        score -= (-change + profile.reversal_collapse_start_pct).max(0.0)
            * profile.reversal_collapse_penalty_slope;
        score -= (change - profile.reversal_chase_start_pct).max(0.0)
            * profile.reversal_chase_penalty_slope;
        if has_column(rows, "rsi_status") {
            let status = row
                .as_object()
                .and_then(|obj| obj.get("rsi_status"))
                .map(value_as_str)
                .unwrap_or_default();
            score += match status.as_str() {
                "oversold" => profile.rsi_oversold_bonus,
                "overbought" => -profile.rsi_overbought_penalty,
                _ => 0.0,
            };
        }
        if has_column(rows, "change_60d") {
            let change_60d = numeric_cell_or(row, "change_60d", 0.0);
            score -= (change_60d - 35.0).max(0.0) * 0.5;
            score -= (-change_60d - 35.0).max(0.0) * 0.8;
        }
        out.push(Some(score.clamp(5.0, 100.0)));
    }
    out
}

fn activity_score(rows: &[Value], profile: &ScoringProfile) -> Vec<Option<f64>> {
    let n = rows.len();
    let mut score: Vec<f64> = vec![50.0; n];
    if has_column(rows, "volume_ratio") {
        for (i, row) in rows.iter().enumerate() {
            let volume_ratio = numeric_cell_or(row, "volume_ratio", 1.0);
            let mut vr_score = 100.0
                - (volume_ratio - profile.activity_ideal_volume_ratio).abs()
                    * profile.activity_volume_ratio_distance_slope;
            vr_score -= (volume_ratio - profile.activity_high_volume_ratio).max(0.0)
                * profile.activity_high_volume_ratio_penalty_slope;
            score[i] = score[i] * 0.45 + vr_score.clamp(5.0, 100.0) * 0.55;
        }
    }
    if has_column(rows, "turnover_rate") {
        for (i, row) in rows.iter().enumerate() {
            let turnover = numeric_cell_or(row, "turnover_rate", 0.0);
            let mut turnover_score = 100.0
                - (turnover - profile.activity_ideal_turnover_rate).abs()
                    * profile.activity_turnover_distance_slope;
            turnover_score -= (turnover - profile.activity_high_turnover_rate).max(0.0)
                * profile.activity_high_turnover_penalty_slope;
            if turnover <= 0.0 {
                turnover_score = 40.0;
            }
            score[i] = score[i] * 0.55 + turnover_score.clamp(5.0, 100.0) * 0.45;
        }
    }
    score
        .into_iter()
        .map(|value| Some(value.clamp(0.0, 100.0)))
        .collect()
}

fn stability_score(rows: &[Value], profile: &ScoringProfile) -> Vec<Option<f64>> {
    let n = rows.len();
    let mut score: Vec<f64> = vec![profile.stability_base; n];
    if has_column(rows, "change_pct") {
        for (i, row) in rows.iter().enumerate() {
            let change = numeric_cell_or(row, "change_pct", 0.0);
            score[i] -= change.abs().min(10.0) * profile.stability_change_abs_penalty_slope;
            score[i] -= (change - profile.stability_hot_change_pct).max(0.0)
                * profile.stability_hot_change_penalty_slope;
        }
    }
    if has_column(rows, "turnover_rate") {
        for (i, row) in rows.iter().enumerate() {
            let turnover = numeric_cell_or(row, "turnover_rate", 0.0);
            score[i] -= (turnover - profile.stability_high_turnover_rate).max(0.0)
                * profile.stability_high_turnover_penalty_slope;
        }
    }
    if has_column(rows, "volume_ratio") {
        for (i, row) in rows.iter().enumerate() {
            let volume_ratio = numeric_cell_or(row, "volume_ratio", 1.0);
            score[i] -= (volume_ratio - profile.stability_high_volume_ratio).max(0.0)
                * profile.stability_high_volume_ratio_penalty_slope;
        }
    }
    if has_column(rows, "pe_ratio") {
        for (i, row) in rows.iter().enumerate() {
            if let Some(pe) = numeric_cell(row, "pe_ratio") {
                if pe <= 0.0 {
                    score[i] -= profile.stability_invalid_pe_penalty;
                }
            }
            // NaN PE keeps the score (isna -> True).
        }
    }
    if has_column(rows, "signal_score") {
        for (i, row) in rows.iter().enumerate() {
            let signal = numeric_cell_or(row, "signal_score", 50.0);
            score[i] += (signal - 50.0) * 0.12;
        }
    }
    if has_column(rows, "volatility_20d_pct") {
        for (i, row) in rows.iter().enumerate() {
            let volatility = numeric_cell_or(row, "volatility_20d_pct", 0.0);
            score[i] -= (volatility - profile.stability_high_volatility_pct).max(0.0)
                * profile.stability_high_volatility_penalty_slope;
        }
    }
    if has_column(rows, "max_drawdown_20d_pct") {
        for (i, row) in rows.iter().enumerate() {
            let drawdown = numeric_cell_or(row, "max_drawdown_20d_pct", 0.0);
            score[i] -= (profile.stability_max_drawdown_floor_pct - drawdown).max(0.0)
                * profile.stability_drawdown_penalty_slope;
        }
    }
    if has_column(rows, "atr_20_pct") {
        for (i, row) in rows.iter().enumerate() {
            let atr = numeric_cell_or(row, "atr_20_pct", 0.0);
            score[i] -= (atr - profile.stability_high_atr_pct).max(0.0)
                * profile.stability_high_atr_penalty_slope;
        }
    }
    if has_column(rows, "daily_quality_score") {
        for (i, row) in rows.iter().enumerate() {
            let quality = numeric_cell_or(row, "daily_quality_score", 0.0);
            score[i] -= (profile.stability_low_daily_quality_score - quality).max(0.0)
                * profile.stability_low_daily_quality_penalty_slope;
        }
    }
    if has_column(rows, "daily_quality_flags") {
        for (i, row) in rows.iter().enumerate() {
            let flags = row
                .as_object()
                .and_then(|obj| obj.get("daily_quality_flags"))
                .map(|value| match value {
                    Value::Null => String::new(),
                    other => value_as_str(other),
                })
                .unwrap_or_default();
            let severe = ["invalid_ohlc", "non_positive_price", "negative_volume", "stale_cache"]
                .iter()
                .any(|needle| flags.contains(needle));
            if severe {
                score[i] -= profile.stability_bad_daily_quality_flag_penalty;
            }
        }
    }
    score
        .into_iter()
        .map(|value| Some(value.clamp(0.0, 100.0)))
        .collect()
}

fn size_score(rows: &[Value]) -> Vec<Option<f64>> {
    if !has_column(rows, "total_mv") {
        return vec![Some(50.0); rows.len()];
    }
    let log_mv: Vec<Option<f64>> = rows
        .iter()
        .map(|row| {
            numeric_cell(row, "total_mv")
                .and_then(|mv| (mv > 0.0).then(|| mv.max(1.0).log10()))
        })
        .collect();
    rank_score(&log_mv, false, 35.0)
        .into_iter()
        .map(Some)
        .collect()
}

fn theme_heat_score(rows: &[Value], profile: &ScoringProfile) -> Vec<Option<f64>> {
    let n = rows.len();
    let base = profile.theme_heat_unknown_score;
    let mut score: Vec<f64>;
    if has_column(rows, "board_heat_score") {
        score = rows
            .iter()
            .map(|row| numeric_cell(row, "board_heat_score").unwrap_or(base))
            .collect();
    } else if has_column(rows, "industry_heat_score") || has_column(rows, "concept_heat_score") {
        score = rows
            .iter()
            .map(|row| {
                let industry = numeric_cell(row, "industry_heat_score");
                let concept = numeric_cell(row, "concept_heat_score");
                match (industry, concept) {
                    (Some(a), Some(b)) => a.max(b),
                    (Some(a), None) => a,
                    (None, Some(b)) => b,
                    (None, None) => base,
                }
            })
            .collect();
    } else if has_column(rows, "industry_change_pct") {
        let has_rank = has_column(rows, "industry_rank");
        score = Vec::with_capacity(n);
        for row in rows {
            let change = numeric_cell_or(row, "industry_change_pct", 0.0);
            let mut value = base + change * profile.theme_heat_change_slope;
            if has_rank {
                if let Some(rank) = numeric_cell(row, "industry_rank") {
                    let clipped = rank.clamp(1.0, 10.0);
                    value += (profile.theme_heat_rank_bonus - clipped).max(0.0);
                }
            }
            score.push(value);
        }
    } else {
        return vec![Some(base.clamp(0.0, 100.0)); n];
    }

    if has_column(rows, "board_heat_trend_score") {
        let has_observations = has_column(rows, "board_heat_observations");
        for (i, row) in rows.iter().enumerate() {
            let trend = numeric_cell_or(row, "board_heat_trend_score", 0.0);
            let observations = if has_observations {
                numeric_cell_or(row, "board_heat_observations", 0.0)
            } else {
                profile.theme_heat_trend_min_observations
            };
            if observations >= profile.theme_heat_trend_min_observations {
                let trend_bonus =
                    (trend.max(0.0) * profile.theme_heat_trend_slope).min(profile.theme_heat_trend_bonus_cap);
                let cooling_penalty = ((-trend).max(0.0) * profile.theme_heat_cooling_penalty_slope)
                    .min(profile.theme_heat_cooling_penalty_cap);
                score[i] += trend_bonus - cooling_penalty;
            }
        }
    }
    if has_column(rows, "board_heat_persistence_score") {
        for (i, row) in rows.iter().enumerate() {
            let persistence = numeric_cell_or(row, "board_heat_persistence_score", 0.0);
            let persistence_bonus = ((persistence - profile.theme_heat_persistence_min_score).max(0.0)
                * profile.theme_heat_persistence_slope)
                .min(profile.theme_heat_persistence_bonus_cap);
            score[i] += persistence_bonus;
        }
    }
    if has_column(rows, "board_heat_cooling_score") {
        for (i, row) in rows.iter().enumerate() {
            let cooling = numeric_cell_or(row, "board_heat_cooling_score", 0.0);
            let cooling_penalty = (cooling * profile.theme_heat_cooling_score_penalty_slope)
                .min(profile.theme_heat_cooling_score_penalty_cap);
            score[i] -= cooling_penalty;
        }
    }
    for value in &mut score {
        let overheat = (*value - profile.theme_heat_overheat_score).max(0.0);
        *value -= overheat * profile.theme_heat_overheat_penalty_slope;
    }
    score
        .into_iter()
        .map(|value| Some(value.clamp(0.0, 100.0)))
        .collect()
}

fn topic_tokens(value: Option<&Value>) -> Vec<String> {
    let text = match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Bool(flag)) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        Some(Value::Number(number)) => {
            if let Some(v) = number.as_f64() {
                if v.fract() == 0.0 && v.abs() < 1e15 {
                    format!("{}", v as i64)
                } else {
                    number.to_string()
                }
            } else {
                number.to_string()
            }
        }
        Some(other) => other.to_string(),
    };
    if text.is_empty() || ["nan", "none", "<na>"].contains(&text.to_lowercase().as_str()) {
        return Vec::new();
    }
    let mut normalized = text;
    for sep in ["|", ",", "，", ";", "；", "/"] {
        normalized = normalized.replace(sep, " ");
    }
    let mut tokens: Vec<String> = Vec::new();
    for raw in normalized.split_whitespace() {
        let token = raw.split(':').next().unwrap_or("").trim().to_owned();
        if !token.is_empty()
            && !["rank", "nan", "none", "<na>"].contains(&token.to_lowercase().as_str())
            && !tokens.contains(&token)
        {
            tokens.push(token);
        }
    }
    tokens
}

fn topic_alignment_score(rows: &[Value], profile: &ScoringProfile) -> Vec<Option<f64>> {
    let base = profile.topic_alignment_unknown_score;
    if !has_column(rows, "industry")
        && !has_column(rows, "concepts")
        && !has_column(rows, "board_heat_summary")
    {
        return vec![Some(base); rows.len()];
    }
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let object = row_object(row);
        let mut candidate_topics = topic_tokens(object.and_then(|o| o.get("industry")));
        for token in topic_tokens(object.and_then(|o| o.get("concepts"))) {
            if !candidate_topics.contains(&token) {
                candidate_topics.push(token);
            }
        }
        let route_topics = topic_tokens(object.and_then(|o| o.get("board_heat_summary")));
        if candidate_topics.is_empty() || route_topics.is_empty() {
            out.push(Some(base.clamp(0.0, 100.0)));
            continue;
        }
        let overlap = candidate_topics
            .iter()
            .any(|token| route_topics.contains(token));
        let mut score = base;
        if overlap {
            score += profile.topic_alignment_match_bonus;
            if let Some(heat) = numeric_cell(row, "board_heat_score") {
                score += (heat - 50.0).max(0.0) * profile.topic_alignment_heat_weight;
            }
        } else {
            score -= profile.topic_alignment_unmatched_penalty;
        }
        out.push(Some(score.clamp(0.0, 100.0)));
    }
    out
}

fn compute_factor_scores(rows: &[Value], profile: &ScoringProfile) -> [Vec<Option<f64>>; FACTOR_COUNT] {
    [
        value_score(rows),
        liquidity_score(rows),
        momentum_score(rows, profile),
        reversal_score(rows, profile),
        activity_score(rows, profile),
        stability_score(rows, profile),
        size_score(rows),
        theme_heat_score(rows, profile),
        topic_alignment_score(rows, profile),
    ]
}

/// Compute `screen_score` and rounded `factor_*_score` for every row.
///
/// Mirrors `compute_screen_scores`:
/// - factor columns are rounded to 4 for output,
/// - `screen_score` is the weighted sum of **unrounded** factor values,
/// - when `factor_rank_blend > 0`, momentum/reversal/activity/stability are
///   blended toward a percentile rank by `blend * min(1, max(0, (N-5)/25))`,
/// - final score is clipped to `0..=100`.
pub fn compute_screen_scores(rows: &[Value], config: &ScreeningConfig) -> Vec<ScoredRow> {
    let n = rows.len();
    let profile = ScoringProfile::from_config(config);
    let mut factors = compute_factor_scores(rows, &profile);
    let raw_blend = config
        .scoring_profile
        .get("factor_rank_blend")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let mut blend = raw_blend.clamp(0.0, 1.0);
    if n > 5 {
        blend *= ((n as f64 - 5.0) / 25.0).clamp(0.0, 1.0);
    } else {
        blend = 0.0;
    }
    let weights = normalized_factor_weights(config);

    let mut screen_score: Vec<f64> = vec![0.0; n];
    let mut emitted: Vec<Vec<Option<f64>>> = vec![Vec::new(); n];

    for (idx, factor_name) in FACTOR_ORDER.iter().enumerate() {
        let mut component = std::mem::take(&mut factors[idx]);
        if blend > 0.0
            && matches!(*factor_name, "momentum" | "reversal" | "activity" | "stability")
        {
            let mut distinct: Vec<f64> = component.iter().filter_map(|v| *v).collect();
            distinct.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            distinct.dedup();
            if distinct.len() > 1 {
                let ranked = rank_score(&component, false, 50.0);
                component = component
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        Some((1.0 - blend) * value.unwrap_or(50.0) + blend * ranked[i])
                    })
                    .collect();
            }
        }
        let rounded: Vec<Option<f64>> = component
            .iter()
            .map(|value| value.map(|v| py_round(v, 4)))
            .collect();
        for i in 0..n {
            emitted[i].push(rounded[i]);
        }
        if let Some((_, weight)) = weights.iter().find(|(name, _)| name == factor_name) {
            for i in 0..n {
                if let Some(value) = component[i] {
                    screen_score[i] += value * weight;
                }
            }
        }
    }

    (0..n)
        .map(|i| {
            let mut scores = FactorScores::default();
            for (idx, factor_name) in FACTOR_ORDER.iter().enumerate() {
                let col = factor_score_column(factor_name).expect("known factor");
                if let Some(value) = emitted[i][idx] {
                    scores.set(col, value);
                }
            }
            ScoredRow {
                factor_scores: scores,
                screen_score: screen_score[i].clamp(0.0, 100.0),
            }
        })
        .collect()
}

/// `_sort_screened_candidates`: stable sort by screen_score desc, then the
/// factor columns in weight order, then `code` ascending.
pub fn sort_screened_indices(
    rows: &[Value],
    scored: &[ScoredRow],
    config: &ScreeningConfig,
) -> Vec<usize> {
    let mut factor_order: Vec<String> = ["stability", "activity", "momentum", "value"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    if !config.factor_weights.is_empty() {
        let mut weighted: Vec<(String, f64)> = config
            .factor_weights
            .iter()
            .filter(|(factor, weight)| {
                FACTOR_ORDER.contains(&factor.as_str()) && weight.is_finite() && *weight > 0.0
            })
            .cloned()
            .collect();
        weighted.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        factor_order = weighted.into_iter().map(|(factor, _)| factor).collect();
    }
    let code_of = |index: usize| -> String {
        rows[index]
            .as_object()
            .and_then(|obj| obj.get("code"))
            .map(value_as_str)
            .unwrap_or_default()
    };
    let mut indices: Vec<usize> = (0..rows.len()).collect();
    indices.sort_by(|a, b| {
        let sa = scored[*a].screen_score;
        let sb = scored[*b].screen_score;
        sb.partial_cmp(&sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                for factor in &factor_order {
                    let col = factor_score_column(factor).expect("known factor");
                    let va = scored[*a].factor_scores.get(col).unwrap_or(f64::NAN);
                    let vb = scored[*b].factor_scores.get(col).unwrap_or(f64::NAN);
                    let ord = vb.partial_cmp(&va).unwrap_or(std::cmp::Ordering::Equal);
                    if ord != std::cmp::Ordering::Equal {
                        return ord;
                    }
                }
                std::cmp::Ordering::Equal
            })
            .then_with(|| code_of(*a).cmp(&code_of(*b)))
    });
    indices
}
