//! Shared normalization and safe parsing helpers (upstream `normalize.py`).

use serde_json::Value;

const NULL_TEXT_VALUES: [&str; 6] = ["", "nan", "none", "<na>", "na", "null"];

/// Return cleaned text, treating common null spellings as empty.
pub fn safe_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if NULL_TEXT_VALUES.contains(&trimmed.to_lowercase().as_str()) {
                String::new()
            } else {
                trimmed.to_owned()
            }
        }
        Some(Value::Number(number)) => {
            if let Some(v) = number.as_f64() {
                if v.is_nan() {
                    return String::new();
                }
            }
            number.to_string()
        }
        Some(Value::Bool(flag)) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        Some(other) => other.to_string(),
    }
}

pub fn safe_text_truncated(value: Option<&Value>, max_len: usize) -> String {
    let text = safe_text(value);
    text.chars().take(max_len).collect()
}

/// Parse a float from loose snapshot/provider values.
pub fn safe_float(value: Option<&Value>) -> Option<f64> {
    let text = safe_text(value);
    if text.is_empty() || text == "-" || text == "--" {
        return None;
    }
    let cleaned = text.replace('%', "").replace(',', "");
    let parsed: f64 = cleaned.trim().parse().ok()?;
    if parsed.is_nan() {
        return None;
    }
    Some(parsed)
}

pub fn safe_int(value: Option<&Value>) -> Option<i64> {
    let parsed = safe_float(value)?;
    if !parsed.is_finite() {
        return None;
    }
    Some(parsed.trunc() as i64)
}

/// Parse a bool when the input is present, otherwise return `None`.
pub fn safe_bool(value: Option<&Value>) -> Option<bool> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(other) => {
            let text = safe_text(Some(other));
            if text.is_empty() {
                return None;
            }
            Some(matches!(
                text.to_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            ))
        }
    }
}

pub fn safe_string_list(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| safe_text_truncated(Some(item), 80))
        .filter(|text| !text.is_empty())
        .collect()
}

/// Normalize analysis skill names: split commas, drop blanks/duplicates/`all`.
pub fn normalize_analysis_skills(value: &Value) -> Vec<String> {
    let raw_items: Vec<String> = match value {
        Value::String(text) => text.split(',').map(|item| item.to_owned()).collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(|text| text.to_owned()))
            .collect(),
        _ => return Vec::new(),
    };
    let mut normalized: Vec<String> = Vec::new();
    for item in raw_items {
        let cleaned = item.trim().to_owned();
        if !cleaned.is_empty()
            && cleaned.to_lowercase() != "all"
            && !normalized.iter().any(|existing| existing == &cleaned)
        {
            normalized.push(cleaned);
        }
    }
    normalized
}

fn looks_like_us_ticker(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || chars.len() > 20 {
        return false;
    }
    let is_alnum = |c: char| c.is_ascii_alphanumeric();
    if !is_alnum(chars[0]) {
        return false;
    }
    if !chars
        .iter()
        .all(|c| is_alnum(*c) || *c == '.' || *c == '-')
    {
        return false;
    }
    chars.iter().any(|c| c.is_ascii_alphabetic())
}

fn zfill_slice(text: &str, width: usize) -> String {
    let digits: Vec<char> = text.chars().collect();
    let mut padded: Vec<char> = if digits.len() < width {
        let mut zeros = vec!['0'; width - digits.len()];
        zeros.extend(digits);
        zeros
    } else {
        digits
    };
    if padded.len() > width {
        padded = padded[padded.len() - width..].to_vec();
    }
    padded.into_iter().collect()
}

/// Normalize A-share style codes from numeric, prefixed, or suffixed text.
pub fn normalize_code(value: Option<&Value>, allow_ticker: bool) -> String {
    let text = if allow_ticker {
        let mut raw = match value {
            Some(Value::String(text)) => text.trim().to_owned(),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Bool(flag)) => flag.to_string(),
            _ => String::new(),
        };
        if raw.len() > 80 {
            raw = raw.chars().take(80).collect();
        }
        if raw.is_empty()
            || ["none", "null", "<na>", "nan"].contains(&raw.to_lowercase().as_str())
        {
            return String::new();
        }
        raw
    } else {
        safe_text_truncated(value, 80)
    };
    if text.is_empty() {
        return String::new();
    }
    let mut text = text;
    if let Some(stripped) = text.strip_suffix(".0") {
        if !stripped.is_empty() && stripped.chars().all(|c| c.is_ascii_digit()) {
            text = stripped.to_owned();
        }
    }
    if text.chars().all(|c| c.is_ascii_digit()) && !text.is_empty() {
        return zfill_slice(&text, 6);
    }
    // (?<!\d)(\d{6})(?!\d)
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index + 6 <= chars.len() {
        let is_six_digits = chars[index..index + 6]
            .iter()
            .all(|c| c.is_ascii_digit());
        let prev_is_digit = index > 0 && chars[index - 1].is_ascii_digit();
        let next_is_digit =
            index + 6 < chars.len() && chars[index + 6].is_ascii_digit();
        if is_six_digits && !prev_is_digit && !next_is_digit {
            return chars[index..index + 6].iter().collect();
        }
        index += 1;
    }
    if allow_ticker && looks_like_us_ticker(&text) {
        return text.to_uppercase();
    }
    let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        String::new()
    } else {
        zfill_slice(&digits, 6)
    }
}

/// Alias-invariant key for matching structured stock codes.
pub fn canonical_ticker_match_key(value: Option<&Value>) -> String {
    let code = normalize_code(value, true);
    if code.is_empty() || code.chars().all(|c| c.is_ascii_digit()) {
        return code;
    }
    // US share classes `BRK-B` -> `BRK.B`; longer Yahoo suffixes are preserved.
    if let Some(rest) = code.strip_prefix("BRK-") {
        if rest.len() == 1 {
            return format!("BRK.{rest}");
        }
    }
    code
}

/// Python-compatible `round(float, ndigits)` via decimal formatting.
pub fn py_round(value: f64, digits: usize) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    let text = format!("{value:.digits$}");
    let rounded: f64 = text.parse().unwrap_or(value);
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// `_unique` helper from risk.py / post_analysis.py.
pub fn unique_strings(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut result = Vec::new();
    for item in items {
        let key = item.trim().to_owned();
        if !key.is_empty() && !seen.contains(&key) {
            seen.push(key.clone());
            result.push(key);
        }
    }
    result
}

/// Numeric coercion mirroring `pd.to_numeric(series, errors="coerce")` for
/// one scalar. Returns `None` for unusable values.
pub fn coerce_number(value: &Value) -> Option<f64> {
    match value {
        Value::Null => None,
        Value::Number(number) => number.as_f64().filter(|v| v.is_finite()),
        Value::Bool(_) => None,
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
        }
        _ => None,
    }
}
