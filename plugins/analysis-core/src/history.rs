//! Read-only adapter for the already-existing `analysis_history` table.

use crate::error::{AnalysisError, Result};
use crate::report::{
    DailyHistoryItem, DailyHistoryListResponse, HistoryListResponse, HistoryRow,
    NewsIntelItem, NewsIntelResponse, SignalChange, StockBarItem, StockBarResponse,
    format_timestamp_shanghai, history_item_from_row, normalize_model_used, parse_json,
    raw_result_value, sentiment_label, signal_change_from_row,
};
use chrono::{NaiveDate, NaiveDateTime};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde_json::Value;

fn db(error: rusqlite::Error) -> AnalysisError {
    AnalysisError::Database(error.to_string())
}

fn normalize_code(code: &str) -> String {
    let raw = code.trim().to_ascii_lowercase();
    if let Some((digits, exchange)) = raw.split_once('.') {
        if matches!(exchange, "sh" | "sse" | "sz" | "szse") && digits.len() == 6 {
            return format!(
                "{}{digits}",
                if exchange == "sz" || exchange == "szse" {
                    "sz"
                } else {
                    "sh"
                }
            );
        }
    }
    if let Some(digits) = raw.strip_prefix("sh").or_else(|| raw.strip_prefix("sz")) {
        if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_digit()) {
            return raw;
        }
    }
    raw
}

fn code_candidates(raw: &str) -> Vec<String> {
    let normalized = normalize_code(raw);
    let mut candidates = vec![normalized.clone()];
    if normalized.len() == 8 && (normalized.starts_with("sh") || normalized.starts_with("sz")) {
        candidates.push(normalized[2..].to_owned());
    } else if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
        candidates.push(format!("sh{normalized}"));
        candidates.push(format!("sz{normalized}"));
    }
    candidates
}

pub fn row_from_query(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        id: row.get(0)?,
        query_id: row.get(1)?,
        code: row.get(2)?,
        name: row.get(3)?,
        report_type: row.get(4)?,
        sentiment_score: row.get(5)?,
        operation_advice: row.get(6)?,
        trend_prediction: row.get(7)?,
        analysis_summary: row.get(8)?,
        raw_result: row.get(9)?,
        news_content: row.get(10)?,
        context_snapshot: row.get(11)?,
        ideal_buy: row.get(12)?,
        secondary_buy: row.get(13)?,
        stop_loss: row.get(14)?,
        take_profit: row.get(15)?,
        created_at: row.get(16)?,
    })
}

const COLUMNS: &str = "id,query_id,code,name,report_type,sentiment_score,operation_advice,\
trend_prediction,analysis_summary,raw_result,news_content,context_snapshot,\
ideal_buy,secondary_buy,stop_loss,take_profit,created_at";

pub fn list_history(
    conn: &Connection,
    stock_code: Option<&str>,
    report_type: Option<&str>,
    start_date: Option<&str>,
    end_date: Option<&str>,
    page: i64,
    limit: i64,
) -> Result<HistoryListResponse> {
    if page < 1 || !(1..=100).contains(&limit) {
        return Err(AnalysisError::Validation(
            "page must be >= 1 and limit must be between 1 and 100".into(),
        ));
    }
    let mut clauses = Vec::<String>::new();
    let mut values = Vec::<String>::new();
    if let Some(code) = stock_code.filter(|v| !v.trim().is_empty()) {
        let candidates = code_candidates(code);
        clauses.push(format!(
            "code IN ({})",
            std::iter::repeat_n("?", candidates.len())
                .collect::<Vec<_>>()
                .join(",")
        ));
        values.extend(candidates);
    }
    if let Some(report_type) = report_type.filter(|v| !v.trim().is_empty()) {
        clauses.push("report_type = ?".into());
        values.push(report_type.to_owned());
    }
    if let Some(start) = start_date.filter(|v| !v.trim().is_empty()) {
        if let Some(start) = parse_date(start) {
            clauses.push("datetime(created_at) >= datetime(?)".into());
            values.push(format!("{} 00:00:00", start.format("%Y-%m-%d")));
        }
    }
    if let Some(end) = end_date.filter(|v| !v.trim().is_empty()) {
        if let Some(end) = parse_date(end) {
            let exclusive = end.succ_opt();
            if let Some(exclusive) = exclusive {
                clauses.push("datetime(created_at) < datetime(?)".into());
                values.push(format!("{} 00:00:00", exclusive.format("%Y-%m-%d")));
            }
        }
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM analysis_history{where_clause}"),
            rusqlite::params_from_iter(values.iter()),
            |row| row.get(0),
        )
        .map_err(db)?;
    let sql = format!(
        "SELECT {COLUMNS} FROM analysis_history{where_clause} \
         ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
    );
    let offset = (page - 1) * limit;
    let mut bind_values: Vec<rusqlite::types::Value> = values
        .into_iter()
        .map(rusqlite::types::Value::Text)
        .collect();
    bind_values.push(rusqlite::types::Value::Integer(limit));
    bind_values.push(rusqlite::types::Value::Integer(offset));
    let mut stmt = conn.prepare(&sql).map_err(db)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(bind_values), row_from_query)
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    Ok(HistoryListResponse {
        total,
        page,
        limit,
        items: rows.iter().map(history_item_from_row).collect(),
    })
}

/// Resolve numeric primary key first, then fall back to query_id.
pub fn find_history(conn: &Connection, id_or_query: &str) -> Result<Option<HistoryRow>> {
    let lookup = |clause: &str, value: &str| -> Result<Option<HistoryRow>> {
        conn.query_row(
            &format!("SELECT {COLUMNS} FROM analysis_history WHERE {clause} LIMIT 1"),
            params![value],
            row_from_query,
        )
        .optional()
        .map_err(db)
    };
    if let Ok(id) = id_or_query.trim().parse::<i64>() {
        if let Some(row) = lookup("id = ?", &id.to_string())? {
            return Ok(Some(row));
        }
    }
    lookup("query_id = ?", id_or_query.trim())
}

/// Return recent signal snapshots, newest first, excluding the current query.
pub fn signal_changes(
    conn: &Connection,
    code: &str,
    limit: usize,
    exclude_query_id: Option<&str>,
    language: Option<&str>,
) -> Result<Vec<SignalChange>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let candidates = code_candidates(code);
    let placeholders = std::iter::repeat_n("?", candidates.len())
        .collect::<Vec<_>>()
        .join(",");
    let mut sql = format!(
        "SELECT {COLUMNS} FROM analysis_history \
         WHERE code IN ({placeholders}) AND datetime(created_at) >= datetime('now','-90 days')"
    );
    let mut values: Vec<rusqlite::types::Value> = candidates
        .into_iter()
        .map(rusqlite::types::Value::Text)
        .collect();
    if let Some(query_id) = exclude_query_id.filter(|v| !v.is_empty()) {
        sql.push_str(" AND (query_id IS NULL OR query_id <> ?)");
        values.push(rusqlite::types::Value::Text(query_id.to_owned()));
    }
    sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
    values.push(rusqlite::types::Value::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql).map_err(db)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values), row_from_query)
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    Ok(rows
        .iter()
        .map(|row| signal_change_from_row(row, language))
        .collect())
}

pub fn signal_changes_batch(
    conn: &Connection,
    codes: &[String],
    limit: usize,
    excludes: &std::collections::BTreeMap<String, String>,
    language: Option<&str>,
) -> Result<std::collections::BTreeMap<String, Vec<SignalChange>>> {
    let mut out = std::collections::BTreeMap::new();
    for code in codes {
        out.insert(
            code.clone(),
            signal_changes(
                conn,
                code,
                limit,
                excludes.get(code).map(String::as_str),
                language,
            )?,
        );
    }
    Ok(out)
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok()
}

fn shanghai_date_of(created_at: Option<&str>) -> Option<NaiveDate> {
    let text = created_at?.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(
            parsed
                .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600)?)
                .date_naive(),
        );
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
            return Some(naive.date());
        }
    }
    parse_date(text.get(..10).unwrap_or(text))
}

/// Grouping key used to merge code variants of the same logical instrument.
/// Phase 1 keeps the common CN/HK/US aliases; the full exchange registry from
/// upstream `stock_list_parser` is a phase-4 plugin concern.
fn logical_group_key(code: &str) -> String {
    let normalized = normalize_code(code);
    normalized
}

fn display_stock_code(code: &str) -> String {
    code.trim().to_owned()
}

fn eligible(row: &HistoryRow) -> bool {
    row.code.trim() != "MARKET"
        && row.code.trim() != ""
        && row
            .report_type
            .as_deref()
            .is_none_or(|value| value != "market_review")
}

fn score_for(row: &HistoryRow) -> Option<i64> {
    let raw = parse_json(row.raw_result.as_deref());
    let raw_map = raw.as_object();
    row.sentiment_score.or_else(|| {
        raw_result_value(raw_map, "sentiment_score").and_then(|v| match v {
            Value::Number(number) => number
                .as_i64()
                .or_else(|| number.as_f64().map(|f| f as i64)),
            Value::String(text) => text.trim().parse::<f64>().ok().map(|f| f as i64),
            _ => None,
        })
    })
}

fn advice_for(row: &HistoryRow) -> Option<String> {
    let raw = parse_json(row.raw_result.as_deref());
    let raw_map = raw.as_object();
    row.operation_advice
        .clone()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| {
            raw_result_value(raw_map, "operation_advice").and_then(|v| match v {
                Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
                Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
        })
}

fn action_fields_for(row: &HistoryRow) -> (Option<String>, Option<String>) {
    let raw = parse_json(row.raw_result.as_deref());
    let raw_map = raw.as_object();
    let score = score_for(row);
    let advice = advice_for(row);
    let explicit_action = raw_result_value(raw_map, "action").and_then(|v| match v {
        Value::String(text) => Some(text.clone()),
        _ => None,
    });
    let language = raw_result_value(raw_map, "report_language")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let fields = crate::action::display_action_fields(
        advice.as_deref(),
        explicit_action.as_deref(),
        raw_map
            .and_then(|v| v.get("action_label"))
            .and_then(Value::as_str),
        row.report_type.as_deref(),
        language.as_deref(),
        score.map(|v| v as f64),
        raw_map
            .and_then(|v| v.get("guardrail_reason"))
            .and_then(Value::as_str),
    );
    (
        fields.action.map(|a| a.as_str().into()),
        fields.action_label,
    )
}

/// Raw codes equal to `code` or any alias mapping to the same normalized key.
fn group_candidates(
    conn: &Connection,
    code: &str,
) -> Result<Vec<String>> {
    let key = logical_group_key(code);
    let mut candidates: Vec<String> = code_candidates(code);
    let mut stmt = conn
        .prepare("SELECT DISTINCT code FROM analysis_history WHERE code IS NOT NULL AND code <> ''")
        .map_err(db)?;
    let codes = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    for candidate in codes {
        if logical_group_key(&candidate) == key && !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    Ok(candidates)
}

pub fn latest_rows(conn: &Connection, limit: i64) -> Result<Vec<HistoryRow>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM analysis_history \
             WHERE {ELIGIBLE_SQL_PLAIN} \
             ORDER BY created_at DESC, id DESC LIMIT ?"
        ))
        .map_err(db)?;
    let rows = stmt
        .query_map(params![limit], row_from_query)
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    Ok(rows)
}

const ELIGIBLE_SQL_PLAIN: &str = "(code IS NOT NULL AND code <> '' AND code <> 'MARKET' \
     AND (report_type IS NULL OR report_type <> 'market_review'))";

/// Upstream `StockBarResponse`: latest analysis per logical stock code, with
/// lifetime analysis counts aggregated across code variants.
pub fn stock_bar(
    conn: &Connection,
    start_date: Option<&str>,
    end_date: Option<&str>,
    limit: i64,
) -> Result<StockBarResponse> {
    if !(1..=500).contains(&limit) {
        return Err(AnalysisError::Validation(
            "limit must be between 1 and 500".into(),
        ));
    }
    let start = start_date.and_then(parse_date);
    let end = end_date.and_then(parse_date);
    let fetch_limit = (limit * 3).min(500);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM analysis_history WHERE {ELIGIBLE_SQL_PLAIN} \
             ORDER BY id DESC LIMIT ?"
        ))
        .map_err(db)?;
    let rows = stmt
        .query_map(params![fetch_limit], row_from_query)
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;

    let mut seen: std::collections::BTreeMap<String, HistoryRow> =
        std::collections::BTreeMap::new();
    for row in rows.into_iter().filter(eligible) {
        let date = shanghai_date_of(row.created_at.as_deref());
        if start.is_some_and(|start| date.is_none_or(|d| d < start)) {
            continue;
        }
        if end.is_some_and(|end| date.is_none_or(|d| d > end)) {
            continue;
        }
        let key = logical_group_key(&row.code);
        seen.entry(key)
            .and_modify(|current| {
                if row.id > current.id {
                    *current = row.clone();
                }
            })
            .or_insert(row);
    }
    let mut ordered: Vec<HistoryRow> = seen.into_values().collect();
    ordered.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    ordered.truncate(limit as usize);

    let mut items = Vec::with_capacity(ordered.len());
    for row in ordered {
        let candidates = group_candidates(conn, &row.code)?;
        let placeholders = std::iter::repeat_n("?", candidates.len())
            .collect::<Vec<_>>()
            .join(",");
        let count: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM analysis_history WHERE code IN ({placeholders})"
                ),
                rusqlite::params_from_iter(candidates.iter()),
                |row| row.get(0),
            )
            .map_err(db)?;
        let raw = parse_json(row.raw_result.as_deref());
        let raw_map = raw.as_object();
        let score = score_for(&row);
        let advice = advice_for(&row);
        let (action, action_label) = action_fields_for(&row);
        let context = parse_json(row.context_snapshot.as_deref());
        let ctx_map = context.as_object();
        items.push(StockBarItem {
            id: row.id,
            stock_code: display_stock_code(&row.code),
            stock_name: row.name.clone(),
            report_type: row.report_type.clone(),
            sentiment_score: score,
            operation_advice: advice,
            action,
            action_label,
            analysis_count: count,
            last_analysis_time: Some(format_timestamp_shanghai(row.created_at.as_deref())),
            model_used: normalize_model_used(raw_map.and_then(|m| m.get("model_used"))),
            market_phase_summary: ctx_map
                .and_then(|m| m.get("market_phase_summary"))
                .cloned(),
            asset_type: crate::report::asset_type(&row.code),
        });
    }
    Ok(StockBarResponse {
        total: items.len() as i64,
        items,
    })
}

/// Upstream `DailyHistoryListResponse`.
pub fn daily_history(
    conn: &Connection,
    date: Option<&str>,
    language: Option<&str>,
    page: i64,
    limit: i64,
) -> Result<DailyHistoryListResponse> {
    if page < 1 || !(1..=100).contains(&limit) {
        return Err(AnalysisError::Validation(
            "page must be >= 1 and limit must be between 1 and 100".into(),
        ));
    }
    let language = language.filter(|value| !value.trim().is_empty()).unwrap_or("zh");

    // Global latest id per logical group across ALL rows, regardless of the
    // date filter or page.
    let mut global_latest: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, code FROM analysis_history WHERE {ELIGIBLE_SQL_PLAIN}"
            ))
            .map_err(db)?;
        let pairs = stmt
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
            .map_err(db)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db)?;
        for (id, code) in pairs {
            let key = logical_group_key(&code);
            global_latest
                .entry(key)
                .and_modify(|current| *current = (*current).max(id))
                .or_insert(id);
        }
    }

    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM analysis_history WHERE {ELIGIBLE_SQL_PLAIN} \
             ORDER BY created_at DESC, id DESC"
        ))
        .map_err(db)?;
    let rows = stmt
        .query_map([], row_from_query)
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;

    let wanted_date = date.and_then(parse_date);
    let mut items: Vec<DailyHistoryItem> = Vec::new();
    if let Some(wanted) = wanted_date {
        // Same logical code merges variants, keeping the largest id and
        // summing the day's report count.
        let mut merged: std::collections::BTreeMap<String, (HistoryRow, i64)> =
            std::collections::BTreeMap::new();
        for row in rows.into_iter().filter(eligible) {
            if shanghai_date_of(row.created_at.as_deref()) != Some(wanted) {
                continue;
            }
            let key = logical_group_key(&row.code);
            merged
                .entry(key)
                .and_modify(|(current, count)| {
                    *count += 1;
                    if row.id > current.id {
                        *current = row.clone();
                    }
                })
                .or_insert((row, 1));
        }
        let mut ordered: Vec<(HistoryRow, i64)> = merged.into_values().collect();
        ordered.sort_by(|(a, _), (b, _)| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        let total = ordered.len() as i64;
        let start = ((page - 1) * limit) as usize;
        for (row, count) in ordered.into_iter().skip(start).take(limit as usize) {
            items.push(daily_item(conn, &row, count, language, &global_latest)?);
        }
        return Ok(DailyHistoryListResponse {
            total,
            page,
            limit,
            items,
        });
    }

    // No date: every eligible record is its own row (analysis_count = 1),
    // ordered by time desc + id desc and paged in SQL-consistent order.
    let eligible_rows: Vec<HistoryRow> = rows.into_iter().filter(eligible).collect();
    let total = eligible_rows.len() as i64;
    let start = ((page - 1) * limit) as usize;
    for row in eligible_rows.into_iter().skip(start).take(limit as usize) {
        items.push(daily_item(conn, &row, 1, language, &global_latest)?);
    }
    Ok(DailyHistoryListResponse {
        total,
        page,
        limit,
        items,
    })
}

fn daily_item(
    conn: &Connection,
    row: &HistoryRow,
    analysis_count: i64,
    language: &str,
    global_latest: &std::collections::BTreeMap<String, i64>,
) -> Result<DailyHistoryItem> {
    let _ = conn;
    let score = score_for(row);
    let (action, action_label) = action_fields_for(row);
    let key = logical_group_key(&row.code);
    Ok(DailyHistoryItem {
        id: row.id,
        code: display_stock_code(&row.code),
        name: row.name.clone().unwrap_or_default(),
        report_type: row.report_type.clone().unwrap_or_default(),
        sentiment_score: score,
        sentiment_label: score.map(|value| sentiment_label(value, Some(language)).to_owned()),
        operation_advice: advice_for(row),
        action,
        action_label,
        trend_prediction: row.trend_prediction.clone(),
        is_latest: global_latest.get(&key) == Some(&row.id),
        analysis_count,
        created_at: format_timestamp_shanghai(row.created_at.as_deref()),
    })
}

/// Read-only `/history/{id}/news`: parses persisted news payloads and returns
/// the public `NewsIntelResponse` shape.
pub fn history_news(
    conn: &Connection,
    id_or_query: &str,
    limit: i64,
) -> Result<Option<NewsIntelResponse>> {
    let Some(row) = find_history(conn, id_or_query)? else {
        return Ok(None);
    };
    let limit = limit.clamp(1, 100) as usize;
    let mut collected: Vec<NewsIntelItem> = Vec::new();
    let raw = parse_json(row.raw_result.as_deref());
    let ctx = parse_json(row.context_snapshot.as_deref());
    let sources: Vec<&Value> = vec![&raw, &ctx];
    for source in sources {
        if let Some(items) = source.get("news_intel").and_then(Value::as_array) {
            for item in items {
                if collected.len() >= limit {
                    break;
                }
                push_news_item(&mut collected, item);
            }
        }
        if let Some(map) = source.as_object() {
            for key in [
                "news_items",
                "news_list",
                "news_results",
                "news_intelligence",
                "news_intel_items",
            ] {
                if let Some(Value::Array(items)) = map.get(key) {
                    for item in items {
                        if collected.len() >= limit {
                            break;
                        }
                        push_news_item(&mut collected, item);
                    }
                }
            }
            if let Some(Value::String(text)) = map.get("news_content") {
                if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                    if let Some(items) = parsed.as_array() {
                        for item in items {
                            if collected.len() >= limit {
                                break;
                            }
                            push_news_item(&mut collected, item);
                        }
                    }
                }
            }
        }
    }
    if collected.is_empty() {
        if let Some(text) = row.news_content.as_deref() {
            if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                if let Some(items) = parsed.as_array() {
                    for item in items {
                        if collected.len() >= limit {
                            break;
                        }
                        push_news_item(&mut collected, item);
                    }
                }
            }
        }
    }
    Ok(Some(NewsIntelResponse {
        total: collected.len() as i64,
        items: collected,
    }))
}

fn push_news_item(out: &mut Vec<NewsIntelItem>, item: &Value) {
    let Some(map) = item.as_object() else {
        return;
    };
    let title = map
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let url = map
        .get("url")
        .or_else(|| map.get("link"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if title.is_empty() && url.is_empty() {
        return;
    }
    let mut snippet = map
        .get("snippet")
        .or_else(|| map.get("summary"))
        .or_else(|| map.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if snippet.chars().count() > 200 {
        let truncated: String = snippet.chars().take(197).collect();
        snippet = format!("{truncated}...");
    }
    if out
        .iter()
        .any(|existing| existing.url == url && existing.title == title)
    {
        return;
    }
    out.push(NewsIntelItem {
        title,
        snippet,
        url,
    });
}
