//! Screening strategy catalog.
//!
//! The 12 screening strategies are data packages, not Agent strategies: they
//! are YAML files loaded from this crate's `assets/strategies` directory and
//! validated with the same closed key sets as upstream
//! `src/services/screening/strategy.py`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::models::{
    HARD_FILTER_FIELDS, HardFilterConfig, ScreeningConfig, Strategy, StrategyInfo, StrategyStyle,
    requires_daily_features,
};
use crate::normalize::normalize_analysis_skills;
use crate::scorer::normalized_factor_weights;

const TOP_LEVEL_KEYS: [&str; 9] = [
    "name",
    "display_name",
    "description",
    "version",
    "category",
    "tags",
    "analysis_skills",
    "style",
    "screening",
];

const SCREENING_KEYS: [&str; 12] = [
    "enabled",
    "market_scope",
    "hard_filters",
    "tech_weight",
    "factor_weights",
    "scoring_profile",
    "risk_profile",
    "portfolio_profile",
    "scorecard_profile",
    "event_profile",
    "ranking_hints",
    "max_output",
];

const SCORING_PROFILE_KEYS: [&str; 68] = [
    "factor_rank_blend",
    "momentum_base",
    "momentum_intraday_slope",
    "momentum_chase_start_pct",
    "momentum_chase_penalty_slope",
    "momentum_downside_start_pct",
    "momentum_downside_penalty_slope",
    "momentum_60d_base",
    "momentum_60d_slope",
    "momentum_60d_overheat_pct",
    "momentum_60d_overheat_penalty_slope",
    "momentum_60d_breakdown_pct",
    "momentum_60d_breakdown_penalty_slope",
    "macd_bullish_bonus",
    "macd_bearish_penalty",
    "reversal_ideal_change_pct",
    "reversal_distance_penalty_slope",
    "reversal_collapse_start_pct",
    "reversal_collapse_penalty_slope",
    "reversal_chase_start_pct",
    "reversal_chase_penalty_slope",
    "rsi_oversold_bonus",
    "rsi_overbought_penalty",
    "activity_ideal_volume_ratio",
    "activity_volume_ratio_distance_slope",
    "activity_high_volume_ratio",
    "activity_high_volume_ratio_penalty_slope",
    "activity_ideal_turnover_rate",
    "activity_turnover_distance_slope",
    "activity_high_turnover_rate",
    "activity_high_turnover_penalty_slope",
    "stability_base",
    "stability_change_abs_penalty_slope",
    "stability_hot_change_pct",
    "stability_hot_change_penalty_slope",
    "stability_high_turnover_rate",
    "stability_high_turnover_penalty_slope",
    "stability_high_volume_ratio",
    "stability_high_volume_ratio_penalty_slope",
    "stability_invalid_pe_penalty",
    "stability_high_volatility_pct",
    "stability_high_volatility_penalty_slope",
    "stability_max_drawdown_floor_pct",
    "stability_drawdown_penalty_slope",
    "stability_high_atr_pct",
    "stability_high_atr_penalty_slope",
    "stability_low_daily_quality_score",
    "stability_low_daily_quality_penalty_slope",
    "stability_bad_daily_quality_flag_penalty",
    "theme_heat_unknown_score",
    "theme_heat_change_slope",
    "theme_heat_rank_bonus",
    "theme_heat_trend_min_observations",
    "theme_heat_trend_slope",
    "theme_heat_trend_bonus_cap",
    "theme_heat_cooling_penalty_slope",
    "theme_heat_cooling_penalty_cap",
    "theme_heat_persistence_min_score",
    "theme_heat_persistence_slope",
    "theme_heat_persistence_bonus_cap",
    "theme_heat_cooling_score_penalty_slope",
    "theme_heat_cooling_score_penalty_cap",
    "theme_heat_overheat_score",
    "theme_heat_overheat_penalty_slope",
    "topic_alignment_unknown_score",
    "topic_alignment_match_bonus",
    "topic_alignment_heat_weight",
    "topic_alignment_unmatched_penalty",
];

const RISK_PROFILE_KEYS: [&str; 27] = [
    "chase_change_pct",
    "chase_points",
    "breakdown_change_pct",
    "breakdown_points",
    "abnormal_volume_ratio",
    "abnormal_volume_ratio_points",
    "high_turnover_rate",
    "high_turnover_points",
    "invalid_pe_points",
    "high_pb",
    "high_pb_points",
    "weak_signal_score",
    "weak_signal_points",
    "macd_bearish_points",
    "rsi_overbought_points",
    "low_llm_confidence",
    "low_llm_confidence_points",
    "llm_risk_points",
    "llm_risk_points_cap",
    "deep_risk_points",
    "deep_risk_points_cap",
    "low_daily_quality_score",
    "low_daily_quality_points",
    "bad_daily_quality_flag_points",
    "stale_daily_cache_points",
    "fallback_daily_errors_points",
    "fetch_failed_daily_points",
];

const PORTFOLIO_PROFILE_KEYS: [&str; 4] = [
    "mode",
    "max_same_bucket",
    "concentration_penalty",
    "buckets",
];

const SCORECARD_PROFILE_KEYS: [&str; 22] = [
    "value_quality_value_min",
    "value_quality_stability_min",
    "value_quality_bonus",
    "capital_confirmed_momentum_min",
    "capital_confirmed_activity_min",
    "capital_confirmed_bonus",
    "controlled_reversal_min",
    "controlled_reversal_bonus",
    "hot_money_activity_min",
    "hot_money_stability_max",
    "hot_money_penalty",
    "volume_spike_ratio",
    "volume_spike_penalty",
    "high_llm_confidence",
    "high_llm_confidence_bonus",
    "low_llm_confidence",
    "low_llm_confidence_penalty",
    "catalyst_bonus",
    "catalyst_bonus_cap",
    "llm_risk_penalty",
    "llm_risk_penalty_cap",
    "score_delta_cap",
];

const EVENT_PROFILE_KEYS: [&str; 6] = [
    "preferred_event_tags",
    "avoided_event_tags",
    "preferred_announcement_categories",
    "avoided_announcement_categories",
    "source_weights",
    "notes",
];

const STYLE_KEYS: [&str; 6] = [
    "risk_profile",
    "holding_period",
    "execution_style",
    "market_regime",
    "capital_profile",
    "ui_badge",
];

/// Built-in strategy sources in deterministic upstream order (file name order).
pub const BUILTIN_STRATEGY_SOURCES: [(&str, &str); 12] = [
    (
        "balanced_alpha",
        include_str!("../assets/strategies/balanced_alpha.yaml"),
    ),
    (
        "blue_chip_income",
        include_str!("../assets/strategies/blue_chip_income.yaml"),
    ),
    (
        "capital_heat",
        include_str!("../assets/strategies/capital_heat.yaml"),
    ),
    (
        "dual_low",
        include_str!("../assets/strategies/dual_low.yaml"),
    ),
    (
        "low_volatility_quality",
        include_str!("../assets/strategies/low_volatility_quality.yaml"),
    ),
    (
        "momentum_quality",
        include_str!("../assets/strategies/momentum_quality.yaml"),
    ),
    (
        "oversold_reversal",
        include_str!("../assets/strategies/oversold_reversal.yaml"),
    ),
    (
        "quality_value",
        include_str!("../assets/strategies/quality_value.yaml"),
    ),
    (
        "shrink_pullback",
        include_str!("../assets/strategies/shrink_pullback.yaml"),
    ),
    (
        "us_liquid_momentum",
        include_str!("../assets/strategies/us_liquid_momentum.yaml"),
    ),
    (
        "us_momentum_quality",
        include_str!("../assets/strategies/us_momentum_quality.yaml"),
    ),
    (
        "volume_breakout",
        include_str!("../assets/strategies/volume_breakout.yaml"),
    ),
];

pub type StrategyMap = BTreeMap<String, Strategy>;

fn raise_unknown_keys(
    map: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
) -> Result<(), String> {
    let mut unknown: Vec<&String> = map
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        return Err(format!(
            "Unknown keys in {context}: {}",
            unknown
                .iter()
                .map(|key| key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(())
}

fn optional_mapping(
    screening: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    file_name: &str,
) -> Result<Map<String, Value>, String> {
    match screening.get(key) {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => {
            raise_unknown_keys(map, allowed, &format!("{key} section of {file_name}"))?;
            Ok(map.clone())
        }
        Some(_) => Err(format!(
            "Invalid {key} section in strategy file: {file_name}"
        )),
    }
}

fn coerce_finite_float(raw: Option<&Value>, context: &str) -> Result<f64, String> {
    let parsed = match raw {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    match parsed {
        Some(value) if value.is_finite() => Ok(value),
        _ => Err(format!("Invalid {context}: expected finite number")),
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .filter(|text| !text.trim().is_empty())
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(|item| item.trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn infer_strategy_style(category: &str, tags: &[String]) -> StrategyStyle {
    let tag_set: Vec<String> = tags.iter().map(|tag| tag.to_lowercase()).collect();
    let has = |needle: &str| tag_set.iter().any(|tag| tag == needle);
    let risk_profile = if category == "value" || has("defensive") {
        "defensive"
    } else if category == "momentum" || category == "trend" {
        "aggressive"
    } else {
        "balanced"
    };
    let holding_period = if has("short_term") || category == "momentum" {
        "short_term"
    } else if has("daily_k") || has("trend") {
        "swing"
    } else {
        "watchlist"
    };
    let execution_style = if category == "value" {
        "mean_reversion"
    } else if category == "reversal" {
        "reversal"
    } else if category == "momentum" || category == "trend" {
        "trend_following"
    } else {
        "multi_factor"
    };
    let market_regime: Vec<String> = if risk_profile == "defensive" {
        vec!["risk_off".into(), "range_bound".into()]
    } else if execution_style == "trend_following" {
        vec!["risk_on".into(), "trend".into()]
    } else if execution_style == "reversal" {
        vec!["oversold_repair".into(), "range_bound".into()]
    } else {
        vec!["neutral".into()]
    };
    StrategyStyle {
        risk_profile: risk_profile.into(),
        holding_period: holding_period.into(),
        execution_style: execution_style.into(),
        market_regime,
        capital_profile: "medium_liquidity".into(),
        ui_badge: category.to_owned(),
    }
}

fn strategy_style(data: &Map<String, Value>, file_name: &str) -> Result<StrategyStyle, String> {
    let raw = data.get("style");
    let style_map = match raw {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(format!(
                "Invalid style section in strategy file: {file_name}"
            ));
        }
    };
    raise_unknown_keys(
        &style_map,
        &STYLE_KEYS,
        &format!("style section of {file_name}"),
    )?;
    let category = data
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or("trend")
        .to_owned();
    let tags: Vec<String> = data
        .get("tags")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(|item| item.to_string()).collect())
        .unwrap_or_default();
    let inferred = infer_strategy_style(&category, &tags);
    let pick_str = |key: &str, fallback: &str| -> String {
        match style_map.get(key).and_then(Value::as_str) {
            Some(value) if !value.is_empty() => value.to_owned(),
            _ => fallback.to_owned(),
        }
    };
    let market_regime = match style_map.get("market_regime") {
        Some(Value::Array(items)) if !items.is_empty() => {
            string_list(Some(&Value::Array(items.clone())))
        }
        Some(Value::String(text)) if !text.trim().is_empty() => {
            string_list(Some(&Value::String(text.clone())))
        }
        _ => inferred.market_regime.clone(),
    };
    Ok(StrategyStyle {
        risk_profile: pick_str("risk_profile", &inferred.risk_profile),
        holding_period: pick_str("holding_period", &inferred.holding_period),
        execution_style: pick_str("execution_style", &inferred.execution_style),
        market_regime,
        capital_profile: pick_str("capital_profile", &inferred.capital_profile),
        ui_badge: pick_str("ui_badge", &inferred.ui_badge),
    })
}

fn validated_factor_weights(
    screening: &Map<String, Value>,
    file_name: &str,
) -> Result<Vec<(String, f64)>, String> {
    match screening.get("factor_weights") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(map)) => {
            let mut out: Vec<(String, f64)> = Vec::new();
            for (key, weight) in map {
                let value = if crate::models::FACTOR_ORDER.contains(&key.as_str()) {
                    coerce_finite_float(
                        Some(weight),
                        &format!("factor weight '{key}' in strategy file {file_name}"),
                    )?
                } else {
                    continue;
                };
                out.push((key.clone(), value));
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "Invalid factor_weights section in strategy file: {file_name}"
        )),
    }
}

/// Parse and validate one strategy YAML document.
pub fn load_strategy_from_str(source: &str, fallback_name: &str) -> Result<Strategy, String> {
    let data: Value =
        serde_yaml::from_str(source).map_err(|error| format!("Invalid strategy YAML: {error}"))?;
    let Some(object) = data.as_object() else {
        return Err("Invalid strategy file: expected mapping".into());
    };
    raise_unknown_keys(object, &TOP_LEVEL_KEYS, "strategy file")?;
    let file_name = fallback_name.to_owned();
    let screening_map = match object.get("screening") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(format!(
                "Invalid screening section in strategy file: {file_name}"
            ));
        }
    };
    raise_unknown_keys(
        &screening_map,
        &SCREENING_KEYS,
        &format!("screening section of {file_name}"),
    )?;

    let hard_filters = match screening_map.get("hard_filters") {
        None | Some(Value::Null) => HardFilterConfig::default(),
        Some(value @ Value::Object(map)) => {
            for key in map.keys() {
                if !HARD_FILTER_FIELDS.contains(&key.as_str()) {
                    return Err(format!(
                        "Unknown keys in hard_filters section of {file_name}: {key}"
                    ));
                }
            }
            HardFilterConfig::from_value(value)?
        }
        Some(_) => {
            return Err(format!(
                "Invalid hard_filters section in strategy file: {file_name}"
            ));
        }
    };

    let factor_weights = validated_factor_weights(&screening_map, &file_name)?;
    let has_factor_weights = !factor_weights.is_empty();
    let tech_weight = match screening_map.get("tech_weight") {
        None | Some(Value::Null) => 0.35,
        Some(raw) => match coerce_finite_float(Some(raw), "tech_weight") {
            Ok(value) => value,
            Err(error) if has_factor_weights => {
                let _ = error;
                0.35
            }
            Err(error) => return Err(error),
        },
    };
    let scoring_profile = optional_mapping(
        &screening_map,
        "scoring_profile",
        &SCORING_PROFILE_KEYS,
        &file_name,
    )?;
    let risk_profile = optional_mapping(
        &screening_map,
        "risk_profile",
        &RISK_PROFILE_KEYS,
        &file_name,
    )?;
    let portfolio_profile = optional_mapping(
        &screening_map,
        "portfolio_profile",
        &PORTFOLIO_PROFILE_KEYS,
        &file_name,
    )?;
    let scorecard_profile = optional_mapping(
        &screening_map,
        "scorecard_profile",
        &SCORECARD_PROFILE_KEYS,
        &file_name,
    )?;
    let event_profile = optional_mapping(
        &screening_map,
        "event_profile",
        &EVENT_PROFILE_KEYS,
        &file_name,
    )?;

    if let Some(mode) = portfolio_profile.get("mode").and_then(Value::as_str) {
        if mode != "penalty" && mode != "hard_cap" {
            return Err(format!("Unknown portfolio mode in {file_name}"));
        }
    }
    let market_scope: Vec<String> = match screening_map.get("market_scope") {
        None | Some(Value::Null) => vec!["cn".to_owned()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(|text| text.to_owned()))
            .collect(),
        Some(Value::String(text)) => vec![text.clone()],
        _ => vec!["cn".to_owned()],
    };
    let screening = ScreeningConfig {
        enabled: screening_map
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        market_scope,
        hard_filters,
        tech_weight,
        factor_weights,
        scoring_profile,
        risk_profile,
        portfolio_profile,
        scorecard_profile,
        event_profile,
        ranking_hints: screening_map
            .get("ranking_hints")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        max_output: screening_map
            .get("max_output")
            .and_then(Value::as_i64)
            .unwrap_or(5),
    };
    // Fail fast for unknown portfolio modes and invalid weight sets.
    let _ = normalized_factor_weights(&screening);

    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(|text| text.to_owned())
        .unwrap_or_else(|| fallback_name.to_owned());
    let display_name = object
        .get("display_name")
        .and_then(Value::as_str)
        .map(|text| text.to_owned())
        .unwrap_or_else(|| name.clone());
    let description = object
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let version = match object.get("version") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => "1".to_owned(),
    };
    let category = object
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or("trend")
        .to_owned();
    let tags: Vec<String> = object
        .get("tags")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let analysis_skills = object
        .get("analysis_skills")
        .map(normalize_analysis_skills)
        .unwrap_or_default();
    let style = strategy_style(object, &file_name)?;

    let mut strategy = Strategy {
        name,
        display_name,
        description,
        version,
        checksum: String::new(),
        declared_version: None,
        category,
        tags,
        analysis_skills,
        style,
        screening,
    };
    use sha2::{Digest, Sha256};
    let canonical = serde_json::to_vec(&strategy).map_err(|error| error.to_string())?;
    strategy.checksum = Sha256::digest(&canonical)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(strategy)
}

/// Strict live-update boundary. The legacy directory parser intentionally remains
/// permissive; live definitions may not silently fall back to scorer defaults.
pub fn load_custom_strategy_from_str(source: &str) -> Result<Strategy, String> {
    // serde_json::Value turns YAML non-finite numbers into null, which is an
    // inactive optional filter. Reject them BEFORE crossing that conversion.
    let yaml: serde_yaml::Value =
        serde_yaml::from_str(source).map_err(|error| format!("Invalid strategy YAML: {error}"))?;
    ensure_finite_yaml(&yaml)?;
    let data: Value =
        serde_yaml::from_str(source).map_err(|error| format!("Invalid strategy YAML: {error}"))?;
    let object = data.as_object().ok_or("strategy must be a mapping")?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or("name is required")?;
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'-')
    {
        return Err(
            "name must contain 1..128 ASCII letters, digits, underscores or hyphens".into(),
        );
    }
    // These static lifecycle paths take precedence over /strategies/{name}.
    // Reject their IDs rather than accepting a strategy that PUT cannot address.
    if ["validate", "apply"].contains(&name) {
        return Err("strategy name is reserved for lifecycle routes".into());
    }
    for key in ["display_name", "description", "category"] {
        if object.get(key).is_some_and(|value| !value.is_string()) {
            return Err(format!("{key} must be a string"));
        }
    }
    if let Some(version) = object.get("version") {
        if !version.is_string() && !version.is_number() {
            return Err("version must be a string or number".into());
        }
    }
    if let Some(style) = object.get("style") {
        let style = style.as_object().ok_or("style must be a mapping")?;
        for (key, value) in style {
            if key == "market_regime" {
                if !value.is_string() {
                    strict_string_list(value, key)?;
                }
            } else if !value.is_string() {
                return Err(format!("style.{key} must be a string"));
            }
        }
    }
    for key in ["tags", "analysis_skills"] {
        if let Some(value) = object.get(key) {
            strict_string_list(value, key)?;
        }
    }
    let screening = object
        .get("screening")
        .and_then(Value::as_object)
        .ok_or("screening must be a mapping")?;
    if screening
        .get("enabled")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err("enabled must be a boolean".into());
    }
    if let Some(value) = screening.get("max_output") {
        if !value.as_i64().is_some_and(|number| number > 0) {
            return Err("max_output must be a positive integer".into());
        }
    }
    if let Some(value) = screening.get("ranking_hints") {
        if !value.is_string() {
            return Err("ranking_hints must be a string".into());
        }
    }
    if let Some(value) = screening.get("market_scope") {
        let scopes = match value {
            Value::String(scope) => vec![scope.as_str()],
            Value::Array(scopes) => scopes
                .iter()
                .map(|scope| scope.as_str().ok_or("market_scope must contain strings"))
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err("market_scope must contain strings".into()),
        };
        if scopes.is_empty()
            || scopes
                .iter()
                .any(|scope| !["cn", "us", "hk"].contains(scope))
        {
            return Err("market_scope must contain cn, us or hk".into());
        }
    }
    if let Some(value) = screening.get("tech_weight") {
        let weight = coerce_finite_float(Some(value), "tech_weight")?;
        if !(0.0..=1.0).contains(&weight) {
            return Err("tech_weight must be in [0, 1]".into());
        }
    }
    if let Some(value) = screening.get("factor_weights") {
        let weights = value
            .as_object()
            .ok_or("factor_weights must be a mapping")?;
        let mut total = 0.0;
        for (factor, value) in weights {
            if !crate::models::FACTOR_ORDER.contains(&factor.as_str()) {
                return Err(format!("unknown factor: {factor}"));
            }
            let weight = coerce_finite_float(Some(value), factor)?;
            if weight < 0.0 {
                return Err("factor weights must be non-negative".into());
            }
            total += weight;
        }
        if total <= 0.0 || !total.is_finite() {
            return Err("factor weights must have a positive finite sum".into());
        }
    }
    let mut strategy = load_strategy_from_str(source, name)?;
    let filters = &strategy.screening.hard_filters;
    for key in HARD_FILTER_FIELDS {
        if let Some(minimum) = key.strip_suffix("_min") {
            let maximum = format!("{minimum}_max");
            if let (Some(min), Some(max)) = (filters.numeric(key), filters.numeric(&maximum)) {
                if min > max {
                    return Err(format!("{key} exceeds {maximum}"));
                }
            }
        }
        if let Some(number) = filters.numeric(key) {
            if [
                "price_",
                "amount_",
                "market_cap_",
                "volume_ratio",
                "turnover_rate",
                "consolidation_days_",
                "volatility_",
                "range_",
                "atr_",
            ]
            .iter()
            .any(|prefix| key.starts_with(prefix))
                && number < 0.0
            {
                return Err(format!("{key} must be non-negative"));
            }
        }
    }
    if let Some(filters) = screening.get("hard_filters").and_then(Value::as_object) {
        for key in ["macd_status_whitelist", "rsi_status_whitelist"] {
            if let Some(value) = filters.get(key).filter(|value| !value.is_null()) {
                strict_string_list(value, key)?;
            }
        }
    }
    for (name, profile) in [
        ("scoring_profile", &strategy.screening.scoring_profile),
        ("risk_profile", &strategy.screening.risk_profile),
        ("scorecard_profile", &strategy.screening.scorecard_profile),
    ] {
        for (key, value) in profile {
            let number = strict_number(value, &format!("{name}.{key}"))?;
            if matches!(
                key.as_str(),
                "low_llm_confidence" | "high_llm_confidence" | "factor_rank_blend"
            ) && !(0.0..=1.0).contains(&number)
            {
                return Err(format!("{key} must be in [0, 1]"));
            }
            if (key.contains("points")
                || key.ends_with("_cap")
                || key.ends_with("_penalty")
                || key.ends_with("_penalty_slope"))
                && number < 0.0
            {
                return Err(format!("{key} must be non-negative"));
            }
        }
    }
    let portfolio = &strategy.screening.portfolio_profile;
    if let Some(value) = portfolio.get("mode") {
        if !matches!(value.as_str(), Some("penalty" | "hard_cap")) {
            return Err("portfolio mode must be penalty or hard_cap".into());
        }
    }
    if let Some(value) = portfolio.get("max_same_bucket") {
        if !value.as_i64().is_some_and(|number| number > 0) {
            return Err("max_same_bucket must be a positive integer".into());
        }
    }
    if let Some(value) = portfolio.get("concentration_penalty") {
        if strict_number(value, "concentration_penalty")? < 0.0 {
            return Err("concentration_penalty must be non-negative".into());
        }
    }
    if let Some(value) = portfolio.get("buckets") {
        for (key, value) in value.as_object().ok_or("buckets must be a mapping")? {
            strict_string_list(value, key)?;
        }
    }
    for (key, value) in &strategy.screening.event_profile {
        if key == "source_weights" {
            for (source, weight) in value
                .as_object()
                .ok_or("source_weights must be a mapping")?
            {
                if strict_number(weight, source)? < 0.0 {
                    return Err("source weights must be non-negative".into());
                }
            }
        } else if key == "notes" {
            if !value.is_string() {
                return Err("event notes must be a string".into());
            }
        } else {
            strict_string_list(value, key)?;
        }
    }
    strategy.declared_version = Some(strategy.version.clone());
    Ok(strategy)
}

fn ensure_finite_yaml(value: &serde_yaml::Value) -> Result<(), String> {
    use serde_yaml::Value as Yaml;
    match value {
        Yaml::Number(number) if number.as_f64().is_some_and(|number| !number.is_finite()) => {
            Err("strategy numbers must be finite".into())
        }
        Yaml::Sequence(items) => items.iter().try_for_each(ensure_finite_yaml),
        Yaml::Mapping(items) => items.iter().try_for_each(|(key, value)| {
            ensure_finite_yaml(key)?;
            ensure_finite_yaml(value)
        }),
        Yaml::Tagged(value) => ensure_finite_yaml(&value.value),
        _ => Ok(()),
    }
}

fn strict_number(value: &Value, context: &str) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| format!("{context} must be a finite number"))
}

fn strict_string_list(value: &Value, context: &str) -> Result<(), String> {
    if value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
    {
        Ok(())
    } else {
        Err(format!("{context} must be a list of strings"))
    }
}

/// Load all enabled strategies from a directory (`load_all_strategies`).
pub fn load_all_strategies(dir: &Path) -> Result<StrategyMap, String> {
    let mut strategies = StrategyMap::new();
    if !dir.is_dir() {
        return Ok(strategies);
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| format!("cannot read strategies dir: {error}"))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("yaml"))
        .collect();
    entries.sort();
    for path in entries {
        let fallback = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_owned();
        let source = match std::fs::read_to_string(&path) {
            Ok(source) => source,
            Err(_) => continue,
        };
        if let Ok(strategy) = load_strategy_from_str(&source, &fallback) {
            if strategy.screening.enabled {
                strategies.insert(strategy.name.clone(), strategy);
            }
        }
    }
    Ok(strategies)
}

/// Load the bundled 12 strategies compiled into the plugin.
pub fn load_builtin_strategies() -> StrategyMap {
    let mut strategies = StrategyMap::new();
    for (fallback, source) in BUILTIN_STRATEGY_SOURCES {
        if let Ok(strategy) = load_strategy_from_str(source, fallback) {
            if strategy.screening.enabled {
                strategies.insert(strategy.name.clone(), strategy);
            }
        }
    }
    strategies
}

fn required_snapshot_fields(filters: &HardFilterConfig) -> Vec<String> {
    let mut fields: Vec<String> = Vec::new();
    if filters.exclude_st {
        fields.push("name".into());
    }
    if filters.amount_min.is_some() {
        fields.push("amount".into());
    }
    if filters.price_min.is_some() || filters.price_max.is_some() {
        fields.push("price".into());
    }
    if filters.market_cap_min.is_some() || filters.market_cap_max.is_some() {
        fields.push("total_mv".into());
    }
    if filters.pe_ttm_min.is_some() || filters.pe_ttm_max.is_some() {
        fields.push("pe_ratio".into());
    }
    if filters.pb_min.is_some() || filters.pb_max.is_some() {
        fields.push("pb_ratio".into());
    }
    if filters.volume_ratio_min.is_some() {
        fields.push("volume_ratio".into());
    }
    if filters.turnover_rate_min.is_some() {
        fields.push("turnover_rate".into());
    }
    if filters.change_pct_min.is_some() || filters.change_pct_max.is_some() {
        fields.push("change_pct".into());
    }
    let mut deduped = Vec::new();
    for field in fields {
        if !deduped.contains(&field) {
            deduped.push(field);
        }
    }
    deduped
}

pub(crate) fn required_daily_fields(filters: &HardFilterConfig) -> Vec<String> {
    let mut fields = Vec::new();
    let checks: [(&str, bool); 15] = [
        (
            "change_60d",
            filters.change_60d_min.is_some() || filters.change_60d_max.is_some(),
        ),
        ("ma_bullish", filters.require_ma_bullish),
        ("price_above_ma20", filters.require_price_above_ma20),
        ("signal_score", filters.signal_score_min.is_some()),
        (
            "macd_status",
            filters
                .macd_status_whitelist
                .as_ref()
                .is_some_and(|v| !v.is_empty()),
        ),
        (
            "rsi_status",
            filters
                .rsi_status_whitelist
                .as_ref()
                .is_some_and(|v| !v.is_empty()),
        ),
        (
            "breakout_20d_pct",
            filters.breakout_20d_pct_min.is_some() || filters.breakout_20d_pct_max.is_some(),
        ),
        ("range_20d_pct", filters.range_20d_pct_max.is_some()),
        (
            "volume_ratio_20d",
            filters.volume_ratio_20d_min.is_some() || filters.volume_ratio_20d_max.is_some(),
        ),
        (
            "body_pct",
            filters.body_pct_min.is_some() || filters.body_pct_max.is_some(),
        ),
        (
            "pullback_to_ma20_pct",
            filters.pullback_to_ma20_pct_min.is_some()
                || filters.pullback_to_ma20_pct_max.is_some(),
        ),
        (
            "consolidation_days_20d",
            filters.consolidation_days_20d_min.is_some()
                || filters.consolidation_days_20d_max.is_some(),
        ),
        (
            "volatility_20d_pct",
            filters.volatility_20d_pct_min.is_some() || filters.volatility_20d_pct_max.is_some(),
        ),
        (
            "max_drawdown_20d_pct",
            filters.max_drawdown_20d_pct_min.is_some()
                || filters.max_drawdown_20d_pct_max.is_some(),
        ),
        (
            "atr_20_pct",
            filters.atr_20_pct_min.is_some() || filters.atr_20_pct_max.is_some(),
        ),
    ];
    for (field, enabled) in checks {
        if enabled {
            fields.push(field.to_owned());
        }
    }
    fields
}

fn strategy_data_requirements(strategy: &Strategy, daily_required: bool) -> Vec<String> {
    let mut requirements = vec!["snapshot".to_owned()];
    if daily_required {
        requirements.push("daily_k".into());
    }
    let factors: Vec<&str> = strategy
        .screening
        .factor_weights
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    if factors
        .iter()
        .any(|factor| matches!(*factor, "theme_heat" | "topic_alignment"))
    {
        requirements.push("industry_context".into());
    }
    if !strategy.screening.event_profile.is_empty() {
        requirements.push("event_context".into());
    }
    requirements
}

fn strategy_profile_keys(screening: &ScreeningConfig) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, map) in [
        ("scoring", &screening.scoring_profile),
        ("risk", &screening.risk_profile),
        ("portfolio", &screening.portfolio_profile),
        ("scorecard", &screening.scorecard_profile),
        ("event", &screening.event_profile),
    ] {
        if !map.is_empty() {
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            out.insert(name.to_owned(), keys);
        }
    }
    out
}

/// Build the API-facing strategy metadata (`list_strategies`).
pub fn list_strategies(strategies: &StrategyMap) -> Vec<StrategyInfo> {
    let mut infos = Vec::new();
    for strategy in strategies.values() {
        let scopes: Vec<String> = strategy
            .screening
            .market_scope
            .iter()
            .map(|scope| scope.trim().to_lowercase())
            .filter(|scope| !scope.is_empty())
            .collect();
        let effective_filters = if scopes.len() == 1 && scopes[0] == "us" {
            crate::models::filters_for_market(&strategy.screening.hard_filters, "us")
        } else {
            strategy.screening.hard_filters.clone()
        };
        let daily_required = requires_daily_features(&effective_filters);
        infos.push(StrategyInfo {
            name: strategy.name.clone(),
            display_name: strategy.display_name.clone(),
            description: strategy.description.clone(),
            version: strategy.version.clone(),
            checksum: strategy.checksum.clone(),
            declared_version: strategy.declared_version.clone(),
            category: strategy.category.clone(),
            tags: strategy.tags.clone(),
            market_scope: strategy.screening.market_scope.clone(),
            analysis_skills: strategy.analysis_skills.clone(),
            requires_daily_features: daily_required,
            data_requirements: strategy_data_requirements(strategy, daily_required),
            required_snapshot_fields: required_snapshot_fields(&effective_filters),
            required_daily_fields: required_daily_fields(&effective_filters),
            active_filters: effective_filters
                .active_filter_names()
                .into_iter()
                .map(|name| name.to_owned())
                .collect(),
            factor_weights: normalized_factor_weights(&strategy.screening),
            profile_keys: strategy_profile_keys(&strategy.screening),
            style: strategy.style.clone(),
        });
    }
    infos
}

/// Default strategy for a market (mirrors the endpoint's mapping).
pub fn default_strategy_for_market(market: &str) -> &'static str {
    match market.trim().to_lowercase().as_str() {
        "us" => "us_momentum_quality",
        _ => "dual_low",
    }
}

/// Normalize a raw strategy payload into an API `ScreeningStrategyResponse`.
pub fn normalize_strategy_payload(item: &Value) -> Value {
    let Some(object) = item.as_object() else {
        return Value::Null;
    };
    let strategy_id = object
        .get("id")
        .or_else(|| object.get("strategy"))
        .or_else(|| object.get("strategy_id"))
        .or_else(|| object.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let name = object
        .get("display_name")
        .or_else(|| object.get("name"))
        .or_else(|| object.get("title"))
        .and_then(Value::as_str)
        .unwrap_or(&strategy_id)
        .to_owned();
    let category = object
        .get("category")
        .or_else(|| object.get("tag"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let tags: Vec<String> = object
        .get("tags")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let market_scope: Vec<String> = object
        .get("market_scope")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_owned()))
                .collect()
        })
        .unwrap_or_default();

    // Sanitize weights: finite, non-negative, renormalized, zero dropped.
    let mut parsed: Vec<(String, f64)> = Vec::new();
    if let Some(Value::Object(weights)) = object
        .get("factor_weights")
        .or_else(|| object.get("factorWeights"))
    {
        for (key, value) in weights {
            let Some(number) = value.as_f64() else {
                continue;
            };
            if !number.is_finite() || number < 0.0 {
                continue;
            }
            if key.trim().is_empty() {
                continue;
            }
            parsed.push((key.trim().to_owned(), number));
        }
    }
    let total: f64 = parsed.iter().map(|(_, weight)| *weight).sum();
    let factor_weights: Map<String, Value> = if total > 0.0 {
        parsed
            .iter()
            .filter(|(_, weight)| *weight > 0.0)
            .map(|(key, weight)| (key.clone(), Value::from(weight / total)))
            .collect()
    } else {
        Map::new()
    };
    let style = object
        .get("style")
        .and_then(Value::as_object)
        .map(|map| {
            let mut style = map.clone();
            if let Some(value) = style.remove("marketRegime") {
                if !style.contains_key("market_regime") {
                    style.insert("market_regime".into(), value);
                }
            }
            if let Some(value) = style.get("market_regime").cloned() {
                let list = match value {
                    Value::String(text) => vec![Value::String(text)],
                    Value::Array(items) => items,
                    _ => Vec::new(),
                };
                style.insert("market_regime".into(), Value::Array(list));
            }
            Value::Object(style)
        })
        .unwrap_or_else(|| Value::Object(Map::new()));

    let mut out = Map::new();
    out.insert("id".into(), Value::String(strategy_id));
    out.insert("name".into(), Value::String(name.clone()));
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&name)
        .to_owned();
    out.insert("title".into(), Value::String(title));
    out.insert(
        "description".into(),
        Value::String(
            object
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        ),
    );
    out.insert("category".into(), Value::String(category.clone()));
    out.insert(
        "tag".into(),
        Value::String(
            object
                .get("tag")
                .and_then(Value::as_str)
                .unwrap_or(&category)
                .to_owned(),
        ),
    );
    out.insert(
        "tags".into(),
        Value::Array(tags.into_iter().map(Value::String).collect()),
    );
    out.insert(
        "market_scope".into(),
        Value::Array(market_scope.into_iter().map(Value::String).collect()),
    );
    out.insert(
        "market".into(),
        Value::String(
            object
                .get("market")
                .or_else(|| object.get("market_id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        ),
    );
    let analysis_skills: Vec<Value> = object
        .get("analysis_skills")
        .or_else(|| object.get("analysisSkills"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| Value::String(s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    out.insert("analysis_skills".into(), Value::Array(analysis_skills));
    out.insert(
        "requires_daily_features".into(),
        Value::Bool(
            object
                .get("requires_daily_features")
                .or_else(|| object.get("requiresDailyFeatures"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
    );
    let active_filters: Vec<Value> = object
        .get("active_filters")
        .or_else(|| object.get("activeFilters"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| Value::String(s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    out.insert("active_filters".into(), Value::Array(active_filters));
    out.insert("factor_weights".into(), Value::Object(factor_weights));
    out.insert("style".into(), style);
    Value::Object(out)
}
