//! Deterministic A-share closing market-sentiment rules.
//!
//! External limit-pool and market-stats collection is intentionally a port:
//! phase 4 owns network providers, caching and freshness checks. This module
//! owns normalization, validation, overlap/board checks, metrics, persistence,
//! and the strict narrative JSON boundary.

use crate::error::{AnalysisError, Result};
use chrono::{DateTime, NaiveDate, NaiveTime};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MARKET: &str = "cn";
pub const DEFINITION_VERSION: &str = "a-share-limit-pool-v1";
pub const LIMIT_POOL_PROVIDER: &str = "eastmoney";
pub const NARRATIVE_FIELDS: [&str; 3] = ["analysis", "next_day_watch", "risk_notes"];
const FIELD_LIMIT: usize = 4000;
const MARKET_CLOSE: (u32, u32) = (15, 0);

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Breadth {
    pub advancing_count: Option<i64>,
    pub declining_count: Option<i64>,
    pub unchanged_count: Option<i64>,
    pub advancing_ratio: Option<f64>,
    pub turnover_yuan: Option<f64>,
    pub provider: Option<String>,
    pub status: String,
    pub requested_at: Option<String>,
    pub collected_at: Option<String>,
    pub coverage: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PoolSnapshot {
    pub closed: Option<BTreeMap<String, u32>>,
    pub broken: Option<BTreeMap<String, u32>>,
    pub previous: Option<BTreeMap<String, u32>>,
    pub previous_closed: Option<BTreeMap<String, u32>>,
    pub down: Option<BTreeMap<String, u32>>,
    pub breadth: Option<Breadth>,
    pub response_dates: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SentimentSnapshot {
    pub definition_version: String,
    pub quality_status: String,
    pub metrics: Value,
    pub provider_trace: Value,
    pub completeness: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredSnapshot {
    pub market: String,
    pub trade_date: String,
    pub created_at: String,
    pub definition_version: String,
    pub quality_status: String,
    pub metrics: Value,
    pub provider_trace: Value,
    pub completeness: Value,
    pub narrative: Option<StoredNarrative>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredNarrative {
    pub analysis: Option<String>,
    pub next_day_watch: Option<String>,
    pub risk_notes: Option<String>,
    pub generated_at: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Trend {
    pub end_date: String,
    pub window_sessions: usize,
    pub definition_version: Option<String>,
    pub session_dates: Vec<String>,
    pub missing_dates: Vec<String>,
    pub different_definition_dates: Vec<String>,
    pub items: Vec<StoredSnapshot>,
}

fn percent(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
}

fn parse_local_timestamp(value: &str) -> Option<DateTime<chrono::offset::FixedOffset>> {
    DateTime::parse_from_rfc3339(value.trim()).ok()
}

fn breadth_all_null(breadth: &Breadth) -> bool {
    breadth.advancing_count.is_none()
        && breadth.declining_count.is_none()
        && breadth.unchanged_count.is_none()
        && breadth.advancing_ratio.is_none()
        && breadth.turnover_yuan.is_none()
}

const MARKET_OFFSET_SECONDS: i32 = 8 * 3600;
const MAX_TURNOVER_YUAN: f64 = 1e18;

fn market_time(value: &str) -> Option<DateTime<chrono::offset::FixedOffset>> {
    let parsed = parse_local_timestamp(value)?;
    let offset = chrono::offset::FixedOffset::east_opt(MARKET_OFFSET_SECONDS)?;
    Some(parsed.with_timezone(&offset))
}

fn trace_with_status(provider: Option<&str>, status: &str) -> Map<String, Value> {
    let mut trace = Map::new();
    if let Some(provider) = provider.filter(|value| !value.trim().is_empty()) {
        trace.insert("provider".into(), Value::String(provider.into()));
    }
    trace.insert("status".into(), Value::String(status.into()));
    trace
}

/// Pure equivalent of upstream `_market_breadth` validation after the provider
/// call. The provider is phase 4; this function only owns the deterministic
/// freshness/coverage gate and returns `(metrics, trace)`.
fn validate_breadth(trade_date: NaiveDate, breadth: Breadth) -> (Breadth, Map<String, Value>) {
    let provider = breadth.provider.as_deref();
    let mut metrics = Breadth {
        status: breadth.status.clone(),
        provider: breadth.provider.clone(),
        ..Default::default()
    };
    // A caller-supplied non-available result is already a provider failure.
    if !matches!(breadth.status.as_str(), "available" | "partial") {
        let status = if breadth.status.trim().is_empty() {
            "source_unavailable"
        } else {
            breadth.status.as_str()
        };
        metrics.status = status.into();
        return (metrics, trace_with_status(provider, status));
    }

    // Upstream records `requested_at` itself before the provider call and
    // never passes a value from another session or from before the close.
    let Some(requested_at) = breadth.requested_at.as_deref().and_then(market_time) else {
        metrics.status = "freshness_unverified".into();
        return (
            metrics,
            trace_with_status(provider, "freshness_unverified"),
        );
    };
    let close_at = NaiveTime::from_hms_opt(MARKET_CLOSE.0, MARKET_CLOSE.1, 0)
        .expect("valid market close time");
    if requested_at.date_naive() != trade_date || requested_at.time() < close_at {
        metrics.status = "not_available_for_session".into();
        return (
            metrics,
            trace_with_status(None, "not_available_for_session"),
        );
    }
    let Some(collected_at) = breadth.collected_at.as_deref().and_then(market_time) else {
        metrics.status = "source_unavailable".into();
        return (metrics, trace_with_status(None, "source_unavailable"));
    };
    if collected_at.date_naive() != trade_date || collected_at < requested_at {
        metrics.status = "source_unavailable".into();
        return (metrics, trace_with_status(None, "source_unavailable"));
    }

    // Tencent aggregates raw quotes, so it must prove the aggregate belongs to
    // the target session and comes from verified closing quotes.
    if provider == Some("TencentFetcher") {
        let coverage_ok = breadth
            .coverage
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|coverage| {
                coverage
                    .get("trade_date")
                    .and_then(Value::as_str)
                    .is_some_and(|value| value == trade_date.format("%Y-%m-%d").to_string())
                    && coverage.get("closing_quotes_verified") == Some(&Value::Bool(true))
            });
        if !coverage_ok {
            metrics.status = "freshness_unverified".into();
            return (
                metrics,
                trace_with_status(provider, "freshness_unverified"),
            );
        }
    }

    // Upstream only publishes the three counts together: if any count is
    // missing/negative/non-integral (or all zero), the whole group stays null.
    let counts = [
        breadth.advancing_count.filter(|value| *value >= 0),
        breadth.declining_count.filter(|value| *value >= 0),
        breadth.unchanged_count.filter(|value| *value >= 0),
    ];
    if counts.iter().all(Option::is_some) {
        let total: i64 = counts.iter().map(|value| value.unwrap_or(0)).sum();
        if total > 0 {
            metrics.advancing_count = counts[0];
            metrics.declining_count = counts[1];
            metrics.unchanged_count = counts[2];
            metrics.advancing_ratio = counts[0].map(|advancing| advancing as f64 / total as f64);
        }
    }
    metrics.turnover_yuan = breadth
        .turnover_yuan
        .filter(|value| value.is_finite() && *value > 0.0 && *value <= MAX_TURNOVER_YUAN);

    let available = metrics.advancing_count.is_some()
        && metrics.declining_count.is_some()
        && metrics.unchanged_count.is_some()
        && metrics.advancing_ratio.is_some()
        && metrics.turnover_yuan.is_some();
    let mut status = if available { "available" } else { "partial" };
    let mut trace = Map::new();
    if let Some(provider) = provider.filter(|value| !value.trim().is_empty()) {
        trace.insert("provider".into(), Value::String(provider.into()));
    }
    trace.insert(
        "requested_at".into(),
        Value::String(requested_at.to_rfc3339()),
    );
    trace.insert(
        "collected_at".into(),
        Value::String(collected_at.to_rfc3339()),
    );
    let mut session_date_verified = false;
    if let Some(coverage) = breadth.coverage.as_ref().and_then(Value::as_object) {
        session_date_verified = coverage
            .get("trade_date")
            .and_then(Value::as_str)
            .is_some_and(|value| value == trade_date.format("%Y-%m-%d").to_string());
        let received = coverage.get("received").and_then(Value::as_u64);
        let expected = coverage.get("expected").and_then(Value::as_u64);
        if matches!((received, expected), (Some(received), Some(expected)) if received < expected)
        {
            status = "partial";
        }
        trace.insert("coverage".into(), Value::Object(coverage.clone()));
    }
    trace.insert("status".into(), Value::String(status.into()));
    trace.insert(
        "session_date_verified".into(),
        Value::Bool(session_date_verified),
    );
    metrics.status = status.into();
    (metrics, trace)
}

/// Pure equivalent of upstream `compute_snapshot` after provider fetches.
pub fn compute_snapshot(
    trade_date: NaiveDate,
    previous_date: NaiveDate,
    inputs: PoolSnapshot,
) -> Result<SentimentSnapshot> {
    let pools = inputs;
    let mut broken = pools.broken.clone();
    let mut pool_status = Map::new();
    for (key, available) in [
        ("closed", pools.closed.is_some()),
        ("broken", pools.broken.is_some()),
        ("previous", pools.previous.is_some()),
        ("previous_closed", pools.previous_closed.is_some()),
        ("down", pools.down.is_some()),
    ] {
        pool_status.insert(
            key.into(),
            Value::String(
                if available {
                    "available"
                } else {
                    "source_unavailable"
                }
                .into(),
            ),
        );
    }
    let overlap = pools
        .closed
        .as_ref()
        .zip(broken.as_ref())
        .is_some_and(|(closed, broken)| {
            !closed
                .keys()
                .collect::<BTreeSet<_>>()
                .is_disjoint(&broken.keys().collect())
        });
    if overlap {
        pool_status.insert("broken".into(), Value::String("overlaps_closed".into()));
        broken = None;
    }

    let board_verified = match (&pools.closed, &pools.previous, &pools.previous_closed) {
        (Some(closed), Some(candidates), Some(previous_closed)) => {
            candidates == previous_closed
                && closed
                    .iter()
                    .all(|(code, board)| *board == candidates.get(code).copied().unwrap_or(0) + 1)
        }
        _ => false,
    };
    let mut promotions = Map::new();
    if board_verified {
        for (label, group) in [("1_to_2", 1), ("2_to_3", 2), ("3_to_4", 3), ("4_plus", 4)] {
            let candidates = pools
                .previous
                .as_ref()
                .expect("verified board has candidates");
            let cohort: BTreeSet<&String> = candidates
                .iter()
                .filter(|(_, board)| **board == group || (group == 4 && **board >= 4))
                .map(|(code, _)| code)
                .collect();
            let closed = pools
                .closed
                .as_ref()
                .expect("verified board has closed pool");
            let promoted = cohort
                .iter()
                .filter(|code| closed.contains_key(**code))
                .count();
            promotions.insert(
                label.into(),
                json!({
                    "numerator": promoted,
                    "denominator": cohort.len(),
                    "rate": percent(promoted, cohort.len()),
                }),
            );
        }
    }
    let touched = pools
        .closed
        .as_ref()
        .zip(broken.as_ref())
        .map(|(closed, broken)| closed.len() + broken.len());
    // Upstream treats a fetched stats payload as availability evidence even
    // when only some breadth fields are present; the all-null placeholder
    // above is different from a caller supplying a partial stats payload.
    let supplied_breadth = pools.breadth.clone().unwrap_or_else(|| Breadth {
        status: "source_unavailable".into(),
        ..Default::default()
    });
    let (breadth, breadth_trace) = validate_breadth(trade_date, supplied_breadth);
    if pools.closed.is_none() && breadth_all_null(&breadth) {
        return Err(AnalysisError::Unavailable(
            "No verified closing pool or usable market statistics".into(),
        ));
    }
    let breadth_status = breadth.status.as_str();
    let complete =
        board_verified && broken.is_some() && pools.down.is_some() && breadth_status == "available";
    let ladder: BTreeMap<String, usize> = if board_verified {
        let mut counts = BTreeMap::new();
        for board in pools.closed.as_ref().expect("verified board").values() {
            *counts.entry(board.to_string()).or_insert(0) += 1;
        }
        counts
    } else {
        BTreeMap::new()
    };
    let max_consecutive = if board_verified {
        pools
            .closed
            .as_ref()
            .and_then(|v| v.values().copied().max())
            .unwrap_or(0)
    } else {
        0
    };
    let metrics = json!({
        "limit_up_count": pools.closed.as_ref().map(BTreeMap::len),
        "limit_down_count": pools.down.as_ref().map(BTreeMap::len),
        "break_rate": touched.and_then(|total| percent(broken.as_ref()?.len(), total)),
        "broken_count": broken.as_ref().map(BTreeMap::len),
        "touched_count": touched,
        "max_consecutive": board_verified.then_some(max_consecutive),
        "limit_up_ladder": board_verified.then_some(ladder),
        "promotions": board_verified.then_some(promotions),
        "advancing_count": breadth.advancing_count,
        "declining_count": breadth.declining_count,
        "unchanged_count": breadth.unchanged_count,
        "advancing_ratio": breadth.advancing_ratio,
        "turnover_yuan": breadth.turnover_yuan,
    });
    let response_dates = pools.response_dates;
    Ok(SentimentSnapshot {
        definition_version: DEFINITION_VERSION.into(),
        quality_status: if complete { "complete" } else { "partial" }.into(),
        metrics,
        provider_trace: json!({
            "limit_pools": {
                "provider": LIMIT_POOL_PROVIDER,
                "closed": pool_status.get("closed"),
                "broken": pool_status.get("broken"),
                "previous": pool_status.get("previous"),
                "previous_closed": pool_status.get("previous_closed"),
                "down": pool_status.get("down"),
                "response_dates": response_dates,
            },
            "market_stats": Value::Object(breadth_trace),
        }),
        completeness: json!({
            "board_verified": board_verified,
            "previous_closed_date_verified": response_dates.get("previous_closed")
                .is_some_and(|d| d == &previous_date.format("%Y-%m-%d").to_string()),
            "broken_pool_verified": broken.is_some(),
        }),
    })
}

fn non_finite_to_null(value: &mut Value) {
    match value {
        Value::Number(number) if number.as_f64().is_some_and(|v| !v.is_finite()) => {
            *value = Value::Null
        }
        Value::Array(items) => items.iter_mut().for_each(non_finite_to_null),
        Value::Object(map) => map.values_mut().for_each(non_finite_to_null),
        _ => {}
    }
}

/// Mirrors upstream `snapshot_data`: legacy breadth values without a
/// collection timestamp are downgraded on read, not rewritten in storage.
pub fn snapshot_view(payload: &str) -> Result<SentimentSnapshot> {
    let mut payload: Value = serde_json::from_str(payload)
        .map_err(|_| AnalysisError::Unavailable("invalid sentiment snapshot payload".into()))?;
    non_finite_to_null(&mut payload);
    let status = payload
        .get("provider_trace")
        .and_then(|v| v.get("market_stats"))
        .and_then(|v| v.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let has_collected = payload
        .get("provider_trace")
        .and_then(|v| v.get("market_stats"))
        .and_then(|v| v.get("collected_at"))
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty());
    if matches!(status, "available" | "partial") && !has_collected {
        if let Some(metrics) = payload.get_mut("metrics").and_then(Value::as_object_mut) {
            for field in [
                "advancing_count",
                "declining_count",
                "unchanged_count",
                "advancing_ratio",
                "turnover_yuan",
            ] {
                metrics.insert(field.into(), Value::Null);
            }
        }
        payload["quality_status"] = Value::String("partial".into());
        if let Some(stats) = payload
            .get_mut("provider_trace")
            .and_then(|v| v.get_mut("market_stats"))
            .and_then(Value::as_object_mut)
        {
            stats.insert(
                "status".into(),
                Value::String("freshness_unverified".into()),
            );
        }
    }
    serde_json::from_value(payload)
        .map_err(|_| AnalysisError::Unavailable("invalid sentiment snapshot payload".into()))
}

pub fn snapshot_json(snapshot: &SentimentSnapshot) -> Result<String> {
    let mut value =
        serde_json::to_value(snapshot).map_err(|e| AnalysisError::Validation(e.to_string()))?;
    non_finite_to_null(&mut value);
    serde_json::to_string(&value).map_err(|e| AnalysisError::Validation(e.to_string()))
}

pub fn save_snapshot(
    conn: &mut Connection,
    trade_date: &str,
    snapshot: &SentimentSnapshot,
) -> Result<bool> {
    let payload = snapshot_json(snapshot)?;
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO market_sentiment_snapshots(market,trade_date,payload,created_at) \
             VALUES (?1,?2,?3,?4)",
        params![MARKET, trade_date, payload, now()],
    )
    .map_err(db)?;
    Ok(changed == 1)
}

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn db(error: rusqlite::Error) -> AnalysisError {
    AnalysisError::Database(error.to_string())
}

fn stored_from_row(
    market: String,
    trade_date: String,
    payload: String,
    created_at: String,
) -> Result<StoredSnapshot> {
    let view = snapshot_view(&payload)?;
    Ok(StoredSnapshot {
        market,
        trade_date,
        created_at,
        definition_version: view.definition_version,
        quality_status: view.quality_status,
        metrics: view.metrics,
        provider_trace: view.provider_trace,
        completeness: view.completeness,
        narrative: None,
    })
}

fn attach_narrative(conn: &Connection, mut snapshot: StoredSnapshot) -> Result<StoredSnapshot> {
    snapshot.narrative = load_narrative(conn, &snapshot.trade_date)?;
    Ok(snapshot)
}

pub fn load_snapshot(conn: &Connection, trade_date: &str) -> Result<Option<StoredSnapshot>> {
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT market,trade_date,payload,coalesce(created_at,'') FROM market_sentiment_snapshots WHERE market=?1 AND trade_date=?2",
            params![MARKET, trade_date],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(db)?;
    let snapshot = row
        .map(|(m, d, p, c)| stored_from_row(m, d, p, c))
        .transpose()?;
    snapshot
        .map(|snapshot| attach_narrative(conn, snapshot))
        .transpose()
}

pub fn list_snapshots(
    conn: &Connection,
    end_date: &str,
    limit: usize,
) -> Result<Vec<StoredSnapshot>> {
    let mut stmt = conn
        .prepare(
            "SELECT market,trade_date,payload,coalesce(created_at,'') \
             FROM market_sentiment_snapshots WHERE market=?1 AND trade_date<=?2 \
             ORDER BY trade_date DESC LIMIT ?3",
        )
        .map_err(db)?;
    let rows = stmt
        .query_map(params![MARKET, end_date, limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    let snapshots = rows
        .into_iter()
        .map(|(m, d, p, c)| stored_from_row(m, d, p, c))
        .collect::<Result<Vec<_>>>()?;
    snapshots
        .into_iter()
        .map(|snapshot| attach_narrative(conn, snapshot))
        .collect()
}

fn clean_field(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    (!text.is_empty()).then(|| text.chars().take(FIELD_LIMIT).collect())
}

fn load_narrative(conn: &Connection, trade_date: &str) -> Result<Option<StoredNarrative>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT payload,coalesce(created_at,'') FROM market_sentiment_narratives WHERE market=?1 AND trade_date=?2",
            params![MARKET, trade_date],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    let Some((payload, created_at)) = row else {
        return Ok(None);
    };
    let cleaned = strip_lone_surrogate_escapes(&payload);
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&cleaned) else {
        return Ok(None);
    };
    Ok(Some(StoredNarrative {
        analysis: clean_field(map.get("analysis")),
        next_day_watch: clean_field(map.get("next_day_watch")),
        risk_notes: clean_field(map.get("risk_notes")),
        generated_at: created_at,
        model: clean_field(map.get("model")),
    }))
}

pub fn save_narrative(
    conn: &mut Connection,
    trade_date: &str,
    fields: &NarrativeFields,
    model: Option<&str>,
    definition_version: Option<&str>,
) -> Result<&'static str> {
    let payload = json!({
        "analysis": fields.analysis,
        "next_day_watch": fields.next_day_watch,
        "risk_notes": fields.risk_notes,
        "model": model,
        "definition_version": definition_version,
    });
    let payload =
        serde_json::to_string(&payload).map_err(|e| AnalysisError::Validation(e.to_string()))?;
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM market_sentiment_narratives WHERE market=?1 AND trade_date=?2",
            params![MARKET, trade_date],
            |row| row.get(0),
        )
        .optional()
        .map_err(db)?;
    if exists.is_some() {
        conn.execute(
            "UPDATE market_sentiment_narratives SET payload=?3, created_at=?4 WHERE market=?1 AND trade_date=?2",
            params![MARKET, trade_date, payload, now()],
        )
        .map_err(db)?;
        Ok("overwritten")
    } else {
        conn.execute(
            "INSERT INTO market_sentiment_narratives(market,trade_date,payload,created_at) VALUES (?1,?2,?3,?4)",
            params![MARKET, trade_date, payload, now()],
        )
        .map_err(db)?;
        Ok("inserted")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NarrativeFields {
    pub analysis: Option<String>,
    pub next_day_watch: Option<String>,
    pub risk_notes: Option<String>,
}

fn balanced_span(chars: &[char], start: usize) -> Option<usize> {
    let opener = chars[start];
    let closer = if opener == '{' { '}' } else { ']' };
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in chars.iter().enumerate().skip(start) {
        if escaped {
            escaped = false;
        } else if in_string {
            if *ch == '\\' {
                escaped = true;
            } else if *ch == '"' {
                in_string = false;
            }
        } else if *ch == '"' {
            in_string = true;
        } else if *ch == opener {
            depth += 1;
        } else if *ch == closer {
            depth -= 1;
            if depth == 0 {
                return Some(index + 1);
            }
        }
    }
    None
}

/// Drop unpaired UTF-16 surrogate escapes (`\ud800`..`\udfff`) before JSON
/// decoding, mirroring upstream `_clean_field`'s lone-surrogate scrub. Paired
/// high/low surrogate escapes are left intact so non-BMP characters survive.
fn strip_lone_surrogate_escapes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\' && index + 1 < chars.len() && chars[index + 1] == 'u' {
            if let Some(code) = parse_hex4(&chars[index + 2..]) {
                if (0xD800..=0xDBFF).contains(&code) {
                    // High surrogate: keep only when immediately followed by a
                    // low-surrogate escape pair.
                    let next_is_low = chars
                        .get(index + 6)
                        .is_some_and(|c| *c == '\\')
                        && chars.get(index + 7).is_some_and(|c| *c == 'u')
                        && parse_hex4(&chars[index + 8..])
                            .is_some_and(|code| (0xDC00..=0xDFFF).contains(&code));
                    if next_is_low {
                        for offset in 0..12 {
                            out.push(chars[index + offset]);
                        }
                        index += 12;
                        continue;
                    }
                    index += 6;
                    continue;
                }
                if (0xDC00..=0xDFFF).contains(&code) {
                    index += 6;
                    continue;
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn parse_hex4(chars: &[char]) -> Option<u32> {
    if chars.len() < 4 {
        return None;
    }
    let mut value = 0u32;
    for ch in &chars[..4] {
        value = value * 16 + ch.to_digit(16)?;
    }
    Some(value)
}

/// Port of upstream `_stripped_tail`: drop leading whitespace and punctuation
/// (any script) but stop at `{}[]`, which signal another JSON container.
fn stripped_tail(tail: &str) -> &str {
    for (index, ch) in tail.char_indices() {
        if matches!(ch, '{' | '}' | '[' | ']') {
            return &tail[index..];
        }
        if ch.is_whitespace() || is_unicode_punctuation(ch) {
            continue;
        }
        return &tail[index..];
    }
    ""
}

fn is_unicode_punctuation(ch: char) -> bool {
    let code = ch as u32;
    // Approximate Unicode P*/Z* categories without pulling a category crate:
    // ASCII punctuation, general punctuation, CJK symbols/punctuation,
    // fullwidth forms, and other spacing punctuation blocks.
    if ch.is_ascii_punctuation() {
        return true;
    }
    matches!(code,
        0x00A1..=0x00BF
        | 0x2000..=0x206F
        | 0x2E00..=0x2E7F
        | 0x3000..=0x303F
        | 0xFE10..=0xFE1F
        | 0xFE30..=0xFE4F
        | 0xFE50..=0xFE6F
        | 0xFF00..=0xFF65
        | 0x30FB
    )
}

fn fields_from_object(value: &Value) -> Option<NarrativeFields> {
    let map = value.as_object()?;
    let fields = NarrativeFields {
        analysis: clean_field(map.get("analysis")),
        next_day_watch: clean_field(map.get("next_day_watch")),
        risk_notes: clean_field(map.get("risk_notes")),
    };
    (fields.analysis.is_some() || fields.next_day_watch.is_some() || fields.risk_notes.is_some())
        .then_some(fields)
}

fn fields_from_candidate(raw: &str) -> Option<NarrativeFields> {
    let cleaned = strip_lone_surrogate_escapes(raw);
    let text = cleaned.trim();
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return fields_from_object(&value);
    }
    let chars: Vec<char> = text.chars().collect();
    let start = chars.iter().position(|c| *c == '{')?;
    let prefix: String = chars[..start].iter().collect();
    if prefix.contains('[') {
        return None;
    }
    let mut in_string = false;
    let mut escaped = false;
    for ch in &chars[..start] {
        if escaped {
            escaped = false;
        } else if in_string {
            if *ch == '\\' {
                escaped = true;
            } else if *ch == '"' {
                in_string = false;
            }
        } else if *ch == '"' {
            in_string = true;
        }
    }
    if in_string {
        return None;
    }
    let end = balanced_span(&chars, start)?;
    let tail: String = chars[end..].iter().collect();
    if tail.contains(']') {
        return None;
    }
    let stripped = stripped_tail(&tail);
    if stripped.starts_with(['{', '[', '}', ']']) {
        return None;
    }
    // Reject a second JSON container anywhere later, including behind prose.
    let mut index = end;
    while index < chars.len() {
        if chars[index] == '{' || chars[index] == '[' {
            if let Some(second_end) = balanced_span(&chars, index) {
                let candidate: String = chars[index..second_end].iter().collect();
                if serde_json::from_str::<Value>(&candidate).is_ok() {
                    return None;
                }
            }
        }
        index += 1;
    }
    let candidate: String = chars[start..end].iter().collect();
    fields_from_object(&serde_json::from_str::<Value>(&candidate).ok()?)
}

/// Strict single-object narrative parser. Fenced blocks are tried in reverse
/// order, matching upstream's "last fence wins" rule for a valid final answer.
pub fn extract_narrative_fields(text: Option<&str>) -> NarrativeFields {
    let Some(text) = text else {
        return NarrativeFields::default();
    };
    // Find all fenced blocks, including an unclosed trailing fence.
    let mut fences = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        let after_open = &rest[open + 3..];
        let content_start = after_open.find('\n').map(|i| i + 1).unwrap_or(0);
        let body_and_tail = &after_open[content_start..];
        let (body, consumed) = match body_and_tail.find("```") {
            Some(close) => (&body_and_tail[..close], content_start + close + 3),
            None => (body_and_tail, after_open.len()),
        };
        let cleaned = body.strip_prefix("json").unwrap_or(body).trim();
        fences.push(cleaned.to_owned());
        if consumed >= after_open.len() {
            break;
        }
        rest = &after_open[consumed..];
    }
    for candidate in fences.iter().rev() {
        if let Some(fields) = fields_from_candidate(candidate) {
            return fields;
        }
    }
    fields_from_candidate(text).unwrap_or_default()
}

pub fn build_trend(
    end_date: &str,
    window: usize,
    sessions: &[String],
    snapshots: &[StoredSnapshot],
) -> Result<Trend> {
    if !matches!(window, 10 | 30 | 60) {
        return Err(AnalysisError::Validation(
            "invalid_trend_window: use 10, 30 or 60 trading sessions".into(),
        ));
    }
    let parsed_sessions: Vec<NaiveDate> = sessions
        .iter()
        .map(|value| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| {
                AnalysisError::Validation(format!("invalid_trade_date: {value}"))
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if parsed_sessions.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(AnalysisError::Validation(
            "invalid_trade_date: trading sessions must be strictly increasing".into(),
        ));
    }
    // The caller supplies the verified trading calendar. The window uses the
    // `window` sessions before the end anchor, mirroring upstream slice.
    if !sessions.last().is_some_and(|d| d == end_date) || sessions.len() <= window {
        return Err(AnalysisError::Validation(
            "invalid_trade_date: target is not a session or has no full trading-session window"
                .into(),
        ));
    }
    let start = sessions.len() - window - 1;
    let dates: Vec<String> = sessions[start..sessions.len() - 1].to_vec();
    let by_date: BTreeMap<&str, &StoredSnapshot> = snapshots
        .iter()
        .map(|snapshot| (snapshot.trade_date.as_str(), snapshot))
        .collect();
    let definition = by_date
        .get(end_date)
        .map(|s| s.definition_version.clone())
        .or_else(|| {
            dates.iter().rev().find_map(|date| {
                by_date
                    .get(date.as_str())
                    .map(|s| s.definition_version.clone())
            })
        });
    let incompatible: Vec<String> = dates
        .iter()
        .filter(|date| {
            by_date
                .get(date.as_str())
                .is_some_and(|s| Some(&s.definition_version) != definition.as_ref())
        })
        .cloned()
        .collect();
    let missing = dates
        .iter()
        .filter(|date| !by_date.contains_key(date.as_str()))
        .cloned()
        .collect();
    let items = dates
        .iter()
        .filter(|date| !incompatible.contains(date))
        .filter_map(|date| by_date.get(date.as_str()).map(|s| (*s).clone()))
        .collect();
    Ok(Trend {
        end_date: end_date.into(),
        window_sessions: window,
        definition_version: definition,
        session_dates: dates,
        missing_dates: missing,
        different_definition_dates: incompatible,
        items,
    })
}
