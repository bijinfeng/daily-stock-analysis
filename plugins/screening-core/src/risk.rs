//! Independent risk overlay and portfolio concentration overlay.
//!
//! Ported from upstream `src/services/screening/risk.py`.

use serde_json::{Map, Value};

use crate::models::Pick;
use crate::normalize::{py_round, unique_strings};

#[derive(Debug, Clone)]
pub struct RiskProfile {
    pub chase_change_pct: f64,
    pub chase_points: f64,
    pub breakdown_change_pct: f64,
    pub breakdown_points: f64,
    pub abnormal_volume_ratio: f64,
    pub abnormal_volume_ratio_points: f64,
    pub high_turnover_rate: f64,
    pub high_turnover_points: f64,
    pub invalid_pe_points: f64,
    pub high_pb: f64,
    pub high_pb_points: f64,
    pub weak_signal_score: f64,
    pub weak_signal_points: f64,
    pub macd_bearish_points: f64,
    pub rsi_overbought_points: f64,
    pub low_llm_confidence: f64,
    pub low_llm_confidence_points: f64,
    pub llm_risk_points: f64,
    pub llm_risk_points_cap: f64,
    pub deep_risk_points: f64,
    pub deep_risk_points_cap: f64,
    pub low_daily_quality_score: f64,
    pub low_daily_quality_points: f64,
    pub bad_daily_quality_flag_points: f64,
    pub stale_daily_cache_points: f64,
    pub fallback_daily_errors_points: f64,
    pub fetch_failed_daily_points: f64,
}

impl Default for RiskProfile {
    fn default() -> Self {
        Self {
            chase_change_pct: 8.0,
            chase_points: 4.0,
            breakdown_change_pct: -7.0,
            breakdown_points: 3.5,
            abnormal_volume_ratio: 6.0,
            abnormal_volume_ratio_points: 3.0,
            high_turnover_rate: 15.0,
            high_turnover_points: 3.0,
            invalid_pe_points: 3.0,
            high_pb: 8.0,
            high_pb_points: 2.0,
            weak_signal_score: 45.0,
            weak_signal_points: 2.5,
            macd_bearish_points: 2.0,
            rsi_overbought_points: 1.5,
            low_llm_confidence: 0.35,
            low_llm_confidence_points: 1.5,
            llm_risk_points: 1.2,
            llm_risk_points_cap: 4.0,
            deep_risk_points: 1.5,
            deep_risk_points_cap: 4.5,
            low_daily_quality_score: 70.0,
            low_daily_quality_points: 2.0,
            bad_daily_quality_flag_points: 3.0,
            stale_daily_cache_points: 2.5,
            fallback_daily_errors_points: 1.5,
            fetch_failed_daily_points: 6.0,
        }
    }
}

impl RiskProfile {
    pub fn from_map(profile: Option<&Map<String, Value>>) -> Self {
        let mut out = RiskProfile::default();
        let Some(map) = profile else {
            return out;
        };
        let mut set = |key: &str, slot: &mut f64| {
            if let Some(value) = map.get(key).and_then(Value::as_f64) {
                *slot = value;
            }
        };
        set("chase_change_pct", &mut out.chase_change_pct);
        set("chase_points", &mut out.chase_points);
        set("breakdown_change_pct", &mut out.breakdown_change_pct);
        set("breakdown_points", &mut out.breakdown_points);
        set("abnormal_volume_ratio", &mut out.abnormal_volume_ratio);
        set(
            "abnormal_volume_ratio_points",
            &mut out.abnormal_volume_ratio_points,
        );
        set("high_turnover_rate", &mut out.high_turnover_rate);
        set("high_turnover_points", &mut out.high_turnover_points);
        set("invalid_pe_points", &mut out.invalid_pe_points);
        set("high_pb", &mut out.high_pb);
        set("high_pb_points", &mut out.high_pb_points);
        set("weak_signal_score", &mut out.weak_signal_score);
        set("weak_signal_points", &mut out.weak_signal_points);
        set("macd_bearish_points", &mut out.macd_bearish_points);
        set("rsi_overbought_points", &mut out.rsi_overbought_points);
        set("low_llm_confidence", &mut out.low_llm_confidence);
        set(
            "low_llm_confidence_points",
            &mut out.low_llm_confidence_points,
        );
        set("llm_risk_points", &mut out.llm_risk_points);
        set("llm_risk_points_cap", &mut out.llm_risk_points_cap);
        set("deep_risk_points", &mut out.deep_risk_points);
        set("deep_risk_points_cap", &mut out.deep_risk_points_cap);
        set("low_daily_quality_score", &mut out.low_daily_quality_score);
        set(
            "low_daily_quality_points",
            &mut out.low_daily_quality_points,
        );
        set(
            "bad_daily_quality_flag_points",
            &mut out.bad_daily_quality_flag_points,
        );
        set(
            "stale_daily_cache_points",
            &mut out.stale_daily_cache_points,
        );
        set(
            "fallback_daily_errors_points",
            &mut out.fallback_daily_errors_points,
        );
        set(
            "fetch_failed_daily_points",
            &mut out.fetch_failed_daily_points,
        );
        out
    }
}

const DEFAULT_PORTFOLIO_BUCKETS: [(&str, &[&str]); 7] = [
    ("金融", &["券商", "银行", "保险", "金融"]),
    ("地产链", &["地产", "房地产", "建材", "家居", "物业"]),
    ("新能源", &["新能源", "光伏", "锂电", "电池", "储能"]),
    ("AI算力", &["AI算力", "算力", "数据中心", "服务器", "光模块"]),
    ("消费", &["白酒", "食品", "家电", "零售", "消费"]),
    ("医药", &["医药", "医疗", "创新药"]),
    ("半导体", &["半导体", "芯片"]),
];

fn daily_quality_flag_set(value: &str) -> Vec<String> {
    let text = value.trim();
    if text.is_empty() || ["nan", "none", "<na>"].contains(&text.to_lowercase().as_str()) {
        return Vec::new();
    }
    let mut normalized = text.to_owned();
    for separator in [",", "，", "|", " "] {
        normalized = normalized.replace(separator, ";");
    }
    normalized
        .split(';')
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

fn risk_level(points: f64, max_penalty: f64) -> &'static str {
    if max_penalty <= 0.0 {
        return "low";
    }
    if points >= max_penalty * 0.66 {
        "high"
    } else if points >= max_penalty * 0.33 {
        "medium"
    } else {
        "low"
    }
}

fn assess_daily_data_risk(pick: &Pick, profile: &RiskProfile) -> (f64, Vec<String>) {
    let mut points = 0.0;
    let mut flags: Vec<String> = Vec::new();
    if let Some(score) = pick.daily_quality_score {
        if score < profile.low_daily_quality_score {
            points += profile.low_daily_quality_points;
            flags.push("low_daily_quality".into());
        }
    }
    let quality_flags = daily_quality_flag_set(&pick.daily_quality_flags);
    let has = |needle: &str| quality_flags.iter().any(|flag| flag == needle);
    if has("fetch_failed") {
        points += profile.fetch_failed_daily_points;
        flags.push("daily_fetch_failed".into());
    }
    if has("stale_cache") {
        points += profile.stale_daily_cache_points;
        flags.push("daily_stale_cache".into());
    }
    if has("fallback_errors") {
        points += profile.fallback_daily_errors_points;
        flags.push("daily_source_fallback_errors".into());
    }
    if ["invalid_ohlc", "non_positive_price", "negative_volume"]
        .iter()
        .any(|severe| has(severe))
    {
        points += profile.bad_daily_quality_flag_points;
        flags.push("bad_daily_quality_flags".into());
    }
    (points, flags)
}

/// Return risk points and human-readable flags for one pick.
pub fn assess_pick_risk(pick: &Pick, profile: &RiskProfile) -> (f64, Vec<String>) {
    let mut points = 0.0;
    let mut flags: Vec<String> = Vec::new();

    if pick.change_pct >= profile.chase_change_pct {
        points += profile.chase_points;
        flags.push("single_day_chase_risk".into());
    } else if pick.change_pct <= profile.breakdown_change_pct {
        points += profile.breakdown_points;
        flags.push("single_day_breakdown_risk".into());
    }
    if let Some(value) = pick.volume_ratio {
        if value >= profile.abnormal_volume_ratio {
            points += profile.abnormal_volume_ratio_points;
            flags.push("abnormal_volume_ratio".into());
        }
    }
    if let Some(value) = pick.turnover_rate {
        if value >= profile.high_turnover_rate {
            points += profile.high_turnover_points;
            flags.push("high_turnover".into());
        }
    }
    if let Some(value) = pick.pe_ratio {
        if value <= 0.0 {
            points += profile.invalid_pe_points;
            flags.push("negative_or_invalid_pe".into());
        }
    }
    if let Some(value) = pick.pb_ratio {
        if value >= profile.high_pb {
            points += profile.high_pb_points;
            flags.push("high_pb".into());
        }
    }
    if let Some(value) = pick.signal_score {
        if value < profile.weak_signal_score {
            points += profile.weak_signal_points;
            flags.push("weak_daily_signal".into());
        }
    }
    if pick.macd_status == "bearish" {
        points += profile.macd_bearish_points;
        flags.push("macd_bearish".into());
    }
    if pick.rsi_status == "overbought" {
        points += profile.rsi_overbought_points;
        flags.push("rsi_overbought".into());
    }
    if let Some(value) = pick.llm_confidence {
        if value < profile.low_llm_confidence {
            points += profile.low_llm_confidence_points;
            flags.push("low_llm_confidence".into());
        }
    }
    let (daily_points, daily_flags) = assess_daily_data_risk(pick, profile);
    points += daily_points;
    flags.extend(daily_flags);

    let llm_risks: Vec<&String> = pick.llm_risks.iter().filter(|r| !r.is_empty()).collect();
    if !llm_risks.is_empty() {
        points += ((llm_risks.len() as f64) * profile.llm_risk_points).min(profile.llm_risk_points_cap);
        flags.extend(llm_risks.into_iter().cloned());
    }
    if !pick.deep_analysis_risk_flags.is_empty() {
        points += ((pick.deep_analysis_risk_flags.len() as f64) * profile.deep_risk_points)
            .min(profile.deep_risk_points_cap);
        flags.extend(pick.deep_analysis_risk_flags.iter().cloned());
    }
    (points, unique_strings(flags))
}

/// Attach risk flags and subtract a bounded penalty from `final_score`.
///
/// Returns the kept picks (sorted, re-ranked) and degradation messages.
pub fn apply_risk_overlay(
    picks: Vec<Pick>,
    max_penalty: f64,
    veto_high_risk: bool,
    profile: Option<&Map<String, Value>>,
) -> (Vec<Pick>, Vec<String>) {
    if picks.is_empty() {
        return (picks, Vec::new());
    }
    let max_penalty = max_penalty.max(0.0);
    let risk_profile = RiskProfile::from_map(profile);
    let mut degradation: Vec<String> = Vec::new();
    let mut kept: Vec<Pick> = Vec::new();
    for mut pick in picks {
        let (points, flags) = assess_pick_risk(&pick, &risk_profile);
        let penalty = points.min(max_penalty);
        pick.risk_penalty = py_round(penalty, 4);
        pick.risk_score = Some(py_round(
            if max_penalty == 0.0 {
                0.0
            } else {
                (points / max_penalty * 100.0).min(100.0)
            },
            4,
        ));
        pick.risk_level = risk_level(points, max_penalty).to_owned();
        let mut merged = pick.risk_flags.clone();
        merged.extend(flags);
        pick.risk_flags = unique_strings(merged);
        pick.final_score = py_round(pick.final_score - penalty, 4);
        pick.excluded_by_risk = veto_high_risk && pick.risk_level == "high";
        if pick.excluded_by_risk {
            degradation.push(format!(
                "Risk veto excluded {}: {}",
                pick.code,
                pick.risk_flags.join(", ")
            ));
            continue;
        }
        kept.push(pick);
    }
    kept.sort_by(|a, b| {
        b.final_score
            .partial_cmp(&a.final_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (index, pick) in kept.iter_mut().enumerate() {
        pick.rank = index as i64 + 1;
    }
    (kept, degradation)
}

fn canonical_sector(label: &str) -> String {
    let cleaned: String = label.trim().chars().take(40).collect();
    if cleaned.is_empty() {
        return String::new();
    }
    let aliases: [(&str, &[&str]); 9] = [
        ("券商", &["券商", "证券"]),
        ("银行", &["银行"]),
        ("保险", &["保险"]),
        ("地产", &["地产", "房地产"]),
        ("医药", &["医药", "医疗", "创新药"]),
        ("白酒", &["白酒", "酿酒"]),
        ("半导体", &["半导体", "芯片"]),
        ("AI算力", &["AI算力", "算力", "数据中心"]),
        ("新能源", &["新能源", "光伏", "锂电", "电池"]),
    ];
    for (canonical, needles) in aliases {
        if needles.iter().any(|needle| cleaned.contains(needle)) {
            return canonical.to_owned();
        }
    }
    cleaned
}

fn pick_sector(pick: &Pick) -> String {
    if !pick.llm_sector.is_empty() {
        pick.llm_sector.clone()
    } else {
        pick.industry.clone()
    }
}

fn portfolio_buckets(custom: Option<&Value>) -> Vec<(String, Vec<String>)> {
    let mut map: Vec<(String, Vec<String>)> = DEFAULT_PORTFOLIO_BUCKETS
        .iter()
        .map(|(bucket, needles)| {
            (
                (*bucket).to_owned(),
                needles.iter().map(|n| (*n).to_owned()).collect(),
            )
        })
        .collect();
    let Some(Value::Object(custom_map)) = custom else {
        return map;
    };
    for (bucket, needles) in custom_map {
        let items: Vec<String> = match needles {
            Value::String(text) => vec![text.clone()],
            // JSON strings would keep their quotes through `Value::to_string`,
            // so match Python's `str(item)` on plain strings.
            Value::Array(list) => list
                .iter()
                .map(|item| match item {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .collect(),
            _ => continue,
        };
        if items.is_empty() {
            continue;
        }
        if let Some(existing) = map.iter_mut().find(|(name, _)| name == bucket) {
            existing.1 = items;
        } else {
            map.push((bucket.clone(), items));
        }
    }
    map
}

fn portfolio_bucket(sector: &str, theme: &str, buckets: &[(String, Vec<String>)]) -> String {
    let text = format!("{sector} {theme}");
    for (bucket, needles) in buckets {
        if needles.iter().any(|needle| text.contains(needle.as_str())) {
            return bucket.clone();
        }
    }
    sector.to_owned()
}

fn format_penalty_codes(items: &[(String, String, f64)], limit: usize) -> String {
    let mut shown: Vec<String> = items
        .iter()
        .take(limit)
        .map(|(code, sector, penalty)| format!("{code}:{sector}(-{penalty:.1})"))
        .collect();
    if items.len() > limit {
        shown.push(format!("+{} more", items.len() - limit));
    }
    shown.join(",")
}

/// Penalize repeated LLM sectors so the Top N is not a single crowded trade.
pub fn apply_portfolio_overlay(
    picks: Vec<Pick>,
    max_same_sector: i64,
    concentration_penalty: f64,
    profile: Option<&Map<String, Value>>,
) -> (Vec<Pick>, Vec<String>) {
    if picks.is_empty() {
        return (picks, Vec::new());
    }
    let empty = Map::new();
    let portfolio_profile = profile.unwrap_or(&empty);
    let max_same_sector = portfolio_profile
        .get("max_same_bucket")
        .and_then(Value::as_f64)
        .map(|value| value as i64)
        .unwrap_or(max_same_sector)
        .max(1);
    let penalty_step = portfolio_profile
        .get("concentration_penalty")
        .and_then(Value::as_f64)
        .unwrap_or(concentration_penalty)
        .max(0.0);
    if portfolio_profile.get("mode").and_then(Value::as_str) == Some("hard_cap") {
        let mut counts: Vec<(String, i64)> = Vec::new();
        let total_before = picks.len();
        let mut ordered = picks;
        ordered.sort_by(|a, b| {
            b.final_score
                .partial_cmp(&a.final_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut selected: Vec<Pick> = Vec::new();
        for mut pick in ordered {
            let sector = if !pick.industry.is_empty() {
                pick.industry.trim().to_lowercase()
            } else {
                pick.llm_sector.trim().to_lowercase()
            };
            if !sector.is_empty() {
                let count = counts
                    .iter()
                    .find(|(name, _)| name == &sector)
                    .map(|(_, count)| *count)
                    .unwrap_or(0);
                if count >= max_same_sector {
                    continue;
                }
                if let Some(entry) = counts.iter_mut().find(|(name, _)| name == &sector) {
                    entry.1 += 1;
                } else {
                    counts.push((sector, 1));
                }
            }
            pick.rank = selected.len() as i64 + 1;
            selected.push(pick);
        }
        let removed = total_before.saturating_sub(selected.len());
        let mut notes = Vec::new();
        if removed > 0 {
            notes.push(format!(
                "Sector cap {max_same_sector}: excluded {removed} candidates"
            ));
        }
        return (selected, notes);
    }
    if penalty_step == 0.0 {
        let mut ordered = picks;
        ordered.sort_by(|a, b| {
            b.final_score
                .partial_cmp(&a.final_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return (ordered, Vec::new());
    }
    let mut ordered = picks;
    ordered.sort_by(|a, b| {
        b.final_score
            .partial_cmp(&a.final_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if !ordered
        .iter()
        .any(|pick| !canonical_sector(&pick_sector(pick)).is_empty())
    {
        return (ordered, Vec::new());
    }
    let buckets = portfolio_buckets(portfolio_profile.get("buckets"));
    let mut bucket_counts: Vec<(String, i64)> = Vec::new();
    let mut bucket_penalties: Vec<(String, Vec<(String, String, f64)>)> = Vec::new();
    for pick in &mut ordered {
        let sector = canonical_sector(&pick_sector(pick));
        if sector.is_empty() {
            continue;
        }
        let bucket = portfolio_bucket(&sector, &pick.llm_theme, &buckets);
        let count = bucket_counts
            .iter()
            .find(|(name, _)| name == &bucket)
            .map(|(_, count)| *count)
            .unwrap_or(0)
            + 1;
        if let Some(entry) = bucket_counts.iter_mut().find(|(name, _)| name == &bucket) {
            entry.1 = count;
        } else {
            bucket_counts.push((bucket.clone(), count));
        }
        let excess = count - max_same_sector;
        if excess <= 0 {
            continue;
        }
        let penalty = (penalty_step * excess as f64).min(penalty_step * 3.0);
        let flag = format!("portfolio_sector_concentration:{bucket}");
        pick.portfolio_penalty = py_round(pick.portfolio_penalty + penalty, 4);
        let mut pf = pick.portfolio_flags.clone();
        pf.push(flag.clone());
        pick.portfolio_flags = unique_strings(pf);
        let mut rf = pick.risk_flags.clone();
        rf.push(flag);
        pick.risk_flags = unique_strings(rf);
        pick.final_score = py_round(pick.final_score - penalty, 4);
        if let Some((_, items)) = bucket_penalties.iter_mut().find(|(name, _)| name == &bucket) {
            items.push((pick.code.clone(), sector.clone(), penalty));
        } else {
            bucket_penalties.push((
                bucket.clone(),
                vec![(pick.code.clone(), sector.clone(), penalty)],
            ));
        }
    }
    ordered.sort_by(|a, b| {
        b.final_score
            .partial_cmp(&a.final_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (index, pick) in ordered.iter_mut().enumerate() {
        pick.rank = index as i64 + 1;
    }
    let notes: Vec<String> = bucket_penalties
        .iter()
        .map(|(bucket, items)| {
            format!(
                "Portfolio concentration bucket={bucket}: penalized={}, codes={}",
                items.len(),
                format_penalty_codes(items, 5)
            )
        })
        .collect();
    (ordered, notes)
}
