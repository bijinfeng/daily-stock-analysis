//! Canonical report projection, history DTOs and deterministic Markdown.

use crate::action::{
    build_action_fields, display_action_fields, extract_guardrail_reason, normalize_language,
};
use chrono::{NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportMeta {
    pub id: Option<i64>,
    pub query_id: String,
    pub stock_code: String,
    pub stock_name: Option<String>,
    pub report_type: Option<String>,
    pub report_language: Option<String>,
    pub created_at: Option<String>,
    pub current_price: Option<f64>,
    pub change_pct: Option<f64>,
    pub model_used: Option<String>,
    pub market_phase_summary: Option<Value>,
    pub asset_type: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportSummary {
    pub analysis_summary: Option<String>,
    pub operation_advice: Option<String>,
    pub action: Option<String>,
    pub action_label: Option<String>,
    pub trend_prediction: Option<String>,
    pub sentiment_score: Option<i64>,
    pub sentiment_label: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportStrategy {
    pub ideal_buy: Option<String>,
    pub secondary_buy: Option<String>,
    pub stop_loss: Option<String>,
    pub take_profit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnalysisReport {
    pub meta: ReportMeta,
    pub summary: ReportSummary,
    pub strategy: Option<ReportStrategy>,
    pub details: Option<Value>,
    pub structured_report: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HistoryItem {
    pub id: Option<i64>,
    pub query_id: String,
    pub stock_code: String,
    pub stock_name: Option<String>,
    pub report_type: Option<String>,
    pub region: Option<String>,
    pub trend_prediction: Option<String>,
    pub analysis_summary: Option<String>,
    pub sentiment_score: Option<i64>,
    pub operation_advice: Option<String>,
    pub action: Option<String>,
    pub action_label: Option<String>,
    pub current_price: Option<f64>,
    pub change_pct: Option<f64>,
    pub volume_ratio: Option<f64>,
    pub turnover_rate: Option<f64>,
    pub model_used: Option<String>,
    pub market_phase_summary: Option<Value>,
    pub created_at: Option<String>,
    pub asset_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryListResponse {
    pub total: i64,
    pub page: i64,
    pub limit: i64,
    pub items: Vec<HistoryItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DailyHistoryItem {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub report_type: String,
    pub sentiment_score: Option<i64>,
    pub sentiment_label: Option<String>,
    pub operation_advice: Option<String>,
    pub action: Option<String>,
    pub action_label: Option<String>,
    pub trend_prediction: Option<String>,
    pub is_latest: bool,
    pub analysis_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DailyHistoryListResponse {
    pub total: i64,
    pub page: i64,
    pub limit: i64,
    pub items: Vec<DailyHistoryItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockBarItem {
    pub id: i64,
    pub stock_code: String,
    pub stock_name: Option<String>,
    pub report_type: Option<String>,
    pub sentiment_score: Option<i64>,
    pub operation_advice: Option<String>,
    pub action: Option<String>,
    pub action_label: Option<String>,
    pub analysis_count: i64,
    pub last_analysis_time: Option<String>,
    pub model_used: Option<String>,
    pub market_phase_summary: Option<Value>,
    pub asset_type: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockBarResponse {
    pub total: i64,
    pub items: Vec<StockBarItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewsIntelItem {
    pub title: String,
    pub snippet: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewsIntelResponse {
    pub total: i64,
    pub items: Vec<NewsIntelItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignalChange {
    pub created_at: Option<String>,
    pub query_id: Option<String>,
    pub sentiment_score: Option<i64>,
    pub operation_advice: Option<String>,
    pub action: Option<String>,
    pub action_label: Option<String>,
    pub trend_prediction: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct HistoryRow {
    pub id: i64,
    pub query_id: Option<String>,
    pub code: String,
    pub name: Option<String>,
    pub report_type: Option<String>,
    pub sentiment_score: Option<i64>,
    pub operation_advice: Option<String>,
    pub trend_prediction: Option<String>,
    pub analysis_summary: Option<String>,
    pub raw_result: Option<String>,
    pub news_content: Option<String>,
    pub context_snapshot: Option<String>,
    pub ideal_buy: Option<f64>,
    pub secondary_buy: Option<f64>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub created_at: Option<String>,
}

pub fn parse_json(value: Option<&str>) -> Value {
    value
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(Value::Null)
}

fn value_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => (!text.trim().is_empty()).then(|| text.trim().to_owned()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    }
}

fn value_f64(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => number.as_f64().filter(|v| v.is_finite()),
        Some(Value::String(text)) => text
            .trim()
            .trim_end_matches('%')
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite()),
        _ => None,
    }
}

fn value_i64(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|v| v as i64)),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok().map(|v| v as i64),
        _ => None,
    }
}

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn first_non_empty<'a>(values: impl IntoIterator<Item = Option<&'a Value>>) -> Option<&'a Value> {
    values.into_iter().flatten().find(|v| match v {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        _ => true,
    })
}

pub fn asset_type(code: &str) -> Option<String> {
    let raw = code.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("MARKET") {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    // Upstream's parser elevates only explicitly prefixed registered indices;
    // this core does not embed the full exchange registry. Publicly known
    // prefixed index families are classified conservatively; bare codes stay stocks.
    if lower.starts_with("sh") || lower.starts_with("sz") {
        let digits = &lower[2..];
        if matches!(
            digits,
            "000001"
                | "000016"
                | "000300"
                | "000688"
                | "000905"
                | "000852"
                | "399001"
                | "399006"
                | "399005"
                | "399300"
        ) {
            return Some("index".into());
        }
    }
    Some("stock".into())
}

pub fn normalize_model_used(value: Option<&Value>) -> Option<String> {
    let text = value_text(value)?;
    if matches!(
        text.to_ascii_lowercase().as_str(),
        "unknown" | "error" | "none" | "null" | "n/a"
    ) {
        return None;
    }
    Some(text)
}

fn localized_name(value: Option<String>, code: &str, language: &str) -> Option<String> {
    let name = value.unwrap_or_default();
    let cleaned = name.trim();
    if cleaned.is_empty()
        || cleaned == code
        || matches!(
            cleaned.to_ascii_lowercase().as_str(),
            "n/a" | "unknown" | "null" | "none"
        )
    {
        return Some(
            match language {
                "en" => "Stock",
                "ko" => "종목",
                _ => "股票",
            }
            .into(),
        );
    }
    Some(cleaned.to_owned())
}

/// Build the same public `AnalysisReport` shape as upstream
/// `build_analysis_report_payload`, while keeping all inputs explicit.
pub fn build_analysis_report(
    report_data: &Value,
    query_id: &str,
    stock_code: &str,
    stock_name: Option<&str>,
    context_snapshot: Option<&Value>,
    fallback_raw: Option<&Value>,
    record_id: Option<i64>,
) -> AnalysisReport {
    let root = object(Some(report_data));
    let meta_data = object(root.and_then(|v| v.get("meta")));
    let summary_data = object(root.and_then(|v| v.get("summary")));
    let strategy_data = object(root.and_then(|v| v.get("strategy")));
    let details_data = object(root.and_then(|v| v.get("details")));
    let ctx = object(context_snapshot);

    let candidate_raw = details_data
        .and_then(|v| v.get("raw_result"))
        .and_then(Value::as_object)
        .or_else(|| {
            fallback_raw
                .and_then(|v| v.get("raw_result"))
                .and_then(Value::as_object)
        })
        .or_else(|| fallback_raw.and_then(Value::as_object));

    let language = normalize_language(
        meta_data
            .and_then(|v| v.get("report_language"))
            .and_then(Value::as_str)
            .or_else(|| {
                ctx.and_then(|v| v.get("report_language"))
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                candidate_raw
                    .and_then(|v| v.get("report_language"))
                    .and_then(Value::as_str)
            }),
    );
    let raw_code = meta_data
        .and_then(|v| v.get("stock_code"))
        .and_then(Value::as_str)
        .unwrap_or(stock_code);
    let display_code = raw_code.trim().to_owned();
    let localized_name = localized_name(
        meta_data
            .and_then(|v| v.get("stock_name"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| stock_name.map(str::to_owned)),
        &display_code,
        language,
    );
    let realtime = extract_realtime_fields(context_snapshot);
    let current_price = meta_data
        .and_then(|v| v.get("current_price"))
        .and_then(|v| value_f64(Some(v)))
        .or(realtime.0);
    let change_pct = meta_data
        .and_then(|v| v.get("change_pct"))
        .and_then(|v| value_f64(Some(v)))
        .or(realtime.1);
    let phase = ctx
        .and_then(|v| v.get("market_phase_summary"))
        .cloned()
        .or_else(|| {
            meta_data
                .and_then(|v| v.get("market_phase_summary"))
                .cloned()
        });
    let raw_result = candidate_raw
        .cloned()
        .unwrap_or_else(|| details_data.cloned().unwrap_or_default());
    let raw_value = Value::Object(raw_result.clone());
    let advice = first_non_empty([
        raw_value.get("operation_advice"),
        details_data.and_then(|v| v.get("operation_advice")),
        summary_data.and_then(|v| v.get("operation_advice")),
    ]);
    let explicit_action = first_non_empty([
        raw_value.get("action"),
        details_data.and_then(|v| v.get("action")),
        summary_data.and_then(|v| v.get("action")),
    ]);
    let score = first_non_empty([
        summary_data.and_then(|v| v.get("sentiment_score")),
        raw_value.get("sentiment_score"),
        details_data.and_then(|v| v.get("sentiment_score")),
    ])
    .and_then(|v| value_i64(Some(v)));
    let guardrail = extract_guardrail_reason(&raw_value);
    let report_type = meta_data
        .and_then(|v| v.get("report_type"))
        .and_then(Value::as_str)
        .unwrap_or("detailed")
        .to_owned();
    let actions = build_action_fields(
        advice.and_then(Value::as_str),
        explicit_action.and_then(Value::as_str),
        Some(&report_type),
        Some(language),
        score.map(|v| v as f64),
        guardrail.as_deref(),
        true,
    );

    let meta = ReportMeta {
        id: meta_data
            .and_then(|v| v.get("id"))
            .and_then(|v| value_i64(Some(v)))
            .or(record_id),
        query_id: meta_data
            .and_then(|v| v.get("query_id"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(query_id)
            .to_owned(),
        stock_code: display_code.clone(),
        stock_name: localized_name,
        report_type: Some(report_type.clone()),
        report_language: Some(language.into()),
        created_at: meta_data
            .and_then(|v| v.get("created_at"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(Utc::now().naive_utc().to_string())),
        current_price,
        change_pct,
        model_used: normalize_model_used(
            meta_data
                .and_then(|v| v.get("model_used"))
                .or_else(|| raw_value.get("model_used")),
        ),
        market_phase_summary: phase,
        asset_type: asset_type(raw_code),
    };

    let summary = ReportSummary {
        analysis_summary: summary_data
            .and_then(|v| v.get("analysis_summary"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        operation_advice: summary_data
            .and_then(|v| v.get("operation_advice"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        action: actions.action.map(|a| a.as_str().into()),
        action_label: actions.action_label,
        trend_prediction: summary_data
            .and_then(|v| v.get("trend_prediction"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        sentiment_score: score,
        sentiment_label: summary_data
            .and_then(|v| v.get("sentiment_label"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    };

    let strategy = strategy_data
        .filter(|values| !values.is_empty())
        .map(|values| ReportStrategy {
            ideal_buy: clean_sniper_value(values.get("ideal_buy")).filter(|v| v != "N/A"),
            secondary_buy: clean_sniper_value(values.get("secondary_buy")).filter(|v| v != "N/A"),
            stop_loss: clean_sniper_value(values.get("stop_loss")).filter(|v| v != "N/A"),
            take_profit: clean_sniper_value(values.get("take_profit")).filter(|v| v != "N/A"),
        });

    let disclosure = empty_news_disclosure(raw_value.as_object(), ctx, language)
        .or_else(|| {
            details_data
                .and_then(|v| v.get("empty_news_disclosure"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let details = build_details(
        details_data,
        raw_value.as_object(),
        ctx,
        details_data,
        disclosure,
    );
    AnalysisReport {
        meta,
        summary,
        strategy,
        details,
        structured_report: root
            .and_then(|v| v.get("structured_report"))
            .map(clean_echoed_report_payload),
    }
}

fn build_details(
    details_data: Option<&Map<String, Value>>,
    raw: Option<&Map<String, Value>>,
    ctx: Option<&Map<String, Value>>,
    original_details: Option<&Map<String, Value>>,
    empty_news_disclosure: Option<String>,
) -> Option<Value> {
    let ctx_value = ctx.map(|v| Value::Object(v.clone()));
    let raw_value = raw.map(|v| Value::Object(v.clone()));
    let overview = ctx.and_then(|v| v.get("analysis_context_pack_overview"));
    let fundamental = extract_fundamental(ctx);
    let boards = extract_boards(ctx);
    let has_board_details = !boards.0.as_array().is_some_and(Vec::is_empty)
        || boards.1.is_some()
        || boards.2.is_some();
    let market_structure = extract_market_structure(ctx_value.as_ref(), raw_value.as_ref());
    let strategy_consensus = extract_consensus(raw_value.as_ref());
    let candlestick_patterns = details_data
        .and_then(|v| v.get("candlestick_patterns"))
        .filter(|value| !is_empty_value(value))
        .cloned();

    let has_non_projection_detail = details_data.is_some_and(|details| {
        details.iter().any(|(key, value)| {
            !matches!(key.as_str(), "strategy_consensus" | "candlestick_patterns")
                && !is_empty_value(value)
        })
    });
    let has_baseline_details = has_non_projection_detail
        || fundamental.0.is_some()
        || fundamental.1.is_some()
        || has_board_details
        || market_structure.is_some()
        || ctx.is_some()
        || overview.is_some()
        || empty_news_disclosure.is_some();

    if has_baseline_details {
        let mut out = Map::new();
        out.insert(
            "news_content".into(),
            details_data
                .and_then(|v| v.get("news_summary").or_else(|| v.get("news_content")))
                .cloned()
                .unwrap_or(Value::Null),
        );
        out.insert(
            "empty_news_disclosure".into(),
            empty_news_disclosure
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        out.insert(
            "raw_result".into(),
            raw_value
                .as_ref()
                .map(clean_echoed_report_payload)
                .unwrap_or(Value::Null),
        );
        out.insert(
            "context_snapshot".into(),
            ctx_value
                .as_ref()
                .map(sanitize_context_snapshot)
                .unwrap_or(Value::Null),
        );
        out.insert(
            "analysis_context_pack_overview".into(),
            overview.cloned().unwrap_or(Value::Null),
        );
        out.insert(
            "financial_report".into(),
            fundamental.0.unwrap_or(Value::Null),
        );
        out.insert(
            "dividend_metrics".into(),
            fundamental.1.unwrap_or(Value::Null),
        );
        out.insert("belong_boards".into(), boards.0);
        out.insert("sector_rankings".into(), boards.1.unwrap_or(Value::Null));
        out.insert("concept_rankings".into(), boards.2.unwrap_or(Value::Null));
        out.insert(
            "market_structure".into(),
            market_structure.unwrap_or(Value::Null),
        );
        out.insert(
            "strategy_consensus".into(),
            strategy_consensus.unwrap_or(Value::Null),
        );
        out.insert(
            "candlestick_patterns".into(),
            candlestick_patterns.unwrap_or(Value::Null),
        );
        if let Some(original) = original_details {
            for (key, value) in original {
                out.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        return Some(Value::Object(out));
    }

    // Summary-only details: keep compact projections without widening the
    // payload with raw_result/context_snapshot (upstream review B1).
    let has_compact = strategy_consensus.is_some() || candlestick_patterns.is_some();
    if !has_compact {
        return None;
    }
    let mut compact = Map::new();
    if let Some(value) = strategy_consensus {
        compact.insert("strategy_consensus".into(), value);
    }
    if let Some(value) = candlestick_patterns {
        compact.insert("candlestick_patterns".into(), value);
    }
    Some(Value::Object(compact))
}

fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

const EMPTY_VALUE_TOKENS: [&str; 7] = ["", "-", "—", "N/A", "n/a", "None", "null"];

fn is_empty_token(value: &str) -> bool {
    EMPTY_VALUE_TOKENS.contains(&value.trim())
}

/// Port of upstream `clean_sniper_value`: empty-ish values become ``N/A`` and
/// echoed label prefixes are stripped (longest prefix first).
pub fn clean_sniper_value(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if value.is_null() {
        return None;
    }
    if let Some(flag) = value.as_bool() {
        return Some(if flag { "True".into() } else { "False".into() });
    }
    if let Some(number) = value.as_number() {
        return Some(number.to_string());
    }
    let raw = value.as_str().unwrap_or("").trim();
    if is_empty_token(raw) {
        return Some("N/A".into());
    }
    const PREFIXES: [&str; 16] = [
        "理想买入点：",
        "理想买入点:",
        "次优买入点：",
        "次优买入点:",
        "止损位：",
        "止损位:",
        "目标位：",
        "目标位:",
        "Ideal Entry:",
        "Secondary Entry:",
        "Stop Loss:",
        "Target:",
        "이상 매수:",
        "차선 매수:",
        "손절:",
        "목표:",
    ];
    let mut ordered: Vec<&str> = PREFIXES.to_vec();
    ordered.sort_by_key(|prefix| std::cmp::Reverse(prefix.chars().count()));
    for prefix in ordered {
        if let Some(rest) = raw.strip_prefix(prefix) {
            let rest = rest.trim();
            return Some(if is_empty_token(rest) {
                "N/A".into()
            } else {
                rest.to_owned()
            });
        }
    }
    Some(raw.to_owned())
}

/// Port of upstream `clean_position_value`: strips echoed position labels,
/// keeping the original text when stripping would leave nothing.
pub fn clean_position_value(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if value.is_null() {
        return None;
    }
    let raw = match value {
        Value::String(text) => text.trim().to_owned(),
        other => other.to_string(),
    };
    if is_empty_token(&raw) {
        return Some("N/A".into());
    }
    let lower = raw.to_ascii_lowercase();
    for prefix in [
        "建议仓位",
        "仓位建议",
        "建议持仓",
        "仓位",
        "suggested position",
        "position size",
        "position",
        "권장 비중",
        "비중 제안",
        "비중",
    ] {
        if lower.starts_with(prefix) {
            let rest = raw[prefix.len()..].trim_start();
            for sep in [':', '：'] {
                if let Some(stripped) = rest.strip_prefix(sep) {
                    let stripped = stripped.trim();
                    if !stripped.is_empty() {
                        return Some(stripped.to_owned());
                    }
                    return Some(raw);
                }
            }
        }
    }
    Some(raw)
}

fn clean_optional_position_text(value: &Value) -> Value {
    match value {
        Value::String(_) => match clean_position_value(Some(value)) {
            Some(cleaned) if cleaned != "N/A" => Value::String(cleaned),
            _ => Value::Null,
        },
        other => other.clone(),
    }
}

fn clean_sniper_points_block(block: Option<&Value>) -> Option<Value> {
    let map = block?.as_object()?;
    let mut changed = false;
    let mut cleaned = map.clone();
    for key in ["ideal_buy", "secondary_buy", "stop_loss", "take_profit"] {
        let Some(Value::String(_)) = map.get(key) else {
            continue;
        };
        let next = match clean_sniper_value(map.get(key)) {
            Some(value) if value == "N/A" => Value::Null,
            Some(value) => Value::String(value),
            None => continue,
        };
        if cleaned.get(key) != Some(&next) {
            cleaned.insert(key.into(), next);
            changed = true;
        }
    }
    changed.then_some(Value::Object(cleaned))
}

fn clean_position_advice_block(block: Option<&Value>) -> Option<Value> {
    match block? {
        Value::String(_) => {
            let next = clean_optional_position_text(block.expect("checked"));
            (next != *block.expect("checked")).then_some(next)
        }
        Value::Object(map) => {
            let mut cleaned = map.clone();
            let mut changed = false;
            for key in ["no_position", "has_position", "suggested_position"] {
                let Some(Value::String(_)) = map.get(key) else {
                    continue;
                };
                let next = clean_optional_position_text(map.get(key).expect("checked"));
                if cleaned.get(key) != Some(&next) {
                    cleaned.insert(key.into(), next);
                    changed = true;
                }
            }
            changed.then_some(Value::Object(cleaned))
        }
        _ => None,
    }
}

/// Port of upstream `_clean_echoed_report_payload_dict`: strips echoed
/// sniper/position prefixes without mutating the caller's value and without
/// touching native numeric values.
pub fn clean_echoed_report_payload(value: &Value) -> Value {
    let Some(root) = value.as_object() else {
        return value.clone();
    };
    if root.is_empty() {
        return value.clone();
    }
    let mut root_copy: Option<Map<String, Value>> = None;

    if let Some(position) = root.get("position_advice") {
        if let Some(cleaned) = clean_position_advice_block(Some(position)) {
            let copy = root_copy.get_or_insert_with(|| root.clone());
            copy.insert("position_advice".into(), cleaned);
        }
    }
    if let Some(sniper) = root.get("sniper_points") {
        if let Some(cleaned) = clean_sniper_points_block(Some(sniper)) {
            let copy = root_copy.get_or_insert_with(|| root.clone());
            copy.insert("sniper_points".into(), cleaned);
        }
    }
    if let Some(dashboard) = root.get("dashboard").and_then(Value::as_object) {
        let mut dash_copy: Option<Map<String, Value>> = None;
        if let Some(core) = dashboard.get("core_conclusion").and_then(Value::as_object) {
            if let Some(cleaned) =
                clean_position_advice_block(core.get("position_advice"))
            {
                let dash = dash_copy.get_or_insert_with(|| dashboard.clone());
                let mut core_copy = core.clone();
                core_copy.insert("position_advice".into(), cleaned);
                dash.insert("core_conclusion".into(), Value::Object(core_copy));
            }
        }
        if let Some(battle) = dashboard.get("battle_plan").and_then(Value::as_object) {
            let mut battle_copy: Option<Map<String, Value>> = None;
            if let Some(cleaned) = clean_sniper_points_block(battle.get("sniper_points")) {
                let copy = battle_copy.get_or_insert_with(|| battle.clone());
                copy.insert("sniper_points".into(), cleaned);
            }
            if let Some(position) = battle.get("position_strategy").and_then(Value::as_object) {
                if let Some(Value::String(_)) = position.get("suggested_position") {
                    let next = clean_optional_position_text(
                        position.get("suggested_position").expect("checked"),
                    );
                    if position.get("suggested_position") != Some(&next) {
                        let copy = battle_copy.get_or_insert_with(|| battle.clone());
                        let mut position_copy = position.clone();
                        position_copy.insert("suggested_position".into(), next);
                        copy.insert("position_strategy".into(), Value::Object(position_copy));
                    }
                }
            }
            if let Some(copy) = battle_copy {
                let dash = dash_copy.get_or_insert_with(|| dashboard.clone());
                dash.insert("battle_plan".into(), Value::Object(copy));
            }
        }
        if let Some(copy) = dash_copy {
            let root = root_copy.get_or_insert_with(|| root.clone());
            root.insert("dashboard".into(), Value::Object(copy));
        }
    }
    root_copy.map(Value::Object).unwrap_or_else(|| value.clone())
}


fn sanitize_context_snapshot(value: &Value) -> Value {
    let Some(map) = value.as_object() else {
        return value.clone();
    };
    let mut sanitized = map.clone();
    for key in [
        "analysis_context_pack_overview",
        "market_phase_summary",
        "daily_market_context_summary",
        "portfolio_context",
        "analysis_memory_section",
    ] {
        sanitized.remove(key);
    }
    if let Some(Value::Object(mut enhanced)) = sanitized.get("enhanced_context").cloned() {
        for key in [
            "analysis_memory_section",
            "daily_market_context_summary",
            "portfolio_context",
        ] {
            enhanced.remove(key);
        }
        sanitized.insert("enhanced_context".into(), Value::Object(enhanced));
    }
    Value::Object(sanitized)
}

fn extract_fundamental(ctx: Option<&Map<String, Value>>) -> (Option<Value>, Option<Value>) {
    let Some(ctx) = ctx else {
        return (None, None);
    };
    let enhanced = ctx.get("enhanced_context").and_then(Value::as_object);
    let fundamental = ctx
        .get("fundamental_context")
        .and_then(Value::as_object)
        .or_else(|| {
            enhanced
                .and_then(|v| v.get("fundamental_context"))
                .and_then(Value::as_object)
        });
    let earnings = fundamental
        .and_then(|v| v.get("earnings"))
        .and_then(Value::as_object)
        .and_then(|v| v.get("data"))
        .and_then(Value::as_object);
    let financial = earnings
        .and_then(|v| v.get("financial_report"))
        .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
        .cloned();
    let dividend = earnings
        .and_then(|v| v.get("dividend"))
        .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
        .cloned();
    (financial, dividend)
}

fn extract_boards(ctx: Option<&Map<String, Value>>) -> (Value, Option<Value>, Option<Value>) {
    let Some(ctx) = ctx else {
        return (json!([]), None, None);
    };
    let enhanced = ctx.get("enhanced_context").and_then(Value::as_object);
    let fundamental = ctx
        .get("fundamental_context")
        .and_then(Value::as_object)
        .or_else(|| {
            enhanced
                .and_then(|v| v.get("fundamental_context"))
                .and_then(Value::as_object)
        });
    let Some(fundamental) = fundamental else {
        return (json!([]), None, None);
    };
    let boards = fundamental.get("belong_boards").and_then(Value::as_array);
    let belong_boards = boards
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    let name = obj.get("name")?.as_str()?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    let mut out = Map::new();
                    out.insert("name".into(), Value::String(name.into()));
                    for field in ["code", "type"] {
                        if let Some(v) = obj
                            .get(field)
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                        {
                            out.insert(field.into(), Value::String(v.into()));
                        }
                    }
                    Some(Value::Object(out))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let sector = ranking_block(fundamental.get("boards"));
    let concept = ranking_block(fundamental.get("concept_boards"))
        .or_else(|| ranking_block(fundamental.get("concepts")))
        .or_else(|| ranking_block(fundamental.get("concept_rankings")));
    (Value::Array(belong_boards), sector, concept)
}

fn ranking_block(value: Option<&Value>) -> Option<Value> {
    let obj = value?.as_object()?;
    if obj.contains_key("top") || obj.contains_key("bottom") {
        return Some(Value::Object(obj.clone()));
    }
    if obj
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| !matches!(s.to_lowercase().as_str(), "ok" | "partial"))
    {
        return None;
    }
    obj.get("data")
        .and_then(Value::as_object)
        .map(|data| Value::Object(data.clone()))
}

fn extract_market_structure(ctx: Option<&Value>, raw: Option<&Value>) -> Option<Value> {
    let ctx = ctx.and_then(Value::as_object)?;
    let candidates = [
        ctx.get("market_structure_context"),
        ctx.get("enhanced_context")
            .and_then(|v| v.get("market_structure_context")),
        raw.and_then(|v| v.get("market_structure_context")),
    ];
    candidates.into_iter().flatten().find_map(|candidate| {
        let object = candidate.as_object()?;
        (object.get("schema_version")?.as_str()? == "market-structure-v1"
            && object.get("market_theme_context")?.is_object()
            && object.get("stock_market_position")?.is_object())
        .then(|| candidate.clone())
    })
}

fn consensus_signal_bucket(signal: Option<&Value>) -> Option<&'static str> {
    let raw = match signal? {
        Value::String(text) => text.trim().to_ascii_lowercase(),
        Value::Number(number) => number.to_string(),
        Value::Bool(_) | Value::Null | Value::Array(_) | Value::Object(_) => return None,
    };
    let normalized = raw.replace('/', "_");
    let score = match normalized.as_str() {
        "strong_buy" | "strong buy" | "strong-buy" | "strongbuy" => 5.0,
        "buy" => 4.0,
        "hold" | "neutral" => 3.0,
        "sell" => 2.0,
        "strong_sell" | "strong sell" | "strong-sell" | "strongsell" => 1.0,
        _ => return None,
    };
    if score > 3.0 {
        Some("bull")
    } else if score < 3.0 {
        Some("bear")
    } else {
        Some("neutral")
    }
}

fn coerce_non_negative_int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Bool(_) | Value::Null => None,
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().filter(|v| v.is_finite()).map(|v| v as i64))
            .map(|v| v.max(0)),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<i64>().ok().map(|v| v.max(0))
        }
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// Port of upstream `project_consensus_summary` (issue #2071).
pub fn project_consensus_summary(synthesis: Option<&Value>) -> Option<Value> {
    let obj = synthesis?.as_object()?;
    if obj.is_empty() {
        return None;
    }
    let mut counts = [0i64; 3]; // bull, bear, neutral
    for group in ["supporting_skills", "opposing_skills"] {
        let Some(Value::Array(items)) = obj.get(group) else {
            continue;
        };
        for item in items {
            let Some(map) = item.as_object() else {
                continue;
            };
            if map
                .get("invalid_signal")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            if let Some(bucket) = consensus_signal_bucket(map.get("signal")) {
                match bucket {
                    "bull" => counts[0] += 1,
                    "bear" => counts[1] += 1,
                    _ => counts[2] += 1,
                }
            }
        }
    }
    let total: i64 = counts.iter().sum();
    if total == 0 {
        return None;
    }
    let raw_conflict_count = obj.get("conflict_count");
    let conflict_count = coerce_non_negative_int(raw_conflict_count);
    let conflict_count_corrupted = conflict_count.is_none() && raw_conflict_count.is_some();
    let mut conflict_count = conflict_count.unwrap_or(0);

    let mut consensus_level = obj
        .get("consensus_level")
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "high" | "medium" | "low" | "insufficient"))
        .unwrap_or("unknown")
        .to_owned();
    let mut conflict_severity = obj
        .get("conflict_severity")
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "none" | "low" | "medium" | "high"))
        .unwrap_or("unknown")
        .to_owned();
    let expected_count = obj
        .get("summary_params")
        .and_then(Value::as_object)
        .and_then(|params| params.get("opinion_count"))
        .and_then(Value::as_i64);
    if expected_count.is_some_and(|expected| expected != total) {
        consensus_level = "unknown".into();
        conflict_severity = "unknown".into();
    } else if matches!(consensus_level.as_str(), "high" | "medium" | "low") && total <= 1 {
        consensus_level = "insufficient".into();
    }
    if conflict_count_corrupted {
        conflict_severity = "unknown".into();
    } else if conflict_severity == "unknown"
        && conflict_count == 0
        && raw_conflict_count.is_none()
    {
        conflict_severity = "none".into();
    }
    if conflict_count < 0 {
        conflict_count = 0;
    }
    Some(json!({
        "bull_count": counts[0],
        "bear_count": counts[1],
        "neutral_count": counts[2],
        "total_count": total,
        "consensus_level": consensus_level,
        "conflict_count": conflict_count,
        "conflict_severity": conflict_severity,
    }))
}

pub fn extract_strategy_consensus(raw: Option<&Value>) -> Option<Value> {
    let dashboard = raw?.get("dashboard")?.as_object()?;
    project_consensus_summary(dashboard.get("strategy_synthesis"))
}

fn extract_consensus(raw: Option<&Value>) -> Option<Value> {
    extract_strategy_consensus(raw)
}

/// Effective raw_result field lookup: top-level first, then legacy
/// `summary` / `dashboard` containers (upstream `_raw_result_fallback_value`).
pub fn raw_result_value<'a>(raw: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    let raw = raw?;
    if let Some(value) = raw.get(key) {
        if is_non_empty_value(value) {
            return Some(value);
        }
    }
    for container_key in ["summary", "dashboard"] {
        if let Some(value) = raw
            .get(container_key)
            .and_then(Value::as_object)
            .and_then(|container| container.get(key))
        {
            if is_non_empty_value(value) {
                return Some(value);
            }
        }
    }
    None
}

fn is_non_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// Localized score-band label (upstream `get_sentiment_label`).
pub fn sentiment_label(score: i64, language: Option<&str>) -> &'static str {
    match normalize_language(language) {
        "en" => match score {
            80.. => "Very Bullish",
            60..=79 => "Bullish",
            40..=59 => "Neutral",
            20..=39 => "Bearish",
            _ => "Very Bearish",
        },
        "ko" => match score {
            80.. => "매우 낙관",
            60..=79 => "낙관",
            40..=59 => "중립",
            20..=39 => "비관",
            _ => "매우 비관",
        },
        _ => match score {
            80.. => "极度乐观",
            60..=79 => "乐观",
            40..=59 => "中性",
            20..=39 => "悲观",
            _ => "极度悲观",
        },
    }
}

const SHANGHAI_OFFSET_SECONDS: i32 = 8 * 3600;

/// Serialize a stored timestamp as an ISO-8601 string in Beijing time with an
/// explicit offset. Naive stored values are treated as Beijing wall time
/// (phase 1 storage uses Beijing local timestamps).
pub fn format_timestamp_shanghai(value: Option<&str>) -> String {
    let Some(text) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return String::new();
    };
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
        if let Some(offset) = chrono::FixedOffset::east_opt(SHANGHAI_OFFSET_SECONDS) {
            return parsed.with_timezone(&offset).to_rfc3339();
        }
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(text, format) {
            return format!("{}+08:00", naive.format("%Y-%m-%dT%H:%M:%S"));
        }
    }
    text.to_owned()
}

pub fn extract_realtime_fields(context_snapshot: Option<&Value>) -> (Option<f64>, Option<f64>) {
    let Some(ctx) = context_snapshot.and_then(Value::as_object) else {
        return (None, None);
    };
    let enhanced = ctx.get("enhanced_context").and_then(Value::as_object);
    let realtime = enhanced
        .and_then(|v| v.get("realtime"))
        .and_then(Value::as_object);
    let enhanced_quote = enhanced
        .and_then(|v| v.get("realtime_quote"))
        .and_then(Value::as_object);
    let top_quote = ctx.get("realtime_quote").and_then(Value::as_object);
    let quote_ineligible = [realtime, enhanced_quote, top_quote]
        .into_iter()
        .flatten()
        .any(|q| {
            q.get("is_stale_for_session")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || q.get("is_unverified_for_session")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        });
    if quote_ineligible {
        return (None, None);
    }
    let mut price = realtime
        .and_then(|v| v.get("price"))
        .and_then(|v| value_f64(Some(v)));
    let mut change = realtime
        .and_then(|v| v.get("change_pct"))
        .and_then(|v| value_f64(Some(v)));
    for field in ["realtime_quote_raw", "realtime_quote"] {
        let Some(quote) = ctx.get(field).and_then(Value::as_object) else {
            continue;
        };
        if price.is_none() {
            price = quote.get("price").and_then(|v| value_f64(Some(v)));
        }
        if change.is_none() {
            change = quote
                .get("change_pct")
                .or_else(|| quote.get("pct_chg"))
                .and_then(|v| value_f64(Some(v)));
        }
    }
    (price, change)
}

/// Extract the list-row market fields while preserving upstream's
/// stale/unverified quote guard and explicit intraday suppression marker.
pub fn extract_history_market_fields(
    context_snapshot: Option<&Value>,
) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    let Some(ctx) = context_snapshot.and_then(Value::as_object) else {
        return (None, None, None, None);
    };
    let enhanced = ctx.get("enhanced_context").and_then(Value::as_object);
    let realtime = enhanced
        .and_then(|v| v.get("realtime"))
        .and_then(Value::as_object);
    let top_raw = ctx.get("realtime_quote_raw").and_then(Value::as_object);
    let top_quote = ctx.get("realtime_quote").and_then(Value::as_object);
    let enhanced_quote = enhanced
        .and_then(|v| v.get("realtime_quote"))
        .and_then(Value::as_object);
    let quote_ineligible = [realtime, top_quote, enhanced_quote]
        .into_iter()
        .flatten()
        .any(|quote| {
            quote
                .get("is_stale_for_session")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || quote
                    .get("is_unverified_for_session")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        });
    let volume_ratio_suppressed = [realtime, top_quote, enhanced_quote]
        .into_iter()
        .flatten()
        .any(|quote| {
            quote
                .get("volume_ratio_suppressed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        });
    let (price, change) = extract_realtime_fields(context_snapshot);
    let mut volume_ratio = None;
    let mut turnover_rate = None;
    if !quote_ineligible {
        for source in [realtime, top_raw, top_quote].into_iter().flatten() {
            if volume_ratio.is_none() && !volume_ratio_suppressed {
                volume_ratio = source
                    .get("volume_ratio")
                    .or_else(|| source.get("volumeRatio"))
                    .and_then(|v| value_f64(Some(v)));
            }
            if turnover_rate.is_none() {
                turnover_rate = source
                    .get("turnover_rate")
                    .or_else(|| source.get("turnoverRate"))
                    .or_else(|| source.get("turnover"))
                    .and_then(|v| value_f64(Some(v)));
            }
        }
    }
    (price, change, volume_ratio, turnover_rate)
}

fn format_timestamp(value: Option<&str>) -> Option<String> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .map(|v| v.format("%Y-%m-%dT%H:%M:%S").to_string())
        .ok()
        .or_else(|| Some(text.to_owned()))
}

pub fn history_item_from_row(row: &HistoryRow) -> HistoryItem {
    let raw = parse_json(row.raw_result.as_deref());
    let raw = raw.as_object();
    let ctx = parse_json(row.context_snapshot.as_deref());
    let ctx = ctx.as_object();
    let ctx_value = ctx.map(|v| Value::Object(v.clone()));
    let (price, change, volume_ratio, turnover_rate) =
        extract_history_market_fields(ctx_value.as_ref());
    let language = normalize_language(
        raw.and_then(|v| v.get("report_language"))
            .and_then(Value::as_str),
    );
    let score = row
        .sentiment_score
        .or_else(|| {
            raw_result_value(raw, "sentiment_score").and_then(|v| value_i64(Some(v)))
        });
    let advice = row
        .operation_advice
        .clone()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| {
            raw_result_value(raw, "operation_advice").and_then(|v| value_text(Some(v)))
        });
    let explicit_action = raw_result_value(raw, "action").and_then(|v| value_text(Some(v)));
    let actions = display_action_fields(
        advice.as_deref(),
        explicit_action.as_deref(),
        raw.and_then(|v| v.get("action_label"))
            .and_then(Value::as_str),
        row.report_type.as_deref(),
        Some(language),
        score.map(|v| v as f64),
        raw.and_then(|v| v.get("guardrail_reason"))
            .and_then(Value::as_str),
    );
    HistoryItem {
        id: Some(row.id),
        query_id: row.query_id.clone().unwrap_or_default(),
        stock_code: row.code.clone(),
        stock_name: row.name.clone(),
        report_type: row.report_type.clone(),
        region: ctx
            .and_then(|v| v.get("market_review_region"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        trend_prediction: row.trend_prediction.clone(),
        analysis_summary: row.analysis_summary.clone(),
        sentiment_score: score,
        operation_advice: advice,
        action: actions.action.map(|a| a.as_str().into()),
        action_label: actions.action_label,
        current_price: price,
        change_pct: change,
        volume_ratio,
        turnover_rate,
        model_used: normalize_model_used(raw.and_then(|v| v.get("model_used"))),
        market_phase_summary: ctx.and_then(|v| v.get("market_phase_summary")).cloned(),
        created_at: format_timestamp(row.created_at.as_deref()),
        asset_type: asset_type(&row.code),
    }
}

pub fn signal_change_from_row(row: &HistoryRow, language: Option<&str>) -> SignalChange {
    let raw = parse_json(row.raw_result.as_deref());
    let raw_map = raw.as_object();
    let advice = raw_result_value(raw_map, "operation_advice")
        .and_then(|v| value_text(Some(v)))
        .or_else(|| row.operation_advice.clone());
    let action = display_action_fields(
        advice.as_deref(),
        raw_result_value(raw_map, "action")
            .and_then(|v| value_text(Some(v)))
            .as_deref(),
        raw_map
            .and_then(|v| v.get("action_label"))
            .and_then(Value::as_str),
        row.report_type.as_deref(),
        Some(normalize_language(language.or_else(|| {
            raw_map
                .and_then(|v| v.get("report_language"))
                .and_then(Value::as_str)
        }))),
        row.sentiment_score.map(|v| v as f64),
        raw_map
            .and_then(|v| v.get("guardrail_reason"))
            .and_then(Value::as_str),
    );
    SignalChange {
        created_at: format_timestamp(row.created_at.as_deref()),
        query_id: row.query_id.clone(),
        sentiment_score: row.sentiment_score,
        operation_advice: advice,
        action: action.action.map(|a| a.as_str().into()),
        action_label: action.action_label,
        trend_prediction: row.trend_prediction.clone(),
    }
}

fn escape_markdown(text: &str) -> String {
    text.replace('*', "\\*").replace('_', "\\_")
}

fn single_line(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

fn field(map: Option<&Map<String, Value>>, key: &str) -> String {
    map.and_then(|v| v.get(key))
        .map(single_line)
        .unwrap_or_default()
}

fn empty_news_disclosure(
    raw: Option<&Map<String, Value>>,
    context: Option<&Map<String, Value>>,
    language: &str,
) -> Option<String> {
    // Upstream `persisted_news_result_state`: raw_result's explicit tri-state
    // wins, then legacy context_snapshot counts; absent in both means "unknown".
    let (count, known) = if let Some(raw) = raw {
        if raw.get("news_result_count_known") == Some(&Value::Bool(false)) {
            (None, false)
        } else if raw.contains_key("news_result_count") {
            (
                raw.get("news_result_count").and_then(|v| value_i64(Some(v))),
                true,
            )
        } else if context.is_some_and(|ctx| ctx.contains_key("news_result_count")) {
            (
                context
                    .and_then(|ctx| ctx.get("news_result_count"))
                    .and_then(|v| value_i64(Some(v))),
                true,
            )
        } else {
            (None, false)
        }
    } else if context.is_some_and(|ctx| ctx.contains_key("news_result_count")) {
        (
            context
                .and_then(|ctx| ctx.get("news_result_count"))
                .and_then(|v| value_i64(Some(v))),
            true,
        )
    } else {
        (None, false)
    };
    if !known {
        return None;
    }
    // `persisted_news_evidence_present`: only raw_result carries the evidence
    // flag; older records fall back to the count itself.
    let evidence = raw
        .and_then(|value| value.get("news_evidence_present"))
        .map(|value| match value {
            Value::Bool(flag) => *flag,
            Value::Number(number) => number.as_f64().is_some_and(|v| v != 0.0),
            Value::String(text) => !text.trim().is_empty(),
            Value::Null => false,
            _ => true,
        })
        .unwrap_or_else(|| count.unwrap_or(0) > 0);
    if evidence {
        return None;
    }
    let agent_status = raw.and_then(|value| value.get("agent_news_status"));
    let agent_status = agent_status.and_then(Value::as_str);
    if agent_status == Some("no_opinion_in_prompt") && count.unwrap_or(0) > 0 {
        return Some(match language {
            "en" => "⚠️ The search found news, but the AI that wrote the conclusion did not receive the related analysis.",
            "ko" => "⚠️ 뉴스를 찾았지만 최종 결론을 작성한 AI가 관련 분석 결과를 받지 못했습니다.",
            _ => "⚠️ 找到了新闻，但生成最终结论的 AI 没有收到相关分析结果。",
        }.into());
    }
    match count {
        None => Some(match language {
            "en" => "⚠️ No news search channel is configured; this analysis does not incorporate news-based evidence.",
            "ko" => "⚠️ 뉴스 검색 채널이 설정되지 않아 이번 분석에는 뉴스 근거를 반영하지 않았습니다.",
            _ => "⚠️ 未配置搜索渠道，本次分析未纳入新闻面证据。",
        }.into()),
        Some(0) => Some(match (agent_status, language) {
            (Some("skipped"), "en") => "The agent did not run a news search.".into(),
            (Some("timeout"), "en") => "News search timed out.".into(),
            (Some("fetch_failed"), "en") => "News search failed.".into(),
            (Some("skipped"), "ko") => "에이전트가 뉴스 검색을 실행하지 않았습니다.".into(),
            (Some("timeout"), "ko") => "뉴스 검색 시간이 초과되었습니다.".into(),
            (Some("fetch_failed"), "ko") => "뉴스 검색에 실패했습니다.".into(),
            (Some("skipped"), _) => "本次 Agent 未执行新闻检索。".into(),
            (Some("timeout"), _) => "新闻检索超时。".into(),
            (Some("fetch_failed"), _) => "新闻检索失败。".into(),
            (_, "en") => "⚠️ No news data could be retrieved for this run; the conclusions below do not incorporate news-based evidence.".into(),
            (_, "ko") => "⚠️ 이번 분석에서 사용 가능한 뉴스 데이터를 가져오지 못해 아래 결론에는 뉴스 근거를 반영하지 않았습니다.".into(),
            _ => "⚠️ 本次未获取到可用的新闻面数据，以下结论未纳入新闻维度证据。".into(),
        }),
        Some(_) => None,
    }
}

/// Render a stable single-stock Markdown report. Unlike upstream's Jinja2
/// templates this function has no implicit environment or external state.
pub fn render_markdown(report: &AnalysisReport) -> String {
    let lang = normalize_language(report.meta.report_language.as_deref());
    let labels = |zh: &'static str, en: &'static str, ko: &'static str| match lang {
        "en" => en,
        "ko" => ko,
        _ => zh,
    };
    let name = escape_markdown(
        report
            .meta
            .stock_name
            .as_deref()
            .unwrap_or(&report.meta.stock_code),
    );
    let created = report.meta.created_at.as_deref().unwrap_or("");
    let date = created.get(..10).unwrap_or(created);
    let time = created.get(11..19).unwrap_or("");
    let title = labels("分析报告", "Analysis Report", "분석 보고서");
    let mut lines = vec![
        format!("# 📊 {name} ({}) {title}", report.meta.stock_code),
        String::new(),
        format!(
            "> {}: **{date}** | {}: {time}",
            labels("分析日期", "Analysis Date", "분석일"),
            labels("报告生成时间", "Report Time", "생성 시각")
        ),
        String::new(),
        "---".into(),
        String::new(),
    ];
    let details = report.details.as_ref().and_then(Value::as_object);
    if let Some(disclosure) = details
        .and_then(|v| v.get("empty_news_disclosure"))
        .and_then(Value::as_str)
    {
        lines.push(disclosure.into());
        lines.push(String::new());
    }
    let signal_text = report
        .summary
        .action_label
        .clone()
        .or_else(|| report.summary.operation_advice.clone())
        .unwrap_or_else(|| labels("暂无信号", "No signal", "신호 없음").into());
    let summary = report.summary.analysis_summary.as_deref().unwrap_or("");
    let trend = report.summary.trend_prediction.as_deref().unwrap_or("N/A");
    lines.extend([
        format!(
            "### 📌 {}",
            labels("核心结论", "Core Conclusion", "핵심 결론")
        ),
        String::new(),
        format!("**{signal_text}** | {trend}"),
        String::new(),
        format!(
            "> **{}**: {summary}",
            labels("一句话结论", "One Sentence", "한 문장 결론")
        ),
        String::new(),
    ]);
    if let Some(strategy) = &report.strategy {
        lines.extend([
            format!("### 🎯 {}", labels("作战计划", "Battle Plan", "전투 계획")),
            String::new(),
            format!(
                "| {} | {} |",
                labels("点位", "Level", "레벨"),
                labels("价格", "Price", "가격")
            ),
            "|---------|------|".into(),
        ]);
        for (label, value) in [
            (
                labels("理想买入点", "Ideal Entry", "이상 매수"),
                &strategy.ideal_buy,
            ),
            (
                labels("次优买入点", "Secondary Entry", "차선 매수"),
                &strategy.secondary_buy,
            ),
            (labels("止损位", "Stop Loss", "손절"), &strategy.stop_loss),
            (labels("目标位", "Target", "목표"), &strategy.take_profit),
        ] {
            lines.push(format!(
                "| {label} | {} |",
                value.as_deref().unwrap_or("N/A")
            ));
        }
        lines.push(String::new());
    }
    if let Some(detail) = details {
        let dashboard = detail
            .get("raw_result")
            .and_then(Value::as_object)
            .and_then(|v| v.get("dashboard"))
            .and_then(Value::as_object);
        if let Some(dashboard) = dashboard {
            let core = dashboard.get("core_conclusion").and_then(Value::as_object);
            let time_sense = field(core, "time_sensitivity");
            if !time_sense.is_empty() {
                lines.extend([
                    format!(
                        "⏰ **{}**: {time_sense}",
                        labels("时效性", "Time Sensitivity", "시효성")
                    ),
                    String::new(),
                ]);
            }
            let battle = dashboard.get("battle_plan").and_then(Value::as_object);
            let position = battle
                .and_then(|v| v.get("position_strategy"))
                .and_then(Value::as_object);
            if let Some(position) = position {
                let suggested = field(Some(position), "suggested_position");
                let entry = field(Some(position), "entry_plan");
                let risk = field(Some(position), "risk_control");
                if !suggested.is_empty() || !entry.is_empty() || !risk.is_empty() {
                    lines.extend([
                        format!(
                            "**{}**: {}",
                            labels("建议仓位", "Suggested Position", "권장 비중"),
                            if suggested.is_empty() {
                                "N/A"
                            } else {
                                &suggested
                            }
                        ),
                        format!(
                            "- {}: {}",
                            labels("入场计划", "Entry Plan", "진입 계획"),
                            if entry.is_empty() { "N/A" } else { &entry }
                        ),
                        format!(
                            "- {}: {}",
                            labels("风险控制", "Risk Control", "리스크 관리"),
                            if risk.is_empty() { "N/A" } else { &risk }
                        ),
                        String::new(),
                    ]);
                }
            }
        }
    }
    lines.extend([
        "---".into(),
        String::new(),
        format!(
            "*{}: {time}*",
            labels("生成时间", "Generated at", "생성 시각")
        ),
    ]);
    lines.join("\n")
}
