//! Technical-indicator alert evaluation.
//!
//! Ported from upstream `src/services/alert_indicators.py`. The upstream code
//! requires pandas; this module works on plain bars and keeps the same Wilder
//! RSI / EMA / KDJ / CCI formulas plus edge-only crossing semantics.

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const TECHNICAL_ALERT_TYPES: &[&str] = &[
    "ma_price_cross",
    "rsi_threshold",
    "macd_cross",
    "kdj_cross",
    "cci_threshold",
];
pub const ABOVE_BELOW_DIRECTIONS: &[&str] = &["above", "below"];
pub const CROSS_DIRECTIONS: &[&str] = &["bullish_cross", "bearish_cross"];
pub const MAX_REQUESTED_DAYS: usize = 365;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub date: String,
    #[serde(default)]
    pub high: Option<f64>,
    #[serde(default)]
    pub low: Option<f64>,
    #[serde(default)]
    pub close: Option<f64>,
    #[serde(default)]
    pub volume: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndicatorEvaluation {
    pub status: String,
    pub observed_value: Option<f64>,
    pub threshold: Option<f64>,
    pub message: String,
    pub data_timestamp: Option<String>,
}

pub fn is_technical_alert_type(alert_type: &str) -> bool {
    TECHNICAL_ALERT_TYPES.contains(&alert_type)
}

/// Normalizes a parameter bag. `serde_json::Value` is used so HTTP callers can
/// send numbers, strings, or booleans and receive upstream-compatible errors.
pub fn normalize_parameters(
    alert_type: &str,
    parameters: &Value,
) -> std::result::Result<Map<String, Value>, String> {
    let Some(object) = parameters.as_object() else {
        return Err("parameters must be an object".into());
    };
    let mut out = Map::new();
    match alert_type {
        "ma_price_cross" => {
            let direction = direction(object.get("direction"), ABOVE_BELOW_DIRECTIONS, "above")?;
            let window = int_in_range(object.get("window"), "window", 20, 2, 250)?;
            out.insert("direction".into(), Value::String(direction));
            out.insert("window".into(), Value::from(window));
        }
        "rsi_threshold" => {
            let direction = direction(object.get("direction"), ABOVE_BELOW_DIRECTIONS, "above")?;
            let period = int_in_range(object.get("period"), "period", 12, 2, 250)?;
            let threshold = float_in_range(object.get("threshold"), "threshold", 0.0, 100.0)?;
            out.insert("direction".into(), Value::String(direction));
            out.insert("period".into(), Value::from(period));
            out.insert("threshold".into(), Value::from(threshold));
        }
        "macd_cross" => {
            let fast = int_in_range(object.get("fast_period"), "fast_period", 12, 2, 250)?;
            let slow = int_in_range(object.get("slow_period"), "slow_period", 26, 2, 250)?;
            if fast >= slow {
                return Err("fast_period must be < slow_period".into());
            }
            let direction =
                direction(object.get("direction"), CROSS_DIRECTIONS, "bullish_cross")?;
            let signal = int_in_range(object.get("signal_period"), "signal_period", 9, 2, 250)?;
            out.insert("direction".into(), Value::String(direction));
            out.insert("fast_period".into(), Value::from(fast));
            out.insert("slow_period".into(), Value::from(slow));
            out.insert("signal_period".into(), Value::from(signal));
        }
        "kdj_cross" => {
            let direction =
                direction(object.get("direction"), CROSS_DIRECTIONS, "bullish_cross")?;
            let period = int_in_range(object.get("period"), "period", 9, 2, 250)?;
            let k_period = int_in_range(object.get("k_period"), "k_period", 3, 2, 250)?;
            let d_period = int_in_range(object.get("d_period"), "d_period", 3, 2, 250)?;
            out.insert("direction".into(), Value::String(direction));
            out.insert("period".into(), Value::from(period));
            out.insert("k_period".into(), Value::from(k_period));
            out.insert("d_period".into(), Value::from(d_period));
        }
        "cci_threshold" => {
            let direction = direction(object.get("direction"), ABOVE_BELOW_DIRECTIONS, "above")?;
            let period = int_in_range(object.get("period"), "period", 14, 2, 250)?;
            let threshold = finite_float(object.get("threshold"), "threshold")?;
            out.insert("direction".into(), Value::String(direction));
            out.insert("period".into(), Value::from(period));
            out.insert("threshold".into(), Value::from(threshold));
        }
        other => return Err(format!("unsupported technical alert_type: {other}")),
    }
    let required = compute_required_bars(alert_type, &Value::Object(out.clone()))?;
    if required > MAX_REQUESTED_DAYS {
        return Err(format!(
            "{alert_type} periods require {required} bars, but at most {MAX_REQUESTED_DAYS} days can be requested"
        ));
    }
    Ok(out)
}

pub fn compute_required_bars(
    alert_type: &str,
    params: &Value,
) -> std::result::Result<usize, String> {
    let get = |key: &str| -> std::result::Result<usize, String> {
        params
            .get(key)
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .ok_or_else(|| format!("missing or invalid {key}"))
    };
    match alert_type {
        "ma_price_cross" => Ok(get("window")? + 1),
        "rsi_threshold" => Ok(get("period")? + 2),
        "macd_cross" => Ok(get("slow_period")? + get("signal_period")? + 1),
        "kdj_cross" => Ok(get("period")? + get("k_period")? + get("d_period")? + 1),
        "cci_threshold" => Ok(get("period")? + 1),
        other => Err(format!("unsupported technical alert_type: {other}")),
    }
}

pub fn compute_requested_days(
    alert_type: &str,
    params: &Value,
) -> std::result::Result<usize, String> {
    let required = compute_required_bars(alert_type, params)?;
    Ok((required * 3).max(required + 30).min(MAX_REQUESTED_DAYS))
}

pub fn threshold_for_indicator(alert_type: &str, params: &Value) -> Option<f64> {
    match alert_type {
        "rsi_threshold" | "cci_threshold" => params.get("threshold").and_then(Value::as_f64),
        "macd_cross" | "kdj_cross" => Some(0.0),
        _ => None,
    }
}

fn direction(
    value: Option<&Value>,
    allowed: &[&str],
    default: &str,
) -> std::result::Result<String, String> {
    let raw = value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
        .to_lowercase();
    if allowed.contains(&raw.as_str()) {
        Ok(raw)
    } else {
        Err(format!("invalid direction: {raw}"))
    }
}

fn int_in_range(
    value: Option<&Value>,
    field: &str,
    default: i64,
    minimum: i64,
    maximum: i64,
) -> std::result::Result<i64, String> {
    let Some(value) = value else {
        return Ok(default);
    };
    let number = match value {
        Value::Null => default,
        Value::String(text) if text.trim().is_empty() => default,
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().filter(|v| v.fract() == 0.0).map(|v| v as i64))
            .ok_or_else(|| format!("{field} must be an integer"))?,
        Value::String(text) => {
            let trimmed = text.trim();
            trimmed
                .parse::<i64>()
                .ok()
                .or_else(|| {
                    trimmed.parse::<f64>().ok().filter(|v| v.fract() == 0.0).map(|v| v as i64)
                })
                .ok_or_else(|| format!("{field} must be an integer"))?
        }
        _ => return Err(format!("invalid {field}: {value}")),
    };
    if !(minimum..=maximum).contains(&number) {
        return Err(format!("{field} must be between {minimum} and {maximum}"));
    }
    Ok(number)
}

fn finite_float(value: Option<&Value>, field: &str) -> std::result::Result<f64, String> {
    let Some(value) = value else {
        return Err(format!("invalid {field}: null"));
    };
    if value.is_boolean() || value.is_array() || value.is_object() {
        return Err(format!("invalid {field}: {value}"));
    }
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|v| v.is_finite())
    .ok_or_else(|| format!("invalid {field}: {value}"))?;
    Ok(number)
}

fn float_in_range(
    value: Option<&Value>,
    field: &str,
    minimum: f64,
    maximum: f64,
) -> std::result::Result<f64, String> {
    let number = finite_float(value, field)?;
    if number < minimum || number > maximum {
        return Err(format!("{field} must be between {minimum} and {maximum}"));
    }
    Ok(number)
}

#[derive(Debug, Clone)]
struct ClosedBar {
    date: DateTime<Utc>,
    high: Option<f64>,
    low: Option<f64>,
    close: Option<f64>,
}

fn parse_date(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, format) {
            return Some(naive.and_utc());
        }
    }
    for format in ["%Y-%m-%d", "%Y/%m/%d", "%d/%m/%Y"] {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, format) {
            return date.and_hms_opt(0, 0, 0).map(|v| v.and_utc());
        }
    }
    None
}

fn normalize_bars(
    bars: &[Bar],
    required: &[&str],
    now: Option<DateTime<Utc>>,
) -> std::result::Result<Vec<ClosedBar>, String> {
    let mut rows: Vec<ClosedBar> = Vec::new();
    for bar in bars {
        let Some(date) = parse_date(&bar.date) else {
            continue;
        };
        let close = bar.close.filter(|v| v.is_finite());
        let high = bar.high.filter(|v| v.is_finite());
        let low = bar.low.filter(|v| v.is_finite());
        if required.contains(&"close") && close.is_none() {
            continue;
        }
        if required.contains(&"high") && high.is_none() {
            return Err("daily data missing high column".into());
        }
        if required.contains(&"low") && low.is_none() {
            return Err("daily data missing low column".into());
        }
        let _ = bar.volume;
        rows.push(ClosedBar { date, high, low, close });
    }
    let now = now.unwrap_or_else(Utc::now);
    // Drop a still-forming bar for today. Datetimes are normalized to UTC for
    // deterministic behavior; upstream uses the market's local close.
    rows.retain(|bar| bar.date.date_naive() < now.date_naive());
    rows.sort_by_key(|bar| bar.date);
    Ok(rows)
}

pub fn evaluate(
    alert_type: &str,
    stock_code: &str,
    params: &Value,
    bars: &[Bar],
    now: Option<DateTime<Utc>>,
) -> IndicatorEvaluation {
    let threshold = threshold_for_indicator(alert_type, params);
    let required: Vec<&str> = match alert_type {
        "kdj_cross" | "cci_threshold" => vec!["high", "low", "close"],
        _ => vec!["close"],
    };
    let normalized = match normalize_bars(bars, &required, now) {
        Ok(rows) => rows,
        Err(message) => {
            return degraded(None, threshold, message, None);
        }
    };
    if normalized.is_empty() {
        return degraded(None, threshold, "No closed daily data available".into(), None);
    }
    let latest = normalized.last().map(|bar| bar.date.naive_utc().to_string());
    if normalized.len() < 2 {
        return degraded(
            None,
            threshold,
            "insufficient closed bars for edge evaluation".into(),
            latest,
        );
    }
    let required_bars = match compute_required_bars(alert_type, params) {
        Ok(value) => value,
        Err(message) => return degraded(None, threshold, message, latest),
    };
    if normalized.len() < required_bars {
        return degraded(
            None,
            threshold,
            format!("insufficient data: need {required_bars} bars, got {}", normalized.len()),
            latest,
        );
    }
    match alert_type {
        "ma_price_cross" => evaluate_ma(stock_code, params, &normalized),
        "rsi_threshold" => evaluate_rsi(stock_code, params, &normalized),
        "macd_cross" => evaluate_macd(stock_code, params, &normalized),
        "kdj_cross" => evaluate_kdj(stock_code, params, &normalized),
        "cci_threshold" => evaluate_cci(stock_code, params, &normalized),
        other => degraded(None, threshold, format!("unsupported alert type: {other}"), latest),
    }
}

fn degraded(
    observed: Option<f64>,
    threshold: Option<f64>,
    message: String,
    timestamp: Option<String>,
) -> IndicatorEvaluation {
    IndicatorEvaluation {
        status: "degraded".into(),
        observed_value: observed,
        threshold,
        message,
        data_timestamp: timestamp,
    }
}

fn latest(rows: &[ClosedBar]) -> Option<String> {
    rows.last().map(|bar| bar.date.naive_utc().to_string())
}

fn evaluate_ma(stock_code: &str, params: &Value, rows: &[ClosedBar]) -> IndicatorEvaluation {
    let window = params["window"].as_u64().unwrap() as usize;
    let direction = params["direction"].as_str().unwrap_or("above");
    let closes: Vec<f64> = rows.iter().filter_map(|b| b.close).collect();
    let n = closes.len();
    let prev_ma: f64 = closes[n - 1 - window..n - 1].iter().sum::<f64>() / window as f64;
    let curr_ma: f64 = closes[n - window..n].iter().sum::<f64>() / window as f64;
    let prev_close = closes[n - 2];
    let curr_close = closes[n - 1];
    let triggered = crossed_zero(prev_close - prev_ma, curr_close - curr_ma, direction);
    let status = if triggered { "triggered" } else { "not_triggered" };
    let message = if triggered {
        format!("{stock_code} close {curr_close:.4} crossed {direction} MA{window} {curr_ma:.4}")
    } else {
        format!("{stock_code} close {curr_close:.4} did not edge-cross {direction} MA{window} {curr_ma:.4}")
    };
    IndicatorEvaluation {
        status: status.into(),
        observed_value: Some(curr_close),
        threshold: Some(curr_ma),
        message,
        data_timestamp: latest(rows),
    }
}

fn evaluate_rsi(stock_code: &str, params: &Value, rows: &[ClosedBar]) -> IndicatorEvaluation {
    let period = params["period"].as_u64().unwrap() as usize;
    let threshold = params["threshold"].as_f64().unwrap();
    let direction = params["direction"].as_str().unwrap_or("above");
    let closes: Vec<f64> = rows.iter().filter_map(|b| b.close).collect();
    let prev = wilder_rsi_at(&closes, closes.len() - 2, period);
    let curr = wilder_rsi_at(&closes, closes.len() - 1, period);
    let (Some(prev), Some(curr)) = (prev, curr) else {
        return degraded(None, Some(threshold), "RSI value is not available".into(), latest(rows));
    };
    let triggered = crossed_threshold(prev, curr, threshold, direction);
    let message = if triggered {
        format!("{stock_code} RSI{period} {curr:.2} crossed {direction} {threshold:.2}")
    } else {
        format!("{stock_code} RSI{period} {curr:.2} did not edge-cross {direction} {threshold:.2}")
    };
    IndicatorEvaluation {
        status: if triggered { "triggered" } else { "not_triggered" }.into(),
        observed_value: Some(curr),
        threshold: Some(threshold),
        message,
        data_timestamp: latest(rows),
    }
}

fn evaluate_macd(stock_code: &str, params: &Value, rows: &[ClosedBar]) -> IndicatorEvaluation {
    let fast = params["fast_period"].as_u64().unwrap() as usize;
    let slow = params["slow_period"].as_u64().unwrap() as usize;
    let signal = params["signal_period"].as_u64().unwrap() as usize;
    let direction = params["direction"].as_str().unwrap_or("bullish_cross");
    let closes: Vec<f64> = rows.iter().filter_map(|b| b.close).collect();
    let ema_fast = ema(&closes, fast);
    let ema_slow = ema(&closes, slow);
    let dif: Vec<f64> = ema_fast.iter().zip(&ema_slow).map(|(a, b)| a - b).collect();
    let dea = ema(&dif, signal);
    let delta: Vec<f64> = dif.iter().zip(&dea).map(|(a, b)| a - b).collect();
    let n = delta.len();
    let (prev, curr) = (delta[n - 2], delta[n - 1]);
    let triggered = crossed_cross_direction(prev, curr, direction);
    let message = if triggered {
        format!("{stock_code} MACD DIF/DEA {direction}: delta = {curr:.4}")
    } else {
        format!("{stock_code} MACD delta {curr:.4} did not edge-cross {direction}")
    };
    IndicatorEvaluation {
        status: if triggered { "triggered" } else { "not_triggered" }.into(),
        observed_value: Some(curr),
        threshold: Some(0.0),
        message,
        data_timestamp: latest(rows),
    }
}

fn evaluate_kdj(stock_code: &str, params: &Value, rows: &[ClosedBar]) -> IndicatorEvaluation {
    let period = params["period"].as_u64().unwrap() as usize;
    let k_period = params["k_period"].as_u64().unwrap() as usize;
    let d_period = params["d_period"].as_u64().unwrap() as usize;
    let direction = params["direction"].as_str().unwrap_or("bullish_cross");
    let mut rsv = Vec::with_capacity(rows.len());
    for index in 0..rows.len() {
        if index + 1 < period {
            rsv.push(50.0);
            continue;
        }
        let window = &rows[index + 1 - period..=index];
        let lowest = window.iter().filter_map(|b| b.low).fold(f64::INFINITY, f64::min);
        let highest = window.iter().filter_map(|b| b.high).fold(f64::NEG_INFINITY, f64::max);
        let close = rows[index].close.unwrap_or(lowest);
        let denominator = highest - lowest;
        rsv.push(if denominator == 0.0 { 50.0 } else { (close - lowest) / denominator * 100.0 });
    }
    let k = ewm_adjust_false(&rsv, 1.0 / k_period as f64);
    let d = ewm_adjust_false(&k, 1.0 / d_period as f64);
    let delta: Vec<f64> = k.iter().zip(&d).map(|(a, b)| a - b).collect();
    let n = delta.len();
    let (prev, curr) = (delta[n - 2], delta[n - 1]);
    let triggered = crossed_cross_direction(prev, curr, direction);
    let message = if triggered {
        format!("{stock_code} KDJ K/D {direction}: delta = {curr:.4}")
    } else {
        format!("{stock_code} KDJ delta {curr:.4} did not edge-cross {direction}")
    };
    IndicatorEvaluation {
        status: if triggered { "triggered" } else { "not_triggered" }.into(),
        observed_value: Some(curr),
        threshold: Some(0.0),
        message,
        data_timestamp: latest(rows),
    }
}

fn evaluate_cci(stock_code: &str, params: &Value, rows: &[ClosedBar]) -> IndicatorEvaluation {
    let period = params["period"].as_u64().unwrap() as usize;
    let threshold = params["threshold"].as_f64().unwrap();
    let direction = params["direction"].as_str().unwrap_or("above");
    let typical: Vec<f64> = rows
        .iter()
        .map(|b| (b.high.unwrap_or(0.0) + b.low.unwrap_or(0.0) + b.close.unwrap_or(0.0)) / 3.0)
        .collect();
    let mut cci = vec![f64::NAN; rows.len()];
    for index in period - 1..rows.len() {
        let window = &typical[index + 1 - period..=index];
        let mean = window.iter().sum::<f64>() / period as f64;
        let mean_dev = window.iter().map(|v| (v - mean).abs()).sum::<f64>() / period as f64;
        cci[index] = if mean_dev == 0.0 {
            f64::NAN
        } else {
            (typical[index] - mean) / (0.015 * mean_dev)
        };
    }
    let n = cci.len();
    let (prev, curr) = (cci[n - 2], cci[n - 1]);
    if !prev.is_finite() || !curr.is_finite() {
        return degraded(None, Some(threshold), "CCI value is not available".into(), latest(rows));
    }
    let triggered = crossed_threshold(prev, curr, threshold, direction);
    let message = if triggered {
        format!("{stock_code} CCI{period} {curr:.2} crossed {direction} {threshold:.2}")
    } else {
        format!("{stock_code} CCI{period} {curr:.2} did not edge-cross {direction} {threshold:.2}")
    };
    IndicatorEvaluation {
        status: if triggered { "triggered" } else { "not_triggered" }.into(),
        observed_value: Some(curr),
        threshold: Some(threshold),
        message,
        data_timestamp: latest(rows),
    }
}

fn crossed_threshold(prev: f64, curr: f64, threshold: f64, direction: &str) -> bool {
    match direction {
        "above" => prev <= threshold && threshold < curr,
        "below" => prev >= threshold && threshold > curr,
        _ => false,
    }
}
fn crossed_zero(prev: f64, curr: f64, direction: &str) -> bool {
    match direction {
        "above" => prev <= 0.0 && 0.0 < curr,
        "below" => prev >= 0.0 && 0.0 > curr,
        _ => false,
    }
}
fn crossed_cross_direction(prev: f64, curr: f64, direction: &str) -> bool {
    match direction {
        "bullish_cross" => prev <= 0.0 && 0.0 < curr,
        "bearish_cross" => prev >= 0.0 && 0.0 > curr,
        _ => false,
    }
}

/// Pandas `ewm(span=span, adjust=False).mean()`.
fn ema(values: &[f64], span: usize) -> Vec<f64> {
    let alpha = 2.0 / (span as f64 + 1.0);
    ewm_adjust_false(values, alpha)
}

fn ewm_adjust_false(values: &[f64], alpha: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        if index == 0 {
            out.push(*value);
        } else {
            let previous = out[index - 1];
            out.push((1.0 - alpha) * previous + alpha * value);
        }
    }
    out
}

/// Wilder RSI at a specific index, `None` while the seed is incomplete.
pub fn wilder_rsi_at(close: &[f64], index: usize, period: usize) -> Option<f64> {
    if period == 0 || index < period || close.len() <= index {
        return None;
    }
    let mut gains = 0.0;
    let mut losses = 0.0;
    for i in 1..=period {
        let delta = close[i] - close[i - 1];
        if delta > 0.0 {
            gains += delta;
        } else {
            losses -= delta;
        }
    }
    let mut avg_gain = gains / period as f64;
    let mut avg_loss = losses / period as f64;
    for i in period + 1..=index {
        let delta = close[i] - close[i - 1];
        let gain = delta.max(0.0);
        let loss = (-delta).max(0.0);
        avg_gain = (avg_gain * (period as f64 - 1.0) + gain) / period as f64;
        avg_loss = (avg_loss * (period as f64 - 1.0) + loss) / period as f64;
    }
    Some(if avg_loss == 0.0 {
        if avg_gain == 0.0 { 50.0 } else { 100.0 }
    } else {
        100.0 - 100.0 / (1.0 + avg_gain / avg_loss)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(value: Value) -> Value {
        value
    }

    #[test]
    fn required_bars_match_upstream_table() {
        for (alert_type, value, expected) in [
            ("ma_price_cross", serde_json::json!({"window":20,"direction":"above"}), 21),
            ("rsi_threshold", serde_json::json!({"period":12,"threshold":70,"direction":"above"}), 14),
            ("macd_cross", serde_json::json!({"fast_period":12,"slow_period":26,"signal_period":9,"direction":"bullish_cross"}), 36),
            ("kdj_cross", serde_json::json!({"period":9,"k_period":3,"d_period":3,"direction":"bullish_cross"}), 16),
            ("cci_threshold", serde_json::json!({"period":14,"threshold":100,"direction":"above"}), 15),
        ] {
            let normalized = Value::Object(normalize_parameters(alert_type, &params(value)).unwrap());
            assert_eq!(compute_required_bars(alert_type, &normalized).unwrap(), expected);
            let days = compute_requested_days(alert_type, &normalized).unwrap();
            assert_eq!(days, (expected * 3).max(expected + 30).min(365));
        }
    }

    #[test]
    fn invalid_parameter_cases_are_rejected() {
        assert!(normalize_parameters("macd_cross", &serde_json::json!({"fast_period":12,"slow_period":10})).is_err());
        assert!(normalize_parameters("rsi_threshold", &serde_json::json!({"period":12,"threshold":101})).is_err());
        assert!(normalize_parameters("ma_price_cross", &serde_json::json!({"window":true})).is_err());
        assert!(normalize_parameters("nope", &serde_json::json!({})).is_err());
    }

    #[test]
    fn rsi_uses_wilder_not_sma() {
        let close = [10.0, 9.0, 11.0, 10.0, 12.0];
        let value = wilder_rsi_at(&close, 4, 2).unwrap();
        assert!((value - 76.923_076_923_076_92).abs() < 1e-9);
        assert!((value - 66.6666).abs() > 1.0);
    }
}
