//! Token usage domain kernel: records one row per LLM call and answers the
//! `/api/v1/usage/*` aggregates the web page displays.
//!
//! Rows never contain prompts, messages or headers; only the call metadata,
//! token counts, latency and status. This mirrors the original project's
//! `llm_usage` audit table without its large telemetry column set.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, NaiveDateTime, SecondsFormat, Utc};
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_storage::Database;
use llm_core::{UsageEvent, UsageSink};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CallTypeBreakdown {
    pub call_type: String,
    pub calls: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelBreakdown {
    pub model: String,
    pub calls: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub max_total_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageRecord {
    pub id: i64,
    pub called_at: String,
    pub call_type: String,
    pub model: String,
    pub provider: Option<String>,
    pub stock_code: Option<String>,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub latency_ms: i64,
    pub status: String,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageSummary {
    pub period: String,
    pub from_date: String,
    pub to_date: String,
    pub total_calls: i64,
    pub total_prompt_tokens: i64,
    pub total_completion_tokens: i64,
    pub total_tokens: i64,
    pub by_call_type: Vec<CallTypeBreakdown>,
    pub by_model: Vec<ModelBreakdown>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageDashboard {
    #[serde(flatten)]
    pub summary: UsageSummary,
    pub recent_calls: Vec<UsageRecord>,
}

fn normalize_period(period: &str) -> &'static str {
    match period.trim().to_ascii_lowercase().as_str() {
        "today" => "today",
        "all" => "all",
        _ => "month",
    }
}

fn utc_stamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Beijing-time calendar window, returned as UTC RFC3339 bounds so they
/// compare correctly against rows stored in UTC.
fn date_range(period: &str) -> (String, String) {
    let offset = FixedOffset::east_opt(8 * 3600).expect("valid offset");
    let now = Utc::now().with_timezone(&offset);
    let from_local = match period {
        "today" => now.date_naive().and_hms_opt(0, 0, 0).expect("valid midnight"),
        "month" => now
            .date_naive()
            .with_day(1)
            .expect("day 1 always exists")
            .and_hms_opt(0, 0, 0)
            .expect("valid midnight"),
        _ => chrono::NaiveDate::from_ymd_opt(2000, 1, 1)
            .expect("valid epoch")
            .and_hms_opt(0, 0, 0)
            .expect("valid midnight"),
    };
    let from = from_local
        .and_local_timezone(offset)
        .single()
        .expect("valid local midnight")
        .with_timezone(&Utc);
    let to = Utc::now();
    (utc_stamp(from), utc_stamp(to))
}

/// Rows written by older builds stored Beijing local time without an offset.
/// Convert them to UTC RFC3339 when read so clients never misparse them.
fn normalize_called_at(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return String::new();
    }
    if DateTime::parse_from_rfc3339(text).is_ok() {
        return text.to_owned();
    }
    let offset = FixedOffset::east_opt(8 * 3600).expect("valid offset");
    if let Ok(naive) = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S") {
        if let Some(local) = naive.and_local_timezone(offset).single() {
            return utc_stamp(local.with_timezone(&Utc));
        }
    }
    text.to_owned()
}

trait WithDay {
    fn with_day(self, day: u32) -> Option<Self>
    where
        Self: Sized;
}

impl WithDay for chrono::NaiveDate {
    fn with_day(self, day: u32) -> Option<Self> {
        chrono::NaiveDate::from_ymd_opt(self.year(), self.month(), day)
    }
}

use chrono::Datelike;

#[derive(Clone)]
pub struct UsageService {
    database: Arc<Database>,
}

impl UsageService {
    pub fn new(database: Arc<Database>) -> Self {
        Self { database }
    }

    /// Inserts one call record. Called from `UsageSink` and from tests.
    pub fn record_event(&self, event: &UsageEvent) {
        let called_at = utc_stamp(Utc::now());
        let Ok(connection) = self.database.connection() else {
            return;
        };
        let _ = connection.execute(
            "INSERT INTO llm_usage\n\
             (call_type, model, stock_code, provider, prompt_tokens, completion_tokens,\n\
              total_tokens, session_id, latency_ms, status, error_code, called_at)\n\
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            rusqlite::params![
                if event.call_type.trim().is_empty() { "analysis" } else { event.call_type.trim() },
                event.model.trim(),
                event.stock_code.as_deref(),
                Some(event.provider.as_str()),
                event.prompt_tokens as i64,
                event.completion_tokens as i64,
                event.total_tokens as i64,
                event.session_id.as_deref(),
                event.latency_ms as i64,
                event.status.as_str(),
                event.error_code.as_deref(),
                called_at,
            ],
        );
    }

    pub fn summary(&self, period: &str) -> UsageSummary {
        let period = normalize_period(period);
        let (from, to) = date_range(period);
        let Ok(connection) = self.database.connection() else {
            return empty_summary(period, &from, &to);
        };
        let params = [&from, &to];
        let totals: (i64, i64, i64, i64) = connection
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt_tokens),0),\n\
                        COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0)\n\
                 FROM llm_usage WHERE called_at >= ?1 AND called_at <= ?2",
                params,
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap_or((0, 0, 0, 0));

        let mut by_call_type = Vec::new();
        if let Ok(mut stmt) = connection.prepare(
            "SELECT call_type, COUNT(*), COALESCE(SUM(prompt_tokens),0),\n\
                    COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0)\n\
             FROM llm_usage WHERE called_at >= ?1 AND called_at <= ?2\n\
             GROUP BY call_type ORDER BY SUM(total_tokens) DESC, call_type ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params, |row| {
                Ok(CallTypeBreakdown {
                    call_type: row.get(0)?,
                    calls: row.get(1)?,
                    prompt_tokens: row.get(2)?,
                    completion_tokens: row.get(3)?,
                    total_tokens: row.get(4)?,
                })
            }) {
                by_call_type = rows.filter_map(std::result::Result::ok).collect();
            }
        }

        let mut by_model = Vec::new();
        if let Ok(mut stmt) = connection.prepare(
            "SELECT model, COUNT(*), COALESCE(SUM(prompt_tokens),0),\n\
                    COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0),\n\
                    COALESCE(MAX(total_tokens),0)\n\
             FROM llm_usage WHERE called_at >= ?1 AND called_at <= ?2\n\
             GROUP BY model ORDER BY SUM(total_tokens) DESC, model ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params, |row| {
                Ok(ModelBreakdown {
                    model: row.get(0)?,
                    calls: row.get(1)?,
                    prompt_tokens: row.get(2)?,
                    completion_tokens: row.get(3)?,
                    total_tokens: row.get(4)?,
                    max_total_tokens: row.get(5)?,
                })
            }) {
                by_model = rows.filter_map(std::result::Result::ok).collect();
            }
        }

        UsageSummary {
            period: period.to_owned(),
            from_date: from.chars().take(10).collect(),
            to_date: to.chars().take(10).collect(),
            total_calls: totals.0,
            total_prompt_tokens: totals.1,
            total_completion_tokens: totals.2,
            total_tokens: totals.3,
            by_call_type,
            by_model,
        }
    }

    pub fn recent(&self, period: &str, limit: usize) -> Vec<UsageRecord> {
        let period = normalize_period(period);
        let (from, to) = date_range(period);
        let limit = limit.clamp(1, 200) as i64;
        let Ok(connection) = self.database.connection() else {
            return Vec::new();
        };
        let Ok(mut stmt) = connection.prepare(
            "SELECT id, called_at, call_type, model, provider, stock_code,\n\
                    prompt_tokens, completion_tokens, total_tokens, latency_ms, status, error_code\n\
             FROM llm_usage WHERE called_at >= ?1 AND called_at <= ?2\n\
             ORDER BY id DESC LIMIT ?3",
        ) else {
            return Vec::new();
        };
        stmt.query_map(rusqlite::params![&from, &to, limit], |row| {
            Ok(UsageRecord {
                id: row.get(0)?,
                called_at: normalize_called_at(&row.get::<_, String>(1)?),
                call_type: row.get(2)?,
                model: row.get(3)?,
                provider: row.get(4)?,
                stock_code: row.get(5)?,
                prompt_tokens: row.get(6)?,
                completion_tokens: row.get(7)?,
                total_tokens: row.get(8)?,
                latency_ms: row.get(9)?,
                status: row.get(10)?,
                error_code: row.get(11)?,
            })
        })
        .map(|rows| rows.filter_map(std::result::Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn dashboard(&self, period: &str, limit: usize) -> UsageDashboard {
        let summary = self.summary(period);
        UsageDashboard {
            recent_calls: self.recent(period, limit),
            summary,
        }
    }
}

fn empty_summary(period: &str, from: &str, to: &str) -> UsageSummary {
    UsageSummary {
        period: period.to_owned(),
        from_date: from.chars().take(10).collect(),
        to_date: to.chars().take(10).collect(),
        total_calls: 0,
        total_prompt_tokens: 0,
        total_completion_tokens: 0,
        total_tokens: 0,
        by_call_type: Vec::new(),
        by_model: Vec::new(),
    }
}

impl UsageSink for UsageService {
    fn record(&self, event: &UsageEvent) {
        self.record_event(event);
    }
}

#[derive(Clone)]
pub struct UsageCore {
    manifest: PluginManifest,
    pub database: Arc<Database>,
}

impl UsageCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("usage-core")
                .name("Usage Core")
                .description("LLM token usage audit, summaries and dashboard")
                .provides("usage.service")
                .capability("storage.sqlite:llm_usage")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> UsageService {
        UsageService::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for UsageCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> UsageService {
        let database = Arc::new(Database::in_memory().unwrap());
        database.migrate().unwrap();
        UsageService::new(database)
    }

    fn event(model: &str, call_type: &str, prompt: u64, completion: u64, status: &str) -> UsageEvent {
        UsageEvent {
            provider: "deepseek".into(),
            model: model.into(),
            call_type: call_type.into(),
            stock_code: Some("600519".into()),
            session_id: None,
            prompt_tokens: prompt,
            completion_tokens: completion,
            total_tokens: prompt + completion,
            latency_ms: 120,
            status: status.into(),
            error_code: if status == "ok" { None } else { Some("transport_error".into()) },
        }
    }

    #[test]
    fn records_calls_and_aggregates_by_type_and_model() {
        let service = service();
        service.record(&event("deepseek-flash", "analysis", 100, 50, "ok"));
        service.record(&event("deepseek-flash", "agent", 200, 80, "ok"));
        service.record(&event("qwen3:8b", "agent", 30, 10, "ok"));
        service.record(&event("deepseek-flash", "agent", 0, 0, "error"));

        let summary = service.summary("today");
        assert_eq!(summary.total_calls, 4);
        assert_eq!(summary.total_prompt_tokens, 330);
        assert_eq!(summary.total_completion_tokens, 140);
        assert_eq!(summary.total_tokens, 470);
        assert_eq!(summary.by_call_type.len(), 2);
        assert_eq!(summary.by_call_type[0].call_type, "agent");
        assert_eq!(summary.by_call_type[0].calls, 3);
        assert_eq!(summary.by_model.len(), 2);
        assert_eq!(summary.by_model[0].model, "deepseek-flash");
        assert_eq!(summary.by_model[0].calls, 3);
        assert_eq!(summary.by_model[0].max_total_tokens, 280);
    }

    #[test]
    fn recent_calls_are_returned_newest_first_with_limit() {
        let service = service();
        service.record(&event("deepseek-flash", "analysis", 10, 5, "ok"));
        service.record(&event("deepseek-flash", "analysis", 20, 10, "ok"));
        service.record(&event("deepseek-flash", "analysis", 30, 15, "ok"));
        let dashboard = service.dashboard("month", 2);
        assert_eq!(dashboard.recent_calls.len(), 2);
        assert_eq!(dashboard.recent_calls[0].total_tokens, 45);
        assert_eq!(dashboard.recent_calls[1].total_tokens, 30);
        assert_eq!(dashboard.summary.total_calls, 3);
    }

    #[test]
    fn record_event_stores_utc_rfc3339() {
        let service = service();
        service.record(&event("deepseek-flash", "analysis", 10, 5, "ok"));
        let recent = service.recent("today", 10);
        assert_eq!(recent.len(), 1);
        let called_at = &recent[0].called_at;
        assert!(called_at.ends_with('Z'), "expected UTC Z timestamp, got {called_at}");
        let parsed = DateTime::parse_from_rfc3339(called_at).expect("valid RFC3339");
        assert_eq!(parsed.offset().local_minus_utc(), 0);
        assert!(Utc::now().signed_duration_since(parsed.with_timezone(&Utc)).num_seconds().abs() < 60);
    }

    #[test]
    fn recent_calls_normalize_legacy_naive_local_rows() {
        let database = Arc::new(Database::in_memory().unwrap());
        database.migrate().unwrap();
        let service = UsageService::new(database.clone());
        let conn = database.connection().unwrap();
        conn.execute(
            "INSERT INTO llm_usage (call_type, model, provider, prompt_tokens, completion_tokens, total_tokens, latency_ms, status, called_at) \
             VALUES ('analysis', 'deepseek-flash', 'deepseek', 1, 1, 2, 10, 'ok', '2026-12-31 13:22:43')",
            [],
        )
        .unwrap();
        drop(conn);
        let recent = service.recent("all", 10);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].called_at, "2026-12-31T05:22:43Z");
        let local: DateTime<FixedOffset> = DateTime::parse_from_rfc3339(&recent[0].called_at)
            .unwrap()
            .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap());
        assert_eq!(local.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-12-31 13:22:43");
    }

    #[test]
    fn unknown_period_falls_back_to_month() {
        let service = service();
        let summary = service.summary("bogus");
        assert_eq!(summary.period, "month");
    }
}
