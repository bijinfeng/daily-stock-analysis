//! Signal-level forward outcome evaluation, statistics, review memory and
//! reassessment.

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};

use crate::models::*;
use crate::policy::*;
use crate::service::{
    normalize_action, normalize_enum, normalize_market, DECISION_SIGNAL_OUTCOME_ENGINE_VERSION,
    DEFAULT_STATS_STATUSES, MIN_PROFILE_CALIBRATION_SAMPLE_SIZE, NEUTRAL_BAND_PCT,
    RETRYABLE_UNABLE_REASONS, REVIEW_COMMON_MISS_REASONS_LIMIT, REVIEW_DOWNGRADE_HIT_RATE_PCT,
    REVIEW_MAX_UNABLE_RATE_PCT, REVIEW_UPGRADE_HIT_RATE_PCT, SUPPORTED_OUTCOME_HORIZONS,
};
use dsa_service_storage::Database;
use std::sync::Arc;

pub const MIN_REVIEW_SAMPLE_SIZE: i64 = 10;

pub struct OutcomeService {
    db: Arc<Database>,
}

#[derive(Debug, Clone)]
struct SignalRow {
    id: i64,
    stock_code: String,
    market: String,
    action: String,
    horizon: Option<String>,
    market_phase: Option<String>,
    source_type: String,
    source_agent: Option<String>,
    plan_quality: String,
    created_at: Option<String>,
    metadata_json: Option<String>,
    data_quality_summary_json: Option<String>,
}

#[derive(Debug, Clone)]
struct OutcomeRow {
    id: i64,
    signal_id: i64,
    horizon: String,
    engine_version: String,
    eval_status: String,
    outcome: Option<String>,
    direction_expected: Option<String>,
    direction_correct: Option<bool>,
    unable_reason: Option<String>,
    anchor_date: Option<String>,
    eval_window_days: Option<i64>,
    start_price: Option<f64>,
    end_close: Option<f64>,
    max_high: Option<f64>,
    min_low: Option<f64>,
    stock_return_pct: Option<f64>,
    action: Option<String>,
    market: Option<String>,
    market_phase: Option<String>,
    source_type: Option<String>,
    source_agent: Option<String>,
    plan_quality: Option<String>,
    data_quality_level: Option<String>,
    holding_state: String,
    created_at: Option<String>,
    updated_at: Option<String>,
    stock_code: String,
    decision_profile: Option<String>,
    metadata_json: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct Aggregate {
    total: i64,
    completed: i64,
    unable: i64,
    hit: i64,
    miss: i64,
    neutral: i64,
    hit_rate_pct: Option<f64>,
    avg_stock_return_pct: Option<f64>,
    unable_reasons: Vec<(String, i64)>,
}

impl OutcomeService {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    fn conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.db
            .connection()
            .map_err(|error| DecisionSignalError::Storage(error.to_string()))
    }

    // -----------------------------------------------------------------
    // Run outcomes
    // -----------------------------------------------------------------

    pub fn run_outcomes(&self, input: &OutcomeRunInput) -> Result<OutcomeRunResult> {
        let signal_id = match input.signal_id {
            Some(id) if id <= 0 => {
                return Err(DecisionSignalError::Validation("signal_id must be positive".into()))
            }
            other => other,
        };
        let market = normalize_market(input.market.as_deref())?;
        let action = match input.action.as_deref() {
            Some(raw) if !raw.is_empty() => Some(normalize_action(Some(raw))?),
            _ => None,
        };
        let source_type = normalize_enum(input.source_type.as_deref(), SOURCE_TYPES, "source_type")?;
        let status = normalize_enum(input.status.as_deref(), SIGNAL_STATUSES, "status")?;
        let horizons = normalize_horizons(input.horizons.as_deref())?;
        let limit = input.limit.clamp(1, 500);

        // Ensure lazy expiry is applied before selecting candidate signals.
        let now = now_utc();
        {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE decision_signals SET status = 'expired', updated_at = ?1 \
                 WHERE status = 'active' AND expires_at IS NOT NULL AND expires_at <= ?1",
                params![format_timestamp(now)],
            )?;
            tx.commit()?;
        }

        let mut statuses: Vec<String> = match status {
            Some(value) => vec![value],
            None if signal_id.is_some() => Vec::new(),
            None => DEFAULT_STATS_STATUSES.iter().map(|s| (*s).to_owned()).collect(),
        };
        if statuses.is_empty() {
            statuses = DEFAULT_STATS_STATUSES.iter().map(|s| (*s).to_owned()).collect();
        }

        let signals = if signal_id.is_some() {
            let conn = self.conn()?;
            let found = self
                .load_signal(&conn, signal_id.unwrap())?
                .into_iter()
                .collect::<Vec<_>>();
            if found.is_empty() {
                return Err(DecisionSignalError::NotFound(format!(
                    "Decision signal not found: {}",
                    signal_id.unwrap()
                )));
            }
            found
        } else {
            self.select_candidates(
                market.as_deref(),
                input.stock_code.as_deref(),
                action.as_deref(),
                source_type.as_deref(),
                &statuses,
                horizons.as_deref(),
                input.force,
                limit,
            )?
        };

        let mut items = Vec::new();
        let mut created_count = 0i64;
        let mut updated_count = 0i64;
        let mut skipped_count = 0i64;
        for signal in signals {
            for horizon in horizons_for_signal(&signal, horizons.as_deref()) {
                let existing = self.get_outcome(&signal, &horizon)?;
                if let Some(row) = &existing {
                    if !input.force && !should_recompute(row) {
                        skipped_count += 1;
                        items.push(to_outcome_item(row));
                        continue;
                    }
                }
                let (fields, created) = self.evaluate_and_upsert(&signal, &horizon)?;
                if created {
                    created_count += 1;
                } else {
                    updated_count += 1;
                }
                items.push(to_outcome_item(&fields));
            }
        }
        Ok(OutcomeRunResult {
            items,
            evaluated: created_count + updated_count,
            created: created_count,
            updated: updated_count,
            skipped: skipped_count,
            engine_version: DECISION_SIGNAL_OUTCOME_ENGINE_VERSION.to_owned(),
        })
    }

    fn select_candidates(
        &self,
        market: Option<&str>,
        stock_code: Option<&str>,
        action: Option<&str>,
        source_type: Option<&str>,
        statuses: &[String],
        requested_horizons: Option<&[String]>,
        force: bool,
        limit: i64,
    ) -> Result<Vec<SignalRow>> {
        let mut conditions: Vec<String> = vec![format!(
            "status IN ({})",
            vec!["?"; statuses.len()].join(",")
        )];
        let mut args: Vec<rusqlite::types::Value> = statuses.iter().cloned().map(Into::into).collect();
        if let Some(market) = market {
            conditions.push("market = ?".into());
            args.push(market.to_owned().into());
        }
        if let Some(code) = stock_code {
            let codes = stock_filter_codes(code, market);
            conditions.push(format!(
                "stock_code IN ({})",
                vec!["?"; codes.len()].join(",")
            ));
            for candidate in codes {
                args.push(candidate.into());
            }
        }
        if let Some(action) = action {
            conditions.push("action = ?".into());
            args.push(action.to_owned().into());
        }
        if let Some(source_type) = source_type {
            conditions.push("source_type = ?".into());
            args.push(source_type.to_owned().into());
        }
        let conn = self.conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT id, stock_code, market, action, horizon, market_phase, source_type, source_agent, \
             plan_quality, status, created_at, metadata_json, data_quality_summary_json \
             FROM decision_signals WHERE {} ORDER BY created_at DESC, id DESC",
            conditions.join(" AND ")
        ))?;
        let all: Vec<SignalRow> = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_signal_row)?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        drop(conn);

        if force {
            return Ok(all.into_iter().take(limit as usize).collect());
        }
        let mut selected = Vec::new();
        let mut retryable: Vec<(String, i64, SignalRow)> = Vec::new();
        let mut selected_ids = std::collections::HashSet::new();
        let conn = self.conn()?;
        for signal in all {
            if selected.len() as i64 >= limit {
                break;
            }
            let outcomes = self.outcomes_for_signal(&conn, signal.id)?;
            let horizons = horizons_for_signal(&signal, requested_horizons);
            let mut is_missing = false;
            let mut retry_times = Vec::new();
            for horizon in &horizons {
                match outcomes.iter().find(|row| &row.horizon == horizon) {
                    None => {
                        is_missing = true;
                        break;
                    }
                    Some(row) if should_recompute(row) => {
                        retry_times.push((
                            row.updated_at
                                .clone()
                                .or_else(|| row.created_at.clone())
                                .unwrap_or_default(),
                            row.id,
                        ));
                    }
                    _ => {}
                }
            }
            if is_missing {
                if selected_ids.insert(signal.id) {
                    selected.push(signal);
                }
            } else if let Some((time, _)) = retry_times.into_iter().min() {
                retryable.push((time, signal.id, signal));
            }
        }
        if (selected.len() as i64) < limit {
            retryable.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
            for (_, _, signal) in retryable {
                if selected_ids.insert(signal.id) {
                    selected.push(signal);
                }
                if selected.len() as i64 >= limit {
                    break;
                }
            }
        }
        Ok(selected)
    }

    fn outcomes_for_signal(&self, conn: &Connection, signal_id: i64) -> Result<Vec<OutcomeRow>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT o.id, o.signal_id, o.horizon, o.engine_version, o.eval_status, o.outcome, \
             o.direction_expected, o.direction_correct, o.unable_reason, o.anchor_date, \
             o.eval_window_days, o.start_price, o.end_close, o.max_high, o.min_low, \
             o.stock_return_pct, o.action, o.market, o.market_phase, o.source_type, o.source_agent, \
             o.plan_quality, o.data_quality_level, o.holding_state, o.created_at, o.updated_at, \
             s.stock_code, s.decision_profile, s.metadata_json \
             FROM decision_signal_outcomes o JOIN decision_signals s ON s.id = o.signal_id \
             WHERE o.signal_id = ?1 AND o.engine_version = ?2"
        ))?;
        let rows = stmt
            .query_map(
                params![signal_id, DECISION_SIGNAL_OUTCOME_ENGINE_VERSION],
                map_outcome_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    fn load_signal(&self, conn: &Connection, id: i64) -> Result<Option<SignalRow>> {
        Ok(conn
            .query_row(
                "SELECT id, stock_code, market, action, horizon, market_phase, source_type, source_agent, \
                 plan_quality, status, created_at, metadata_json, data_quality_summary_json \
                 FROM decision_signals WHERE id = ?1",
                params![id],
                map_signal_row,
            )
            .optional()?)
    }

    fn get_outcome(&self, signal: &SignalRow, horizon: &str) -> Result<Option<OutcomeRow>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT o.id, o.signal_id, o.horizon, o.engine_version, o.eval_status, o.outcome, \
             o.direction_expected, o.direction_correct, o.unable_reason, o.anchor_date, \
             o.eval_window_days, o.start_price, o.end_close, o.max_high, o.min_low, \
             o.stock_return_pct, o.action, o.market, o.market_phase, o.source_type, o.source_agent, \
             o.plan_quality, o.data_quality_level, o.holding_state, o.created_at, o.updated_at, \
             s.stock_code, s.decision_profile, s.metadata_json \
             FROM decision_signal_outcomes o JOIN decision_signals s ON s.id = o.signal_id \
             WHERE o.signal_id = ?1 AND o.horizon = ?2 AND o.engine_version = ?3",
        )?;
        Ok(stmt
            .query_row(
                params![
                    signal.id,
                    horizon,
                    DECISION_SIGNAL_OUTCOME_ENGINE_VERSION
                ],
                map_outcome_row,
            )
            .optional()?)
    }

    fn evaluate_and_upsert(&self, signal: &SignalRow, horizon: &str) -> Result<(OutcomeRow, bool)> {
        let mut eval = self.evaluate_signal_horizon(signal, horizon)?;
        let conn = self.conn()?;
        let existing_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM decision_signal_outcomes WHERE signal_id = ?1 AND horizon = ?2 AND engine_version = ?3",
                params![signal.id, horizon, DECISION_SIGNAL_OUTCOME_ENGINE_VERSION],
                |row| row.get(0),
            )
            .optional()?;
        let now = format_timestamp(now_utc());
        let created = existing_id.is_none();
        if let Some(id) = existing_id {
            conn.execute(
                "UPDATE decision_signal_outcomes SET eval_status = ?1, outcome = ?2, direction_expected = ?3, \
                 direction_correct = ?4, unable_reason = ?5, anchor_date = ?6, eval_window_days = ?7, \
                 start_price = ?8, end_close = ?9, max_high = ?10, min_low = ?11, stock_return_pct = ?12, \
                 action = ?13, market = ?14, market_phase = ?15, source_type = ?16, source_agent = ?17, \
                 plan_quality = ?18, data_quality_level = ?19, holding_state = ?20, updated_at = ?21 \
                 WHERE id = ?22",
                params![
                    eval.eval_status,
                    eval.outcome,
                    eval.direction_expected,
                    eval.direction_correct,
                    eval.unable_reason,
                    eval.anchor_date,
                    eval.eval_window_days,
                    eval.start_price,
                    eval.end_close,
                    eval.max_high,
                    eval.min_low,
                    eval.stock_return_pct,
                    eval.action,
                    eval.market,
                    eval.market_phase,
                    eval.source_type,
                    eval.source_agent,
                    eval.plan_quality,
                    eval.data_quality_level,
                    eval.holding_state,
                    now,
                    id,
                ],
            )?;
            eval.id = id;
        } else {
            conn.execute(
                "INSERT INTO decision_signal_outcomes(signal_id, horizon, engine_version, eval_status, outcome, \
                 direction_expected, direction_correct, unable_reason, anchor_date, eval_window_days, \
                 start_price, end_close, max_high, min_low, stock_return_pct, action, market, market_phase, \
                 source_type, source_agent, plan_quality, data_quality_level, holding_state, created_at, updated_at) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25)",
                params![
                    signal.id,
                    horizon,
                    DECISION_SIGNAL_OUTCOME_ENGINE_VERSION,
                    eval.eval_status,
                    eval.outcome,
                    eval.direction_expected,
                    eval.direction_correct,
                    eval.unable_reason,
                    eval.anchor_date,
                    eval.eval_window_days,
                    eval.start_price,
                    eval.end_close,
                    eval.max_high,
                    eval.min_low,
                    eval.stock_return_pct,
                    eval.action,
                    eval.market,
                    eval.market_phase,
                    eval.source_type,
                    eval.source_agent,
                    eval.plan_quality,
                    eval.data_quality_level,
                    eval.holding_state,
                    now,
                    now,
                ],
            )?;
            eval.id = conn.last_insert_rowid();
        }
        eval.created_at = Some(now.clone());
        eval.updated_at = Some(now);
        Ok((eval, created))
    }

    fn evaluate_signal_horizon(&self, signal: &SignalRow, horizon: &str) -> Result<OutcomeRow> {
        let data_quality = self.data_quality_level(signal);
        let holding_state = holding_state(signal.metadata_json.as_deref());
        let base = OutcomeRow {
            id: 0,
            signal_id: signal.id,
            horizon: horizon.to_owned(),
            engine_version: DECISION_SIGNAL_OUTCOME_ENGINE_VERSION.to_owned(),
            eval_status: "unable".into(),
            outcome: None,
            direction_expected: None,
            direction_correct: None,
            unable_reason: None,
            anchor_date: None,
            eval_window_days: None,
            start_price: None,
            end_close: None,
            max_high: None,
            min_low: None,
            stock_return_pct: None,
            action: Some(signal.action.clone()),
            market: Some(signal.market.clone()),
            market_phase: signal.market_phase.clone(),
            source_type: Some(signal.source_type.clone()),
            source_agent: signal.source_agent.clone(),
            plan_quality: Some(signal.plan_quality.clone()),
            data_quality_level: Some(data_quality),
            holding_state,
            created_at: None,
            updated_at: None,
            stock_code: signal.stock_code.clone(),
            decision_profile: None,
            metadata_json: signal.metadata_json.clone(),
        };

        let direction = direction_for_action(&signal.action);
        let Some(direction) = direction else {
            return Ok(unable_fields(base, "non_directional_action", None, None, None, None));
        };
        let Some(&(_, eval_days)) = SUPPORTED_OUTCOME_HORIZONS.iter().find(|(h, _)| *h == horizon)
        else {
            return Ok(unable_fields(
                base,
                "unsupported_horizon",
                Some(direction),
                None,
                None,
                None,
            ));
        };
        let Some(anchor_date) = anchor_date(signal) else {
            return Ok(unable_fields(
                base,
                "missing_anchor_date",
                Some(direction),
                None,
                None,
                None,
            ));
        };

        let conn = self.conn()?;
        let Some((start_price, forward)) = self.resolve_window(&conn, signal, &anchor_date, eval_days)?
        else {
            return Ok(unable_fields(
                base,
                "missing_anchor_price",
                Some(direction),
                Some(anchor_date),
                Some(eval_days),
                None,
            ));
        };
        let Some(start_price) = start_price.filter(|value| value.is_finite() && *value > 0.0) else {
            return Ok(unable_fields(
                base,
                "invalid_anchor_price",
                Some(direction),
                Some(anchor_date),
                Some(eval_days),
                start_price,
            ));
        };

        if (forward.len() as i64) < eval_days {
            return Ok(unable_fields(
                base,
                "insufficient_forward_bars",
                Some(direction),
                Some(anchor_date),
                Some(eval_days),
                Some(start_price),
            ));
        }
        let window = &forward[..eval_days as usize];
        let last = window.last().expect("non-empty window");
        let end_close = last.close;
        let max_high = window.iter().filter_map(|bar| bar.high).filter(|v| v.is_finite()).fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |a| a.max(v)))
        });
        let min_low = window.iter().filter_map(|bar| bar.low).filter(|v| v.is_finite()).fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |a| a.min(v)))
        });
        let Some(end_close) = end_close.filter(|value| value.is_finite()) else {
            let reason = if last.close.is_none() {
                "missing_end_close"
            } else {
                "invalid_end_close"
            };
            return Ok(unable_fields(
                base,
                reason,
                Some(direction),
                Some(anchor_date),
                Some(eval_days),
                Some(start_price),
            ));
        };
        // Keep a stable 4-decimal return so persisted outcomes are diffable
        // against the upstream golden fixtures (107/100 → 7.0, not 7.000000000000001).
        let stock_return_pct = round((end_close - start_price) / start_price * 100.0, 4);
        let (outcome, direction_correct) =
            classify_outcome(stock_return_pct, direction, NEUTRAL_BAND_PCT);
        Ok(OutcomeRow {
            eval_status: "completed".into(),
            outcome: Some(outcome.to_owned()),
            direction_expected: Some(direction.to_owned()),
            direction_correct,
            unable_reason: None,
            anchor_date: Some(anchor_date.to_string()),
            eval_window_days: Some(eval_days),
            start_price: Some(start_price),
            end_close: Some(end_close),
            max_high,
            min_low,
            stock_return_pct: Some(stock_return_pct),
            ..base
        })
    }

    fn resolve_window(
        &self,
        conn: &Connection,
        signal: &SignalRow,
        anchor: &NaiveDate,
        eval_days: i64,
    ) -> Result<Option<(Option<f64>, Vec<Bar>)>> {
        let candidates = code_candidates(&signal.market, &signal.stock_code);
        let mut best: Option<(bool, usize, usize, f64, Vec<Bar>)> = None;
        for (rank, code) in candidates.iter().enumerate() {
            let start: Option<f64> = conn
                .query_row(
                    "SELECT close FROM stock_daily WHERE code = ?1 AND date = ?2",
                    params![code, anchor.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            let Some(start_close) = start else { continue };
            let forward = self.forward_bars(conn, code, anchor, eval_days)?;
            let key = (
                forward.len() as i64 >= eval_days,
                forward.len(),
                usize::MAX - rank,
            );
            let replace = match &best {
                None => true,
                Some((best_complete, best_len, best_rank, _, _)) => {
                    key.0 && !*best_complete
                        || (key.0 == *best_complete
                            && (key.1 > *best_len || (key.1 == *best_len && key.2 > *best_rank)))
                }
            };
            if replace {
                best = Some((key.0, key.1, key.2, start_close, forward));
            }
        }
        Ok(best.map(|(_, _, _, start, forward)| (Some(start), forward)))
    }

    fn forward_bars(
        &self,
        conn: &Connection,
        code: &str,
        anchor: &NaiveDate,
        eval_days: i64,
    ) -> Result<Vec<Bar>> {
        let mut stmt = conn.prepare(
            "SELECT date, high, low, close FROM stock_daily \
             WHERE code = ?1 AND date > ?2 ORDER BY date ASC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(
                params![code, anchor.to_string(), eval_days],
                |row| {
                    let date: String = row.get(0)?;
                    Ok(Bar {
                        date,
                        high: row.get(1)?,
                        low: row.get(2)?,
                        close: row.get(3)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn data_quality_level(&self, signal: &SignalRow) -> String {
        if let Some(raw) = signal.data_quality_summary_json.as_deref() {
            if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
                if let Some(level) = explicit_quality_level(&parsed) {
                    return level.to_ascii_lowercase().chars().take(24).collect();
                }
            } else {
                return "unknown".into();
            }
        }
        if let Some(metadata) = signal
            .metadata_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        {
            if let Some(level) = metadata.get("data_quality_level") {
                let normalized = normalize_data_quality(level);
                return normalized.as_str().to_owned();
            }
        }
        "unknown".into()
    }

    // -----------------------------------------------------------------
    // List outcomes
    // -----------------------------------------------------------------

    pub fn list_outcomes(&self, filter: &OutcomeFilter) -> Result<OutcomePage> {
        let page = filter.page.max(1);
        let page_size = filter.page_size.clamp(1, 100);
        let horizon = normalize_enum(filter.horizon.as_deref(), HORIZONS, "horizon")?;
        let engine_version = filter
            .engine_version
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(DECISION_SIGNAL_OUTCOME_ENGINE_VERSION)
            .to_owned();
        let eval_status = normalize_enum(filter.eval_status.as_deref(), &["completed", "unable"], "eval_status")?;
        let outcome = normalize_enum(filter.outcome.as_deref(), &["hit", "miss", "neutral"], "outcome")?;

        let mut conditions = vec!["o.engine_version = ?".to_owned()];
        let mut args: Vec<rusqlite::types::Value> = vec![engine_version.into()];
        if let Some(signal_id) = filter.signal_id {
            if signal_id <= 0 {
                return Err(DecisionSignalError::Validation("signal_id must be positive".into()));
            }
            conditions.push("o.signal_id = ?".into());
            args.push(signal_id.into());
        }
        if let Some(horizon) = horizon {
            conditions.push("o.horizon = ?".into());
            args.push(horizon.into());
        }
        if let Some(eval_status) = eval_status {
            conditions.push("o.eval_status = ?".into());
            args.push(eval_status.into());
        }
        if let Some(outcome) = outcome {
            conditions.push("o.outcome = ?".into());
            args.push(outcome.into());
        }
        let where_clause = conditions.join(" AND ");
        let conn = self.conn()?;
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM decision_signal_outcomes o WHERE {where_clause}"),
            rusqlite::params_from_iter(args.iter()),
            |row| row.get(0),
        )?;
        let offset = (page - 1) * page_size;
        let mut page_args = args.clone();
        page_args.push(page_size.into());
        page_args.push(offset.into());
        let mut stmt = conn.prepare(&format!(
            "SELECT o.id, o.signal_id, o.horizon, o.engine_version, o.eval_status, o.outcome, \
             o.direction_expected, o.direction_correct, o.unable_reason, o.anchor_date, \
             o.eval_window_days, o.start_price, o.end_close, o.max_high, o.min_low, \
             o.stock_return_pct, o.action, o.market, o.market_phase, o.source_type, o.source_agent, \
             o.plan_quality, o.data_quality_level, o.holding_state, o.created_at, o.updated_at, \
             s.stock_code, s.decision_profile, s.metadata_json \
             FROM decision_signal_outcomes o JOIN decision_signals s ON s.id = o.signal_id \
             WHERE {where_clause} ORDER BY o.updated_at DESC, o.id DESC LIMIT ? OFFSET ?"
        ))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(page_args.iter()), map_outcome_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(OutcomePage {
            items: rows.iter().map(to_outcome_item).collect(),
            total,
            page,
            page_size,
        })
    }

    pub fn list_signal_outcomes(&self, signal_id: i64) -> Result<OutcomePage> {
        if signal_id <= 0 {
            return Err(DecisionSignalError::Validation("signal_id must be positive".into()));
        }
        {
            let conn = self.conn()?;
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT id FROM decision_signals WHERE id = ?1",
                    params![signal_id],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(DecisionSignalError::NotFound(format!(
                    "Decision signal not found: {signal_id}"
                )));
            }
        }
        self.list_outcomes(&OutcomeFilter {
            signal_id: Some(signal_id),
            page: 1,
            page_size: 100,
            ..Default::default()
        })
    }

    // -----------------------------------------------------------------
    // Stats
    // -----------------------------------------------------------------

    pub fn get_stats(&self, filter: &StatsFilter) -> Result<Value> {
        let engine_version = filter
            .engine_version
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(DECISION_SIGNAL_OUTCOME_ENGINE_VERSION)
            .to_owned();
        let horizons = normalize_horizons(filter.horizons.as_deref())?;
        let statuses = match &filter.statuses {
            Some(list) if !list.is_empty() => list
                .iter()
                .map(|item| normalize_enum(Some(item), SIGNAL_STATUSES, "status"))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .map(|value| value.unwrap_or_default())
                .collect::<Vec<_>>(),
            _ => DEFAULT_STATS_STATUSES.iter().map(|s| (*s).to_owned()).collect(),
        };

        let rows = self.stats_rows(&engine_version, horizons.as_deref(), &statuses, None)?;
        let dimensions: &[(&str, &str)] = &[
            ("action", "action"),
            ("market", "market"),
            ("market_phase", "market_phase"),
            ("source_type", "source_type"),
            ("source_agent", "source_agent"),
            ("plan_quality", "plan_quality"),
            ("data_quality_level", "data_quality_level"),
            ("holding_state", "holding_state"),
        ];
        let mut breakdowns = Map::new();
        for (name, _) in dimensions {
            breakdowns.insert((*name).to_owned(), Value::Array(self.breakdown(&rows, name)));
        }

        let aggregate = aggregate(&rows);
        let mut response = aggregate_to_json(&aggregate);
        response.insert("engine_version".into(), Value::String(engine_version));
        response.insert(
            "horizons".into(),
            match horizons {
                Some(list) => Value::Array(list.into_iter().map(Value::String).collect()),
                None => Value::Null,
            },
        );
        response.insert(
            "statuses".into(),
            Value::Array(statuses.into_iter().map(Value::String).collect()),
        );
        response.insert("breakdowns".into(), Value::Object(breakdowns));
        response.insert(
            "profile_calibration".into(),
            self.profile_calibration(&rows),
        );
        Ok(Value::Object(response))
    }

    fn stats_rows(
        &self,
        engine_version: &str,
        horizons: Option<&[String]>,
        statuses: &[String],
        stock_codes: Option<&[String]>,
    ) -> Result<Vec<OutcomeRow>> {
        let mut conditions: Vec<String> = vec!["o.engine_version = ?".to_owned()];
        let mut args: Vec<rusqlite::types::Value> = vec![engine_version.to_owned().into()];
        if let Some(horizons) = horizons {
            conditions.push(format!("o.horizon IN ({})", vec!["?"; horizons.len()].join(",")));
            for horizon in horizons {
                args.push(horizon.clone().into());
            }
        }
        if !statuses.is_empty() {
            conditions.push(format!("s.status IN ({})", vec!["?"; statuses.len()].join(",")));
            for status in statuses {
                args.push(status.clone().into());
            }
        }
        if let Some(codes) = stock_codes {
            conditions.push(format!("s.stock_code IN ({})", vec!["?"; codes.len()].join(",")));
            for code in codes {
                args.push(code.clone().into());
            }
        }
        let conn = self.conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT o.id, o.signal_id, o.horizon, o.engine_version, o.eval_status, o.outcome, \
             o.direction_expected, o.direction_correct, o.unable_reason, o.anchor_date, \
             o.eval_window_days, o.start_price, o.end_close, o.max_high, o.min_low, \
             o.stock_return_pct, o.action, o.market, o.market_phase, o.source_type, o.source_agent, \
             o.plan_quality, o.data_quality_level, o.holding_state, o.created_at, o.updated_at, \
             s.stock_code, s.decision_profile, s.metadata_json \
             FROM decision_signal_outcomes o JOIN decision_signals s ON s.id = o.signal_id \
             WHERE {}",
            conditions.join(" AND ")
        ))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_outcome_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn breakdown(&self, rows: &[OutcomeRow], dimension: &str) -> Vec<Value> {
        let mut groups: std::collections::BTreeMap<String, Vec<OutcomeRow>> =
            std::collections::BTreeMap::new();
        for row in rows {
            let value = dimension_value(row, dimension);
            groups.entry(value).or_default().push(row.clone());
        }
        let mut buckets: Vec<(String, Value)> = groups
            .into_iter()
            .map(|(value, bucket_rows)| {
                let aggregate = aggregate(&bucket_rows);
                let mut object = Map::new();
                object.insert("dimension".into(), Value::String(dimension.to_owned()));
                object.insert("value".into(), Value::String(value.clone()));
                object.extend(aggregate_to_json(&aggregate));
                (value, Value::Object(object))
            })
            .collect();
        buckets.sort_by(|a, b| {
            let total_a = a.1.get("total").and_then(Value::as_i64).unwrap_or(0);
            let total_b = b.1.get("total").and_then(Value::as_i64).unwrap_or(0);
            total_b.cmp(&total_a).then_with(|| a.0.cmp(&b.0))
        });
        buckets.into_iter().map(|(_, value)| value).collect()
    }

    fn profile_calibration(&self, rows: &[OutcomeRow]) -> Value {
        let definitions: &[(&str, &[&str])] = &[
            ("decision_profile", &["decision_profile"]),
            ("decision_profile_action", &["decision_profile", "action"]),
            ("decision_profile_horizon", &["decision_profile", "horizon"]),
            ("decision_profile_market_phase", &["decision_profile", "market_phase"]),
            ("decision_profile_data_quality_level", &["decision_profile", "data_quality_level"]),
            ("profile_source", &["profile_source"]),
        ];
        let mut breakdowns = Map::new();
        for (name, dimensions) in definitions {
            breakdowns.insert((*name).to_owned(), Value::Array(self.profile_breakdown(rows, dimensions)));
        }
        json!({
            "minimum_completed_sample_size": MIN_PROFILE_CALIBRATION_SAMPLE_SIZE,
            "breakdowns": breakdowns,
        })
    }

    fn profile_breakdown(&self, rows: &[OutcomeRow], dimensions: &[&str]) -> Vec<Value> {
        let mut groups: std::collections::BTreeMap<Vec<String>, Vec<OutcomeRow>> =
            std::collections::BTreeMap::new();
        for row in rows {
            let key: Vec<String> = dimensions
                .iter()
                .map(|dimension| profile_dimension_value(row, dimension))
                .collect();
            groups.entry(key).or_default().push(row.clone());
        }
        let mut buckets: Vec<(i64, Vec<String>, Value)> = groups
            .into_iter()
            .map(|(key, bucket_rows)| {
                let aggregate = aggregate(&bucket_rows);
                let sufficient = aggregate.completed >= MIN_PROFILE_CALIBRATION_SAMPLE_SIZE;
                let direction_denominator = aggregate.hit + aggregate.miss;
                let adverse: Vec<f64> = bucket_rows
                    .iter()
                    .filter_map(max_adverse_excursion_pct)
                    .collect();
                let mut dims = Map::new();
                for (name, value) in dimensions.iter().zip(key.iter()) {
                    dims.insert((*name).to_owned(), Value::String(value.clone()));
                }
                let mut object = Map::new();
                object.insert("dimensions".into(), Value::Object(dims));
                object.insert("total".into(), json!(aggregate.total));
                object.insert("completed".into(), json!(aggregate.completed));
                object.insert("unable".into(), json!(aggregate.unable));
                object.insert("hit".into(), json!(aggregate.hit));
                object.insert("miss".into(), json!(aggregate.miss));
                object.insert("neutral".into(), json!(aggregate.neutral));
                object.insert("sample_sufficient".into(), Value::Bool(sufficient));
                object.insert(
                    "hit_rate_pct".into(),
                    if sufficient { json!(aggregate.hit_rate_pct) } else { Value::Null },
                );
                object.insert(
                    "avg_stock_return_pct".into(),
                    if sufficient { json!(aggregate.avg_stock_return_pct) } else { Value::Null },
                );
                object.insert(
                    "miss_rate_pct".into(),
                    if sufficient && direction_denominator > 0 {
                        json!(round(aggregate.miss as f64 / direction_denominator as f64 * 100.0, 2))
                    } else {
                        Value::Null
                    },
                );
                object.insert(
                    "unable_rate_pct".into(),
                    if sufficient && aggregate.total > 0 {
                        json!(round(aggregate.unable as f64 / aggregate.total as f64 * 100.0, 2))
                    } else {
                        Value::Null
                    },
                );
                object.insert(
                    "max_adverse_excursion_pct".into(),
                    if sufficient {
                        match adverse.iter().cloned().fold(None, |acc: Option<f64>, v| {
                            Some(acc.map_or(v, |a| a.max(v)))
                        }) {
                            Some(value) => json!(round(value, 4)),
                            None => Value::Null,
                        }
                    } else {
                        Value::Null
                    },
                );
                (aggregate.total, key, Value::Object(object))
            })
            .collect();
        buckets.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        buckets.into_iter().map(|(_, _, value)| value).collect()
    }

    // -----------------------------------------------------------------
    // Stock review
    // -----------------------------------------------------------------

    pub fn get_stock_review(&self, stock_code: &str, horizon: Option<&str>) -> Result<Value> {
        let code = stock_code.trim();
        if code.is_empty() {
            return Err(DecisionSignalError::Validation("stock_code must not be empty".into()));
        }
        let horizon_norm = normalize_enum(horizon, SUPPORTED_OUTCOME_HORIZONS.iter().map(|(h, _)| *h).collect::<Vec<_>>().as_slice(), "horizon")?;
        let filter_codes = stock_filter_codes(code, None);
        let mut canonical_code = filter_codes.first().cloned().unwrap_or_else(|| code.to_owned());
        let horizons: Vec<String> = match horizon_norm {
            Some(value) => vec![value],
            None => {
                let mut all: Vec<String> = SUPPORTED_OUTCOME_HORIZONS
                    .iter()
                    .map(|(h, _)| (*h).to_owned())
                    .collect();
                all.sort();
                all
            }
        };
        let statuses: Vec<String> = DEFAULT_STATS_STATUSES
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let rows = self.stats_rows(
            DECISION_SIGNAL_OUTCOME_ENGINE_VERSION,
            Some(&horizons),
            &statuses,
            Some(&filter_codes),
        )?;
        if let Some(first_code) = rows.iter().find_map(|row| {
            if row.stock_code.is_empty() { None } else { Some(row.stock_code.clone()) }
        }) {
            canonical_code = first_code;
        }

        let aggregate = aggregate(&rows);
        let sample_size = aggregate.total;
        let completed = aggregate.completed;
        let unable = aggregate.unable;
        let unable_rate_pct = if sample_size > 0 {
            round(unable as f64 / sample_size as f64 * 100.0, 2)
        } else {
            0.0
        };
        let dominant_quality = dominant_quality_level(&rows);

        let (adjustment, notes) = if sample_size == 0 {
            ("observe", "no decision-signal outcome data for this stock yet".to_owned())
        } else if completed < MIN_REVIEW_SAMPLE_SIZE {
            (
                "observe",
                format!(
                    "insufficient sample: {completed} completed outcomes (< {MIN_REVIEW_SAMPLE_SIZE}); observation only"
                ),
            )
        } else if unable_rate_pct > REVIEW_MAX_UNABLE_RATE_PCT {
            (
                "observe",
                format!(
                    "high unable rate: {unable_rate_pct}% of outcomes could not be evaluated; observation only"
                ),
            )
        } else if matches!(dominant_quality.as_str(), "low" | "poor") {
            (
                "observe",
                format!("weak data quality (dominant level: {dominant_quality}); observation only"),
            )
        } else {
            let hit_rate = aggregate.hit_rate_pct;
            let adjustment = match hit_rate {
                Some(rate) if rate >= REVIEW_UPGRADE_HIT_RATE_PCT => "upgrade",
                Some(rate) if rate <= REVIEW_DOWNGRADE_HIT_RATE_PCT => "downgrade",
                _ => "neutral",
            };
            (
                adjustment,
                format!(
                    "{completed} completed outcomes, hit_rate={}%; observation only, not a trading signal",
                    hit_rate.map_or_else(|| "null".to_owned(), |r| r.to_string())
                ),
            )
        };

        Ok(json!({
            "stock_code": canonical_code,
            "scope": "stock",
            "sample_size": sample_size,
            "completed": completed,
            "hit_rate_pct": aggregate.hit_rate_pct,
            "avg_return_pct": aggregate.avg_stock_return_pct,
            "common_miss_reasons": self.common_miss_reasons(&rows, &aggregate)?,
            "confidence_adjustment": adjustment,
            "notes": notes,
        }))
    }

    fn common_miss_reasons(&self, rows: &[OutcomeRow], aggregate: &Aggregate) -> Result<Vec<String>> {
        let missed_ids: Vec<i64> = rows
            .iter()
            .filter(|row| row.eval_status == "completed" && row.outcome.as_deref() == Some("miss"))
            .map(|row| row.signal_id)
            .collect();
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        if !missed_ids.is_empty() {
            let conn = self.conn()?;
            for id in &missed_ids {
                let code: Option<String> = conn
                    .query_row(
                        "SELECT reason_code FROM decision_signal_feedback \
                         WHERE signal_id = ?1 AND feedback_value = 'not_useful' AND reason_code IS NOT NULL",
                        params![id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(code) = code.filter(|c| !c.is_empty()) {
                    let label = normalize_reason_label(&code);
                    *counts.entry(label).or_default() += 1;
                }
            }
        }
        if !counts.is_empty() {
            let mut pairs: Vec<(String, usize)> = counts.into_iter().collect();
            pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            return Ok(pairs
                .into_iter()
                .take(REVIEW_COMMON_MISS_REASONS_LIMIT)
                .map(|(code, _)| code)
                .collect());
        }
        let mut unable = aggregate.unable_reasons.clone();
        unable.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(unable
            .into_iter()
            .take(REVIEW_COMMON_MISS_REASONS_LIMIT)
            .map(|(reason, _)| normalize_reason_label(&reason))
            .collect())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Bar {
    #[allow(dead_code)]
    date: String,
    high: Option<f64>,
    low: Option<f64>,
    close: Option<f64>,
}

fn direction_for_action(action: &str) -> Option<&'static str> {
    match action {
        "buy" | "add" => Some("up"),
        "hold" => Some("not_down"),
        "reduce" | "sell" | "avoid" => Some("not_up"),
        _ => None,
    }
}

fn classify_outcome(stock_return_pct: f64, direction: &str, neutral_band_pct: f64) -> (&'static str, Option<bool>) {
    let band = neutral_band_pct.abs();
    let r = stock_return_pct;
    match direction {
        "up" => {
            if r >= band {
                ("hit", Some(true))
            } else if r <= -band {
                ("miss", Some(false))
            } else {
                ("neutral", None)
            }
        }
        "not_down" => {
            if r >= 0.0 {
                ("hit", Some(true))
            } else if r <= -band {
                ("miss", Some(false))
            } else {
                ("neutral", None)
            }
        }
        "not_up" => {
            if r <= band {
                ("hit", Some(true))
            } else {
                ("miss", Some(false))
            }
        }
        _ => ("neutral", None),
    }
}

fn unable_fields(
    mut base: OutcomeRow,
    reason: &str,
    direction: Option<&str>,
    anchor: Option<NaiveDate>,
    eval_days: Option<i64>,
    start_price: Option<f64>,
) -> OutcomeRow {
    base.eval_status = "unable".into();
    base.outcome = None;
    base.direction_expected = direction.map(str::to_owned);
    base.direction_correct = None;
    base.unable_reason = Some(reason.to_owned());
    base.anchor_date = anchor.map(|d| d.to_string());
    base.eval_window_days = eval_days;
    base.start_price = start_price;
    base.end_close = None;
    base.max_high = None;
    base.min_low = None;
    base.stock_return_pct = None;
    base
}

fn anchor_date(signal: &SignalRow) -> Option<NaiveDate> {
    if let Some(metadata) = signal
        .metadata_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
    {
        if let Some(session) = metadata
            .get("market_phase_summary")
            .and_then(|s| s.get("session_date"))
            .and_then(Value::as_str)
        {
            if let Some(date) = parse_date(session) {
                return Some(date);
            }
        }
    }
    signal.created_at.as_deref().and_then(parse_date)
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    let text = value.trim();
    if text.len() < 10 {
        return None;
    }
    NaiveDate::parse_from_str(&text[..10], "%Y-%m-%d").ok()
}

fn holding_state(metadata_json: Option<&str>) -> String {
    let metadata = metadata_json.and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    if let Some(value) = metadata
        .as_ref()
        .and_then(|m| m.get("holding_state"))
        .and_then(Value::as_str)
    {
        let normalized = value.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "holding" | "empty" | "unknown") {
            return normalized;
        }
    }
    "unknown".into()
}

fn explicit_quality_level(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            for key in ["level", "quality_level"] {
                if let Some(v) = map.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()) {
                    return Some(v.to_owned());
                }
            }
            if let Some(nested) = map.get("data_quality").and_then(Value::as_object) {
                if let Some(level) = nested
                    .get("level")
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
                {
                    return Some(level.to_owned());
                }
            }
            None
        }
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    }
}

fn code_candidates(market: &str, stock_code: &str) -> Vec<String> {
    let mut candidates = vec![stock_code.to_owned()];
    let normalized = normalize_stock_code(stock_code, Some(market));
    if !normalized.is_empty() && !candidates.contains(&normalized) {
        candidates.push(normalized);
    }
    if market == "hk" {
        let alias = stock_code.trim_start_matches("HK").trim_start_matches('.');
        if !alias.is_empty() && !candidates.contains(&alias.to_owned()) {
            candidates.push(alias.to_owned());
        }
    }
    candidates
}

fn horizons_for_signal(signal: &SignalRow, requested: Option<&[String]>) -> Vec<String> {
    if let Some(requested) = requested {
        if !requested.is_empty() {
            return requested.to_vec();
        }
    }
    if let Some(horizon) = signal.horizon.as_deref().filter(|h| !h.is_empty()) {
        return vec![horizon.to_owned()];
    }
    SUPPORTED_OUTCOME_HORIZONS.iter().map(|(h, _)| (*h).to_owned()).collect()
}

fn should_recompute(row: &OutcomeRow) -> bool {
    row.eval_status == "unable"
        && row
            .unable_reason
            .as_deref()
            .is_some_and(|reason| RETRYABLE_UNABLE_REASONS.contains(&reason))
}

fn normalize_horizons(values: Option<&[String]>) -> Result<Option<Vec<String>>> {
    let Some(values) = values else { return Ok(None) };
    if values.is_empty() {
        return Ok(None);
    }
    let mut out: Vec<String> = Vec::new();
    for value in values {
        let horizon = normalize_enum(Some(value), HORIZONS, "horizon")?.unwrap_or_default();
        if !out.contains(&horizon) {
            out.push(horizon);
        }
    }
    Ok(Some(out))
}

fn map_signal_row(row: &Row<'_>) -> rusqlite::Result<SignalRow> {
    Ok(SignalRow {
        id: row.get(0)?,
        stock_code: row.get(1)?,
        market: row.get(2)?,
        action: row.get(3)?,
        horizon: row.get(4)?,
        market_phase: row.get(5)?,
        source_type: row.get(6)?,
        source_agent: row.get(7)?,
        plan_quality: row.get(8)?,
        created_at: row.get(10)?,
        metadata_json: row.get(11)?,
        data_quality_summary_json: row.get(12)?,
    })
}

fn map_outcome_row(row: &Row<'_>) -> rusqlite::Result<OutcomeRow> {
    Ok(OutcomeRow {
        id: row.get(0)?,
        signal_id: row.get(1)?,
        horizon: row.get(2)?,
        engine_version: row.get(3)?,
        eval_status: row.get(4)?,
        outcome: row.get(5)?,
        direction_expected: row.get(6)?,
        direction_correct: row.get(7)?,
        unable_reason: row.get(8)?,
        anchor_date: row.get(9)?,
        eval_window_days: row.get(10)?,
        start_price: row.get(11)?,
        end_close: row.get(12)?,
        max_high: row.get(13)?,
        min_low: row.get(14)?,
        stock_return_pct: row.get(15)?,
        action: row.get(16)?,
        market: row.get(17)?,
        market_phase: row.get(18)?,
        source_type: row.get(19)?,
        source_agent: row.get(20)?,
        plan_quality: row.get(21)?,
        data_quality_level: row.get(22)?,
        holding_state: row.get(23)?,
        created_at: row.get(24)?,
        updated_at: row.get(25)?,
        stock_code: row.get(26)?,
        decision_profile: row.get(27)?,
        metadata_json: row.get(28)?,
    })
}

fn to_outcome_item(row: &OutcomeRow) -> OutcomeItem {
    OutcomeItem {
        id: row.id,
        signal_id: row.signal_id,
        horizon: row.horizon.clone(),
        engine_version: row.engine_version.clone(),
        eval_status: row.eval_status.clone(),
        outcome: row.outcome.clone(),
        direction_expected: row.direction_expected.clone(),
        direction_correct: row.direction_correct,
        unable_reason: row.unable_reason.clone(),
        anchor_date: row.anchor_date.clone(),
        eval_window_days: row.eval_window_days,
        start_price: row.start_price,
        end_close: row.end_close,
        max_high: row.max_high,
        min_low: row.min_low,
        stock_return_pct: row.stock_return_pct,
        action: row.action.clone(),
        market: row.market.clone(),
        market_phase: row.market_phase.clone(),
        source_type: row.source_type.clone(),
        source_agent: row.source_agent.clone(),
        plan_quality: row.plan_quality.clone(),
        data_quality_level: row.data_quality_level.clone(),
        holding_state: row.holding_state.clone(),
        created_at: row.created_at.clone(),
        updated_at: row.updated_at.clone(),
    }
}

fn round(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    (value * factor).round() / factor
}

fn aggregate(rows: &[OutcomeRow]) -> Aggregate {
    let total = rows.len() as i64;
    let completed_rows: Vec<&OutcomeRow> = rows.iter().filter(|r| r.eval_status == "completed").collect();
    let unable_rows: Vec<&OutcomeRow> = rows.iter().filter(|r| r.eval_status == "unable").collect();
    let hit = completed_rows.iter().filter(|r| r.outcome.as_deref() == Some("hit")).count() as i64;
    let miss = completed_rows.iter().filter(|r| r.outcome.as_deref() == Some("miss")).count() as i64;
    let neutral = completed_rows.iter().filter(|r| r.outcome.as_deref() == Some("neutral")).count() as i64;
    let denominator = hit + miss;
    let returns: Vec<f64> = completed_rows
        .iter()
        .filter_map(|r| r.stock_return_pct)
        .collect();
    let mut reason_counts: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for row in &unable_rows {
        let reason = row.unable_reason.clone().unwrap_or_else(|| "unknown".into());
        *reason_counts.entry(reason).or_default() += 1;
    }
    Aggregate {
        total,
        completed: completed_rows.len() as i64,
        unable: unable_rows.len() as i64,
        hit,
        miss,
        neutral,
        hit_rate_pct: (denominator > 0)
            .then(|| round(hit as f64 / denominator as f64 * 100.0, 2)),
        avg_stock_return_pct: (!returns.is_empty())
            .then(|| round(returns.iter().sum::<f64>() / returns.len() as f64, 4)),
        unable_reasons: reason_counts.into_iter().collect(),
    }
}

fn aggregate_to_json(aggregate: &Aggregate) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("total".into(), json!(aggregate.total));
    map.insert("completed".into(), json!(aggregate.completed));
    map.insert("unable".into(), json!(aggregate.unable));
    map.insert("hit".into(), json!(aggregate.hit));
    map.insert("miss".into(), json!(aggregate.miss));
    map.insert("neutral".into(), json!(aggregate.neutral));
    map.insert("hit_rate_pct".into(), json!(aggregate.hit_rate_pct));
    map.insert(
        "avg_stock_return_pct".into(),
        json!(aggregate.avg_stock_return_pct),
    );
    let mut reasons = Map::new();
    for (reason, count) in &aggregate.unable_reasons {
        reasons.insert(reason.clone(), json!(count));
    }
    map.insert("unable_reasons".into(), Value::Object(reasons));
    map
}

fn dimension_value(row: &OutcomeRow, dimension: &str) -> String {
    let value = match dimension {
        "action" => row.action.clone(),
        "market" => row.market.clone(),
        "market_phase" => row.market_phase.clone(),
        "source_type" => row.source_type.clone(),
        "source_agent" => row.source_agent.clone(),
        "plan_quality" => row.plan_quality.clone(),
        "data_quality_level" => row.data_quality_level.clone(),
        "holding_state" => Some(row.holding_state.clone()),
        _ => None,
    };
    value.filter(|v| !v.is_empty()).unwrap_or_else(|| "unknown".into())
}

fn profile_dimension_value(row: &OutcomeRow, dimension: &str) -> String {
    match dimension {
        "decision_profile" => row
            .decision_profile
            .as_deref()
            .map(str::trim)
            .filter(|p| DECISION_PROFILES.contains(p))
            .unwrap_or("unknown")
            .to_owned(),
        "profile_source" => {
            let source = row
                .metadata_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .and_then(|m| m.get("profile_source").and_then(Value::as_str).map(str::to_owned));
            match source.as_deref() {
                Some(value) if PROFILE_SOURCES.contains(&value) => value.to_owned(),
                _ => "unknown".into(),
            }
        }
        other => dimension_value(row, other),
    }
}

fn max_adverse_excursion_pct(row: &OutcomeRow) -> Option<f64> {
    let start = row.start_price.filter(|v| v.is_finite() && *v > 0.0)?;
    match row.action.as_deref() {
        Some("buy" | "add" | "hold" | "watch" | "alert") => {
            let low = row.min_low.filter(|v| v.is_finite() && *v > 0.0)?;
            Some(((start - low) / start * 100.0).max(0.0))
        }
        Some("sell" | "reduce" | "avoid") => {
            let high = row.max_high.filter(|v| v.is_finite() && *v > 0.0)?;
            Some(((high - start) / start * 100.0).max(0.0))
        }
        _ => None,
    }
}

fn dominant_quality_level(rows: &[OutcomeRow]) -> String {
    if rows.is_empty() {
        return "unknown".into();
    }
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for row in rows {
        let level = row
            .data_quality_level
            .clone()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "unknown".into());
        *counts.entry(level).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(level, _)| level)
        .unwrap_or_else(|| "unknown".into())
}

fn normalize_reason_label(value: &str) -> String {
    let text = value.trim();
    let valid = !text.is_empty()
        && text.len() <= 32
        && text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if valid {
        text.to_owned()
    } else {
        "other".into()
    }
}

