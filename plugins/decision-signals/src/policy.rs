//! Pure decision-signal policy: canonical score/action scale, guardrails,
//! plan quality, data-quality normalization and lifecycle defaults.

use chrono::{DateTime, Duration, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const CANONICAL_DECISION_SCALE_VERSION: &str = "decision-scale-v1";

pub const ACTIONS: &[&str] = &[
    "buy", "add", "hold", "reduce", "sell", "watch", "avoid", "alert",
];
pub const MARKETS: &[&str] = &["cn", "hk", "us", "jp", "kr", "tw", "au"];
pub const SOURCE_TYPES: &[&str] = &["analysis", "agent", "alert", "market_review", "manual"];
pub const SIGNAL_STATUSES: &[&str] = &["active", "expired", "invalidated", "closed", "archived"];
pub const TERMINAL_STATUSES: &[&str] = &["expired", "invalidated", "closed", "archived"];
pub const PLAN_QUALITIES: &[&str] = &["complete", "partial", "minimal", "unknown"];
pub const HORIZONS: &[&str] = &["intraday", "1d", "3d", "5d", "10d", "swing", "long"];
pub const MARKET_PHASES: &[&str] = &[
    "premarket",
    "intraday",
    "lunch_break",
    "closing_auction",
    "postmarket",
    "non_trading",
    "unknown",
];
pub const DECISION_PROFILES: &[&str] = &["conservative", "balanced", "aggressive"];
pub const PROFILE_SOURCES: &[&str] = &[
    "auto_default",
    "backfill_defaulted",
    "legacy_unknown",
    "user_selected",
];

pub const BULLISH_ACTIONS: &[&str] = &["buy", "add"];
pub const DEFENSIVE_ACTIONS: &[&str] = &["reduce", "sell", "avoid"];
pub const INTRADAY_PHASES: &[&str] = &[
    "premarket",
    "intraday",
    "lunch_break",
    "closing_auction",
];

pub const PROFILE_POLICY_VERSION: &str = "decision-profile-v1";
pub const SIGNAL_GENERATION_VERSION: &str = "decision-profile-reassess-v1";
pub const SCORING_VERSION: &str = "decision-profile-scoring-v1";
pub const MIN_ACTIONABLE_CONFIDENCE: f64 = 0.5;

pub const PRICE_RELATIONSHIP_VIOLATIONS: &[&str] = &[
    "entry_range_invalid",
    "stop_loss_not_below_target_price",
    "stop_loss_not_below_entry_high",
    "target_price_not_above_entry_low",
];

pub fn is_valid_enum(value: &str, allowed: &[&str]) -> bool {
    allowed.contains(&value)
}

pub fn normalize_stock_code(value: &str, market: Option<&str>) -> String {
    let raw = value.trim();
    if raw.is_empty() {
        return String::new();
    }
    let upper = raw.to_ascii_uppercase();
    if market == Some("hk") || upper.starts_with("HK") || upper.ends_with(".HK") {
        let digits = if let Some(rest) = upper.strip_prefix("HK") {
            rest.trim_start_matches('.').to_owned()
        } else if let Some(rest) = upper.strip_suffix(".HK") {
            rest.to_owned()
        } else {
            upper.clone()
        };
        if !digits.is_empty() && digits.len() <= 5 && digits.chars().all(|c| c.is_ascii_digit()) {
            return format!("HK{:0>5}", digits);
        }
        return upper;
    }
    if upper.ends_with(".SH") || upper.ends_with(".SZ") || upper.ends_with(".BJ") {
        let code = &upper[..upper.len() - 3];
        if code.chars().all(|c| c.is_ascii_digit()) {
            return code.to_owned();
        }
    }
    if upper.starts_with("SH") || upper.starts_with("SZ") || upper.starts_with("SS") || upper.starts_with("BJ") {
        let rest = upper[2..].trim_start_matches('.');
        if rest.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty() {
            return rest.to_owned();
        }
    }
    upper
}

/// Stock-code candidates for filtering: the canonical form plus the HK alias.
pub fn stock_filter_codes(value: &str, market: Option<&str>) -> Vec<String> {
    let normalized = normalize_stock_code(value, market);
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut codes = vec![normalized.clone()];
    if market.is_none() && normalized.chars().all(|c| c.is_ascii_digit()) && normalized.len() <= 5 {
        codes.push(format!("HK{:0>5}", normalized));
    }
    codes
}

// ---------------------------------------------------------------------------
// Canonical score/action scale
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreBand {
    pub min: i64,
    pub max: i64,
    pub signal_key: &'static str,
    pub action: &'static str,
    pub decision_type: &'static str,
}

pub const CANONICAL_SCALE: &[ScoreBand] = &[
    ScoreBand { min: 80, max: 100, signal_key: "strong_buy", action: "buy", decision_type: "buy" },
    ScoreBand { min: 60, max: 79, signal_key: "buy", action: "buy", decision_type: "buy" },
    ScoreBand { min: 40, max: 59, signal_key: "watch", action: "watch", decision_type: "hold" },
    ScoreBand { min: 20, max: 39, signal_key: "reduce", action: "reduce", decision_type: "sell" },
    ScoreBand { min: 0, max: 19, signal_key: "sell", action: "sell", decision_type: "sell" },
];

pub fn normalize_score(value: Option<i64>) -> Option<i64> {
    value.filter(|score| (0..=100).contains(score))
}

pub fn decision_band_for_score(score: Option<i64>) -> Option<&'static ScoreBand> {
    let score = normalize_score(score)?;
    CANONICAL_SCALE.iter().find(|band| band.min <= score && score <= band.max)
}

pub fn action_for_score(score: Option<i64>) -> Option<&'static str> {
    decision_band_for_score(score).map(|band| band.action)
}

/// True when a neutral action contradicts a directional score and no guardrail
/// reason was supplied. Mirrors `score_action_conflicts_without_guardrail`.
pub fn score_action_conflicts_without_guardrail(
    score: Option<i64>,
    action: Option<&str>,
    guardrail_reason: Option<&str>,
) -> bool {
    if guardrail_reason.is_some_and(|reason| !reason.trim().is_empty()) {
        return false;
    }
    let Some(action) = action else { return false };
    if !matches!(action, "hold" | "watch") {
        return false;
    }
    matches!(action_for_score(score), Some("buy" | "reduce" | "sell"))
}

/// Aligns a neutral action with a directional score when there is no guardrail.
/// Returns `(action, adjusted)`.
pub fn align_action_with_score(
    action: &str,
    score: Option<i64>,
    guardrail_reason: Option<&str>,
) -> (String, bool) {
    let normalized = normalize_decision_action(action);
    if score_action_conflicts_without_guardrail(score, normalized, guardrail_reason) {
        if let Some(score_action) = action_for_score(score) {
            if score_action != normalized.unwrap_or("") {
                return (score_action.to_owned(), true);
            }
        }
    }
    (normalized.unwrap_or(action).to_owned(), false)
}

pub fn normalize_decision_action(value: &str) -> Option<&'static str> {
    let text = value.trim().to_ascii_lowercase().replace(['_', '-'], " ");
    if text.is_empty() {
        return None;
    }
    let canonical = match text.as_str() {
        "buy" | "strong buy" => Some("buy"),
        "add" | "accumulate" => Some("add"),
        "hold" => Some("hold"),
        "reduce" | "trim" => Some("reduce"),
        "sell" | "strong sell" => Some("sell"),
        "watch" | "wait" => Some("watch"),
        "avoid" => Some("avoid"),
        "alert" => Some("alert"),
        _ => None,
    };
    if canonical.is_some() {
        return canonical;
    }
    // Phrase matching mirrors the upstream eight-state taxonomy: explicit
    // guard actions win, negated phrases map to avoid/hold, and ambiguous text
    // resolves to None rather than a neutral default.
    const AVOID_PHRASES: &[&str] = &["不建议买入", "避免买入", "do not buy", "don't buy", "回避", "规避"];
    const ALERT_PHRASES: &[&str] = &["风险预警", "触发告警", "risk alert", "警惕"];
    const BUY_PHRASES: &[&str] = &["强烈买入", "strong buy", "买入", "布局", "建仓"];
    const ADD_PHRASES: &[&str] = &["加仓", "增持"];
    const HOLD_PHRASES: &[&str] = &["持有观察", "洗盘观察", "持有"];
    const WATCH_PHRASES: &[&str] = &["观望", "等待"];
    const REDUCE_PHRASES: &[&str] = &["减仓"];
    const SELL_PHRASES: &[&str] = &["强烈卖出", "strong sell", "卖出", "清仓"];

    fn hit(text: &str, phrases: &[&str]) -> bool {
        phrases.iter().any(|phrase| text.contains(phrase))
    }

    if hit(&text, AVOID_PHRASES) {
        return Some("avoid");
    }
    if hit(&text, ALERT_PHRASES) {
        return Some("alert");
    }
    if hit(&text, SELL_PHRASES) {
        return Some("sell");
    }
    if hit(&text, REDUCE_PHRASES) {
        return Some("reduce");
    }
    if hit(&text, ADD_PHRASES) {
        return Some("add");
    }
    if hit(&text, BUY_PHRASES) {
        return Some("buy");
    }
    let hold = hit(&text, HOLD_PHRASES);
    let watch = hit(&text, WATCH_PHRASES);
    match (hold, watch) {
        (true, true) => Some("watch"),
        (true, false) => Some("hold"),
        (false, true) => Some("watch"),
        _ => None,
    }
}

pub fn action_label(action: &str, language: Option<&str>) -> Option<String> {
    let lang = language.unwrap_or("zh");
    let en = lang.to_ascii_lowercase().starts_with("en");
    let ko = lang.to_ascii_lowercase().starts_with("ko");
    let label = match action {
        "buy" => if en { "Buy" } else if ko { "매수" } else { "买入" },
        "add" => if en { "Add" } else if ko { "추가 매수" } else { "加仓" },
        "hold" => if en { "Hold" } else if ko { "보유" } else { "持有" },
        "reduce" => if en { "Reduce" } else if ko { "비중축소" } else { "减仓" },
        "sell" => if en { "Sell" } else if ko { "매도" } else { "卖出" },
        "watch" => if en { "Watch" } else if ko { "관망" } else { "观望" },
        "avoid" => if en { "Avoid" } else if ko { "회피" } else { "回避" },
        "alert" => if en { "Alert" } else if ko { "경고" } else { "预警" },
        _ => return None,
    };
    Some(label.to_owned())
}

pub fn score_band_metadata(score: Option<i64>) -> Option<Value> {
    let score = normalize_score(score)?;
    let band = decision_band_for_score(Some(score))?;
    let mut map = Map::new();
    map.insert("scale_version".into(), Value::String(CANONICAL_DECISION_SCALE_VERSION.into()));
    map.insert("score".into(), Value::Number(score.into()));
    map.insert("score_band".into(), Value::String(format!("{}-{}", band.min, band.max)));
    map.insert("signal_key".into(), Value::String(band.signal_key.into()));
    map.insert("canonical_action".into(), Value::String(band.action.into()));
    map.insert("canonical_decision_type".into(), Value::String(band.decision_type.into()));
    Some(Value::Object(map))
}

/// Extracts an applied guardrail reason from a result payload, mirroring
/// `extract_decision_guardrail_reason` in `decision_scale.py`.
pub fn extract_decision_guardrail_reason(payload: &Value) -> Option<String> {
    let data = payload.as_object()?;
    let dashboard = data.get("dashboard").and_then(Value::as_object);
    let calibration = dashboard
        .and_then(|d| d.get("decision_score_calibration"))
        .and_then(Value::as_object);
    let stability = dashboard
        .and_then(|d| d.get("decision_stability"))
        .and_then(Value::as_object);
    let metadata = data.get("metadata").and_then(Value::as_object);

    let stability_applied = stability.and_then(|s| s.get("applied"));
    let include_stability = match stability_applied {
        Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => false,
        Some(Value::String(s)) if s == "0" || s.eq_ignore_ascii_case("false") => false,
        _ => true,
    };

    let mut candidates: Vec<Option<&Value>> = vec![
        data.get("guardrail_reason"),
        data.get("downgrade_reason"),
        data.get("decision_score_guardrail_reason"),
        metadata.and_then(|m| m.get("guardrail_reason")),
        metadata.and_then(|m| m.get("downgrade_reason")),
        calibration.and_then(|c| c.get("guardrail_reason")),
        calibration.and_then(|c| c.get("downgrade_reason")),
    ];
    if include_stability {
        candidates.extend([
            stability.and_then(|s| s.get("guardrail_reason")),
            stability.and_then(|s| s.get("downgrade_reason")),
            stability.and_then(|s| s.get("reason")),
        ]);
    }
    candidates.into_iter().flatten().find_map(|value| {
        let text = value_as_text(value);
        text.filter(|t| !t.trim().is_empty())
    })
}

fn value_as_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub const NEUTRAL_GUARDRAIL_HINTS: &[&str] = &[
    "等待",
    "待",
    "需要确认",
    "回踩",
    "支撑",
    "压力",
    "风险",
    "资金",
    "突破",
    "不追",
    "不宜",
    "缺少",
    "缺少确认",
    "未确认",
    "wait",
    "waiting",
    "pending confirmation",
    "lack confirmation",
    "pullback",
    "support",
    "resistance",
    "risk",
    "flow",
];

pub fn contains_guardrail_hint(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    NEUTRAL_GUARDRAIL_HINTS.iter().any(|hint| lower.contains(hint))
}

// ---------------------------------------------------------------------------
// Plan quality
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct PlanSlots<'a> {
    pub action: Option<&'a str>,
    pub reason: Option<&'a str>,
    pub entry_low: Option<f64>,
    pub entry_high: Option<f64>,
    pub stop_loss: Option<f64>,
    pub target_price: Option<f64>,
    pub invalidation: Option<&'a str>,
    pub watch_conditions: Option<&'a str>,
}

pub fn derive_plan_quality(explicit: Option<&str>, slots: &PlanSlots<'_>) -> String {
    if let Some(explicit) = explicit {
        if PLAN_QUALITIES.contains(&explicit) {
            return explicit.to_owned();
        }
    }
    let has_action_or_reason = slots.action.is_some_and(|v| !v.trim().is_empty())
        || slots.reason.is_some_and(|v| !v.trim().is_empty());
    if !has_action_or_reason {
        return "unknown".to_owned();
    }
    let mut count = 0u32;
    if slots.entry_low.is_some() || slots.entry_high.is_some() {
        count += 1;
    }
    for present in [
        slots.stop_loss.is_some(),
        slots.target_price.is_some(),
        slots.invalidation.is_some_and(|v| !v.trim().is_empty()),
        slots.watch_conditions.is_some_and(|v| !v.trim().is_empty()),
    ] {
        if present {
            count += 1;
        }
    }
    match count {
        4.. => "complete".to_owned(),
        2..=3 => "partial".to_owned(),
        _ => "minimal".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Data quality normalization
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataQuality {
    Unknown,
    High,
    Medium,
    Low,
    Poor,
}

impl DataQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Poor => "poor",
        }
    }

    fn severity(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::High => 1,
            Self::Medium => 2,
            Self::Low => 3,
            Self::Poor => 4,
        }
    }
}

fn normalize_quality_scalar(value: &Value) -> DataQuality {
    let Some(text) = value.as_str() else {
        return DataQuality::Unknown;
    };
    match text.trim().to_ascii_lowercase().as_str() {
        "high" | "good" => DataQuality::High,
        "medium" | "usable" | "ok" | "fair" => DataQuality::Medium,
        "low" | "limited" | "partial" | "degraded" | "stale" | "fallback" => DataQuality::Low,
        "poor" | "missing" | "unavailable" | "fetch_failed" | "not_supported" => DataQuality::Poor,
        _ => DataQuality::Unknown,
    }
}

fn explicit_quality_levels(value: &Value, out: &mut Vec<DataQuality>) {
    let scalar = normalize_quality_scalar(value);
    if scalar != DataQuality::Unknown {
        out.push(scalar);
        return;
    }
    let Some(object) = value.as_object() else {
        out.push(DataQuality::Unknown);
        return;
    };
    for key in ["level", "quality_level", "status", "data_quality", "quality"] {
        if let Some(inner) = object.get(key) {
            explicit_quality_levels(inner, out);
        }
    }
    for key in ["quote", "daily_bars", "technical"] {
        if let Some(inner) = object.get(key) {
            explicit_quality_levels(inner, out);
        }
    }
    if let Some(overview) = object.get("analysis_context_pack_overview").and_then(Value::as_object) {
        if let Some(inner) = overview.get("data_quality") {
            explicit_quality_levels(inner, out);
        }
    }
}

pub fn normalize_data_quality(value: &Value) -> DataQuality {
    let mut levels = Vec::new();
    explicit_quality_levels(value, &mut levels);
    levels
        .into_iter()
        .filter(|level| *level != DataQuality::Unknown)
        .max_by_key(|level| level.severity())
        .unwrap_or(DataQuality::Unknown)
}

// ---------------------------------------------------------------------------
// Lifecycle / TTL
// ---------------------------------------------------------------------------

pub fn default_horizon(action: &str, market_phase: Option<&str>) -> &'static str {
    if action == "alert" || market_phase.is_some_and(|p| INTRADAY_PHASES.contains(&p)) {
        "intraday"
    } else {
        "3d"
    }
}

pub fn intraday_fallback_hours(market: &str) -> f64 {
    match market {
        "cn" => 4.0,
        "hk" => 5.5,
        "us" => 6.5,
        _ => 4.0,
    }
}

pub fn horizon_days(horizon: Option<&str>) -> Option<i64> {
    match horizon {
        Some("1d") => Some(1),
        Some("3d") => Some(3),
        Some("5d") => Some(5),
        Some("10d") => Some(10),
        _ => None,
    }
}

fn metadata_minutes(metadata: &Value, field: &str) -> Option<i64> {
    let value = metadata.get("market_phase_summary")?.get(field)?;
    let number = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    Some(number as i64)
}

/// Compute `expires_at` from a base instant, matching `_expires_at_from_base`.
pub fn expires_at_from_base(
    horizon: Option<&str>,
    market: &str,
    metadata: &Value,
    base: DateTime<chrono::Utc>,
) -> Option<DateTime<chrono::Utc>> {
    if horizon == Some("intraday") {
        if let Some(minutes) = metadata_minutes(metadata, "minutes_to_close") {
            return Some(base + Duration::minutes(minutes));
        }
        if let Some(minutes) = metadata_minutes(metadata, "minutes_to_open") {
            let fallback_minutes = (intraday_fallback_hours(market) * 60.0) as i64;
            return Some(base + Duration::minutes(minutes + fallback_minutes));
        }
        return Some(base + Duration::seconds((intraday_fallback_hours(market) * 3600.0) as i64));
    }
    horizon_days(horizon).map(|days| base + Duration::days(days))
}

pub fn parse_datetime(value: &str) -> Option<DateTime<chrono::Utc>> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return Some(dt.with_timezone(&chrono::Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(naive.and_utc());
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S") {
        return Some(naive.and_utc());
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Some(date.and_hms_opt(0, 0, 0)?.and_utc());
    }
    None
}

/// Serializes UTC instants the way upstream stores them: ISO-8601 without a
/// timezone suffix, in UTC.
pub fn format_timestamp(value: DateTime<chrono::Utc>) -> String {
    let naive = value.naive_utc();
    if naive.nanosecond() == 0 {
        naive.format("%Y-%m-%dT%H:%M:%S").to_string()
    } else {
        naive.format("%Y-%m-%dT%H:%M:%S%.6f").to_string()
    }
}

pub fn now_utc() -> DateTime<chrono::Utc> {
    chrono::Utc::now()
}

pub fn is_expired(expires_at: Option<&str>, now: DateTime<chrono::Utc>) -> bool {
    expires_at
        .and_then(parse_datetime)
        .is_some_and(|expires| expires <= now)
}

// ---------------------------------------------------------------------------
// Reassessment policy (guardrail)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Candidate {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub score: Option<i64>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub horizon: Option<String>,
    #[serde(default)]
    pub entry_low: Option<f64>,
    #[serde(default)]
    pub entry_high: Option<f64>,
    #[serde(default)]
    pub stop_loss: Option<f64>,
    #[serde(default)]
    pub target_price: Option<f64>,
    #[serde(default)]
    pub invalidation: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub risk_summary: Option<String>,
    #[serde(default)]
    pub watch_conditions: Option<String>,
    #[serde(default)]
    pub market_phase: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailResult {
    pub raw_action: String,
    pub final_action: String,
    pub passed: bool,
    pub violations: Vec<String>,
    pub adjustments: Vec<String>,
    pub adjusted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuardrailWarning {
    pub code: String,
    pub message: Option<String>,
    pub params: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct PolicyResult {
    pub candidate: Candidate,
    pub guardrail: GuardrailResult,
    pub warnings: Vec<GuardrailWarning>,
    pub blocked_reason: Option<String>,
    pub scoring_breakdown: Value,
}

fn price_violations(candidate: &Candidate) -> Vec<String> {
    let mut violations = Vec::new();
    if let (Some(low), Some(high)) = (candidate.entry_low, candidate.entry_high) {
        if low > high {
            violations.push("entry_range_invalid".into());
        }
    }
    if let (Some(stop), Some(target)) = (candidate.stop_loss, candidate.target_price) {
        if stop >= target {
            violations.push("stop_loss_not_below_target_price".into());
        }
    }
    if let (Some(stop), Some(high)) = (candidate.stop_loss, candidate.entry_high) {
        if stop >= high {
            violations.push("stop_loss_not_below_entry_high".into());
        }
    }
    if let (Some(target), Some(low)) = (candidate.target_price, candidate.entry_low) {
        if target <= low {
            violations.push("target_price_not_above_entry_low".into());
        }
    }
    violations
}

pub fn apply_profile_policy(
    candidate: &Candidate,
    decision_profile: &str,
    data_quality: DataQuality,
) -> PolicyResult {
    let mut normalized = candidate.clone();
    if normalized
        .horizon
        .as_deref()
        .is_none_or(|h| h.trim().is_empty())
    {
        normalized.horizon = Some(
            default_horizon(&normalized.action, normalized.market_phase.as_deref()).to_owned(),
        );
    }

    let mut violations: Vec<String> = Vec::new();
    let mut adjustments: Vec<String> = Vec::new();
    let raw_action = normalized.action.clone();
    let mut final_action = raw_action.clone();
    let mut passed = true;

    if matches!(raw_action.as_str(), "buy" | "add") {
        if normalized.horizon.as_deref().is_none_or(|h| h.is_empty()) {
            violations.push("missing_horizon".into());
        }
        if normalized.invalidation.as_deref().is_none_or(|v| v.trim().is_empty())
            && normalized.stop_loss.is_none()
        {
            violations.push("missing_invalidation_or_stop_loss".into());
        }
        if matches!(data_quality, DataQuality::Poor | DataQuality::Unknown) {
            violations.push("insufficient_data_quality".into());
        }
        match normalized.confidence {
            None => violations.push("missing_confidence".into()),
            Some(confidence) if confidence < MIN_ACTIONABLE_CONFIDENCE => {
                violations.push("confidence_below_actionable_threshold".into());
            }
            _ => {}
        }
        let has_invalidation = normalized
            .invalidation
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());
        if decision_profile == "aggressive" && !has_invalidation {
            violations.push("aggressive_missing_explicit_invalidation".into());
        }
        if decision_profile == "aggressive" && normalized.horizon.as_deref() == Some("long") {
            violations.push("aggressive_horizon_long_not_allowed".into());
        }
        violations.extend(price_violations(&normalized));
    }

    if matches!(raw_action.as_str(), "buy" | "add") && !violations.is_empty() {
        let has_price_violation = violations
            .iter()
            .any(|code| PRICE_RELATIONSHIP_VIOLATIONS.contains(&code.as_str()));
        final_action = if has_price_violation { "alert" } else { "watch" }.to_owned();
        adjustments.push("action_downgraded_by_guardrail".into());
        passed = !has_price_violation;
    }

    let adjusted = raw_action != final_action || !adjustments.is_empty();
    let guardrail = GuardrailResult {
        raw_action: raw_action.clone(),
        final_action: final_action.clone(),
        passed,
        violations: violations.clone(),
        adjustments: adjustments.clone(),
        adjusted,
    };
    normalized.action = final_action.clone();

    let mut warnings = Vec::new();
    if adjusted {
        warnings.push(GuardrailWarning {
            code: "action_adjusted_by_guardrail".into(),
            message: Some(format!(
                "原始动作 {raw_action} 已由风控调整为 {final_action}。"
            )),
            params: Some(serde_json::json!({
                "raw_action": raw_action,
                "final_action": final_action,
            })),
        });
    }
    if !passed {
        warnings.push(GuardrailWarning {
            code: "action_blocked_by_guardrail".into(),
            message: Some("重评估结果未通过持久化风控，未保存为决策信号。".into()),
            params: Some(serde_json::json!({
                "raw_action": raw_action,
                "final_action": final_action,
                "violations": violations,
            })),
        });
    }
    let blocked_reason = (!passed).then(|| "actionable_signal_blocked_by_guardrail".to_owned());
    let scoring_breakdown = serde_json::json!({
        "raw_action": candidate.action,
        "final_action": final_action,
        "decision_profile": decision_profile,
        "score": candidate.score,
        "confidence": candidate.confidence,
        "data_quality_level": data_quality.as_str(),
        "policy": "minimal_deterministic",
    });

    PolicyResult {
        candidate: normalized,
        guardrail,
        warnings,
        blocked_reason,
        scoring_breakdown,
    }
}

pub fn opposing_actions(action: &str) -> Vec<&'static str> {
    if BULLISH_ACTIONS.contains(&action) {
        DEFENSIVE_ACTIONS.to_vec()
    } else if DEFENSIVE_ACTIONS.contains(&action) {
        BULLISH_ACTIONS.to_vec()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_bands_match_canonical_scale() {
        assert_eq!(action_for_score(Some(100)), Some("buy"));
        assert_eq!(action_for_score(Some(80)), Some("buy"));
        assert_eq!(action_for_score(Some(79)), Some("buy"));
        assert_eq!(action_for_score(Some(60)), Some("buy"));
        assert_eq!(action_for_score(Some(59)), Some("watch"));
        assert_eq!(action_for_score(Some(40)), Some("watch"));
        assert_eq!(action_for_score(Some(39)), Some("reduce"));
        assert_eq!(action_for_score(Some(20)), Some("reduce"));
        assert_eq!(action_for_score(Some(19)), Some("sell"));
        assert_eq!(action_for_score(Some(0)), Some("sell"));
        assert_eq!(action_for_score(Some(101)), None);
        assert_eq!(action_for_score(Some(-1)), None);
    }

    #[test]
    fn neutral_action_alignment_respects_guardrail() {
        assert_eq!(align_action_with_score("hold", Some(72), None), ("buy".to_owned(), true));
        assert_eq!(align_action_with_score("watch", Some(72), None), ("buy".to_owned(), true));
        assert_eq!(align_action_with_score("hold", Some(30), None), ("reduce".to_owned(), true));
        assert_eq!(align_action_with_score("hold", Some(10), None), ("sell".to_owned(), true));
        assert_eq!(
            align_action_with_score("hold", Some(72), Some("待回踩确认")),
            ("hold".to_owned(), false)
        );
        assert_eq!(align_action_with_score("hold", Some(50), None), ("hold".to_owned(), false));
        assert_eq!(align_action_with_score("sell", Some(82), None), ("sell".to_owned(), false));
        assert_eq!(align_action_with_score("buy", Some(82), None), ("buy".to_owned(), false));
    }

    #[test]
    fn plan_quality_slots() {
        let unknown = PlanSlots::default();
        assert_eq!(derive_plan_quality(None, &unknown), "unknown");
        let minimal = PlanSlots { action: Some("buy"), ..Default::default() };
        assert_eq!(derive_plan_quality(None, &minimal), "minimal");
        let partial = PlanSlots {
            action: Some("buy"),
            entry_low: Some(10.0),
            stop_loss: Some(9.0),
            ..Default::default()
        };
        assert_eq!(derive_plan_quality(None, &partial), "partial");
        let complete = PlanSlots {
            action: Some("buy"),
            entry_low: Some(10.0),
            stop_loss: Some(9.0),
            target_price: Some(12.0),
            invalidation: Some("跌破 9 元"),
            ..Default::default()
        };
        assert_eq!(derive_plan_quality(None, &complete), "complete");
        assert_eq!(derive_plan_quality(Some("minimal"), &complete), "minimal");
    }

    #[test]
    fn data_quality_takes_most_severe_explicit_level() {
        use serde_json::json;
        assert_eq!(normalize_data_quality(&json!("goOD")), DataQuality::High);
        assert_eq!(normalize_data_quality(&json!("usable")), DataQuality::Medium);
        assert_eq!(normalize_data_quality(&json!("partial")), DataQuality::Low);
        assert_eq!(normalize_data_quality(&json!("fetch_failed")), DataQuality::Poor);
        assert_eq!(normalize_data_quality(&json!("nonsense")), DataQuality::Unknown);
        assert_eq!(
            normalize_data_quality(&json!({"level": "high", "quote": {"status": "stale"}})),
            DataQuality::Low
        );
        assert_eq!(
            normalize_data_quality(&json!({
                "analysis_context_pack_overview": {"data_quality": "poor"},
                "daily_bars": {"quality": "good"}
            })),
            DataQuality::Poor
        );
        assert_eq!(normalize_data_quality(&json!({"level": "unknown"})), DataQuality::Unknown);
        assert_eq!(normalize_data_quality(&json!({})), DataQuality::Unknown);
    }

    #[test]
    fn lifecycle_defaults_match_upstream() {
        assert_eq!(default_horizon("buy", None), "3d");
        assert_eq!(default_horizon("buy", Some("postmarket")), "3d");
        assert_eq!(default_horizon("alert", None), "intraday");
        assert_eq!(default_horizon("buy", Some("lunch_break")), "intraday");
        assert_eq!(intraday_fallback_hours("cn"), 4.0);
        assert_eq!(intraday_fallback_hours("hk"), 5.5);
        assert_eq!(intraday_fallback_hours("us"), 6.5);
        assert_eq!(intraday_fallback_hours("jp"), 4.0);
        assert_eq!(horizon_days(Some("3d")), Some(3));
        assert_eq!(horizon_days(Some("swing")), None);
        assert_eq!(horizon_days(Some("long")), None);
    }

    #[test]
    fn ttl_uses_phase_minutes_then_fallback() {
        let base = parse_datetime("2024-01-02T02:00:00").unwrap();
        let empty = serde_json::json!({});
        assert_eq!(
            expires_at_from_base(Some("intraday"), "cn", &empty, base),
            Some(base + Duration::hours(4))
        );
        let to_close = serde_json::json!({"market_phase_summary": {"minutes_to_close": 45}});
        assert_eq!(
            expires_at_from_base(Some("intraday"), "cn", &to_close, base),
            Some(base + Duration::minutes(45))
        );
        let to_open = serde_json::json!({"market_phase_summary": {"minutes_to_open": 30}});
        assert_eq!(
            expires_at_from_base(Some("intraday"), "hk", &to_open, base),
            Some(base + Duration::minutes(30 + 330))
        );
        assert_eq!(
            expires_at_from_base(Some("3d"), "cn", &empty, base),
            Some(base + Duration::days(3))
        );
        assert_eq!(expires_at_from_base(Some("swing"), "cn", &empty, base), None);
    }

    #[test]
    fn guardrail_downgrades_missing_confidence_to_watch_and_blocks_price_errors() {
        let candidate = Candidate {
            action: "buy".into(),
            score: Some(80),
            confidence: None,
            horizon: Some("3d".into()),
            invalidation: Some("跌破止损".into()),
            ..Default::default()
        };
        let result = apply_profile_policy(&candidate, "balanced", DataQuality::High);
        assert_eq!(result.candidate.action, "watch");
        assert!(result.guardrail.passed);
        assert!(result.guardrail.adjusted);
        assert!(result.guardrail.violations.contains(&"missing_confidence".to_owned()));
        assert!(result.blocked_reason.is_none());

        let broken = Candidate {
            action: "buy".into(),
            confidence: Some(0.8),
            horizon: Some("3d".into()),
            entry_low: Some(100.0),
            entry_high: Some(95.0),
            stop_loss: Some(96.0),
            target_price: Some(94.0),
            ..Default::default()
        };
        let result = apply_profile_policy(&broken, "balanced", DataQuality::High);
        assert_eq!(result.candidate.action, "alert");
        assert!(!result.guardrail.passed);
        assert!(result.guardrail.violations.contains(&"entry_range_invalid".to_owned()));
        assert_eq!(
            result.blocked_reason.as_deref(),
            Some("actionable_signal_blocked_by_guardrail")
        );
    }

    #[test]
    fn aggressive_requires_explicit_invalidation_and_rejects_long_horizon() {
        let candidate = Candidate {
            action: "add".into(),
            confidence: Some(0.9),
            horizon: Some("long".into()),
            stop_loss: Some(9.0),
            ..Default::default()
        };
        let result = apply_profile_policy(&candidate, "aggressive", DataQuality::High);
        assert_eq!(result.candidate.action, "watch");
        assert!(result.guardrail.violations.contains(&"aggressive_missing_explicit_invalidation".to_owned()));
        assert!(result.guardrail.violations.contains(&"aggressive_horizon_long_not_allowed".to_owned()));
        assert!(result.guardrail.passed);
    }

    #[test]
    fn opposing_actions_pairs() {
        assert_eq!(opposing_actions("buy"), vec!["reduce", "sell", "avoid"]);
        assert_eq!(opposing_actions("avoid"), vec!["buy", "add"]);
        assert!(opposing_actions("hold").is_empty());
        assert!(opposing_actions("watch").is_empty());
        assert!(opposing_actions("alert").is_empty());
    }

    #[test]
    fn stock_code_normalization_matches_upstream_shapes() {
        assert_eq!(normalize_stock_code("SH600519", Some("cn")), "600519");
        assert_eq!(normalize_stock_code("600519.SH", None), "600519");
        assert_eq!(normalize_stock_code("600519", None), "600519");
        assert_eq!(normalize_stock_code("1810.HK", None), "HK01810");
        assert_eq!(normalize_stock_code("HK00700", None), "HK00700");
        assert_eq!(normalize_stock_code("hK700", None), "HK00700");
        assert_eq!(normalize_stock_code("aapl", Some("us")), "AAPL");
        assert_eq!(stock_filter_codes("00700", None), vec!["00700", "HK00700"]);
        assert_eq!(stock_filter_codes("HK00700", Some("hk")), vec!["HK00700"]);
    }
}

