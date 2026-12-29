//! SQLite-backed orchestration for backtest runs, result queries and summaries.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use dsa_service_storage::StorageError;

use crate::engine::{
    BacktestEngine, EvaluationConfig, EvaluationResult, QuantRow, Summary, OVERALL_SENTINEL_CODE,
};

pub type Result<T> = std::result::Result<T, BacktestError>;

#[derive(Debug, thiserror::Error)]
pub enum BacktestError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("storage error: {0}")]
    Storage(String),
}

impl From<StorageError> for BacktestError {
    fn from(value: StorageError) -> Self {
        Self::Storage(value.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRequest {
    pub code: Option<String>,
    pub force: bool,
    pub eval_window_days: Option<i64>,
    pub min_age_days: Option<i64>,
    pub analysis_date_from: Option<NaiveDate>,
    pub analysis_date_to: Option<NaiveDate>,
    pub limit: i64,
    pub engine_version: Option<String>,
    pub neutral_band_pct: Option<f64>,
}

impl Default for RunRequest {
    fn default() -> Self {
        Self {
            code: None,
            force: false,
            eval_window_days: None,
            min_age_days: None,
            analysis_date_from: None,
            analysis_date_to: None,
            limit: 200,
            engine_version: None,
            neutral_band_pct: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunStats {
    pub processed: u64,
    pub saved: u64,
    pub completed: u64,
    pub insufficient: u64,
    pub errors: u64,
    pub applied_eval_window_days: i64,
    pub message: Option<String>,
    pub diagnostics: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultItem {
    pub analysis_history_id: i64,
    pub analysis_query_id: Option<String>,
    pub analysis_created_at: Option<String>,
    pub code: String,
    pub stock_name: Option<String>,
    pub analysis_date: Option<String>,
    pub eval_window_days: i64,
    pub engine_version: String,
    pub eval_status: String,
    pub evaluated_at: Option<String>,
    pub operation_advice: Option<String>,
    pub position_recommendation: Option<String>,
    pub start_price: Option<f64>,
    pub end_close: Option<f64>,
    pub max_high: Option<f64>,
    pub min_low: Option<f64>,
    pub stock_return_pct: Option<f64>,
    pub actual_return_pct: Option<f64>,
    pub actual_movement: Option<String>,
    pub direction_expected: Option<String>,
    pub direction_correct: Option<bool>,
    pub outcome: Option<String>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub hit_stop_loss: Option<bool>,
    pub hit_take_profit: Option<bool>,
    pub first_hit: Option<String>,
    pub first_hit_date: Option<String>,
    pub first_hit_trading_days: Option<i64>,
    pub simulated_entry_price: Option<f64>,
    pub simulated_exit_price: Option<f64>,
    pub simulated_exit_reason: Option<String>,
    pub simulated_return_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultsPage {
    pub total: u64,
    pub page: i64,
    pub limit: i64,
    pub items: Vec<ResultItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ResultFilter {
    pub code: Option<String>,
    pub eval_window_days: Option<i64>,
    pub analysis_date_from: Option<NaiveDate>,
    pub analysis_date_to: Option<NaiveDate>,
    pub page: i64,
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Performance {
    #[serde(flatten)]
    pub summary: Summary,
    pub computed_at: Option<String>,
}

struct Candidate {
    id: i64,
    code: String,
    advice: Option<String>,
    stop_loss: Option<f64>,
    take_profit: Option<f64>,
    snapshot: Option<String>,
    created_at: Option<String>,
}

#[derive(Clone)]
pub struct BacktestService {
    pub db: Arc<dsa_service_storage::Database>,
}

impl BacktestService {
    pub fn new(db: Arc<dsa_service_storage::Database>) -> Self {
        Self { db }
    }

    pub fn run(&self, request: &RunRequest) -> Result<RunStats> {
        if let (Some(from), Some(to)) = (request.analysis_date_from, request.analysis_date_to) {
            if from > to {
                return Err(BacktestError::Invalid(
                    "analysis_date_from cannot be after analysis_date_to".into(),
                ));
            }
        }
        let eval_window_days = request.eval_window_days.unwrap_or(10);
        if !(1..=120).contains(&eval_window_days) {
            return Err(BacktestError::Invalid(
                "eval_window_days must be between 1 and 120".into(),
            ));
        }
        let min_age_days = request.min_age_days.unwrap_or(14);
        if !(0..=365).contains(&min_age_days) {
            return Err(BacktestError::Invalid(
                "min_age_days must be between 0 and 365".into(),
            ));
        }
        if !(1..=2000).contains(&request.limit) {
            return Err(BacktestError::Invalid(
                "limit must be between 1 and 2000".into(),
            ));
        }
        let engine_version = request.engine_version.clone().unwrap_or_else(|| "v1.2".into());
        let neutral_band_pct = request.neutral_band_pct.unwrap_or(2.0);
        if !neutral_band_pct.is_finite() || neutral_band_pct < 0.0 {
            return Err(BacktestError::Invalid(
                "neutral_band_pct must be a non-negative number".into(),
            ));
        }
        let config = EvaluationConfig {
            eval_window_days,
            neutral_band_pct,
            engine_version: engine_version.clone(),
        };
        let today = Utc::now().date_naive();
        let conn = self.db.connection().map_err(|_| {
            BacktestError::Invalid("storage connection unavailable".into())
        })?;

        let mut stats = RunStats {
            processed: 0,
            saved: 0,
            completed: 0,
            insufficient: 0,
            errors: 0,
            applied_eval_window_days: eval_window_days,
            message: None,
            diagnostics: BTreeMap::new(),
        };
        let mut touched: Vec<String> = Vec::new();
        let now = Utc::now().naive_utc();
        {
            let mut sql = String::from(
                "SELECT a.id, a.code, a.operation_advice, a.stop_loss, a.take_profit, \
                 a.context_snapshot, a.created_at FROM analysis_history a WHERE 1=1",
            );
            if !request.force {
                sql.push_str(
                    " AND NOT EXISTS (SELECT 1 FROM backtest_results r \
                       WHERE r.analysis_history_id = a.id AND r.eval_window_days = ?1 \
                       AND r.engine_version = ?2)",
                );
            }
            let mut values: Vec<rusqlite::types::Value> = vec![
                eval_window_days.into(),
                engine_version.clone().into(),
            ];
            if let Some(code) = request.code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                values.push(format!("%{code}%").into());
                sql.push_str(&format!(" AND a.code LIKE ?{}", values.len()));
            }
            if let Some(from) = request.analysis_date_from {
                values.push(from.to_string().into());
                sql.push_str(&format!(" AND substr(a.created_at, 1, 10) >= ?{}", values.len()));
            }
            if let Some(to) = request.analysis_date_to {
                values.push(to.to_string().into());
                sql.push_str(&format!(" AND substr(a.created_at, 1, 10) <= ?{}", values.len()));
            }
            values.push(request.limit.into());
            sql.push_str(&format!(" ORDER BY a.created_at ASC, a.id ASC LIMIT ?{}", values.len()));
            let candidates: Vec<Candidate> = {
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
                    Ok(Candidate {
                        id: row.get(0)?,
                        code: row.get(1)?,
                        advice: row.get(2)?,
                        stop_loss: row.get(3)?,
                        take_profit: row.get(4)?,
                        snapshot: row.get(5)?,
                        created_at: row.get(6)?,
                    })
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for candidate in candidates {
                let analysis_date = resolve_analysis_date(candidate.snapshot.as_deref(), candidate.created_at.as_deref());
                let Some(analysis_date) = analysis_date else {
                    stats.processed += 1;
                    stats.errors += 1;
                    continue;
                };
                if min_age_days > 0 && (today - analysis_date).num_days() < min_age_days {
                    continue;
                }
                stats.processed += 1;
                let existing: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM backtest_results WHERE analysis_history_id=?1 AND eval_window_days=?2 AND engine_version=?3",
                        params![candidate.id, eval_window_days, engine_version],
                        |row| row.get(0),
                    )
                    .optional()?;
                if existing.is_some() && !request.force {
                    continue;
                }
                let bars = load_forward_bars(&conn, &candidate.code, analysis_date, eval_window_days as usize)?;
                let Some((start_price, forward_bars)) = bars else {
                    stats.insufficient += 1;
                    insert_result(&conn, &candidate, analysis_date, &config, None, now)?;
                    stats.saved += 1;
                    continue;
                };
                let evaluation = BacktestEngine::evaluate_single(
                    candidate.advice.as_deref(),
                    analysis_date,
                    start_price,
                    &forward_bars,
                    candidate.stop_loss,
                    candidate.take_profit,
                    &config,
                )
                .map_err(BacktestError::Invalid)?;
                match evaluation.eval_status.as_str() {
                    "completed" => stats.completed += 1,
                    "insufficient_data" => stats.insufficient += 1,
                    _ => stats.errors += 1,
                }
                insert_result(&conn, &candidate, analysis_date, &config, Some(&evaluation), now)?;
                stats.saved += 1;
                if let Some(code) = normalize_code(&candidate.code) {
                    if !touched.contains(&code) {
                        touched.push(code);
                    }
                }
            }
        }
        drop(conn);
        for code in &touched {
            self.recompute_summary("stock", Some(code), eval_window_days, &engine_version)?;
        }
        self.recompute_summary("overall", Some(OVERALL_SENTINEL_CODE), eval_window_days, &engine_version)?;
        if stats.processed == 0 {
            stats.message = Some("no eligible analysis history records".into());
        }
        Ok(stats)
    }

    pub fn results(&self, filter: &ResultFilter) -> Result<ResultsPage> {
        if let (Some(from), Some(to)) = (filter.analysis_date_from, filter.analysis_date_to) {
            if from > to {
                return Err(BacktestError::Invalid(
                    "analysis_date_from cannot be after analysis_date_to".into(),
                ));
            }
        }
        let page = filter.page.max(1);
        let limit = if filter.limit == 0 { 20 } else { filter.limit.clamp(1, 200) };
        let conn = self.db.connection()?;
        let mut where_sql = String::from(" WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(code) = filter.code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            values.push(code.to_string().into());
            where_sql.push_str(&format!(" AND code = ?{}", values.len()));
        }
        if let Some(days) = filter.eval_window_days {
            values.push(days.into());
            where_sql.push_str(&format!(" AND eval_window_days = ?{}", values.len()));
        }
        if let Some(from) = filter.analysis_date_from {
            values.push(from.to_string().into());
            where_sql.push_str(&format!(" AND analysis_date >= ?{}", values.len()));
        }
        if let Some(to) = filter.analysis_date_to {
            values.push(to.to_string().into());
            where_sql.push_str(&format!(" AND analysis_date <= ?{}", values.len()));
        }
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM backtest_results{where_sql}"),
            rusqlite::params_from_iter(values.iter()),
            |row| row.get(0),
        )?;
        let offset = (page - 1) * limit;
        values.push(limit.into());
        let limit_idx = values.len();
        values.push(offset.into());
        let sql = format!(
            "SELECT id, analysis_history_id, code, analysis_date, eval_window_days, engine_version, \
             eval_status, evaluated_at, operation_advice, position_recommendation, start_price, \
             end_close, max_high, min_low, stock_return_pct, direction_expected, direction_correct, \
             outcome, stop_loss, take_profit, hit_stop_loss, hit_take_profit, first_hit, \
             first_hit_date, first_hit_trading_days, simulated_entry_price, simulated_exit_price, \
             simulated_exit_reason, simulated_return_pct \
             FROM backtest_results{where_sql} ORDER BY analysis_date DESC, id DESC LIMIT ?{limit_idx} OFFSET ?{}",
            values.len()
        );
        let mut stmt = conn.prepare(&sql)?;
        let items = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                let stock_return_pct: Option<f64> = row.get(14)?;
                Ok(ResultItem {
                    analysis_history_id: row.get(1)?,
                    analysis_query_id: None,
                    analysis_created_at: None,
                    code: row.get(2)?,
                    stock_name: None,
                    analysis_date: row.get(3)?,
                    eval_window_days: row.get(4)?,
                    engine_version: row.get(5)?,
                    eval_status: row.get(6)?,
                    evaluated_at: row.get(7)?,
                    operation_advice: row.get(8)?,
                    position_recommendation: row.get(9)?,
                    start_price: row.get(10)?,
                    end_close: row.get(11)?,
                    max_high: row.get(12)?,
                    min_low: row.get(13)?,
                    stock_return_pct,
                    actual_return_pct: stock_return_pct,
                    actual_movement: stock_return_pct.map(actual_movement),
                    direction_expected: row.get(15)?,
                    direction_correct: row.get::<_, Option<i64>>(16)?.map(|v| v != 0),
                    outcome: row.get(17)?,
                    stop_loss: row.get(18)?,
                    take_profit: row.get(19)?,
                    hit_stop_loss: row.get::<_, Option<i64>>(20)?.map(|v| v != 0),
                    hit_take_profit: row.get::<_, Option<i64>>(21)?.map(|v| v != 0),
                    first_hit: row.get(22)?,
                    first_hit_date: row.get(23)?,
                    first_hit_trading_days: row.get(24)?,
                    simulated_entry_price: row.get(25)?,
                    simulated_exit_price: row.get(26)?,
                    simulated_exit_reason: row.get(27)?,
                    simulated_return_pct: row.get(28)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ResultsPage {
            total: total as u64,
            page,
            limit,
            items,
        })
    }

    pub fn best_effort_summary(
        &self,
        scope: &str,
        code: Option<&str>,
        eval_window_days: Option<i64>,
        engine_version: Option<&str>,
    ) -> Result<Option<Performance>> {
        let days = eval_window_days.unwrap_or(10);
        let version = engine_version.unwrap_or("v1.2");
        let rows = self.load_rows(scope, code, days, version)?;
        if rows.is_empty() && scope == "stock" {
            return Ok(None);
        }
        let mut summary = BacktestEngine::compute_summary(
            &rows,
            scope,
            if scope == "overall" { Some(OVERALL_SENTINEL_CODE) } else { code },
            days,
            version,
        );
        if scope == "overall" {
            summary.code = None;
        }
        Ok(Some(Performance {
            summary,
            computed_at: Some(Utc::now().naive_utc().to_string()),
        }))
    }

    fn load_rows(&self, scope: &str, code: Option<&str>, days: i64, version: &str) -> Result<Vec<QuantRow>> {
        let conn = self.db.connection()?;
        let sql = "SELECT eval_status, position_recommendation, outcome, direction_correct, \
                   stock_return_pct, simulated_return_pct, hit_stop_loss, hit_take_profit, \
                   first_hit, first_hit_trading_days, operation_advice, simulated_exit_reason, \
                   analysis_date, analysis_history_id, code FROM backtest_results \
                   WHERE eval_window_days = ?1 AND engine_version = ?2";
        let map = |row: &rusqlite::Row<'_>| -> rusqlite::Result<QuantRow> {
            Ok(QuantRow {
                eval_status: row.get(0)?,
                position_recommendation: row.get(1)?,
                outcome: row.get(2)?,
                direction_correct: row.get::<_, Option<i64>>(3)?.map(|v| v != 0),
                stock_return_pct: row.get(4)?,
                simulated_return_pct: row.get(5)?,
                hit_stop_loss: row.get::<_, Option<i64>>(6)?.map(|v| v != 0),
                hit_take_profit: row.get::<_, Option<i64>>(7)?.map(|v| v != 0),
                first_hit: row.get(8)?,
                first_hit_trading_days: row.get(9)?,
                operation_advice: row.get(10)?,
                simulated_exit_reason: row.get(11)?,
                analysis_date: row.get::<_, Option<String>>(12)?.and_then(|v| BacktestEngine::parse_analysis_date(&v)),
                analysis_history_id: row.get(13)?,
                code: row.get(14)?,
            })
        };
        if scope == "stock" {
            if let Some(code) = code {
                let mut stmt = conn.prepare(&format!("{sql} AND code = ?3"))?;
                let rows = stmt.query_map(params![days, version, code], map)?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            } else {
                Ok(Vec::new())
            }
        } else {
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(params![days, version], map)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        }
    }

    fn recompute_summary(&self, scope: &str, code: Option<&str>, days: i64, version: &str) -> Result<()> {
        let rows = self.load_rows(scope, code, days, version)?;
        let summary = BacktestEngine::compute_summary(
            &rows,
            scope,
            if scope == "overall" { Some(OVERALL_SENTINEL_CODE) } else { code },
            days,
            version,
        );
        let conn = self.db.connection()?;
        let breakdown = serde_json::to_string(&summary.advice_breakdown).unwrap_or_else(|_| "{}".into());
        let diagnostics = serde_json::to_string(&summary.diagnostics).unwrap_or_else(|_| "{}".into());
        conn.execute(
            "INSERT INTO backtest_summaries (\
               scope, code, eval_window_days, engine_version, computed_at, total_evaluations, \
               completed_count, insufficient_count, long_count, cash_count, win_count, loss_count, \
               neutral_count, direction_accuracy_pct, win_rate_pct, neutral_rate_pct, \
               avg_stock_return_pct, avg_simulated_return_pct, stop_loss_trigger_rate, \
               take_profit_trigger_rate, ambiguous_rate, avg_days_to_first_hit, \
               advice_breakdown_json, diagnostics_json\
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24) \
             ON CONFLICT(scope, code, eval_window_days, engine_version) DO UPDATE SET \
               computed_at=excluded.computed_at, total_evaluations=excluded.total_evaluations, \
               completed_count=excluded.completed_count, insufficient_count=excluded.insufficient_count, \
               long_count=excluded.long_count, cash_count=excluded.cash_count, win_count=excluded.win_count, \
               loss_count=excluded.loss_count, neutral_count=excluded.neutral_count, \
               direction_accuracy_pct=excluded.direction_accuracy_pct, win_rate_pct=excluded.win_rate_pct, \
               neutral_rate_pct=excluded.neutral_rate_pct, avg_stock_return_pct=excluded.avg_stock_return_pct, \
               avg_simulated_return_pct=excluded.avg_simulated_return_pct, \
               stop_loss_trigger_rate=excluded.stop_loss_trigger_rate, \
               take_profit_trigger_rate=excluded.take_profit_trigger_rate, ambiguous_rate=excluded.ambiguous_rate, \
               avg_days_to_first_hit=excluded.avg_days_to_first_hit, \
               advice_breakdown_json=excluded.advice_breakdown_json, diagnostics_json=excluded.diagnostics_json",
            params![
                scope, code, days, version, Utc::now().naive_utc().to_string(),
                summary.total_evaluations as i64, summary.completed_count as i64,
                summary.insufficient_count as i64, summary.long_count as i64, summary.cash_count as i64,
                summary.win_count as i64, summary.loss_count as i64, summary.neutral_count as i64,
                summary.direction_accuracy_pct, summary.win_rate_pct, summary.neutral_rate_pct,
                summary.avg_stock_return_pct, summary.avg_simulated_return_pct,
                summary.stop_loss_trigger_rate, summary.take_profit_trigger_rate,
                summary.ambiguous_rate, summary.avg_days_to_first_hit, breakdown, diagnostics,
            ],
        )?;
        Ok(())
    }

    pub fn has_summary(&self, scope: &str, code: Option<&str>, days: i64, version: &str) -> Result<bool> {
        let conn = self.db.connection()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM backtest_summaries WHERE scope=?1 AND code=?2 AND eval_window_days=?3 AND engine_version=?4",
                params![scope, code, days, version],
                |row| row.get(0),
            )
            .optional()?;
        Ok(exists.is_some())
    }

    /// Reads the persisted summary if present, otherwise computes it from the
    /// current result rows.
    pub fn performance(
        &self,
        scope: &str,
        code: Option<&str>,
        eval_window_days: Option<i64>,
        engine_version: Option<&str>,
    ) -> Result<Option<Performance>> {
        let days = eval_window_days.unwrap_or(10);
        if !(1..=120).contains(&days) {
            return Err(BacktestError::Invalid(
                "eval_window_days must be between 1 and 120".into(),
            ));
        }
        let version = engine_version.unwrap_or("v1.2");
        let scoped_code = if scope == "overall" {
            Some(OVERALL_SENTINEL_CODE)
        } else {
            code
        };
        if scope == "stock" && scoped_code.is_none() {
            return Err(BacktestError::Invalid("stock code is required".into()));
        }
        let rows = self.load_rows(scope, if scope == "stock" { code } else { None }, days, version)?;
        if scope == "stock" && rows.is_empty() {
            return Ok(None);
        }
        let summary = BacktestEngine::compute_summary(
            &rows,
            scope,
            if scope == "overall" { Some(OVERALL_SENTINEL_CODE) } else { code },
            days,
            version,
        );
        Ok(Some(Performance {
            summary,
            computed_at: Some(Utc::now().naive_utc().to_string()),
        }))
    }
}

fn normalize_code(raw: &str) -> Option<String> {
    let code = raw
        .trim()
        .to_uppercase()
        .trim_start_matches("SH")
        .trim_start_matches("SZ")
        .trim_start_matches("BJ")
        .trim_end_matches(".SH")
        .trim_end_matches(".SZ")
        .trim_end_matches(".BJ")
        .to_owned();
    (!code.is_empty()).then_some(code)
}

fn resolve_analysis_date(snapshot: Option<&str>, created_at: Option<&str>) -> Option<NaiveDate> {
    if let Some(snapshot) = snapshot {
        if let Ok(value) = serde_json::from_str::<Value>(snapshot) {
            for pointer in [
                "/analysis_date",
                "/market_phase_summary/trade_date",
                "/meta/analysis_date",
                "/as_of",
            ] {
                if let Some(text) = value.pointer(pointer).and_then(Value::as_str) {
                    if let Some(date) = BacktestEngine::parse_analysis_date(text) {
                        return Some(date);
                    }
                }
            }
        }
    }
    created_at.and_then(BacktestEngine::parse_analysis_date)
}

fn load_forward_bars(
    conn: &rusqlite::Connection,
    code: &str,
    analysis_date: NaiveDate,
    eval_window_days: usize,
) -> Result<Option<(f64, Vec<crate::engine::DailyBar>)>> {
    let normalized = normalize_code(code).unwrap_or_else(|| code.to_owned());
    let mut stmt = conn.prepare(
        "SELECT date, open, high, low, close FROM stock_daily \
         WHERE code IN (?1, ?2, ?3, ?4) AND date >= ?5 AND close IS NOT NULL \
         ORDER BY date ASC LIMIT ?6",
    )?;
    let candidates = [
        normalized.clone(),
        format!("SH{normalized}"),
        format!("SZ{normalized}"),
        format!("{normalized}.SH"),
    ];
    let mut rows = stmt.query(rusqlite::params![
        candidates[0], candidates[1], candidates[2], candidates[3],
        analysis_date.to_string(), (eval_window_days + 1) as i64
    ])?;
    let mut bars = Vec::new();
    while let Some(row) = rows.next()? {
        let date: String = row.get(0)?;
        if let Some(date) = BacktestEngine::parse_analysis_date(&date) {
            bars.push(crate::engine::DailyBar {
                date,
                open: row.get(1)?,
                high: row.get(2)?,
                low: row.get(3)?,
                close: row.get(4)?,
            });
        }
    }
    if bars.is_empty() {
        return Ok(None);
    }
    let start_index = bars.iter().position(|bar| bar.date >= analysis_date).unwrap_or(0);
    let start_price = bars.get(start_index).and_then(|bar| bar.close);
    let forward = bars[start_index + 1..].to_vec();
    Ok(start_price.map(|price| (price, forward)))
}

fn insert_result(
    conn: &rusqlite::Connection,
    candidate: &Candidate,
    analysis_date: NaiveDate,
    config: &EvaluationConfig,
    evaluation: Option<&EvaluationResult>,
    now: chrono::NaiveDateTime,
) -> Result<()> {
    let bool_int = |b: Option<bool>| b.map(|v| if v { 1 } else { 0 });
    conn.execute(
        "INSERT INTO backtest_results (\
           analysis_history_id, code, analysis_date, eval_window_days, engine_version, \
           eval_status, evaluated_at, operation_advice, position_recommendation, \
           start_price, end_close, max_high, min_low, stock_return_pct, direction_expected, \
           direction_correct, outcome, stop_loss, take_profit, hit_stop_loss, hit_take_profit, \
           first_hit, first_hit_date, first_hit_trading_days, simulated_entry_price, \
           simulated_exit_price, simulated_exit_reason, simulated_return_pct\
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28) \
         ON CONFLICT(analysis_history_id, eval_window_days, engine_version) DO UPDATE SET \
           eval_status=excluded.eval_status, evaluated_at=excluded.evaluated_at",
        params![
            candidate.id, candidate.code, analysis_date.to_string(), config.eval_window_days,
            config.engine_version, evaluation.map(|e| e.eval_status.clone()).unwrap_or_else(|| "insufficient_data".into()),
            now.to_string(), candidate.advice, evaluation.and_then(|e| Some(e.position_recommendation.clone())),
            evaluation.and_then(|e| e.start_price), evaluation.and_then(|e| e.end_close),
            evaluation.and_then(|e| e.max_high), evaluation.and_then(|e| e.min_low),
            evaluation.and_then(|e| e.stock_return_pct), evaluation.and_then(|e| Some(e.direction_expected.clone())),
            bool_int(evaluation.and_then(|e| e.direction_correct)), evaluation.and_then(|e| e.outcome.clone()),
            evaluation.and_then(|e| e.stop_loss), evaluation.and_then(|e| e.take_profit),
            bool_int(evaluation.and_then(|e| e.hit_stop_loss)), bool_int(evaluation.and_then(|e| e.hit_take_profit)),
            evaluation.and_then(|e| e.first_hit.clone()), evaluation.and_then(|e| e.first_hit_date.map(|d| d.to_string())),
            evaluation.and_then(|e| e.first_hit_trading_days), evaluation.and_then(|e| e.simulated_entry_price),
            evaluation.and_then(|e| e.simulated_exit_price), evaluation.and_then(|e| e.simulated_exit_reason.clone()),
            evaluation.and_then(|e| e.simulated_return_pct),
        ],
    )?;
    Ok(())
}

fn actual_movement(value: f64) -> String {
    if value > 0.0 { "上涨".into() } else if value < 0.0 { "下跌".into() } else { "持平".into() }
}
