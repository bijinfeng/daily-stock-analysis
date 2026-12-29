//! SQLite-backed DecisionSignal service: CRUD, dedupe/refresh, opposing
//! invalidation, lazy expiry, feedback, outcome evaluation and statistics.

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{Map, Value};

use crate::models::*;
use crate::policy::*;

pub const DECISION_SIGNAL_OUTCOME_ENGINE_VERSION: &str = "decision-signal-v1";
pub const DEFAULT_STATS_STATUSES: &[&str] = &["active", "expired", "invalidated", "closed"];
pub const SUPPORTED_OUTCOME_HORIZONS: &[(&str, i64)] =
    &[("1d", 1), ("3d", 3), ("5d", 5), ("10d", 10)];
pub const RETRYABLE_UNABLE_REASONS: &[&str] = &[
    "missing_anchor_price",
    "invalid_anchor_price",
    "insufficient_forward_bars",
    "missing_end_close",
    "invalid_end_close",
];
pub const MIN_PROFILE_CALIBRATION_SAMPLE_SIZE: i64 = 30;
pub const MIN_REVIEW_SAMPLE_SIZE: i64 = 10;
pub const REVIEW_UPGRADE_HIT_RATE_PCT: f64 = 60.0;
pub const REVIEW_DOWNGRADE_HIT_RATE_PCT: f64 = 40.0;
pub const REVIEW_MAX_UNABLE_RATE_PCT: f64 = 50.0;
pub const REVIEW_COMMON_MISS_REASONS_LIMIT: usize = 3;
pub const NEUTRAL_BAND_PCT: f64 = 2.0;

const SIGNAL_COLUMNS: &str = "id, stock_code, stock_name, market, source_type, source_agent, \
    source_report_id, trace_id, decision_profile, market_phase, trigger_source, action, action_label, \
    confidence, score, horizon, entry_low, entry_high, stop_loss, target_price, invalidation, \
    watch_conditions, reason, risk_summary, catalyst_summary, evidence_json, \
    data_quality_summary_json, plan_quality, status, expires_at, created_at, updated_at, metadata_json";

pub struct SignalService {
    db: std::sync::Arc<dsa_service_storage::Database>,
}

#[derive(Debug, Clone)]
struct StoredSignal {
    item: SignalItem,
}

impl SignalService {
    pub fn new(db: std::sync::Arc<dsa_service_storage::Database>) -> Self {
        Self { db }
    }

    pub fn database(&self) -> &std::sync::Arc<dsa_service_storage::Database> {
        &self.db
    }

    fn conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.db
            .connection()
            .map_err(|error| DecisionSignalError::Storage(error.to_string()))
    }

    // -----------------------------------------------------------------
    // Create / dedupe / refresh
    // -----------------------------------------------------------------

    pub fn create_signal(&self, input: &SignalInput) -> Result<SignalWriteResult> {
        self.create_signal_request(&CreateSignalRequest {
            payload: input.clone(),
            decision_profile_explicit_null: false,
        })
    }

    /// Canonical write entry that also honours omitted-vs-null
    /// `decision_profile` semantics from the HTTP schema.
    pub fn create_signal_request(&self, request: &CreateSignalRequest) -> Result<SignalWriteResult> {
        let input = &request.payload;
        if request.decision_profile_explicit_null {
            return Err(DecisionSignalError::Validation(
                "decision_profile must be one of: conservative, balanced, aggressive".into(),
            ));
        }
        let now = now_utc();
        let normalized = self.normalize_payload(input, now)?;
        self.create_normalized(&normalized, now)
    }

    /// Persists a signal derived from a historical analysis report, anchored to
    /// that report's timestamp (mirrors `create_history_bound_signal_with_outcome`).
    pub fn create_history_bound_signal(
        &self,
        input: &SignalInput,
        history_created_at: Option<DateTime<Utc>>,
        market_phase_summary: Option<Value>,
    ) -> Result<SignalWriteResult> {
        let Some(history_created_at) = history_created_at else {
            return Err(DecisionSignalError::Validation(
                "source report created_at is required for persistence".into(),
            ));
        };
        let mut normalized = self.normalize_payload(input, now_utc())?;

        // Anchor to the report's timeline: drop the "now"-relative lifecycle
        // and recompute expiry from the historical base instant.
        let mut metadata = match normalized.metadata.take() {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        if let Some(summary) = market_phase_summary.filter(|value| value.is_object()) {
            metadata.insert("market_phase_summary".into(), summary);
        }
        let metadata_value = Value::Object(metadata);
        normalized.metadata = Some(metadata_value.clone());
        normalized.created_at_override = Some(history_created_at);
        normalized.status = "active".into();
        normalized.expires_at =
            expires_at_from_base(normalized.horizon.as_deref(), &normalized.market, &metadata_value, history_created_at);
        if is_expired(
            normalized.expires_at.map(format_timestamp).as_deref(),
            now_utc(),
        ) {
            normalized.status = "expired".into();
        }
        self.create_normalized(&normalized, now_utc())
    }

    fn create_normalized(
        &self,
        normalized: &NormalizedSignal,
        now: DateTime<Utc>,
    ) -> Result<SignalWriteResult> {
        let mut result = {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            let result = Self::store_signal_tx(&tx, normalized, now)?;
            if result.item.status == "active" {
                let reference = if result.refreshed {
                    result.item.updated_at.clone()
                } else {
                    result.item.created_at.clone()
                };
                invalidate_opposing_tx(&tx, &result.item, reference.as_deref(), now)?;
            }
            tx.commit()?;
            result
        };

        // Re-read so metadata reflects any invalidation side effects.
        if let Some(refreshed_item) = self.get_signal(result.item.id).ok() {
            result.item = refreshed_item;
        }
        Ok(result)
    }

    fn store_signal_tx(
        tx: &rusqlite::Transaction<'_>,
        fields: &NormalizedSignal,
        now: DateTime<Utc>,
    ) -> Result<SignalWriteResult> {
        expire_due_tx(tx, now)?;

        // Upstream order: exact identity first, then a narrow relaxed merge that
        // only fills missing default-generated dimensions. Exact lookup requires
        // non-null horizon/phase as well after defaults are applied, so a relaxed
        // match is the normal dedupe path for defaulted fields.
        if let Some(existing) = find_exact_duplicate_tx(tx, fields)? {
            if existing.item.horizon == fields.horizon && existing.item.market_phase == fields.market_phase {
                if should_refresh(&existing, fields, now) {
                    refresh_existing_tx(tx, existing.item.id, fields, now)?;
                    let item = load_signal_by_id(tx, existing.item.id)?.expect("signal exists").item;
                    return Ok(SignalWriteResult { item, created: false, refreshed: true });
                }
                return Ok(SignalWriteResult { item: existing.item, created: false, refreshed: false });
            }
        }

        if let Some(existing) = find_relaxed_duplicate_tx(tx, fields)? {
            if should_refresh(&existing, fields, now) {
                refresh_existing_tx(tx, existing.item.id, fields, now)?;
                let merged = fill_relaxed_dimensions_tx(tx, existing.item.id, fields, true, now)?;
                let item = load_signal_by_id(tx, existing.item.id)?.expect("signal exists").item;
                return Ok(SignalWriteResult { item, created: false, refreshed: merged });
            }
            if existing.item.status == "active" {
                let changed = fill_relaxed_dimensions_tx(tx, existing.item.id, fields, true, now)?;
                if changed {
                    let item = load_signal_by_id(tx, existing.item.id)?.expect("signal exists").item;
                    return Ok(SignalWriteResult { item, created: false, refreshed: true });
                }
            }
            return Ok(SignalWriteResult { item: existing.item, created: false, refreshed: false });
        }

        let created_at = fields.created_at_override.unwrap_or(now);
        let metadata_json = fields.metadata.as_ref().map(|v| v.to_string());
        let evidence_json = fields.evidence.as_ref().map(|v| v.to_string());
        let quality_json = fields.data_quality_summary.as_ref().map(|v| v.to_string());
        tx.execute(
            "INSERT INTO decision_signals(stock_code, stock_name, market, source_type, source_agent, \
             source_report_id, trace_id, decision_profile, market_phase, trigger_source, action, \
             action_label, confidence, score, horizon, entry_low, entry_high, stop_loss, target_price, \
             invalidation, watch_conditions, reason, risk_summary, catalyst_summary, evidence_json, \
             data_quality_summary_json, plan_quality, status, expires_at, created_at, updated_at, metadata_json) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,\
             ?23,?24,?25,?26,?27,?28,?29,?30,?31,?32)",
            params![
                fields.stock_code,
                fields.stock_name,
                fields.market,
                fields.source_type,
                fields.source_agent,
                fields.source_report_id,
                fields.trace_id,
                fields.decision_profile,
                fields.market_phase,
                fields.trigger_source,
                fields.action,
                fields.action_label,
                fields.confidence,
                fields.score,
                fields.horizon,
                fields.entry_low,
                fields.entry_high,
                fields.stop_loss,
                fields.target_price,
                fields.invalidation,
                fields.watch_conditions,
                fields.reason,
                fields.risk_summary,
                fields.catalyst_summary,
                evidence_json,
                quality_json,
                fields.plan_quality,
                fields.status,
                fields.expires_at.map(format_timestamp),
                format_timestamp(created_at),
                format_timestamp(now),
                metadata_json,
            ],
        )?;
        let id = tx.last_insert_rowid();
        let item = load_signal_by_id(tx, id)?.expect("inserted signal").item;
        Ok(SignalWriteResult { item, created: true, refreshed: false })
    }

    // -----------------------------------------------------------------
    // Read
    // -----------------------------------------------------------------

    pub fn get_signal(&self, signal_id: i64) -> Result<SignalItem> {
        if signal_id <= 0 {
            return Err(DecisionSignalError::Validation("signal_id must be positive".into()));
        }
        let now = now_utc();
        {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            expire_due_tx(&tx, now)?;
            tx.commit()?;
        }
        let conn = self.conn()?;
        let row = conn
            .query_row(
                &format!("SELECT {SIGNAL_COLUMNS} FROM decision_signals WHERE id = ?1"),
                params![signal_id],
                deserialize_signal_row,
            )
            .optional()?
            .flatten();
        match row {
            Some(stored) => Ok(stored.item),
            None => Err(DecisionSignalError::NotFound(format!(
                "Decision signal not found: {signal_id}"
            ))),
        }
    }

    pub fn list_signals(&self, filter: &SignalFilter) -> Result<SignalPage> {
        let page = filter.page.max(1);
        let page_size = filter.page_size.clamp(1, 100);
        let now = now_utc();
        {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            expire_due_tx(&tx, now)?;
            tx.commit()?;
        }
        let market = match filter.market.as_deref() {
            Some(value) => normalize_market(Some(value))?,
            None => None,
        };
        let action = filter
            .action
            .as_deref()
            .map(|value| normalize_action(Some(value)))
            .transpose()?;
        let status = filter
            .status
            .as_deref()
            .map(|value| normalize_enum(Some(value), SIGNAL_STATUSES, "status"))
            .transpose()?;
        let source_type = filter
            .source_type
            .as_deref()
            .map(|value| normalize_enum(Some(value), SOURCE_TYPES, "source_type"))
            .transpose()?;
        let market_phase = filter
            .market_phase
            .as_deref()
            .map(|value| normalize_enum(Some(value), MARKET_PHASES, "market_phase"))
            .transpose()?;
        let decision_profile = filter
            .decision_profile
            .as_deref()
            .map(|value| normalize_decision_profile_filter(value))
            .transpose()?;

        let mut conditions: Vec<String> = Vec::new();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();

        if filter.holding_only {
            let holdings = self.cached_holding_identities(filter.account_id)?;
            if holdings.is_empty() {
                return Ok(SignalPage { items: Vec::new(), total: 0, page, page_size });
            }
            let mut clauses = Vec::new();
            for (held_market, held_code) in &holdings {
                if let Some(market_filter) = market.as_deref() {
                    if held_market != market_filter {
                        continue;
                    }
                }
                clauses.push("(market = ? AND stock_code = ?)".to_owned());
                args.push(held_market.clone().into());
                args.push(held_code.clone().into());
            }
            if clauses.is_empty() {
                return Ok(SignalPage { items: Vec::new(), total: 0, page, page_size });
            }
            conditions.push(format!("({})", clauses.join(" OR ")));
        } else if let Some(stock_code) = filter.stock_code.as_deref() {
            let codes = stock_filter_codes(stock_code, market.as_deref());
            if codes.is_empty() {
                return Ok(SignalPage { items: Vec::new(), total: 0, page, page_size });
            }
            let placeholders = vec!["?"; codes.len()].join(",");
            conditions.push(format!("stock_code IN ({placeholders})"));
            for code in codes {
                args.push(code.into());
            }
        }
        if let Some(ref value) = market {
            conditions.push("market = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(ref value) = action {
            conditions.push("action = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(ref value) = market_phase {
            conditions.push("market_phase = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(ref value) = source_type {
            conditions.push("source_type = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(value) = filter.source_report_id {
            conditions.push("source_report_id = ?".to_owned());
            args.push(value.into());
        }
        if let Some(ref value) = filter.trace_id {
            conditions.push("trace_id = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(ref value) = filter.trigger_source {
            conditions.push("trigger_source = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(ref value) = status {
            conditions.push("status = ?".to_owned());
            args.push(value.clone().into());
        }
        if let Some(ref value) = decision_profile {
            match value {
                ProfileFilter::Unknown => conditions.push("decision_profile IS NULL".to_owned()),
                ProfileFilter::Profile(name) => {
                    conditions.push("decision_profile = ?".to_owned());
                    args.push(name.clone().into());
                }
                ProfileFilter::All => {}
            }
        }
        for (field, raw, is_lower) in [
            ("created_at", filter.created_from.as_deref(), true),
            ("created_at", filter.created_to.as_deref(), false),
            ("expires_at", filter.expires_from.as_deref(), true),
            ("expires_at", filter.expires_to.as_deref(), false),
        ] {
            if let Some(raw) = raw {
                let parsed = parse_datetime(raw)
                    .ok_or_else(|| DecisionSignalError::Validation(format!("invalid datetime value: {raw}")))?;
                let op = if is_lower { ">=" } else { "<=" };
                conditions.push(format!("{field} {op} ?"));
                args.push(format_timestamp(parsed).into());
            }
        }
        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        let conn = self.conn()?;
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM decision_signals{where_clause}"),
            rusqlite::params_from_iter(args.iter()),
            |row| row.get(0),
        )?;
        let offset = (page - 1) * page_size;
        let mut page_args = args.clone();
        page_args.push(page_size.into());
        page_args.push(offset.into());
        let mut stmt = conn.prepare(&format!(
            "SELECT {SIGNAL_COLUMNS} FROM decision_signals{where_clause} \
             ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(page_args.iter()),
            deserialize_signal_row,
        )?;
        let mut items = Vec::new();
        for row in rows {
            if let Some(stored) = row? {
                items.push(stored.item);
            }
        }
        Ok(SignalPage { items, total, page, page_size })
    }

    pub fn get_latest_active(
        &self,
        stock_code: &str,
        market: Option<&str>,
        limit: i64,
    ) -> Result<SignalPage> {
        let market = normalize_market(market)?;
        let codes = stock_filter_codes(stock_code, market.as_deref());
        let limit = limit.clamp(1, 100);
        let now = now_utc();
        {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            expire_due_tx(&tx, now)?;
            tx.commit()?;
        }
        if codes.is_empty() {
            return Ok(SignalPage { items: Vec::new(), total: 0, page: 1, page_size: limit });
        }
        let placeholders = vec!["?"; codes.len()].join(",");
        let mut args: Vec<rusqlite::types::Value> = codes.iter().cloned().map(Into::into).collect();
        let mut sql = format!(
            "SELECT {SIGNAL_COLUMNS} FROM decision_signals WHERE status = 'active' \
             AND stock_code IN ({placeholders})"
        );
        if let Some(ref market) = market {
            sql.push_str(" AND market = ?");
            args.push(market.clone().into());
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
        args.push(limit.into());
        let conn = self.conn()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(args.iter()),
            deserialize_signal_row,
        )?;
        let mut items = Vec::new();
        for row in rows {
            if let Some(stored) = row? {
                items.push(stored.item);
            }
        }
        let total = items.len() as i64;
        Ok(SignalPage { items, total, page: 1, page_size: limit })
    }

    // -----------------------------------------------------------------
    // Status PATCH
    // -----------------------------------------------------------------

    pub fn update_status(&self, signal_id: i64, patch: &StatusPatch) -> Result<SignalItem> {
        let status = normalize_enum(Some(&patch.status), SIGNAL_STATUSES, "status")?
            .unwrap_or_default();
        let now = now_utc();
        {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            expire_due_tx(&tx, now)?;
            let existing = load_signal_by_id(&tx, signal_id)?.ok_or_else(|| {
                DecisionSignalError::NotFound(format!("Decision signal not found: {signal_id}"))
            })?;
            if status == "active"
                && (TERMINAL_STATUSES.contains(&existing.item.status.as_str())
                    || is_expired(existing.item.expires_at.as_deref(), now))
            {
                return Err(DecisionSignalError::Validation(
                    "terminal decision signal cannot be reactivated through status update".into(),
                ));
            }

            let metadata_replace = match &patch.metadata {
                None => None,
                Some(None) => Some(None),
                Some(Some(value)) => {
                    if !value.is_object() {
                        return Err(DecisionSignalError::Validation(
                            "metadata must be an object or null".into(),
                        ));
                    }
                    let mut map = value.as_object().cloned().unwrap_or_default();
                    match existing.item.decision_profile.as_deref() {
                        Some(profile) => {
                            map.insert("decision_profile".into(), Value::String(profile.to_owned()));
                        }
                        None => {
                            map.remove("decision_profile");
                        }
                    }
                    Some(Some(Value::Object(map)))
                }
            };
            tx.execute(
                "UPDATE decision_signals SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![status, format_timestamp(now), signal_id],
            )?;
            if let Some(metadata) = metadata_replace {
                let json = metadata.as_ref().map(|value| value.to_string());
                tx.execute(
                    "UPDATE decision_signals SET metadata_json = ?1 WHERE id = ?2",
                    params![json, signal_id],
                )?;
            }
            tx.commit()?;
        }
        self.get_signal(signal_id)
    }

    // -----------------------------------------------------------------
    // Certification / lazy expiry
    // -----------------------------------------------------------------

    fn cached_holding_identities(&self, account_id: Option<i64>) -> Result<Vec<(String, String)>> {
        let conn = self.conn()?;
        let mut stmt = match account_id {
            Some(_) => conn.prepare(
                "SELECT DISTINCT market, symbol FROM portfolio_positions \
                 WHERE account_id = ?1 AND quantity > 0",
            )?,
            None => conn.prepare(
                "SELECT DISTINCT market, symbol FROM portfolio_positions WHERE quantity > 0",
            )?,
        };
        let map_row = |row: &Row<'_>| -> rusqlite::Result<(String, String)> {
            let market: String = row.get(0)?;
            let symbol: String = row.get(1)?;
            Ok((market, symbol))
        };
        let rows: Vec<(String, String)> = match account_id {
            Some(account) => stmt.query_map(params![account], map_row)?.collect::<rusqlite::Result<_>>()?,
            None => stmt.query_map([], map_row)?.collect::<rusqlite::Result<_>>()?,
        };
        let mut out = Vec::new();
        for (market, symbol) in rows {
            if symbol.trim().is_empty() {
                continue;
            }
            let market_norm = market.trim().to_ascii_lowercase();
            out.push((market_norm.clone(), normalize_stock_code(&symbol, Some(&market_norm))));
        }
        Ok(out)
    }

    // -----------------------------------------------------------------
    // Payload normalization
    // -----------------------------------------------------------------

    fn normalize_payload(
        &self,
        input: &SignalInput,
        now: DateTime<Utc>,
    ) -> Result<NormalizedSignal> {
        let market = normalize_market(input.market.as_deref())?
            .ok_or_else(|| DecisionSignalError::Validation("market must be one of cn, hk, us, jp, kr, tw, au".into()))?;
        let raw_code = input.stock_code.as_deref().unwrap_or("").trim();
        let stock_code = normalize_stock_code(raw_code, Some(&market));
        if stock_code.is_empty() {
            return Err(DecisionSignalError::Validation("stock_code is required".into()));
        }
        let action = normalize_action(input.action.as_deref())?;
        let report_language = input.report_language.clone().unwrap_or_else(|| "zh".into());
        let action_label = match input.action_label.as_deref() {
            Some(label) if !label.trim().is_empty() => {
                let text = label.trim();
                if text.chars().count() > 32 {
                    return Err(DecisionSignalError::Validation(
                        "action_label must be at most 32 characters".into(),
                    ));
                }
                Some(sanitize_text(text))
            }
            _ => action_label(&action, Some(&report_language)),
        };

        let mut metadata: Map<String, Value> = match &input.metadata {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(DecisionSignalError::Validation("metadata must be an object".into()))
            }
        };

        let decision_profile = match &input.decision_profile {
            Some(raw) => {
                let profile = normalize_decision_profile_filter(raw)?;
                match profile {
                    ProfileFilter::Profile(name) => name,
                    _ => {
                        return Err(DecisionSignalError::Validation(
                            "decision_profile must be one of: conservative, balanced, aggressive".into(),
                        ))
                    }
                }
            }
            None => metadata
                .get("decision_profile")
                .and_then(Value::as_str)
                .and_then(|raw| normalize_decision_profile_filter(raw).ok())
                .and_then(|profile| match profile {
                    ProfileFilter::Profile(name) => Some(name),
                    _ => None,
                })
                .unwrap_or_else(|| "balanced".to_owned()),
        };
        metadata.insert("decision_profile".into(), Value::String(decision_profile.clone()));
        let metadata_value = Value::Object(metadata);

        let confidence = input.confidence;
        if let Some(value) = confidence {
            if !(0.0..=1.0).contains(&value) || !value.is_finite() {
                return Err(DecisionSignalError::Validation(
                    "confidence must be between 0.0 and 1.0".into(),
                ));
            }
        }
        let score = input.score;
        if let Some(value) = score {
            if !(0..=100).contains(&value) {
                return Err(DecisionSignalError::Validation(
                    "score must be between 0 and 100".into(),
                ));
            }
        }
        let market_phase = normalize_enum(input.market_phase.as_deref(), MARKET_PHASES, "market_phase")?;
        let horizon_explicit = input.horizon.as_deref().is_some_and(|h| !h.is_empty());
        let mut horizon = normalize_enum(input.horizon.as_deref(), HORIZONS, "horizon")?;
        let mut horizon_defaulted = false;
        if horizon.is_none() {
            horizon = Some(default_horizon(&action, market_phase.as_deref()).to_owned());
            horizon_defaulted = !horizon_explicit;
        }
        let expires_explicit = input.expires_at.as_deref().is_some_and(|v| !v.is_empty());
        let mut expires_at = match input.expires_at.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(parse_datetime(raw).ok_or_else(|| {
                DecisionSignalError::Validation(format!("invalid datetime value: {raw}"))
            })?),
            _ => None,
        };
        if expires_at.is_none() && !expires_explicit {
            expires_at = expires_at_from_base(horizon.as_deref(), &market, &metadata_value, now);
        }
        let mut status = normalize_enum(input.status.as_deref(), SIGNAL_STATUSES, "status")?
            .unwrap_or_else(|| "active".to_owned());
        if status == "active" && is_expired(expires_at.map(format_timestamp).as_deref(), now) {
            status = "expired".to_owned();
        }

        let entry_low = optional_price(input.entry_low, "entry_low")?;
        let entry_high = optional_price(input.entry_high, "entry_high")?;
        if let (Some(low), Some(high)) = (entry_low, entry_high) {
            if low > high {
                return Err(DecisionSignalError::Validation(
                    "entry_low must be less than or equal to entry_high".into(),
                ));
            }
        }
        let stop_loss = optional_price(input.stop_loss, "stop_loss")?;
        let target_price = optional_price(input.target_price, "target_price")?;

        let invalidation = optional_signal_text(input.invalidation.as_ref());
        let watch_conditions = optional_signal_text(input.watch_conditions.as_ref());
        let reason = optional_signal_text(input.reason.as_ref());
        let risk_summary = optional_signal_text(input.risk_summary.as_ref());
        let catalyst_summary = optional_signal_text(input.catalyst_summary.as_ref());
        let plan_quality = derive_plan_quality(
            input.plan_quality.as_deref(),
            &PlanSlots {
                action: Some(&action),
                reason: reason.as_deref(),
                entry_low,
                entry_high,
                stop_loss,
                target_price,
                invalidation: invalidation.as_deref(),
                watch_conditions: watch_conditions.as_deref(),
            },
        );

        let schema = |name: &str, required: bool, max: usize, value: Option<&str>| -> Result<Option<String>> {
            match value {
                None => {
                    if required {
                        Err(DecisionSignalError::Validation(format!("{name} is required")))
                    } else {
                        Ok(None)
                    }
                }
                Some(raw) => {
                    let text = sanitize_text(raw.trim());
                    if text.is_empty() {
                        if required {
                            Err(DecisionSignalError::Validation(format!("{name} is required")))
                        } else {
                            Ok(None)
                        }
                    } else if text.chars().count() > max {
                        Err(DecisionSignalError::Validation(format!(
                            "{name} must be at most {max} characters"
                        )))
                    } else {
                        Ok(Some(text))
                    }
                }
            }
        };
        let stock_name = schema("stock_name", false, 64, input.stock_name.as_deref())?;
        let source_agent = schema("source_agent", false, 64, input.source_agent.as_deref())?;
        let trace_id = match schema("trace_id", false, 64, input.trace_id.as_deref())? {
            Some(text) if text.contains("[REDACTED]") => {
                return Err(DecisionSignalError::Validation(
                    "trace_id must not contain sensitive credentials".into(),
                ))
            }
            other => other,
        };
        let trigger_source = schema("trigger_source", true, 64, input.trigger_source.as_deref())?
            .unwrap_or_default();
        let source_type = normalize_enum(input.source_type.as_deref(), SOURCE_TYPES, "source_type")?
            .ok_or_else(|| DecisionSignalError::Validation("source_type must be one of analysis, agent, alert, market_review, manual".into()))?;

        Ok(NormalizedSignal {
            stock_code,
            stock_name,
            market: market.clone(),
            source_type,
            source_agent,
            source_report_id: input.source_report_id,
            trace_id,
            decision_profile: Some(decision_profile),
            market_phase,
            trigger_source,
            action: action.clone(),
            action_label,
            confidence,
            score,
            horizon,
            entry_low,
            entry_high,
            stop_loss,
            target_price,
            invalidation,
            watch_conditions,
            reason,
            risk_summary,
            catalyst_summary,
            evidence: input.evidence.clone().filter(|v| !v.is_null()),
            data_quality_summary: input.data_quality_summary.clone().filter(|v| !v.is_null()),
            plan_quality,
            status,
            expires_at,
            metadata: Some(metadata_value),
            horizon_defaulted,
            created_at_override: None,
        })
    }
}

// ---------------------------------------------------------------------------
// Normalized payload / row helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct NormalizedSignal {
    pub stock_code: String,
    pub stock_name: Option<String>,
    pub market: String,
    pub source_type: String,
    pub source_agent: Option<String>,
    pub source_report_id: Option<i64>,
    pub trace_id: Option<String>,
    pub decision_profile: Option<String>,
    pub market_phase: Option<String>,
    pub trigger_source: String,
    pub action: String,
    pub action_label: Option<String>,
    pub confidence: Option<f64>,
    pub score: Option<i64>,
    pub horizon: Option<String>,
    pub entry_low: Option<f64>,
    pub entry_high: Option<f64>,
    pub stop_loss: Option<f64>,
    pub target_price: Option<f64>,
    pub invalidation: Option<String>,
    pub watch_conditions: Option<String>,
    pub reason: Option<String>,
    pub risk_summary: Option<String>,
    pub catalyst_summary: Option<String>,
    pub evidence: Option<Value>,
    pub data_quality_summary: Option<Value>,
    pub plan_quality: String,
    pub status: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub metadata: Option<Value>,
    pub horizon_defaulted: bool,
    pub created_at_override: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileFilter {
    All,
    Unknown,
    Profile(String),
}

pub fn normalize_decision_profile_filter(value: &str) -> Result<ProfileFilter> {
    let text = value.trim().to_ascii_lowercase();
    match text.as_str() {
        "" | "all" => Ok(ProfileFilter::All),
        "unknown" => Ok(ProfileFilter::Unknown),
        other if DECISION_PROFILES.contains(&other) => Ok(ProfileFilter::Profile(other.to_owned())),
        _ => Err(DecisionSignalError::Validation(format!(
            "decision_profile must be one of: conservative, balanced, aggressive, unknown"
        ))),
    }
}

pub fn normalize_market(value: Option<&str>) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(raw) if raw.trim().is_empty() => Ok(None),
        Some(raw) => {
            let market = raw.trim().to_ascii_lowercase();
            if !MARKETS.contains(&market.as_str()) {
                return Err(DecisionSignalError::Validation(
                    "market must be one of cn, hk, us, jp, kr, tw, au".into(),
                ));
            }
            Ok(Some(market))
        }
    }
}

pub fn normalize_action(value: Option<&str>) -> Result<String> {
    let raw = value.unwrap_or("").trim().to_ascii_lowercase();
    if raw.is_empty() || !ACTIONS.contains(&raw.as_str()) {
        return Err(DecisionSignalError::Validation(
            "action must be one of buy/add/hold/reduce/sell/watch/avoid/alert".into(),
        ));
    }
    Ok(raw)
}

pub fn normalize_enum(value: Option<&str>, allowed: &[&str], field: &str) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(raw) if raw.trim().is_empty() => Ok(None),
        Some(raw) => {
            let text = raw.trim().to_owned();
            if !allowed.contains(&text.as_str()) {
                let mut sorted: Vec<&str> = allowed.to_vec();
                sorted.sort_unstable();
                return Err(DecisionSignalError::Validation(format!(
                    "{field} must be one of {}",
                    sorted.join(", ")
                )));
            }
            Ok(Some(text))
        }
    }
}

fn optional_price(value: Option<f64>, field: &str) -> Result<Option<f64>> {
    match value {
        None => Ok(None),
        Some(number) if !number.is_finite() || number <= 0.0 => Err(
            DecisionSignalError::Validation(format!("{field} must be a finite positive number")),
        ),
        Some(number) => Ok(Some(number)),
    }
}

pub fn sanitize_text(value: &str) -> String {
    // Upstream masks obvious credentials before persisting public text.
    let mut text = value.trim().to_owned();
    for marker in ["sk-", "Bearer ", "token="] {
        if text.contains(marker) {
            text = text.replace(marker, "[REDACTED]");
        }
    }
    text
}

fn optional_signal_text(value: Option<&Value>) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let cleaned = sanitize_text(text);
            (!cleaned.is_empty()).then_some(cleaned)
        }
        Some(other) => Some(other.to_string()),
    }
}

fn deserialize_json_column(raw: Option<String>) -> Option<Value> {
    raw.and_then(|text| serde_json::from_str(&text).ok())
}

fn opt_f64(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<f64>> {
    row.get::<_, Option<f64>>(idx)
}

fn opt_i64(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<i64>> {
    row.get::<_, Option<i64>>(idx)
}

fn deserialize_signal_row(row: &Row<'_>) -> rusqlite::Result<Option<StoredSignal>> {
    let evidence: Option<String> = row.get(25)?;
    let data_quality: Option<String> = row.get(26)?;
    let metadata: Option<String> = row.get(32)?;
    let item = SignalItem {
        id: row.get(0)?,
        stock_code: row.get(1)?,
        stock_name: row.get(2)?,
        market: row.get(3)?,
        source_type: row.get(4)?,
        source_agent: row.get(5)?,
        source_report_id: opt_i64(row, 6)?,
        trace_id: row.get(7)?,
        decision_profile: row.get(8)?,
        market_phase: row.get(9)?,
        trigger_source: row.get(10)?,
        action: row.get(11)?,
        action_label: row.get(12)?,
        confidence: opt_f64(row, 13)?,
        score: opt_i64(row, 14)?,
        horizon: row.get(15)?,
        entry_low: opt_f64(row, 16)?,
        entry_high: opt_f64(row, 17)?,
        stop_loss: opt_f64(row, 18)?,
        target_price: opt_f64(row, 19)?,
        invalidation: row.get(20)?,
        watch_conditions: row.get(21)?,
        reason: row.get(22)?,
        risk_summary: row.get(23)?,
        catalyst_summary: row.get(24)?,
        evidence: deserialize_json_column(evidence.clone()),
        data_quality_summary: deserialize_json_column(data_quality.clone()),
        plan_quality: row.get(27)?,
        status: row.get(28)?,
        expires_at: row.get(29)?,
        created_at: row.get(30)?,
        updated_at: row.get(31)?,
        metadata: deserialize_json_column(metadata.clone()),
    };
    Ok(Some(StoredSignal { item }))
}

fn load_signal_by_id(conn: &Connection, id: i64) -> Result<Option<StoredSignal>> {
    Ok(conn
        .query_row(
            &format!("SELECT {SIGNAL_COLUMNS} FROM decision_signals WHERE id = ?1"),
            params![id],
            deserialize_signal_row,
        )
        .optional()?
        .flatten())
}

fn expire_due_tx(tx: &rusqlite::Transaction<'_>, now: DateTime<Utc>) -> Result<()> {
    tx.execute(
        "UPDATE decision_signals SET status = 'expired', updated_at = ?1 \
         WHERE status = 'active' AND expires_at IS NOT NULL AND expires_at <= ?1",
        params![format_timestamp(now)],
    )?;
    Ok(())
}

fn find_exact_duplicate_tx(
    tx: &rusqlite::Transaction<'_>,
    fields: &NormalizedSignal,
) -> Result<Option<StoredSignal>> {
    let (column, value): (&str, String) = match (fields.source_report_id, fields.trace_id.as_deref()) {
        (Some(report_id), _) => ("source_report_id", report_id.to_string()),
        (None, Some(trace_id)) if !trace_id.is_empty() => ("trace_id", trace_id.to_owned()),
        _ => return Ok(None),
    };
    let sql = format!(
        "SELECT {SIGNAL_COLUMNS} FROM decision_signals WHERE {column} = ?1 \
         AND source_type = ?2 AND market = ?3 AND stock_code = ?4 \
         AND decision_profile IS ?5 AND action = ?6 AND horizon IS ?7 AND market_phase IS ?8 \
         ORDER BY id ASC LIMIT 1"
    );
    let mut stmt = tx.prepare(&sql)?;
    Ok(stmt
        .query_row(
            params![
                value,
                fields.source_type,
                fields.market,
                fields.stock_code,
                fields.decision_profile,
                fields.action,
                fields.horizon,
                fields.market_phase,
            ],
            deserialize_signal_row,
        )
        .optional()?
        .flatten())
}

fn find_relaxed_duplicate_tx(
    tx: &rusqlite::Transaction<'_>,
    fields: &NormalizedSignal,
) -> Result<Option<StoredSignal>> {
    let (column, value): (&str, String) = match (fields.source_report_id, fields.trace_id.as_deref()) {
        (Some(report_id), _) => ("source_report_id", report_id.to_string()),
        (None, Some(trace_id)) if !trace_id.is_empty() => ("trace_id", trace_id.to_owned()),
        _ => return Ok(None),
    };
    let sql = format!(
        "SELECT {SIGNAL_COLUMNS} FROM decision_signals WHERE {column} = ?1 \
         AND source_type = ?2 AND market = ?3 AND stock_code = ?4 \
         AND decision_profile IS ?5 AND action = ?6 ORDER BY id ASC"
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map(
        params![
            value,
            fields.source_type,
            fields.market,
            fields.stock_code,
            fields.decision_profile,
            fields.action,
        ],
        deserialize_signal_row,
    )?;
    for row in rows {
        let candidate = row?;
        let Some(candidate) = candidate else { continue };
        if !matches!(candidate.item.status.as_str(), "active" | "expired") {
            continue;
        }
        if can_relaxed_merge(&candidate.item, fields) {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn can_relaxed_merge(existing: &SignalItem, fields: &NormalizedSignal) -> bool {
    let horizon_fill = existing.horizon.is_none() && fields.horizon.is_some();
    if horizon_fill && !fields.horizon_defaulted {
        return false;
    }
    if let (Some(old), Some(new)) = (existing.horizon.as_deref(), fields.horizon.as_deref()) {
        if old != new {
            return false;
        }
    }
    let phase_fill = existing.market_phase.is_none() && fields.market_phase.is_some();
    if let (Some(old), Some(new)) = (existing.market_phase.as_deref(), fields.market_phase.as_deref()) {
        if old != new {
            return false;
        }
    }
    horizon_fill || phase_fill
}

fn should_refresh(existing: &StoredSignal, fields: &NormalizedSignal, now: DateTime<Utc>) -> bool {
    existing.item.status == "expired"
        && fields.status == "active"
        && fields.expires_at.is_some_and(|expires| expires > now)
}

fn refresh_existing_tx(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    fields: &NormalizedSignal,
    now: DateTime<Utc>,
) -> Result<()> {
    // Immutable provenance fields are deliberately preserved.
    tx.execute(
        "UPDATE decision_signals SET stock_name = ?1, action_label = ?2, confidence = ?3, score = ?4, \
         entry_low = ?5, entry_high = ?6, stop_loss = ?7, target_price = ?8, invalidation = ?9, \
         watch_conditions = ?10, reason = ?11, risk_summary = ?12, catalyst_summary = ?13, \
         evidence_json = ?14, data_quality_summary_json = ?15, plan_quality = ?16, status = ?17, \
         expires_at = ?18, metadata_json = ?19, updated_at = ?20 WHERE id = ?21",
        params![
            fields.stock_name,
            fields.action_label,
            fields.confidence,
            fields.score,
            fields.entry_low,
            fields.entry_high,
            fields.stop_loss,
            fields.target_price,
            fields.invalidation,
            fields.watch_conditions,
            fields.reason,
            fields.risk_summary,
            fields.catalyst_summary,
            fields.evidence.as_ref().map(|v| v.to_string()),
            fields.data_quality_summary.as_ref().map(|v| v.to_string()),
            fields.plan_quality,
            fields.status,
            fields.expires_at.map(format_timestamp),
            fields.metadata.as_ref().map(|v| v.to_string()),
            format_timestamp(now),
            id,
        ],
    )?;
    Ok(())
}

fn fill_relaxed_dimensions_tx(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    fields: &NormalizedSignal,
    allow_horizon_fill: bool,
    now: DateTime<Utc>,
) -> Result<bool> {
    let existing = load_signal_by_id(tx, id)?.expect("signal exists");
    let mut changed = false;
    if existing.item.horizon.is_none() && fields.horizon.is_some() && allow_horizon_fill {
        tx.execute(
            "UPDATE decision_signals SET horizon = ?1 WHERE id = ?2",
            params![fields.horizon, id],
        )?;
        changed = true;
    }
    if existing.item.market_phase.is_none() && fields.market_phase.is_some() {
        tx.execute(
            "UPDATE decision_signals SET market_phase = ?1 WHERE id = ?2",
            params![fields.market_phase, id],
        )?;
        changed = true;
    }
    if changed {
        tx.execute(
            "UPDATE decision_signals SET updated_at = ?1 WHERE id = ?2",
            params![format_timestamp(now), id],
        )?;
    }
    Ok(changed)
}

fn invalidate_opposing_tx(
    tx: &rusqlite::Transaction<'_>,
    current: &SignalItem,
    reference_at: Option<&str>,
    now: DateTime<Utc>,
) -> Result<()> {
    let opposing = opposing_actions(&current.action);
    if opposing.is_empty() {
        return Ok(());
    }
    let placeholders = vec!["?"; opposing.len()].join(",");
    let sql = format!(
        "SELECT {SIGNAL_COLUMNS} FROM decision_signals WHERE status = 'active' \
         AND market = ? AND stock_code = ? AND decision_profile IS ? AND id != ? \
         AND action IN ({placeholders}) ORDER BY created_at DESC, id DESC"
    );
    let mut args: Vec<rusqlite::types::Value> = vec![
        current.market.clone().into(),
        current.stock_code.clone().into(),
        current.decision_profile.clone().into(),
        current.id.into(),
    ];
    for action in &opposing {
        args.push((*action).to_owned().into());
    }
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), deserialize_signal_row)?;
    let mut candidates = Vec::new();
    for row in rows {
        if let Some(candidate) = row? {
            candidates.push(candidate);
        }
    }
    drop(stmt);

    for candidate in candidates {
        let is_prior = match (candidate.item.created_at.as_deref(), reference_at) {
            (Some(candidate_created), Some(reference)) => {
                match (parse_datetime(candidate_created), parse_datetime(reference)) {
                    (Some(candidate_at), Some(reference_at)) if candidate_at != reference_at => {
                        candidate_at < reference_at
                    }
                    _ => candidate.item.id < current.id,
                }
            }
            _ => candidate.item.id < current.id,
        };
        if !is_prior {
            continue;
        }
        let mut metadata = match candidate.item.metadata.clone() {
            Some(Value::Object(map)) => map,
            Some(_) => {
                let mut map = Map::new();
                map.insert("metadata_replaced_due_to_non_object".into(), Value::Bool(true));
                map
            }
            None => Map::new(),
        };
        metadata.insert("invalidated_by_signal_id".into(), Value::Number(current.id.into()));
        metadata.insert(
            "invalidated_reason".into(),
            Value::String(format!(
                "opposite_active_signal:{}->{}",
                candidate.item.action, current.action
            )),
        );
        metadata.insert("invalidated_at".into(), Value::String(format_timestamp(now)));
        metadata.insert(
            "previous_status".into(),
            Value::String(candidate.item.status.clone()),
        );
        if let Some(profile) = candidate.item.decision_profile.clone() {
            metadata.insert("decision_profile".into(), Value::String(profile));
        }
        tx.execute(
            "UPDATE decision_signals SET status = 'invalidated', metadata_json = ?1, updated_at = ?2 \
             WHERE id = ?3",
            params![
                Value::Object(metadata).to_string(),
                format_timestamp(now),
                candidate.item.id
            ],
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Feedback
// ---------------------------------------------------------------------------

impl SignalService {
    pub fn get_feedback(&self, signal_id: i64) -> Result<FeedbackItem> {
        let _ = self.get_signal(signal_id)?;
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT signal_id, feedback_value, reason_code, note, source, created_at, updated_at \
                 FROM decision_signal_feedback WHERE signal_id = ?1",
                params![signal_id],
                |row| {
                    Ok(FeedbackItem {
                        signal_id: row.get(0)?,
                        feedback_value: row.get(1)?,
                        reason_code: row.get(2)?,
                        note: row.get(3)?,
                        source: row.get(4)?,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or(FeedbackItem {
            signal_id,
            feedback_value: None,
            reason_code: None,
            note: None,
            source: None,
            created_at: None,
            updated_at: None,
        }))
    }

    pub fn put_feedback(&self, signal_id: i64, input: &FeedbackInput) -> Result<FeedbackItem> {
        let _ = self.get_signal(signal_id)?;
        let value = normalize_enum(Some(&input.feedback_value), &["useful", "not_useful"], "feedback_value")?
            .ok_or_else(|| DecisionSignalError::Validation("feedback_value is required".into()))?;
        let source = normalize_enum(Some(&input.source), &["web", "api"], "source")?
            .unwrap_or_else(|| "api".into());
        let reason_code = match input.reason_code.as_deref() {
            None => None,
            Some(raw) => {
                let text = sanitize_text(raw);
                if text.chars().count() > 64 {
                    return Err(DecisionSignalError::Validation(
                        "reason_code must be at most 64 characters".into(),
                    ));
                }
                (!text.is_empty()).then_some(text)
            }
        };
        let note = match input.note.as_deref() {
            None => None,
            Some(raw) => {
                let text = sanitize_text(raw);
                if text.chars().count() > 1000 {
                    return Err(DecisionSignalError::Validation(
                        "note must be at most 1000 characters".into(),
                    ));
                }
                (!text.is_empty()).then_some(text)
            }
        };
        let now = format_timestamp(now_utc());
        let conn = self.conn()?;
        let existing_created: Option<String> = conn
            .query_row(
                "SELECT created_at FROM decision_signal_feedback WHERE signal_id = ?1",
                params![signal_id],
                |row| row.get(0),
            )
            .optional()?;
        conn.execute(
            "INSERT INTO decision_signal_feedback(signal_id, feedback_value, reason_code, note, source, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(signal_id) DO UPDATE SET feedback_value = excluded.feedback_value, \
             reason_code = excluded.reason_code, note = excluded.note, source = excluded.source, \
             updated_at = excluded.updated_at",
            params![
                signal_id,
                value,
                reason_code,
                note,
                source,
                existing_created.unwrap_or_else(|| now.clone()),
                now
            ],
        )?;
        drop(conn);
        self.get_feedback(signal_id)
    }
}

