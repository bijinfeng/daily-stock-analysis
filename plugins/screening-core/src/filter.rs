//! L1 hard filters and single-snapshot condition checks.
//!
//! Ported from upstream `src/services/screening/filter.py`. Evaluation is
//! row-local so the core stays free of pandas: a "frame" is a slice of JSON
//! objects (the snapshot rows returned by a snapshot provider).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::models::{HardFilterConfig, HARD_FILTER_FIELDS};
use crate::normalize::coerce_number;

pub const MAX_SNAPSHOT_FIELDS: usize = 64;
pub const MAX_TEXT_VALUE_CHARS: usize = 256;

/// Raise-like error for missing required snapshot columns (upstream
/// `SnapshotFieldMissingError`).
#[derive(Debug, Clone, thiserror::Error)]
pub enum FilterError {
    #[error("snapshot field missing: {0}")]
    SnapshotFieldMissing(String),
    #[error("invalid snapshot: {0}")]
    InvalidSnapshot(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConditionCheck {
    pub filter: String,
    pub field: String,
    pub source_field: Option<String>,
    pub threshold: Value,
    pub current_value: Value,
    pub status: String,
    pub passed: Option<bool>,
    pub missing_reason: Option<String>,
}

fn column_aliases(field: &str) -> &'static [&'static str] {
    match field {
        "exclude_st" | "name" => &["name", "股票名称", "名称"],
        "amount" => &["amount", "成交额"],
        "price" => &["price", "最新价", "现价"],
        // `market_cap_min` / `pe_ttm_min` / `pb_min` strip their suffix to
        // these stems before lookup; upstream maps them to the snapshot
        // columns `total_mv` / `pe_ratio` / `pb_ratio`.
        "market_cap" | "total_mv" => &["total_mv", "总市值"],
        "pe_ttm" | "pe_ratio" => &["pe_ratio", "市盈率"],
        "pb" | "pb_ratio" => &["pb_ratio", "市净率"],
        "volume_ratio" => &["volume_ratio", "量比"],
        "turnover_rate" => &["turnover_rate", "换手率"],
        "change_pct" => &["change_pct", "涨跌幅"],
        "industry" => &["industry", "行业", "所属行业"],
        "concepts" => &["concepts", "概念", "概念题材"],
        _ => &[],
    }
}

/// Find the first present column among the canonical name and its aliases.
pub fn find_column<'a>(row: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    let Some(column) = row.keys().find(|key| key.as_str() == field) else {
        let aliases = column_aliases(field);
        if aliases.is_empty() {
            return None;
        }
        return aliases
            .iter()
            .copied()
            .find(|alias| row.contains_key(*alias));
    };
    return Some(column.as_str());
}

/// Canonical column lookup for aliased snapshot columns (e.g. `name`, `amount`),
/// returning the alias list's first present key.
pub fn find_aliased<'a>(
    row: &'a Map<String, Value>,
    candidates: &[&'static str],
) -> Option<(&'static str, &'a Value)> {
    candidates
        .iter()
        .copied()
        .find_map(|name| row.get(name).map(|value| (name, value)))
}

fn contains_st(raw: &str) -> bool {
    raw.contains("ST") || raw.contains('退')
}

/// Numeric min/max predicate: `pd.to_numeric(...).ge/le(value) & notna`.
fn numeric_compare(value: Option<&Value>, threshold: f64, is_min: bool) -> bool {
    let Some(number) = value.and_then(coerce_number) else {
        return false;
    };
    if is_min {
        number >= threshold
    } else {
        number <= threshold
    }
}

fn bool_true(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(true)))
}

fn whitelisted(value: Option<&Value>, allowed: &[String]) -> bool {
    let Some(value) = value else {
        return false;
    };
    let text = match value {
        Value::String(s) => s.clone(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        Value::Number(number) => number.to_string(),
        Value::Null => "None".to_owned(),
        other => other.to_string(),
    };
    allowed.iter().any(|item| item == &text)
}

/// Apply one hard-filter condition to a single row.
pub fn row_passes_condition(row: &Map<String, Value>, filters: &HardFilterConfig, name: &str) -> bool {
    if !filters.is_active(name) {
        return true;
    }
    match name {
        "exclude_st" => {
            let Some((_, value)) = find_aliased(row, &["name", "股票名称", "名称"]) else {
                return true;
            };
            match value {
                Value::String(text) => !contains_st(text),
                Value::Null => true,
                other => {
                    let text = other.to_string();
                    !contains_st(&text)
                }
            }
        }
        "require_ma_bullish" => bool_true(row.get("ma_bullish")),
        "require_price_above_ma20" => bool_true(row.get("price_above_ma20")),
        "macd_status_whitelist" => whitelisted(
            row.get("macd_status"),
            filters.macd_status_whitelist.as_deref().unwrap_or(&[]),
        ),
        "rsi_status_whitelist" => whitelisted(
            row.get("rsi_status"),
            filters.rsi_status_whitelist.as_deref().unwrap_or(&[]),
        ),
        _ => {
            let Some(threshold) = filters.numeric(name) else {
                return true;
            };
            let field = name
                .strip_suffix("_min")
                .or_else(|| name.strip_suffix("_max"))
                .unwrap_or(name);
            let is_min = name.ends_with("_min");
            let value = numeric_column_value(row, field);
            numeric_compare(value, threshold, is_min)
        }
    }
}

fn numeric_column_value<'a>(row: &'a Map<String, Value>, field: &str) -> Option<&'a Value> {
    match find_column(row, field) {
        Some(column) => row.get(column),
        None => None,
    }
}

/// Apply every active filter to one row. Missing observations fail closed,
/// matching pandas' `NaN` comparisons.
pub fn row_passes_filters(row: &Map<String, Value>, filters: &HardFilterConfig) -> bool {
    HARD_FILTER_FIELDS
        .iter()
        .all(|name| row_passes_condition(row, filters, name))
}

/// Return row indices (into `rows`) that pass all active filters.
pub fn matching_indices(rows: &[Value], filters: &HardFilterConfig) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let object = row.as_object()?;
            row_passes_filters(object, filters).then_some(index)
        })
        .collect()
}

/// Bounded, flat JSON snapshot validation (upstream `validate_check_snapshot`).
pub fn validate_check_snapshot(snapshot: &Value) -> Result<(), FilterError> {
    let Some(object) = snapshot.as_object() else {
        return Err(FilterError::InvalidSnapshot(
            "snapshot must be an object with 1 to 64 fields".into(),
        ));
    };
    if object.is_empty() || object.len() > MAX_SNAPSHOT_FIELDS {
        return Err(FilterError::InvalidSnapshot(
            "snapshot must be an object with 1 to 64 fields".into(),
        ));
    }
    for (key, value) in object {
        let key_len = key.chars().count();
        if key_len == 0 || key_len > 64 {
            return Err(FilterError::InvalidSnapshot(
                "snapshot field names must contain 1 to 64 characters".into(),
            ));
        }
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
            Value::String(text) => {
                if text.chars().count() > MAX_TEXT_VALUE_CHARS {
                    return Err(FilterError::InvalidSnapshot(
                        "snapshot text values must not exceed 256 characters".into(),
                    ));
                }
            }
            _ => {
                return Err(FilterError::InvalidSnapshot(
                    "snapshot values must be JSON scalars or null".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Evaluate every active condition independently on one supplied snapshot.
///
/// Missing or unusable observations are explicit (`missing`), never an inferred
/// passing result. No market data is loaded.
pub fn check_hard_filters(
    snapshot: &Value,
    filters: &HardFilterConfig,
) -> Result<Vec<ConditionCheck>, FilterError> {
    validate_check_snapshot(snapshot)?;
    let row = snapshot.as_object().expect("validated object");
    let mut checks: Vec<ConditionCheck> = Vec::new();
    for name in HARD_FILTER_FIELDS {
        if !filters.is_active(name) {
            continue;
        }
        // Python: field = name.removeprefix("require_").removesuffix("_whitelist")
        //         field = field.removesuffix("_min").removesuffix("_max")
        let mut field = name
            .strip_prefix("require_")
            .unwrap_or(name)
            .strip_suffix("_whitelist")
            .unwrap_or_else(|| name.strip_prefix("require_").unwrap_or(name))
            .to_owned();
        for suffix in ["_min", "_max"] {
            if let Some(stripped) = field.strip_suffix(suffix) {
                field = stripped.to_owned();
            }
        }

        let aliases: &[&str] = match field.as_str() {
            "exclude_st" => &["name", "股票名称", "名称"],
            "amount" => &["amount", "成交额"],
            "price" => &["price", "最新价", "现价"],
            "market_cap" => &["total_mv", "总市值"],
            "pe_ttm" => &["pe_ratio", "市盈率"],
            "pb" => &["pb_ratio", "市净率"],
            "volume_ratio" => &["volume_ratio", "量比"],
            "turnover_rate" => &["turnover_rate", "换手率"],
            "change_pct" => &["change_pct", "涨跌幅"],
            _ => &[],
        };
        let canonical_field = aliases.first().copied().unwrap_or(field.as_str()).to_owned();
        let column: Option<&str> = if aliases.is_empty() {
            row.contains_key(field.as_str()).then(|| field.as_str())
        } else {
            aliases
                .iter()
                .copied()
                .find(|key| row.contains_key(*key))
        };
        let current: Option<&Value> = column.and_then(|key| row.get(key));

        let numeric = name.ends_with("_min") || name.ends_with("_max");
        let mut reason: Option<String> = None;
        let mut observed: Value = Value::Null;
        let mut is_missing = true;
        match column {
            None => reason = Some("missing_field".into()),
            Some(_) => match current {
                None | Some(Value::Null) => reason = Some("missing_value".into()),
                Some(Value::String(text)) if text.trim().is_empty() => {
                    reason = Some("missing_value".into())
                }
                Some(value) => {
                    if numeric {
                        match numeric_observation(value) {
                            Ok(converted) => {
                                observed = converted;
                                is_missing = false;
                                if name == "exclude_st" && !matches!(observed, Value::String(_)) {
                                    reason = Some("invalid_text".into());
                                    is_missing = true;
                                }
                            }
                            Err(code) => reason = Some(code.into()),
                        }
                    } else if name == "exclude_st" && !matches!(value, Value::String(_)) {
                        reason = Some("invalid_text".into());
                    } else {
                        observed = value.clone();
                        is_missing = false;
                    }
                }
            },
        }

        let passed = if is_missing {
            None
        } else {
            Some(row_passes_condition(row, filters, name))
        };
        checks.push(ConditionCheck {
            filter: (*name).to_owned(),
            field: canonical_field,
            source_field: column.map(|key| key.to_owned()),
            threshold: threshold_value(filters, name),
            current_value: if is_missing { Value::Null } else { observed },
            status: if is_missing {
                "missing".to_owned()
            } else if passed == Some(true) {
                "pass".to_owned()
            } else {
                "fail".to_owned()
            },
            passed,
            missing_reason: reason,
        });
    }
    Ok(checks)
}

/// Mimic `pd.to_numeric(pd.Series([value]), errors="coerce")` followed by the
/// `isna` / `isfinite` checks in `check_hard_filters`.
fn numeric_observation(value: &Value) -> Result<Value, &'static str> {
    match value {
        Value::Bool(flag) => Ok(Value::Bool(*flag)),
        Value::Number(number) => match number.as_f64() {
            Some(parsed) if parsed.is_finite() => Ok(number_to_value(parsed)),
            _ => Err("non_finite"),
        },
        Value::String(text) => {
            let trimmed = text.trim();
            let lowered = trimmed.to_ascii_lowercase();
            if matches!(
                lowered.as_str(),
                "nan" | "+nan" | "-nan" | "na" | "n/a" | "none" | "null"
            ) {
                // pandas parses these to NaN => isna => invalid_numeric.
                return Err("invalid_numeric");
            }
            match trimmed.parse::<f64>() {
                Ok(parsed) if parsed.is_nan() => Err("invalid_numeric"),
                Ok(parsed) if parsed.is_finite() => Ok(number_to_value(parsed)),
                Ok(_) => Err("non_finite"),
                Err(_) => Err("invalid_numeric"),
            }
        }
        _ => Err("invalid_numeric"),
    }
}

fn number_to_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        // Preserve Python's int-vs-float JSON shape where the snapshot held an
        // integer; both compare equal in Rust after `as_f64`.
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

fn threshold_value(filters: &HardFilterConfig, name: &str) -> Value {
    match name {
        "exclude_st" => Value::Bool(filters.exclude_st),
        "require_ma_bullish" => Value::Bool(filters.require_ma_bullish),
        "require_price_above_ma20" => Value::Bool(filters.require_price_above_ma20),
        "macd_status_whitelist" => Value::Array(
            filters
                .macd_status_whitelist
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
        "rsi_status_whitelist" => Value::Array(
            filters
                .rsi_status_whitelist
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
        other => filters
            .numeric(other)
            .map(number_to_value)
            .unwrap_or(Value::Null),
    }
}

/// Sequential rejection counts (`hard_filter_rejection_summary`).
pub fn hard_filter_rejection_summary(
    rows: &[Value],
    filters: &HardFilterConfig,
    limit: usize,
) -> Vec<String> {
    if rows.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut current: Vec<usize> = (0..rows.len()).collect();
    let mut diagnostics: Vec<String> = Vec::new();
    for name in HARD_FILTER_FIELDS {
        if !filters.is_active(name) {
            continue;
        }
        let before = current.len();
        if before == 0 {
            break;
        }
        let next: Vec<usize> = current
            .iter()
            .copied()
            .filter(|index| {
                rows[*index]
                    .as_object()
                    .is_some_and(|row| row_passes_condition(row, filters, name))
            })
            .collect();
        let after = next.len();
        let removed = before.saturating_sub(after);
        if removed > 0 && diagnostics.len() < limit {
            diagnostics.push(format!("{name} removed {removed} ({before}->{after})"));
        }
        current = next;
    }
    diagnostics
}

/// Convenience for callers holding a serde_json object.
pub fn check_hard_filters_on_object(
    snapshot: &Value,
    filters: &HardFilterConfig,
) -> Result<Vec<ConditionCheck>, FilterError> {
    check_hard_filters(snapshot, filters)
}
