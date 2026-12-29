//! Decision action taxonomy shared by report, history and comparison DTOs.
//! This ports upstream `decision_action.py` and the score-band guardrails.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum DecisionAction {
    Buy,
    Add,
    Hold,
    Reduce,
    Sell,
    Watch,
    Avoid,
    Alert,
}

impl DecisionAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Add => "add",
            Self::Hold => "hold",
            Self::Reduce => "reduce",
            Self::Sell => "sell",
            Self::Watch => "watch",
            Self::Avoid => "avoid",
            Self::Alert => "alert",
        }
    }

    pub fn label(self, language: &str) -> &'static str {
        match (self, normalize_language(Some(language))) {
            (Self::Buy, "en") => "Buy",
            (Self::Buy, "ko") => "매수",
            (Self::Buy, _) => "买入",
            (Self::Add, "en") => "Add",
            (Self::Add, "ko") => "추가 매수",
            (Self::Add, _) => "加仓",
            (Self::Hold, "en") => "Hold",
            (Self::Hold, "ko") => "보유",
            (Self::Hold, _) => "持有",
            (Self::Reduce, "en") => "Reduce",
            (Self::Reduce, "ko") => "비중축소",
            (Self::Reduce, _) => "减仓",
            (Self::Sell, "en") => "Sell",
            (Self::Sell, "ko") => "매도",
            (Self::Sell, _) => "卖出",
            (Self::Watch, "en") => "Watch",
            (Self::Watch, "ko") => "관망",
            (Self::Watch, _) => "观望",
            (Self::Avoid, "en") => "Avoid",
            (Self::Avoid, "ko") => "회피",
            (Self::Avoid, _) => "回避",
            (Self::Alert, "en") => "Alert",
            (Self::Alert, "ko") => "경고",
            (Self::Alert, _) => "预警",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionFields {
    pub action: Option<DecisionAction>,
    pub action_label: Option<String>,
}

pub fn normalize_language(value: Option<&str>) -> &'static str {
    let raw = value
        .unwrap_or("zh")
        .trim()
        .to_ascii_lowercase()
        .replace(' ', "_");
    match raw.as_str() {
        "en" | "en-us" | "en_us" | "en-gb" | "en_gb" | "english" => "en",
        "ko" | "kr" | "ko-kr" | "ko_kr" | "korean" => "ko",
        "zh" | "zh-cn" | "zh_cn" | "zh-hans" | "zh_hans" | "zh-tw" | "zh_tw" | "cn" | "chinese" => {
            "zh"
        }
        _ => "zh",
    }
}

fn normalize_key(value: &str) -> String {
    value.trim().to_lowercase().replace(['_', '-'], " ")
}

fn explicit_action(value: &str) -> Option<DecisionAction> {
    match normalize_key(value).as_str() {
        "buy" | "strong buy" => Some(DecisionAction::Buy),
        "add" | "accumulate" => Some(DecisionAction::Add),
        "hold" => Some(DecisionAction::Hold),
        "reduce" | "trim" => Some(DecisionAction::Reduce),
        "sell" | "strong sell" => Some(DecisionAction::Sell),
        "watch" | "wait" => Some(DecisionAction::Watch),
        "avoid" => Some(DecisionAction::Avoid),
        "alert" => Some(DecisionAction::Alert),
        _ => None,
    }
}

fn is_ascii_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn has_boundaries(text: &str, start: usize, end: usize) -> bool {
    let bytes = text.as_bytes();
    let left_ok = start == 0 || !is_ascii_word(bytes[start - 1]);
    let right_ok = end == bytes.len() || !is_ascii_word(bytes[end]);
    left_ok && right_ok
}

fn phrase_match(text: &str, phrase: &str) -> bool {
    if text.is_empty() || phrase.is_empty() {
        return false;
    }
    if !phrase.chars().any(|c| c.is_ascii_alphabetic()) {
        return text.contains(phrase);
    }
    text.match_indices(phrase)
        .any(|(start, value)| has_boundaries(text, start, start + value.len()))
}

fn word_or_substring_match(text: &str, phrase: &str) -> bool {
    phrase_match(text, &normalize_key(phrase))
}

fn replace_bounded(text: &str, pattern: &Regex, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for found in pattern.find_iter(text) {
        if found.start() < cursor || !has_boundaries(text, found.start(), found.end()) {
            continue;
        }
        out.push_str(&text[cursor..found.start()]);
        out.push_str(replacement);
        cursor = found.end();
    }
    out.push_str(&text[cursor..]);
    out
}

fn mask_english_financial_compounds(text: &str) -> String {
    static MARGIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:not\s+(?:(?:a|an)\s+|to\s+|(?:recommended|advised|suggested)\s+to\s+)?|",
            r"no\s+(?:need\s+to\s+)?|need\s+not\s+|cannot\s+|can't\s+|cant\s+|",
            r"do\s+not\s+|don't\s+|dont\s+|never\s+|avoid\s+)",
            r"(?:strong\s+|aggressive\s+)?buy(?:ing)?\s+",
            r"(?:on|with|using)\s+(?:margin|leverage)"
        ))
        .unwrap()
    });
    static BUYBACK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"buy\s*back").unwrap());
    static SELLOFF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"sell\s*off").unwrap());
    let masked = replace_bounded(text, &MARGIN, "financialcompound");
    let masked = replace_bounded(&masked, &BUYBACK, "financialcompound");
    replace_bounded(&masked, &SELLOFF, "financialcompound")
}

fn english_negated_matches(text: &str) -> BTreeSet<DecisionAction> {
    static NEGATED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:not\s+(?:(?:a|an)\s+|to\s+|(?:recommended|advised|suggested)\s+to\s+)?|",
            r"no\s+(?:need\s+to\s+)?|need\s+not\s+|cannot\s+|can't\s+|cant\s+|",
            r"do\s+not\s+|don't\s+|dont\s+)",
            r"(strong\s+buy|aggressive\s+buy|buy|",
            r"strong\s+sell|add|accumulate|sell|reduce|trim)"
        ))
        .unwrap()
    });
    let mut matches = BTreeSet::new();
    for captures in NEGATED.captures_iter(text) {
        let whole = captures.get(0).unwrap();
        if !has_boundaries(text, whole.start(), whole.end()) {
            continue;
        }
        let term = captures.get(1).map(|m| m.as_str()).unwrap_or("");
        if matches!(term, "strong buy" | "aggressive buy" | "buy") {
            matches.insert(DecisionAction::Avoid);
        } else if matches!(
            term,
            "strong sell" | "add" | "accumulate" | "sell" | "reduce" | "trim"
        ) {
            matches.insert(DecisionAction::Hold);
        }
    }
    matches
}

fn has_english_avoided_hold_action(text: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"avoid\s+(?:adding|accumulating|selling|reducing|trimming)").unwrap()
    });
    RE.find_iter(text)
        .any(|found| has_boundaries(text, found.start(), found.end()))
}

fn has_english_deferred_action(text: &str) -> bool {
    static TO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"wait(?:ing)?\s+to\s+(?:buy|add|accumulate|sell|reduce|trim)").unwrap()
    });
    static FOR_UNTIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"waiting\s+(?:for|until)\s+.*?(?:buy|add|accumulate|sell|reduce|trim)").unwrap()
    });
    TO.find_iter(text)
        .chain(FOR_UNTIL.find_iter(text))
        .any(|found| has_boundaries(text, found.start(), found.end()))
}

fn phrases(action: DecisionAction, negated: bool) -> &'static [&'static str] {
    match (action, negated) {
        (DecisionAction::Avoid, false) => &[
            "不建议买入",
            "避免买入",
            "do not buy",
            "don't buy",
            "dont buy",
            "回避",
            "规避",
            "avoid",
        ],
        (DecisionAction::Alert, false) => &["风险预警", "触发告警", "risk alert", "警惕", "alert"],
        (DecisionAction::Buy, false) => &[
            "强烈买入",
            "strong_buy",
            "strong buy",
            "买入",
            "布局",
            "建仓",
            "buy",
        ],
        (DecisionAction::Add, false) => &["加仓", "增持", "accumulate", "add"],
        (DecisionAction::Hold, false) => &["持有观察", "洗盘观察", "持有", "hold"],
        (DecisionAction::Watch, false) => &["观望", "等待", "wait", "watch"],
        (DecisionAction::Reduce, false) => &["减仓", "trim", "reduce"],
        (DecisionAction::Sell, false) => &[
            "强烈卖出",
            "strong_sell",
            "strong sell",
            "卖出",
            "清仓",
            "sell",
        ],
        (DecisionAction::Avoid, true) => &[
            "暂不买入",
            "不要买入",
            "不宜买入",
            "先不买入",
            "不建议建仓",
            "暂不建仓",
            "不要建仓",
            "不宜建仓",
            "先不建仓",
            "无需建仓",
            "无须建仓",
            "不建议布局",
            "暂不布局",
            "不要布局",
            "不宜布局",
            "先不布局",
            "无需布局",
            "无须布局",
            "无需买入",
            "无须买入",
            "not buy",
            "do not buy",
            "don't buy",
            "dont buy",
            "no buy",
            "no need to buy",
            "need not buy",
            "cannot buy",
            "can't buy",
            "cant buy",
        ],
        (DecisionAction::Hold, true) => &[
            "不建议加仓",
            "无需加仓",
            "不要加仓",
            "不宜加仓",
            "暂不加仓",
            "无须加仓",
            "不建议增持",
            "无需增持",
            "不要增持",
            "不宜增持",
            "暂不增持",
            "无须增持",
            "不建议卖出",
            "无需卖出",
            "不要卖出",
            "不宜卖出",
            "暂不卖出",
            "无须卖出",
            "不建议减仓",
            "无需减仓",
            "不要减仓",
            "不宜减仓",
            "暂不减仓",
            "无须减仓",
            "不建议清仓",
            "无需清仓",
            "不要清仓",
            "不宜清仓",
            "暂不清仓",
            "无须清仓",
            "not add",
            "do not add",
            "don't add",
            "dont add",
            "no add",
            "no need to add",
            "need not add",
            "cannot add",
            "can't add",
            "cant add",
            "not accumulate",
            "do not accumulate",
            "don't accumulate",
            "dont accumulate",
            "no accumulate",
            "no need to accumulate",
            "need not accumulate",
            "cannot accumulate",
            "can't accumulate",
            "cant accumulate",
            "not sell",
            "do not sell",
            "don't sell",
            "dont sell",
            "no sell",
            "no need to sell",
            "need not sell",
            "cannot sell",
            "can't sell",
            "cant sell",
            "not reduce",
            "do not reduce",
            "don't reduce",
            "dont reduce",
            "no reduce",
            "no need to reduce",
            "need not reduce",
            "cannot reduce",
            "can't reduce",
            "cant reduce",
            "not trim",
            "do not trim",
            "don't trim",
            "dont trim",
            "no trim",
            "no need to trim",
            "need not trim",
            "cannot trim",
            "can't trim",
            "cant trim",
        ],
        _ => &[],
    }
}

/// Direct equivalent of upstream `normalize_decision_action`.
pub fn normalize_decision_action(value: &str) -> Option<DecisionAction> {
    if let Some(action) = explicit_action(value) {
        return Some(action);
    }
    let masked = mask_english_financial_compounds(&normalize_key(value));
    if masked.is_empty() || has_english_deferred_action(&masked) {
        return None;
    }
    let mut negated = english_negated_matches(&masked);
    if has_english_avoided_hold_action(&masked) {
        negated.insert(DecisionAction::Hold);
    }
    for action in [DecisionAction::Avoid, DecisionAction::Hold] {
        if phrases(action, true)
            .iter()
            .any(|phrase| word_or_substring_match(&masked, phrase))
        {
            negated.insert(action);
        }
    }
    if negated.len() == 1 {
        return negated.into_iter().next();
    }
    if negated.len() > 1 {
        return None;
    }

    let mut guards = BTreeSet::new();
    for action in [DecisionAction::Avoid, DecisionAction::Alert] {
        if phrases(action, false)
            .iter()
            .any(|phrase| word_or_substring_match(&masked, phrase))
        {
            guards.insert(action);
        }
    }
    if guards.len() == 1 {
        return guards.into_iter().next();
    }
    if guards.len() > 1 {
        return None;
    }

    let mut matches = BTreeSet::new();
    for action in [
        DecisionAction::Buy,
        DecisionAction::Add,
        DecisionAction::Hold,
        DecisionAction::Watch,
        DecisionAction::Reduce,
        DecisionAction::Sell,
    ] {
        if phrases(action, false)
            .iter()
            .any(|phrase| word_or_substring_match(&masked, phrase))
        {
            matches.insert(action);
        }
    }
    if matches.len() == 1 {
        return matches.into_iter().next();
    }
    if !matches.is_empty()
        && matches
            .iter()
            .all(|a| matches!(a, DecisionAction::Hold | DecisionAction::Watch))
    {
        return Some(if matches.contains(&DecisionAction::Watch) {
            DecisionAction::Watch
        } else {
            DecisionAction::Hold
        });
    }
    None
}

pub fn action_for_score(value: Option<f64>) -> Option<DecisionAction> {
    let score = value? as i64;
    if !(0..=100).contains(&score) {
        return None;
    }
    Some(match score {
        60..=100 => DecisionAction::Buy,
        40..=59 => DecisionAction::Watch,
        20..=39 => DecisionAction::Reduce,
        _ => DecisionAction::Sell,
    })
}

fn score_conflicts(
    score: Option<f64>,
    action: Option<DecisionAction>,
    guardrail: Option<&str>,
) -> bool {
    if guardrail.is_some_and(|v| !v.trim().is_empty()) {
        return false;
    }
    if !matches!(action, Some(DecisionAction::Hold | DecisionAction::Watch)) {
        return false;
    }
    matches!(
        action_for_score(score),
        Some(DecisionAction::Buy | DecisionAction::Reduce | DecisionAction::Sell)
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_action_fields(
    operation_advice: Option<&str>,
    explicit_action: Option<&str>,
    report_type: Option<&str>,
    report_language: Option<&str>,
    sentiment_score: Option<f64>,
    guardrail_reason: Option<&str>,
    align_with_score: bool,
) -> ActionFields {
    if report_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("market_review")) {
        return ActionFields::default();
    }
    let mut action = explicit_action
        .and_then(normalize_decision_action)
        .or_else(|| operation_advice.and_then(normalize_decision_action));
    if align_with_score && score_conflicts(sentiment_score, action, guardrail_reason) {
        action = action_for_score(sentiment_score);
    }
    ActionFields {
        action,
        action_label: action.map(|value| value.label(report_language.unwrap_or("zh")).to_owned()),
    }
}

pub fn display_action_fields(
    operation_advice: Option<&str>,
    explicit_action: Option<&str>,
    action_label: Option<&str>,
    report_type: Option<&str>,
    report_language: Option<&str>,
    sentiment_score: Option<f64>,
    guardrail_reason: Option<&str>,
) -> ActionFields {
    let mut source = explicit_action;
    if source.and_then(normalize_decision_action).is_none() {
        if let Some(label) = action_label.filter(|label| !label.trim().is_empty()) {
            source = Some(label);
        }
    }
    build_action_fields(
        operation_advice,
        source,
        report_type,
        report_language,
        sentiment_score,
        guardrail_reason,
        true,
    )
}

pub fn extract_guardrail_reason(payload: &serde_json::Value) -> Option<String> {
    let dashboard = payload.get("dashboard");
    let metadata = payload.get("metadata");
    let calibration = dashboard.and_then(|v| v.get("decision_score_calibration"));
    let stability = dashboard.and_then(|v| v.get("decision_stability"));
    let stability_applied = stability.and_then(|v| v.get("applied"));
    let stability_disabled = matches!(stability_applied, Some(serde_json::Value::Bool(false)))
        || stability_applied.and_then(serde_json::Value::as_i64) == Some(0)
        || matches!(
            stability_applied.and_then(serde_json::Value::as_str),
            Some("0" | "false" | "False")
        );
    let mut candidates: Vec<Option<&serde_json::Value>> = vec![
        payload.get("guardrail_reason"),
        payload.get("downgrade_reason"),
        payload.get("decision_score_guardrail_reason"),
        metadata.and_then(|v| v.get("guardrail_reason")),
        metadata.and_then(|v| v.get("downgrade_reason")),
        calibration.and_then(|v| v.get("guardrail_reason")),
        calibration.and_then(|v| v.get("downgrade_reason")),
    ];
    if !stability_disabled {
        candidates.extend([
            stability.and_then(|v| v.get("guardrail_reason")),
            stability.and_then(|v| v.get("downgrade_reason")),
            stability.and_then(|v| v.get("reason")),
        ]);
    }
    candidates.into_iter().flatten().find_map(|value| {
        let text = value.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    })
}
