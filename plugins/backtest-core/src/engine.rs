//! Faithful Rust port of upstream `src/core/backtest_engine.py`.
//!
//! The upstream engine is deterministic and database-independent. Keeping the
//! port in the same shape lets golden fixtures exercise it without a server.

use std::collections::BTreeMap;

use chrono::{NaiveDate, Datelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const OVERALL_SENTINEL_CODE: &str = "__overall__";
const LEGACY_PRE_V1_2_VERSIONS: &[&str] = &["v1", "1", "1.0", "v1.1", "1.1"];

const BULLISH_KEYWORDS: &[&str] = &["买入", "加仓", "强烈买入", "增持", "建仓", "strong buy", "buy", "add"];
const BEARISH_KEYWORDS: &[&str] = &["卖出", "减仓", "强烈卖出", "清仓", "strong sell", "sell", "reduce"];
const HOLD_KEYWORDS: &[&str] = &["持有", "震荡观望", "洗盘观察", "持有观察", "hold", "range-bound watch", "shakeout watch", "hold and watch"];
const WAIT_KEYWORDS: &[&str] = &["观望", "等待", "wait"];
const NEGATION_PATTERNS: &[&str] = &["not", "don't", "do not", "no", "never", "avoid", "不要", "不", "别", "勿", "没有"];
const NEGATION_CONNECTOR_WORDS: &[&str] = &["建议", "应", "应当", "宜", "先", "再", "暂", "不必", "必须", "无需"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyBar {
    pub date: NaiveDate,
    #[serde(default)]
    pub open: Option<f64>,
    #[serde(default)]
    pub high: Option<f64>,
    #[serde(default)]
    pub low: Option<f64>,
    #[serde(default)]
    pub close: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationConfig {
    pub eval_window_days: i64,
    #[serde(default = "default_neutral_band")]
    pub neutral_band_pct: f64,
    #[serde(default = "default_engine_version")]
    pub engine_version: String,
}

fn default_neutral_band() -> f64 {
    2.0
}
fn default_engine_version() -> String {
    "v1.2".to_owned()
}

impl EvaluationConfig {
    pub fn new(eval_window_days: i64) -> Self {
        Self {
            eval_window_days,
            neutral_band_pct: 2.0,
            engine_version: "v1.2".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationResult {
    pub analysis_date: NaiveDate,
    #[serde(default)]
    pub eval_window_days: Option<i64>,
    #[serde(default)]
    pub engine_version: Option<String>,
    pub eval_status: String,
    pub operation_advice: Option<String>,
    pub position_recommendation: String,
    #[serde(default)]
    pub start_price: Option<f64>,
    #[serde(default)]
    pub end_close: Option<f64>,
    #[serde(default)]
    pub max_high: Option<f64>,
    #[serde(default)]
    pub min_low: Option<f64>,
    #[serde(default)]
    pub stock_return_pct: Option<f64>,
    pub direction_expected: String,
    #[serde(default)]
    pub direction_correct: Option<bool>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub stop_loss: Option<f64>,
    #[serde(default)]
    pub take_profit: Option<f64>,
    #[serde(default)]
    pub hit_stop_loss: Option<bool>,
    #[serde(default)]
    pub hit_take_profit: Option<bool>,
    #[serde(default)]
    pub first_hit: Option<String>,
    #[serde(default)]
    pub first_hit_date: Option<NaiveDate>,
    #[serde(default)]
    pub first_hit_trading_days: Option<i64>,
    #[serde(default)]
    pub simulated_entry_price: Option<f64>,
    #[serde(default)]
    pub simulated_exit_price: Option<f64>,
    #[serde(default)]
    pub simulated_exit_reason: Option<String>,
    #[serde(default)]
    pub simulated_return_pct: Option<f64>,
}

impl EvaluationResult {
    /// Reproduces the exact key set returned by the Python dict for each status.
    pub fn to_legacy_json(&self) -> Value {
        match self.eval_status.as_str() {
            "error" => json!({
                "analysis_date": self.analysis_date.to_string(),
                "operation_advice": self.operation_advice,
                "position_recommendation": self.position_recommendation,
                "direction_expected": self.direction_expected,
                "eval_status": "error",
            }),
            "insufficient_data" => json!({
                "analysis_date": self.analysis_date.to_string(),
                "operation_advice": self.operation_advice,
                "position_recommendation": self.position_recommendation,
                "direction_expected": self.direction_expected,
                "eval_status": "insufficient_data",
                "eval_window_days": self.eval_window_days,
            }),
            _ => json!({
                "analysis_date": self.analysis_date.to_string(),
                "eval_window_days": self.eval_window_days,
                "engine_version": self.engine_version,
                "eval_status": self.eval_status,
                "operation_advice": self.operation_advice,
                "position_recommendation": self.position_recommendation,
                "start_price": self.start_price,
                "end_close": self.end_close,
                "max_high": self.max_high,
                "min_low": self.min_low,
                "stock_return_pct": self.stock_return_pct,
                "direction_expected": self.direction_expected,
                "direction_correct": self.direction_correct,
                "outcome": self.outcome,
                "stop_loss": self.stop_loss,
                "take_profit": self.take_profit,
                "hit_stop_loss": self.hit_stop_loss,
                "hit_take_profit": self.hit_take_profit,
                "first_hit": self.first_hit,
                "first_hit_date": self.first_hit_date.map(|d| d.to_string()),
                "first_hit_trading_days": self.first_hit_trading_days,
                "simulated_entry_price": self.simulated_entry_price,
                "simulated_exit_price": self.simulated_exit_price,
                "simulated_exit_reason": self.simulated_exit_reason,
                "simulated_return_pct": self.simulated_return_pct,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalEvaluation {
    pub anchor_date: NaiveDate,
    #[serde(default)]
    pub eval_window_days: Option<i64>,
    #[serde(default)]
    pub engine_version: Option<String>,
    pub direction_expected: String,
    pub eval_status: String,
    #[serde(default)]
    pub unable_reason: Option<String>,
    #[serde(default)]
    pub direction_correct: Option<bool>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub start_price: Option<f64>,
    #[serde(default)]
    pub end_close: Option<f64>,
    #[serde(default)]
    pub max_high: Option<f64>,
    #[serde(default)]
    pub min_low: Option<f64>,
    #[serde(default)]
    pub stock_return_pct: Option<f64>,
}

impl SignalEvaluation {
    pub fn to_legacy_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("anchor_date".into(), json!(self.anchor_date.to_string()));
        if let Some(days) = self.eval_window_days {
            object.insert("eval_window_days".into(), json!(days));
        }
        if let Some(version) = &self.engine_version {
            object.insert("engine_version".into(), json!(version));
        }
        object.insert("direction_expected".into(), json!(self.direction_expected));
        object.insert("eval_status".into(), json!(self.eval_status));
        if let Some(reason) = &self.unable_reason {
            object.insert("unable_reason".into(), json!(reason));
        }
        if self.eval_status == "completed" {
            object.insert("direction_correct".into(), json!(self.direction_correct));
            object.insert("outcome".into(), json!(self.outcome));
            object.insert("start_price".into(), json!(self.start_price));
            object.insert("end_close".into(), json!(self.end_close));
            object.insert("max_high".into(), json!(self.max_high));
            object.insert("min_low".into(), json!(self.min_low));
            object.insert("stock_return_pct".into(), json!(self.stock_return_pct));
        } else if self.unable_reason.as_deref() == Some("missing_end_close")
            || self.unable_reason.as_deref() == Some("invalid_end_close")
        {
            object.insert("start_price".into(), json!(self.start_price));
            object.insert("end_close".into(), json!(self.end_close));
            object.insert("max_high".into(), json!(self.max_high));
            object.insert("min_low".into(), json!(self.min_low));
        }
        Value::Object(object)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuantRow {
    pub eval_status: String,
    pub position_recommendation: Option<String>,
    pub outcome: Option<String>,
    pub direction_correct: Option<bool>,
    pub stock_return_pct: Option<f64>,
    pub simulated_return_pct: Option<f64>,
    pub hit_stop_loss: Option<bool>,
    pub hit_take_profit: Option<bool>,
    pub first_hit: Option<String>,
    pub first_hit_trading_days: Option<i64>,
    pub operation_advice: Option<String>,
    pub simulated_exit_reason: Option<String>,
    pub analysis_date: Option<NaiveDate>,
    pub analysis_history_id: Option<i64>,
    pub code: Option<String>,
}

impl Default for QuantRow {
    fn default() -> Self {
        Self {
            eval_status: "completed".to_owned(),
            position_recommendation: Some("long".into()),
            outcome: Some("win".into()),
            direction_correct: Some(true),
            stock_return_pct: Some(0.0),
            simulated_return_pct: Some(0.0),
            hit_stop_loss: Some(false),
            hit_take_profit: Some(false),
            first_hit: Some("neither".into()),
            first_hit_trading_days: None,
            operation_advice: Some("买入".into()),
            simulated_exit_reason: Some("window_end".into()),
            analysis_date: None,
            analysis_history_id: None,
            code: Some("600519".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdviceBucket {
    pub total: u64,
    pub win: u64,
    pub loss: u64,
    pub neutral: u64,
    pub win_rate_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EquityPoint {
    pub index: usize,
    pub date: Option<String>,
    pub code: Option<String>,
    pub return_pct: f64,
    pub equity_pct: Option<f64>,
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuantMetrics {
    pub sample_count: u64,
    pub active_trade_count: u64,
    pub profit_factor: Option<f64>,
    pub expectancy_pct: Option<f64>,
    pub payoff_ratio: Option<f64>,
    pub avg_win_pct: Option<f64>,
    pub avg_loss_pct: Option<f64>,
    pub cumulative_return_pct: Option<f64>,
    pub max_drawdown_pct: Option<f64>,
    pub sharpe_ratio: Option<f64>,
    pub sortino_ratio: Option<f64>,
    pub calmar_ratio: Option<f64>,
    pub best_trade_pct: Option<f64>,
    pub worst_trade_pct: Option<f64>,
    pub max_consecutive_wins: u64,
    pub max_consecutive_losses: u64,
    pub exit_reason_breakdown: BTreeMap<String, u64>,
    pub equity_curve: Vec<EquityPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostics {
    pub eval_status: BTreeMap<String, u64>,
    pub first_hit: BTreeMap<String, u64>,
    pub quant_metrics: QuantMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub scope: String,
    pub code: Option<String>,
    pub eval_window_days: i64,
    pub engine_version: String,
    pub total_evaluations: u64,
    pub completed_count: u64,
    pub insufficient_count: u64,
    pub long_count: u64,
    pub cash_count: u64,
    pub win_count: u64,
    pub loss_count: u64,
    pub neutral_count: u64,
    pub direction_accuracy_pct: Option<f64>,
    pub win_rate_pct: Option<f64>,
    pub neutral_rate_pct: Option<f64>,
    pub avg_stock_return_pct: Option<f64>,
    pub avg_simulated_return_pct: Option<f64>,
    pub stop_loss_trigger_rate: Option<f64>,
    pub take_profit_trigger_rate: Option<f64>,
    pub ambiguous_rate: Option<f64>,
    pub avg_days_to_first_hit: Option<f64>,
    pub advice_breakdown: BTreeMap<String, AdviceBucket>,
    pub diagnostics: Diagnostics,
    pub quant_metrics: QuantMetrics,
}

pub struct BacktestEngine;

impl BacktestEngine {
    pub fn uses_v1_2_semantics(engine_version: Option<&str>) -> bool {
        let Some(version) = engine_version else {
            return true;
        };
        let normalized = version.trim().to_lowercase();
        if normalized.is_empty() {
            return true;
        }
        !LEGACY_PRE_V1_2_VERSIONS.contains(&normalized.as_str())
    }

    fn normalize_text(value: Option<&str>) -> String {
        value.unwrap_or("").trim().to_lowercase()
    }

    pub fn infer_direction_expected(operation_advice: Option<&str>) -> String {
        let text = Self::normalize_text(operation_advice);
        if Self::first_intent_position(&text, BEARISH_KEYWORDS).is_some() {
            return "down".into();
        }
        if let Some(wait_pos) = Self::first_intent_position(&text, WAIT_KEYWORDS) {
            let bullish_pos = Self::first_intent_position(&text, BULLISH_KEYWORDS);
            let hold_pos = Self::first_intent_position(&text, HOLD_KEYWORDS);
            if bullish_pos.is_none_or(|p| wait_pos < p) && hold_pos.is_none_or(|p| wait_pos < p) {
                return "flat".into();
            }
        }
        if Self::first_intent_position(&text, BULLISH_KEYWORDS).is_some() {
            return "up".into();
        }
        if Self::first_intent_position(&text, HOLD_KEYWORDS).is_some() {
            return "not_down".into();
        }
        if Self::first_intent_position(&text, WAIT_KEYWORDS).is_some() {
            return "flat".into();
        }
        "flat".into()
    }

    pub fn infer_position_recommendation(operation_advice: Option<&str>) -> String {
        let text = Self::normalize_text(operation_advice);
        if Self::first_intent_position(&text, BEARISH_KEYWORDS).is_some() {
            return "cash".into();
        }
        if let Some(wait_pos) = Self::first_intent_position(&text, WAIT_KEYWORDS) {
            let bullish_pos = Self::first_intent_position(&text, BULLISH_KEYWORDS);
            let hold_pos = Self::first_intent_position(&text, HOLD_KEYWORDS);
            if bullish_pos.is_none_or(|p| wait_pos < p) && hold_pos.is_none_or(|p| wait_pos < p) {
                return "cash".into();
            }
        }
        if Self::first_intent_position(&text, BULLISH_KEYWORDS).is_some()
            || Self::first_intent_position(&text, HOLD_KEYWORDS).is_some()
        {
            return "long".into();
        }
        "cash".into()
    }

    fn first_intent_position(text: &str, keywords: &[&str]) -> Option<usize> {
        if text.is_empty() {
            return None;
        }
        let mut best: Option<usize> = None;
        for raw_kw in keywords {
            let kw = raw_kw.trim();
            if kw.is_empty() {
                continue;
            }
            if text == kw {
                return Some(0);
            }
            let keyword = kw.to_lowercase();
            if keyword.chars().any(|c| c.is_ascii_lowercase()) {
                let bytes = text.as_bytes();
                let kb = keyword.as_bytes();
                for start in 0..=bytes.len().saturating_sub(kb.len()) {
                    if !text.is_char_boundary(start) {
                        continue;
                    }
                    if start + kb.len() > bytes.len() {
                        continue;
                    }
                    if &bytes[start..start + kb.len()] != kb {
                        continue;
                    }
                    let before_ok = start == 0
                        || !Self::is_ascii_word(bytes[start - 1]);
                    let after = start + kb.len();
                    let after_ok = after >= bytes.len() || !Self::is_ascii_word(bytes[after]);
                    if !before_ok || !after_ok {
                        continue;
                    }
                    if !Self::is_negated(&text[..start], &keyword) {
                        if best.is_none_or(|p| start < p) {
                            best = Some(start);
                        }
                        break;
                    }
                }
            }
            if keyword.chars().any(is_cjk) {
                let mut search_from = 0;
                while let Some(offset) = text[search_from..].find(&keyword) {
                    let idx = search_from + offset;
                    if !Self::is_negated(&text[..idx], &keyword) {
                        if best.is_none_or(|p| idx < p) {
                            best = Some(idx);
                        }
                        break;
                    }
                    search_from = idx + keyword.len();
                    if search_from >= text.len() {
                        break;
                    }
                }
            }
        }
        best
    }

    fn is_ascii_word(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    fn is_negated(prefix: &str, keyword: &str) -> bool {
        let stripped = prefix.trim_end();
        let target = keyword.trim().to_lowercase();
        if target.is_empty() {
            return false;
        }
        if NEGATION_PATTERNS.iter().any(|neg| stripped.ends_with(neg)) {
            return true;
        }
        let chars: Vec<char> = stripped.chars().collect();
        let lookback: String = chars[chars.len().saturating_sub(12)..].iter().collect();
        for neg in NEGATION_PATTERNS {
            let Some(neg_idx) = lookback.rfind(neg) else {
                continue;
            };
            let suffix_gap = lookback[neg_idx + neg.len()..].trim();
            if suffix_gap.is_empty() {
                return true;
            }
            if suffix_gap.chars().any(|c| "，,。；;:!?！？".contains(c)) {
                continue;
            }
            if Self::contains_keyword(suffix_gap, &target) {
                return true;
            }
            if !suffix_gap.chars().any(is_cjk) {
                if suffix_gap.chars().count() <= 6 {
                    return true;
                }
                continue;
            }
            if Self::is_negation_connector_gap(suffix_gap) {
                return true;
            }
        }
        false
    }

    fn contains_keyword(text: &str, keyword: &str) -> bool {
        if text.is_empty() || keyword.is_empty() {
            return false;
        }
        if keyword.chars().any(|c| c.is_ascii_lowercase()) {
            let bytes = text.as_bytes();
            let kb = keyword.as_bytes();
            return (0..=bytes.len().saturating_sub(kb.len())).any(|start| {
                &bytes[start..start + kb.len()] == kb
                    && (start == 0 || !Self::is_ascii_word(bytes[start - 1]))
                    && (start + kb.len() >= bytes.len()
                        || !Self::is_ascii_word(bytes[start + kb.len()]))
            });
        }
        text.contains(keyword)
    }

    fn is_negation_connector_gap(gap: &str) -> bool {
        let compact: String = gap
            .chars()
            .filter(|c| !c.is_whitespace() && !"，,。；;:!?！？".contains(*c))
            .collect();
        compact.is_empty() || NEGATION_CONNECTOR_WORDS.contains(&compact.as_str())
    }

    pub fn evaluate_single(
        operation_advice: Option<&str>,
        analysis_date: NaiveDate,
        start_price: f64,
        forward_bars: &[DailyBar],
        stop_loss: Option<f64>,
        take_profit: Option<f64>,
        config: &EvaluationConfig,
    ) -> Result<EvaluationResult, String> {
        let position = Self::infer_position_recommendation(operation_advice);
        let direction = Self::infer_direction_expected(operation_advice);
        if !start_price.is_finite() || start_price <= 0.0 {
            return Ok(EvaluationResult {
                analysis_date,
                eval_window_days: None,
                engine_version: None,
                eval_status: "error".into(),
                operation_advice: operation_advice.map(str::to_owned),
                position_recommendation: position,
                start_price: None,
                end_close: None,
                max_high: None,
                min_low: None,
                stock_return_pct: None,
                direction_expected: direction,
                direction_correct: None,
                outcome: None,
                stop_loss: None,
                take_profit: None,
                hit_stop_loss: None,
                hit_take_profit: None,
                first_hit: None,
                first_hit_date: None,
                first_hit_trading_days: None,
                simulated_entry_price: None,
                simulated_exit_price: None,
                simulated_exit_reason: None,
                simulated_return_pct: None,
            });
        }
        if config.eval_window_days <= 0 {
            return Err("eval_window_days must be positive".into());
        }
        let eval_days = config.eval_window_days;
        if (forward_bars.len() as i64) < eval_days {
            return Ok(EvaluationResult {
                analysis_date,
                eval_window_days: Some(eval_days),
                engine_version: None,
                eval_status: "insufficient_data".into(),
                operation_advice: operation_advice.map(str::to_owned),
                position_recommendation: position,
                start_price: None,
                end_close: None,
                max_high: None,
                min_low: None,
                stock_return_pct: None,
                direction_expected: direction,
                direction_correct: None,
                outcome: None,
                stop_loss: None,
                take_profit: None,
                hit_stop_loss: None,
                hit_take_profit: None,
                first_hit: None,
                first_hit_date: None,
                first_hit_trading_days: None,
                simulated_entry_price: None,
                simulated_exit_price: None,
                simulated_exit_reason: None,
                simulated_return_pct: None,
            });
        }
        let window = &forward_bars[..eval_days as usize];
        let end_close = window.last().and_then(|b| b.close);
        let mut highs: Vec<f64> = window.iter().filter_map(|b| b.high).collect();
        let mut lows: Vec<f64> = window.iter().filter_map(|b| b.low).collect();
        let max_high = py_max(&mut highs);
        let min_low = py_min(&mut lows);
        let stock_return_pct = end_close.map(|end| (end - start_price) / start_price * 100.0);
        let (outcome, direction_correct) = Self::classify_outcome(
            stock_return_pct,
            &direction,
            config.neutral_band_pct,
        );
        let (hit_sl, hit_tp, first_hit, first_hit_date, first_hit_days, exit_price, exit_reason) =
            Self::evaluate_targets(
                &position,
                start_price,
                stop_loss,
                take_profit,
                window,
                end_close,
                Self::uses_v1_2_semantics(Some(&config.engine_version)),
            );
        let simulated_entry_price = (position == "long").then_some(start_price);
        let simulated_return_pct = if position != "long" {
            Some(0.0)
        } else {
            exit_price.map(|price| (price - start_price) / start_price * 100.0)
        };
        Ok(EvaluationResult {
            analysis_date,
            eval_window_days: Some(eval_days),
            engine_version: Some(config.engine_version.clone()),
            eval_status: "completed".into(),
            operation_advice: operation_advice.map(str::to_owned),
            position_recommendation: position,
            start_price: Some(start_price),
            end_close,
            max_high,
            min_low,
            stock_return_pct,
            direction_expected: direction,
            direction_correct,
            outcome: outcome.map(str::to_owned),
            stop_loss,
            take_profit,
            hit_stop_loss: hit_sl,
            hit_take_profit: hit_tp,
            first_hit: Some(first_hit.to_owned()),
            first_hit_date,
            first_hit_trading_days: first_hit_days,
            simulated_entry_price,
            simulated_exit_price: exit_price,
            simulated_exit_reason: Some(exit_reason.to_owned()),
            simulated_return_pct,
        })
    }

    pub fn evaluate_decision_signal(
        direction_expected: &str,
        anchor_date: NaiveDate,
        start_price: f64,
        forward_bars: &[DailyBar],
        config: &EvaluationConfig,
    ) -> Result<SignalEvaluation, String> {
        let base_signal = |status: &str, reason: Option<&str>| SignalEvaluation {
            anchor_date,
            eval_window_days: None,
            engine_version: None,
            direction_expected: direction_expected.to_owned(),
            eval_status: status.into(),
            unable_reason: reason.map(str::to_owned),
            direction_correct: None,
            outcome: None,
            start_price: None,
            end_close: None,
            max_high: None,
            min_low: None,
            stock_return_pct: None,
        };
        let Some(start) = finite_optional(Some(start_price)) else {
            return Ok(base_signal("unable", Some("invalid_anchor_price")));
        };
        if start <= 0.0 {
            return Ok(base_signal("unable", Some("invalid_anchor_price")));
        }
        if config.eval_window_days <= 0 {
            return Err("eval_window_days must be positive".into());
        }
        let eval_days = config.eval_window_days;
        if (forward_bars.len() as i64) < eval_days {
            let mut value = base_signal("unable", Some("insufficient_forward_bars"));
            value.eval_window_days = Some(eval_days);
            value.engine_version = Some(config.engine_version.clone());
            return Ok(value);
        }
        let window = &forward_bars[..eval_days as usize];
        let raw_end = window.last().and_then(|b| b.close);
        let end = finite_optional(raw_end);
        let highs: Vec<f64> = window.iter().filter_map(|b| finite_optional(b.high)).collect();
        let lows: Vec<f64> = window.iter().filter_map(|b| finite_optional(b.low)).collect();
        let mut highs = highs;
        let mut lows = lows;
        let max_high = py_max(&mut highs);
        let min_low = py_min(&mut lows);
        let Some(end) = end else {
            let mut value = base_signal(
                "unable",
                Some(if raw_end.is_none() {
                    "missing_end_close"
                } else {
                    "invalid_end_close"
                }),
            );
            value.eval_window_days = Some(eval_days);
            value.engine_version = Some(config.engine_version.clone());
            value.start_price = Some(start);
            value.end_close = end;
            value.max_high = max_high;
            value.min_low = min_low;
            return Ok(value);
        };
        let ret = (end - start) / start * 100.0;
        let (outcome, correct) =
            Self::classify_signal_outcome(ret, direction_expected, config.neutral_band_pct);
        Ok(SignalEvaluation {
            anchor_date,
            eval_window_days: Some(eval_days),
            engine_version: Some(config.engine_version.clone()),
            direction_expected: direction_expected.to_owned(),
            eval_status: "completed".into(),
            unable_reason: None,
            direction_correct: correct,
            outcome: outcome.map(str::to_owned),
            start_price: Some(start),
            end_close: Some(end),
            max_high,
            min_low,
            stock_return_pct: Some(ret),
        })
    }

    fn classify_outcome(
        stock_return_pct: Option<f64>,
        direction_expected: &str,
        neutral_band_pct: f64,
    ) -> (Option<&'static str>, Option<bool>) {
        let Some(r) = stock_return_pct else {
            return (None, None);
        };
        let band = neutral_band_pct.abs();
        match direction_expected {
            "up" => {
                if r >= band {
                    (Some("win"), Some(true))
                } else if r <= -band {
                    (Some("loss"), Some(false))
                } else {
                    (Some("neutral"), None)
                }
            }
            "down" => {
                if r <= -band {
                    (Some("win"), Some(true))
                } else if r >= band {
                    (Some("loss"), Some(false))
                } else {
                    (Some("neutral"), None)
                }
            }
            "not_down" => {
                if r >= 0.0 {
                    (Some("win"), Some(true))
                } else if r <= -band {
                    (Some("loss"), Some(false))
                } else {
                    (Some("neutral"), None)
                }
            }
            _ => {
                if r.abs() <= band {
                    (Some("win"), Some(true))
                } else {
                    (Some("loss"), Some(false))
                }
            }
        }
    }

    fn classify_signal_outcome(
        stock_return_pct: f64,
        direction_expected: &str,
        neutral_band_pct: f64,
    ) -> (Option<&'static str>, Option<bool>) {
        let band = neutral_band_pct.abs();
        let r = stock_return_pct;
        match direction_expected {
            "up" => {
                if r >= band {
                    (Some("hit"), Some(true))
                } else if r <= -band {
                    (Some("miss"), Some(false))
                } else {
                    (Some("neutral"), None)
                }
            }
            "not_down" => {
                if r >= 0.0 {
                    (Some("hit"), Some(true))
                } else if r <= -band {
                    (Some("miss"), Some(false))
                } else {
                    (Some("neutral"), None)
                }
            }
            "not_up" => {
                if r <= band {
                    (Some("hit"), Some(true))
                } else {
                    (Some("miss"), Some(false))
                }
            }
            _ => (None, None),
        }
    }

    #[allow(clippy::type_complexity)]
    fn evaluate_targets(
        position: &str,
        start_price: f64,
        stop_loss: Option<f64>,
        take_profit: Option<f64>,
        window: &[DailyBar],
        end_close: Option<f64>,
        use_gap_open_stop_fill: bool,
    ) -> (
        Option<bool>,
        Option<bool>,
        &'static str,
        Option<NaiveDate>,
        Option<i64>,
        Option<f64>,
        &'static str,
    ) {
        if position != "long" {
            return (None, None, "not_applicable", None, None, None, "cash");
        }
        for (target, is_stop) in [(stop_loss, true), (take_profit, false)] {
            let Some(raw) = target else {
                continue;
            };
            let invalid = match finite_optional(Some(raw)) {
                None => true,
                Some(value) if value <= 0.0 => true,
                Some(value) if is_stop && value >= start_price => true,
                Some(value) if !is_stop && value <= start_price => true,
                _ => false,
            };
            if invalid {
                return (
                    None,
                    None,
                    "not_applicable",
                    None,
                    None,
                    None,
                    "invalid_targets",
                );
            }
        }
        if stop_loss.is_none() && take_profit.is_none() {
            return (None, None, "neither", None, None, end_close, "window_end");
        }
        let mut hit_sl = stop_loss.map(|_| false);
        let mut hit_tp = take_profit.map(|_| false);
        let mut first_hit = "neither";
        let mut first_hit_date = None;
        let mut first_hit_days = None;
        let mut exit_price = end_close;
        let mut exit_reason = "window_end";
        for (idx, bar) in window.iter().enumerate() {
            let low = bar.low;
            let high = bar.high;
            let mut open_price = if use_gap_open_stop_fill {
                finite_optional(bar.open)
            } else {
                None
            };
            if open_price.is_some_and(|v| v <= 0.0) {
                open_price = None;
            }
            let stop_hit = stop_loss.is_some()
                && (low.zip(stop_loss).is_some_and(|(l, s)| l <= s)
                    || open_price.zip(stop_loss).is_some_and(|(o, s)| o <= s));
            let tp_hit = take_profit.is_some()
                && (high.zip(take_profit).is_some_and(|(h, t)| h >= t)
                    || open_price
                        .zip(take_profit)
                        .is_some_and(|(o, t)| o >= t));
            if stop_hit {
                hit_sl = Some(true);
            }
            if tp_hit {
                hit_tp = Some(true);
            }
            if !stop_hit && !tp_hit {
                continue;
            }
            first_hit_date = Some(bar.date);
            first_hit_days = Some(idx as i64 + 1);
            let stop_fill_price = if use_gap_open_stop_fill {
                match (stop_loss, open_price) {
                    (Some(stop), Some(open)) => Some(py_min_value(stop, open)),
                    _ => stop_loss,
                }
            } else {
                stop_loss
            };
            if stop_hit && tp_hit {
                if let (Some(open), Some(tp)) = (open_price, take_profit) {
                    if open >= tp {
                        first_hit = "take_profit";
                        exit_price = Some(tp);
                        exit_reason = "take_profit";
                        break;
                    }
                }
                if let (Some(open), Some(stop)) = (open_price, stop_loss) {
                    if open <= stop {
                        first_hit = "stop_loss";
                        exit_price = stop_fill_price;
                        exit_reason = "stop_loss";
                        break;
                    }
                }
                first_hit = "ambiguous";
                exit_price = stop_fill_price;
                exit_reason = "ambiguous_stop_loss";
                break;
            }
            if stop_hit {
                first_hit = "stop_loss";
                exit_price = stop_fill_price;
                exit_reason = "stop_loss";
                break;
            }
            first_hit = "take_profit";
            exit_price = take_profit;
            exit_reason = "take_profit";
            break;
        }
        (
            hit_sl,
            hit_tp,
            first_hit,
            first_hit_date,
            first_hit_days,
            exit_price,
            exit_reason,
        )
    }

    pub fn compute_summary(
        results: &[QuantRow],
        scope: &str,
        code: Option<&str>,
        eval_window_days: i64,
        engine_version: &str,
    ) -> Summary {
        let completed: Vec<&QuantRow> = results
            .iter()
            .filter(|r| r.eval_status == "completed")
            .collect();
        let total = results.len() as u64;
        let insufficient = results
            .iter()
            .filter(|r| r.eval_status == "insufficient_data")
            .count() as u64;
        let long_count = completed
            .iter()
            .filter(|r| r.position_recommendation.as_deref() == Some("long"))
            .count() as u64;
        let cash_count = completed
            .iter()
            .filter(|r| r.position_recommendation.as_deref() == Some("cash"))
            .count() as u64;
        let win_count = completed
            .iter()
            .filter(|r| r.outcome.as_deref() == Some("win"))
            .count() as u64;
        let loss_count = completed
            .iter()
            .filter(|r| r.outcome.as_deref() == Some("loss"))
            .count() as u64;
        let neutral_count = completed
            .iter()
            .filter(|r| r.outcome.as_deref() == Some("neutral"))
            .count() as u64;
        let direction_denominator = completed
            .iter()
            .filter(|r| r.direction_correct.is_some())
            .count() as u64;
        let direction_numerator = completed
            .iter()
            .filter(|r| r.direction_correct == Some(true))
            .count() as u64;
        let direction_accuracy_pct = (direction_denominator > 0)
            .then(|| py_round(direction_numerator as f64 / direction_denominator as f64 * 100.0, 2));
        let win_loss_denominator = win_count + loss_count;
        let win_rate_pct = (win_loss_denominator > 0)
            .then(|| py_round(win_count as f64 / win_loss_denominator as f64 * 100.0, 2));
        let neutral_rate_pct = (!completed.is_empty())
            .then(|| py_round(neutral_count as f64 / completed.len() as f64 * 100.0, 2));
        let avg_stock_return_pct = average(completed.iter().map(|r| r.stock_return_pct));
        let avg_simulated_return_pct = average(completed.iter().map(|r| r.simulated_return_pct));

        let stop_applicable: Vec<&&QuantRow> = completed
            .iter()
            .filter(|r| {
                r.position_recommendation.as_deref() == Some("long") && r.hit_stop_loss.is_some()
            })
            .collect();
        let stop_loss_trigger_rate = (!stop_applicable.is_empty()).then(|| {
            let hits = stop_applicable
                .iter()
                .filter(|r| r.hit_stop_loss == Some(true))
                .count();
            py_round(hits as f64 / stop_applicable.len() as f64 * 100.0, 2)
        });
        let tp_applicable: Vec<&&QuantRow> = completed
            .iter()
            .filter(|r| {
                r.position_recommendation.as_deref() == Some("long") && r.hit_take_profit.is_some()
            })
            .collect();
        let take_profit_trigger_rate = (!tp_applicable.is_empty()).then(|| {
            let hits = tp_applicable
                .iter()
                .filter(|r| r.hit_take_profit == Some(true))
                .count();
            py_round(hits as f64 / tp_applicable.len() as f64 * 100.0, 2)
        });
        let any_target_applicable: Vec<&&QuantRow> = completed
            .iter()
            .filter(|r| {
                r.position_recommendation.as_deref() == Some("long")
                    && (r.hit_stop_loss.is_some() || r.hit_take_profit.is_some())
            })
            .collect();
        let ambiguous_rate = (!any_target_applicable.is_empty()).then(|| {
            let ambiguous = any_target_applicable
                .iter()
                .filter(|r| r.first_hit.as_deref() == Some("ambiguous"))
                .count();
            py_round(ambiguous as f64 / any_target_applicable.len() as f64 * 100.0, 2)
        });
        let avg_days_to_first_hit = average(any_target_applicable.iter().map(|r| {
            let first_hit = r.first_hit.as_deref().unwrap_or("");
            if !matches!(first_hit, "stop_loss" | "take_profit" | "ambiguous") {
                return None;
            }
            r.first_hit_trading_days.map(|d| d as f64)
        }));
        let advice_breakdown = compute_advice_breakdown(&completed);
        let quant_metrics = Self::compute_quant_metrics(
            &completed,
            eval_window_days,
            Some(engine_version),
        );
        let mut diagnostics = compute_diagnostics(results);
        diagnostics.quant_metrics = quant_metrics.clone();
        Summary {
            scope: scope.to_owned(),
            code: code.map(str::to_owned),
            eval_window_days,
            engine_version: engine_version.to_owned(),
            total_evaluations: total,
            completed_count: completed.len() as u64,
            insufficient_count: insufficient,
            long_count,
            cash_count,
            win_count,
            loss_count,
            neutral_count,
            direction_accuracy_pct,
            win_rate_pct,
            neutral_rate_pct,
            avg_stock_return_pct,
            avg_simulated_return_pct,
            stop_loss_trigger_rate,
            take_profit_trigger_rate,
            ambiguous_rate,
            avg_days_to_first_hit,
            advice_breakdown,
            diagnostics,
            quant_metrics,
        }
    }

    pub fn compute_quant_metrics(
        completed: &[&QuantRow],
        eval_window_days: i64,
        engine_version: Option<&str>,
    ) -> QuantMetrics {
        let use_v1_2 = Self::uses_v1_2_semantics(engine_version);
        let mut indexed: Vec<(usize, &QuantRow)> = completed.iter().copied().enumerate().collect();
        indexed.sort_by(|(ia, a), (ib, b)| {
            let da = a.analysis_date.unwrap_or(NaiveDate::MIN);
            let db = b.analysis_date.unwrap_or(NaiveDate::MIN);
            da.cmp(&db)
                .then(a.analysis_history_id.unwrap_or(0).cmp(&b.analysis_history_id.unwrap_or(0)))
                .then(a.code.as_deref().unwrap_or("").cmp(b.code.as_deref().unwrap_or("")))
                .then(ia.cmp(ib))
        });

        struct Cohort<'a> {
            row_date: Option<NaiveDate>,
            date_label: Option<String>,
            items: Vec<(&'a QuantRow, f64, bool)>,
        }
        let mut exit_reason_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut sample_count = 0u64;
        let mut ordered_returns = Vec::new();
        let mut active_returns = Vec::new();
        let mut cohorts: Vec<Cohort> = Vec::new();
        for (_, row) in indexed {
            let reason = row
                .simulated_exit_reason
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_owned();
            if !reason.is_empty() {
                *exit_reason_counts.entry(reason).or_insert(0) += 1;
            }
            let Some(trade_ret) = finite_optional(row.simulated_return_pct) else {
                continue;
            };
            sample_count += 1;
            ordered_returns.push(trade_ret);
            let row_date = row.analysis_date;
            let is_active = row.position_recommendation.as_deref() == Some("long");
            if is_active {
                active_returns.push(trade_ret);
            }
            let label = row.analysis_date.map(|d| d.to_string());
            if use_v1_2 && row_date.is_some() {
                if cohorts.last().is_some_and(|c| c.row_date == row_date) {
                    cohorts.last_mut().unwrap().items.push((row, trade_ret, is_active));
                    continue;
                }
            }
            cohorts.push(Cohort {
                row_date,
                date_label: label,
                items: vec![(row, trade_ret, is_active)],
            });
        }
        if sample_count == 0 {
            return QuantMetrics {
                sample_count: 0,
                active_trade_count: 0,
                profit_factor: None,
                expectancy_pct: None,
                payoff_ratio: None,
                avg_win_pct: None,
                avg_loss_pct: None,
                cumulative_return_pct: None,
                max_drawdown_pct: None,
                sharpe_ratio: None,
                sortino_ratio: None,
                calmar_ratio: None,
                best_trade_pct: None,
                worst_trade_pct: None,
                max_consecutive_wins: 0,
                max_consecutive_losses: 0,
                exit_reason_breakdown: exit_reason_counts,
                equity_curve: vec![],
            };
        }

        let mut log_equity = 0.0f64;
        let mut peak_log_equity = 0.0f64;
        let mut equity_zeroed = false;
        let mut max_drawdown_pct = 0.0f64;
        let mut first_valid_date: Option<NaiveDate> = None;
        let mut last_valid_date: Option<NaiveDate> = None;
        let mut active_cohort_returns: Vec<f64> = Vec::new();
        let mut equity_curve: Vec<EquityPoint> = Vec::new();
        for cohort in &cohorts {
            let (cohort_ret, cohort_code, cohort_outcome): (f64, Option<String>, Option<String>) =
                if !use_v1_2 {
                    let (rep, ret, _) = cohort.items[0];
                    (ret, rep.code.clone(), rep.outcome.clone())
                } else {
                    let long_items: Vec<(&QuantRow, f64)> = cohort
                        .items
                        .iter()
                        .filter(|(_, _, active)| *active)
                        .map(|(r, ret, _)| (*r, *ret))
                        .collect();
                    if !long_items.is_empty() {
                        let ret = long_items.iter().map(|(_, r)| *r).sum::<f64>()
                            / long_items.len() as f64;
                        active_cohort_returns.push(ret);
                        if long_items.len() == 1 {
                            let rep = long_items[0].0;
                            (ret, rep.code.clone(), rep.outcome.clone())
                        } else {
                            let codes: Vec<String> = long_items
                                .iter()
                                .filter_map(|(r, _)| r.code.clone())
                                .filter(|c| !c.is_empty())
                                .collect();
                            let mut unique_codes: Vec<String> = Vec::new();
                            for code in codes {
                                if !unique_codes.contains(&code) {
                                    unique_codes.push(code);
                                }
                            }
                            let code = if unique_codes.len() == 1 {
                                Some(unique_codes[0].clone())
                            } else if let Some(first) = unique_codes.first() {
                                Some(format!("{first}+{}", long_items.len() - 1))
                            } else {
                                None
                            };
                            let outcome = if ret > 0.0 {
                                Some("win".to_owned())
                            } else if ret < 0.0 {
                                Some("loss".to_owned())
                            } else {
                                Some("neutral".to_owned())
                            };
                            (ret, code, outcome)
                        }
                    } else {
                        let (rep, _, _) = cohort.items[0];
                        (0.0, rep.code.clone(), rep.outcome.clone())
                    }
                };
            let step_factor = (1.0 + cohort_ret / 100.0).max(0.0);
            let equity_pct_val: Option<f64>;
            if equity_zeroed || step_factor <= 0.0 {
                equity_zeroed = true;
                equity_pct_val = Some(-100.0);
                max_drawdown_pct = max_drawdown_pct.max(100.0);
            } else {
                log_equity += step_factor.ln();
                if log_equity > peak_log_equity {
                    peak_log_equity = log_equity;
                }
                let drawdown_pct = (1.0 - (log_equity - peak_log_equity).exp()) * 100.0;
                if log_equity <= 700.0 {
                    let raw_pct = log_equity.exp_m1() * 100.0;
                    equity_pct_val = raw_pct.is_finite().then(|| py_round(raw_pct, 2));
                } else {
                    equity_pct_val = None;
                }
                if drawdown_pct > max_drawdown_pct {
                    max_drawdown_pct = drawdown_pct;
                }
            }
            if let Some(row_date) = cohort.row_date {
                if first_valid_date.is_none_or(|d| row_date < d) {
                    first_valid_date = Some(row_date);
                }
                if last_valid_date.is_none_or(|d| row_date > d) {
                    last_valid_date = Some(row_date);
                }
            }
            equity_curve.push(EquityPoint {
                index: equity_curve.len() + 1,
                date: cohort.date_label.clone(),
                code: cohort_code,
                return_pct: py_round(cohort_ret, 2),
                equity_pct: equity_pct_val,
                outcome: cohort_outcome,
            });
        }

        let active_trade_count = active_returns.len() as u64;
        let metric_returns: &[f64] = if use_v1_2 {
            &active_returns
        } else {
            &ordered_returns
        };
        let pos_wins: Vec<f64> = metric_returns.iter().copied().filter(|r| *r > 0.0).collect();
        let neg_losses: Vec<f64> = metric_returns.iter().copied().filter(|r| *r < 0.0).collect();
        let gross_profit: f64 = pos_wins.iter().sum();
        let gross_loss = neg_losses.iter().sum::<f64>().abs();
        let profit_factor = (gross_loss > 1e-9).then(|| py_round(gross_profit / gross_loss, 2));
        let avg_win_pct = (!pos_wins.is_empty())
            .then(|| py_round(gross_profit / pos_wins.len() as f64, 2));
        let avg_loss_pct = (!neg_losses.is_empty()).then(|| {
            py_round(neg_losses.iter().sum::<f64>() / neg_losses.len() as f64, 2)
        });
        let payoff_ratio = avg_win_pct
            .zip(avg_loss_pct)
            .and_then(|(win, loss)| {
                (loss.abs() > 1e-9).then(|| py_round(win / loss.abs(), 2))
            });
        let expectancy_pct = (!metric_returns.is_empty()).then(|| {
            py_round(metric_returns.iter().sum::<f64>() / metric_returns.len() as f64, 2)
        });
        let cumulative_return_pct = if equity_zeroed {
            Some(-100.0)
        } else if log_equity <= 700.0 {
            let raw = log_equity.exp_m1() * 100.0;
            raw.is_finite().then(|| py_round(raw, 2))
        } else {
            None
        };
        let max_drawdown_rounded = py_round(max_drawdown_pct, 2);
        let ann_factor = (252.0 / eval_window_days.max(1) as f64).sqrt();
        let mut sharpe_ratio = None;
        let mut sortino_ratio = None;
        let risk_returns: &[f64] = if use_v1_2 {
            &active_cohort_returns
        } else {
            &ordered_returns
        };
        if risk_returns.len() >= 2 {
            let n = risk_returns.len() as f64;
            let mean = risk_returns.iter().sum::<f64>() / n;
            let variance = risk_returns
                .iter()
                .map(|r| (r - mean).powi(2))
                .sum::<f64>()
                / (n - 1.0);
            let stdev = if variance > 0.0 { variance.sqrt() } else { 0.0 };
            if stdev > 1e-9 {
                sharpe_ratio = Some(py_round(mean / stdev * ann_factor, 2));
            }
            let downside_sq = risk_returns
                .iter()
                .map(|r| r.min(0.0).powi(2))
                .sum::<f64>()
                / n;
            let downside_rms = if downside_sq > 0.0 {
                downside_sq.sqrt()
            } else {
                0.0
            };
            if downside_rms > 1e-9 {
                sortino_ratio = Some(py_round(mean / downside_rms * ann_factor, 2));
            }
        }
        let mut calmar_ratio = None;
        if !equity_zeroed && max_drawdown_pct >= 0.01 && max_drawdown_rounded > 1e-6 {
            if let (Some(first), Some(last)) = (first_valid_date, last_valid_date) {
                let span_days = (last - first).num_days();
                if span_days >= 30 {
                    let years = span_days as f64 / 365.25;
                    let ann_log = log_equity / years;
                    if ann_log.is_finite() && ann_log <= 700.0 {
                        let cagr_pct = ann_log.exp_m1() * 100.0;
                        let value = cagr_pct / max_drawdown_pct;
                        if value.is_finite() {
                            calmar_ratio = Some(py_round(value, 2));
                        }
                    }
                }
            }
        }
        let (max_wins, max_losses) = streak_counts(metric_returns);
        let tail_start = equity_curve.len().saturating_sub(40);
        QuantMetrics {
            sample_count,
            active_trade_count,
            profit_factor,
            expectancy_pct,
            payoff_ratio,
            avg_win_pct,
            avg_loss_pct,
            cumulative_return_pct,
            max_drawdown_pct: Some(max_drawdown_rounded),
            sharpe_ratio,
            sortino_ratio,
            calmar_ratio,
            best_trade_pct: metric_returns.iter().copied().reduce(f64::max).map(|v| py_round(v, 2)),
            worst_trade_pct: metric_returns.iter().copied().reduce(f64::min).map(|v| py_round(v, 2)),
            max_consecutive_wins: max_wins,
            max_consecutive_losses: max_losses,
            exit_reason_breakdown: exit_reason_counts,
            equity_curve: equity_curve[tail_start..].to_vec(),
        }
    }

    /// Parses an ISO date prefix exactly like `_parse_analysis_date`.
    pub fn parse_analysis_date(label: &str) -> Option<NaiveDate> {
        let trimmed = label.trim();
        if trimmed.len() < 10 {
            return NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").ok();
        }
        NaiveDate::parse_from_str(&trimmed[..10], "%Y-%m-%d").ok()
    }
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

fn finite_optional(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite())
}

fn py_max(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    // Python's max returns the first argument when later NaN comparisons are
    // false; preserving input order avoids silently dropping a NaN.
    let mut best = values[0];
    for value in values.iter().skip(1) {
        if *value > best {
            best = *value;
        }
    }
    Some(best)
}

fn py_min(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut best = values[0];
    for value in values.iter().skip(1) {
        if *value < best {
            best = *value;
        }
    }
    Some(best)
}

fn py_min_value(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python `round()` is round-half-to-even for binary floats. Matching it keeps
/// persisted/golden values stable on exact `.xx5` cases.
pub fn py_round(value: f64, digits: i32) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    // Python's built-in `round(float, ndigits)` returns the closest binary
    // float to the correctly rounded decimal value (see `float_round` in
    // CPython). Formatting the decimal string and parsing it back reproduces
    // that behavior, including tie cases such as 20.174999999999997 -> 20.17.
    let digits = digits.max(0) as usize;
    let text = format!("{value:.digits$}");
    let rounded = text.parse::<f64>().unwrap_or(value);
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn average(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let items: Vec<f64> = values.flatten().collect();
    if items.is_empty() {
        return None;
    }
    Some(py_round(items.iter().sum::<f64>() / items.len() as f64, 4))
}

fn compute_advice_breakdown(completed: &[&QuantRow]) -> BTreeMap<String, AdviceBucket> {
    let mut buckets: BTreeMap<String, AdviceBucket> = BTreeMap::new();
    for row in completed {
        let raw = row.operation_advice.clone().unwrap_or_default();
        let advice = if raw.trim().is_empty() {
            "(unknown)".to_owned()
        } else {
            raw.trim().to_owned()
        };
        let bucket = buckets.entry(advice).or_insert(AdviceBucket {
            total: 0,
            win: 0,
            loss: 0,
            neutral: 0,
            win_rate_pct: None,
        });
        bucket.total += 1;
        match row.outcome.as_deref().unwrap_or("").trim() {
            "win" => bucket.win += 1,
            "loss" => bucket.loss += 1,
            "neutral" => bucket.neutral += 1,
            _ => {}
        }
    }
    for bucket in buckets.values_mut() {
        let denom = bucket.win + bucket.loss;
        bucket.win_rate_pct =
            (denom > 0).then(|| py_round(bucket.win as f64 / denom as f64 * 100.0, 2));
    }
    buckets
}

fn compute_diagnostics(results: &[QuantRow]) -> Diagnostics {
    let mut status_counts = BTreeMap::new();
    let mut first_hit_counts = BTreeMap::new();
    for row in results {
        let status = {
            let value = row.eval_status.trim();
            if value.is_empty() {
                "(unknown)".to_owned()
            } else {
                value.to_owned()
            }
        };
        *status_counts.entry(status).or_insert(0) += 1;
        let first_hit = {
            let value = row.first_hit.as_deref().unwrap_or("").trim();
            if value.is_empty() {
                "(none)".to_owned()
            } else {
                value.to_owned()
            }
        };
        *first_hit_counts.entry(first_hit).or_insert(0) += 1;
    }
    // Quant metrics are replaced by the caller; this placeholder is never
    // exposed outside compute_summary.
    Diagnostics {
        eval_status: status_counts,
        first_hit: first_hit_counts,
        quant_metrics: BacktestEngine::compute_quant_metrics(&[], 1, Some("v1.2")),
    }
}

fn streak_counts(returns: &[f64]) -> (u64, u64) {
    let mut max_wins = 0u64;
    let mut max_losses = 0u64;
    let mut cur_wins = 0u64;
    let mut cur_losses = 0u64;
    for ret in returns {
        if *ret > 0.0 {
            cur_wins += 1;
            cur_losses = 0;
            max_wins = max_wins.max(cur_wins);
        } else if *ret < 0.0 {
            cur_losses += 1;
            cur_wins = 0;
            max_losses = max_losses.max(cur_losses);
        } else {
            cur_wins = 0;
            cur_losses = 0;
        }
    }
    (max_wins, max_losses)
}

/// Calendar-month return aggregation for the parameterized backtest result.
pub fn monthly_returns(equity_curve: &[(NaiveDate, f64)]) -> BTreeMap<String, f64> {
    let mut month_end: BTreeMap<(i32, u32), f64> = BTreeMap::new();
    for (date, equity) in equity_curve {
        month_end.insert((date.year(), date.month()), *equity);
    }
    let first_equity = equity_curve.first().map(|(_, equity)| *equity).unwrap_or(1.0);
    let mut previous = if first_equity > 0.0 { first_equity } else { 1.0 };
    let mut result = BTreeMap::new();
    for ((year, month), equity) in month_end {
        let ret = (equity / previous - 1.0) * 100.0;
        result.insert(format!("{year:04}-{month:02}"), py_round(ret, 2));
        previous = equity;
    }
    result
}
