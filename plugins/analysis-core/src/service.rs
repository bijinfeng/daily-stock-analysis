//! Application service over the read-only history table and sentiment tables.

use crate::error::{AnalysisError, Result};
use crate::history;
use crate::diagnostics::build_run_diagnostic_summary;
use crate::report::{
    AnalysisReport, DailyHistoryListResponse, HistoryListResponse, HistoryRow,
    NewsIntelResponse, SignalChange, StockBarResponse, build_analysis_report, parse_json,
    render_markdown,
};
use crate::sentiment::{self, NarrativeFields, SentimentSnapshot, StoredSnapshot, Trend};
use dsa_service_storage::Database;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct AnalysisService {
    database: Arc<Database>,
}

impl AnalysisService {
    pub fn new(database: Arc<Database>) -> Self {
        Self { database }
    }

    pub fn database(&self) -> &Arc<Database> {
        &self.database
    }

    pub fn connection(&self) -> Result<std::sync::MutexGuard<'_, rusqlite::Connection>> {
        self.conn()
    }

    fn conn(&self) -> Result<std::sync::MutexGuard<'_, rusqlite::Connection>> {
        self.database
            .connection()
            .map_err(|e| AnalysisError::Database(e.to_string()))
    }

    pub fn list_history(
        &self,
        stock_code: Option<&str>,
        report_type: Option<&str>,
        start_date: Option<&str>,
        end_date: Option<&str>,
        page: i64,
        limit: i64,
    ) -> Result<HistoryListResponse> {
        history::list_history(
            &*self.conn()?,
            stock_code,
            report_type,
            start_date,
            end_date,
            page,
            limit,
        )
    }

    pub fn find_history(&self, id_or_query: &str) -> Result<Option<HistoryRow>> {
        history::find_history(&*self.conn()?, id_or_query)
    }

    pub fn detail(&self, id_or_query: &str) -> Result<Option<AnalysisReport>> {
        Ok(self
            .find_history(id_or_query)?
            .map(|row| report_from_row(&row)))
    }

    pub fn markdown(&self, id_or_query: &str) -> Result<Option<String>> {
        Ok(self
            .detail(id_or_query)?
            .map(|report| render_markdown(&report)))
    }

    pub fn signal_changes(
        &self,
        code: &str,
        limit: usize,
        exclude: Option<&str>,
        language: Option<&str>,
    ) -> Result<Vec<SignalChange>> {
        history::signal_changes(&*self.conn()?, code, limit, exclude, language)
    }

    pub fn signal_changes_batch(
        &self,
        codes: &[String],
        limit: usize,
        excludes: &BTreeMap<String, String>,
        language: Option<&str>,
    ) -> Result<BTreeMap<String, Vec<SignalChange>>> {
        history::signal_changes_batch(&*self.conn()?, codes, limit, excludes, language)
    }

    pub fn latest_rows(&self, limit: i64) -> Result<Vec<HistoryRow>> {
        history::latest_rows(&*self.conn()?, limit)
    }

    pub fn daily_history(
        &self,
        date: Option<&str>,
        language: Option<&str>,
        page: i64,
        limit: i64,
    ) -> Result<DailyHistoryListResponse> {
        history::daily_history(&*self.conn()?, date, language, page, limit)
    }

    pub fn stock_bar(
        &self,
        start_date: Option<&str>,
        end_date: Option<&str>,
        limit: i64,
    ) -> Result<StockBarResponse> {
        history::stock_bar(&*self.conn()?, start_date, end_date, limit)
    }

    pub fn history_news(&self, id_or_query: &str, limit: i64) -> Result<Option<NewsIntelResponse>> {
        history::history_news(&*self.conn()?, id_or_query, limit)
    }

    pub fn diagnostics(&self, id_or_query: &str) -> Result<Option<Value>> {
        let Some(row) = self.find_history(id_or_query)? else {
            return Ok(None);
        };
        let raw = parse_json(row.raw_result.as_deref());
        let ctx = parse_json(row.context_snapshot.as_deref());
        Ok(Some(build_run_diagnostic_summary(
            (!ctx.is_null()).then_some(&ctx),
            (!raw.is_null()).then_some(&raw),
            Some(true),
            row.query_id.as_deref(),
            Some(&row.code),
        )))
    }

    pub fn compute_snapshot(
        &self,
        trade_date: &str,
        previous_date: &str,
        pools: sentiment::PoolSnapshot,
    ) -> Result<SentimentSnapshot> {
        let trade = parse_date(trade_date)?;
        let previous = parse_date(previous_date)?;
        if previous >= trade {
            return Err(AnalysisError::Validation(
                "previous_date must be before trade_date".into(),
            ));
        }
        sentiment::compute_snapshot(trade, previous, pools)
    }

    pub fn store_snapshot(
        &self,
        trade_date: &str,
        previous_date: &str,
        pools: sentiment::PoolSnapshot,
    ) -> Result<Value> {
        // Existing rows win: upstream `generate_snapshot` returns the stored
        // read-normalized quality without recomputing provider inputs.
        let mut conn = self.conn()?;
        if let Some(existing) = sentiment::load_snapshot(&conn, trade_date)? {
            return Ok(json!({
                "trade_date": trade_date,
                "action": "unchanged",
                "quality_status": existing.quality_status,
            }));
        }
        let snapshot = self.compute_snapshot(trade_date, previous_date, pools)?;
        let inserted = sentiment::save_snapshot(&mut conn, trade_date, &snapshot)?;
        if !inserted {
            if let Some(existing) = sentiment::load_snapshot(&conn, trade_date)? {
                return Ok(json!({
                    "trade_date": trade_date,
                    "action": "unchanged",
                    "quality_status": existing.quality_status,
                }));
            }
        }
        Ok(json!({
            "trade_date": trade_date,
            "action": "inserted",
            "quality_status": snapshot.quality_status,
        }))
    }

    pub fn list_snapshots(&self, end_date: &str, limit: usize) -> Result<Vec<StoredSnapshot>> {
        sentiment::list_snapshots(&*self.conn()?, end_date, limit)
    }

    pub fn get_snapshot(&self, trade_date: &str) -> Result<Option<StoredSnapshot>> {
        sentiment::load_snapshot(&*self.conn()?, trade_date)
    }

    pub fn store_narrative(
        &self,
        trade_date: &str,
        fields: &NarrativeFields,
        model: Option<&str>,
    ) -> Result<Value> {
        if fields.analysis.is_none()
            && fields.next_day_watch.is_none()
            && fields.risk_notes.is_none()
        {
            return Err(AnalysisError::Validation(
                "narrative must contain at least one valid narrative field".into(),
            ));
        }
        let mut conn = self.conn()?;
        let definition_version = match sentiment::load_snapshot(&conn, trade_date)? {
            Some(snapshot) => snapshot.definition_version,
            None => {
                return Err(AnalysisError::NotFound(format!(
                    "No sentiment snapshot stored for {trade_date}"
                )));
            }
        };
        let action = sentiment::save_narrative(
            &mut conn,
            trade_date,
            fields,
            model,
            Some(&definition_version),
        )?;
        Ok(json!({"trade_date": trade_date, "action": action}))
    }

    pub fn trend(&self, end_date: &str, window: usize, sessions: &[String]) -> Result<Trend> {
        let snapshots = sentiment::list_snapshots(&*self.conn()?, end_date, 180)?;
        sentiment::build_trend(end_date, window, sessions, &snapshots)
    }
}

fn parse_date(value: &str) -> Result<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| AnalysisError::Validation(format!("invalid trade date: {value}")))
}

#[allow(dead_code)]
fn snapshot_metric(snapshot: &SentimentSnapshot) -> Value {
    snapshot.metrics.clone()
}

pub fn report_from_row(row: &HistoryRow) -> AnalysisReport {
    let raw = parse_json(row.raw_result.as_deref());
    let context = parse_json(row.context_snapshot.as_deref());
    let raw_object = raw.as_object();
    let payload = json!({
        "meta": {
            "id": row.id,
            "query_id": row.query_id,
            "stock_code": row.code,
            "stock_name": row.name,
            "report_type": row.report_type,
            "created_at": row.created_at,
            "model_used": raw_object.and_then(|v| v.get("model_used")),
            "report_language": raw_object.and_then(|v| v.get("report_language")),
        },
        "summary": {
            "analysis_summary": row.analysis_summary,
            "operation_advice": row.operation_advice,
            "trend_prediction": row.trend_prediction,
            "sentiment_score": row.sentiment_score,
        },
        "strategy": {
            "ideal_buy": row.ideal_buy,
            "secondary_buy": row.secondary_buy,
            "stop_loss": row.stop_loss,
            "take_profit": row.take_profit,
        },
        "details": {
            "news_content": row.news_content,
            "raw_result": if raw.is_null() { Value::Null } else { raw.clone() },
        },
    });
    build_analysis_report(
        &payload,
        row.query_id.as_deref().unwrap_or(""),
        &row.code,
        row.name.as_deref(),
        (!context.is_null()).then_some(&context),
        (!raw.is_null()).then_some(&raw),
        Some(row.id),
    )
}
