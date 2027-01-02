//! Screening domain kernel: strategy catalog, L1 hard filters, L2 scoring,
//! risk/portfolio overlays, L3 scorecard and seeded selection variants.
//!
//! The plugin owns the algorithm only. A snapshot provider port supplies the
//! market rows; the API layer supplies the seeded run store.

pub mod daily;
pub mod filter;
pub mod models;
pub mod normalize;
pub mod post_analysis;
pub mod risk;
pub mod scorer;
pub mod selection_variant;
pub mod strategy;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_storage::Database;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::filter::{FilterError, matching_indices};
use crate::models::{Pick, ScreenResult, Strategy, StrategyInfo, filters_for_market};
use crate::normalize::{normalize_code, safe_bool, safe_float, safe_int, safe_text};
use crate::post_analysis::{
    normalize_post_analyzers, rerank as rerank_by_final_score, run_scorecard,
};
use crate::risk::{apply_portfolio_overlay, apply_risk_overlay};
use crate::scorer::{compute_screen_scores, normalized_factor_weights, sort_screened_indices};
use crate::selection_variant::apply_seeded_selection_variant;
use crate::strategy::{list_strategies, load_builtin_strategies};

/// One screening request after the API has resolved the caller's body.
#[derive(Debug, Clone, Deserialize)]
pub struct ScreenRequest {
    pub strategy: String,
    #[serde(default = "default_market")]
    pub market: String,
    #[serde(default)]
    pub max_output: Option<i64>,
    #[serde(default)]
    pub rows: Vec<Value>,
    #[serde(default)]
    pub selection_seed: String,
    #[serde(default)]
    pub post_analyzers: Vec<String>,
    #[serde(default = "default_true")]
    pub risk_enabled: bool,
    #[serde(default = "default_true")]
    pub portfolio_diversity_enabled: bool,
}

fn default_market() -> String {
    "cn".into()
}

fn default_true() -> bool {
    true
}

/// Screening failure surfaced to the API layer.
#[derive(Debug, thiserror::Error)]
pub enum ScreeningError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("daily enrichment: {0}")]
    DailyEnrichment(String),
    #[error("storage: {0}")]
    Storage(String),
}

type Result<T> = std::result::Result<T, ScreeningError>;

/// A persisted screening run row as returned by the history endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredRun {
    pub run_id: String,
    pub strategy: String,
    pub market: String,
    pub snapshot_source: Option<String>,
    pub snapshot_count: Option<i64>,
    pub after_filter_count: Option<i64>,
    pub candidate_count: i64,
    pub llm_ranked: Option<bool>,
    pub daily_enriched: Option<bool>,
    pub created_at: String,
    pub result: Option<ScreenResult>,
}

/// Screening service: pure evaluation over supplied snapshot rows.
#[derive(Clone)]
pub struct ScreeningService {
    pub database: Arc<Database>,
}

impl ScreeningService {
    pub fn new(database: Arc<Database>) -> Self {
        Self { database }
    }

    /// Compatibility catalog accessor. Storage failures fail closed; execution and
    /// API paths use `try_strategies` to surface the actual storage error.
    pub fn strategies(&self) -> BTreeMap<String, models::Strategy> {
        self.try_strategies().unwrap_or_default()
    }

    /// Rebuild the complete execution registry from one committed SQLite snapshot.
    /// There is no second in-memory cache that can lag behind revision commits,
    /// including across independently constructed services or process restarts.
    pub fn try_strategies(&self) -> Result<BTreeMap<String, Strategy>> {
        let connection = self.database.connection().map_err(storage_error)?;
        let mut registry = read_strategy_registry(&connection)?;
        registry.retain(|_, strategy| strategy.screening.enabled);
        Ok(registry)
    }

    pub fn strategy_infos(&self) -> Vec<StrategyInfo> {
        list_strategies(&self.strategies())
    }

    /// Validate a full candidate registry without publishing or consuming revisions.
    pub fn validate_strategies(&self, sources: &[String]) -> Result<Vec<Strategy>> {
        self.stage_strategies(sources, None, false)
    }

    /// Atomic upsert batch. Every source and the existing registry must validate
    /// before any revision is inserted; COMMIT is the single publication point.
    pub fn apply_strategies(&self, sources: &[String]) -> Result<Vec<Strategy>> {
        self.stage_strategies(sources, None, true)
    }

    /// Update an existing custom ID; renames and built-in overrides are forbidden.
    pub fn update_strategy(&self, name: &str, source: &str) -> Result<Strategy> {
        let mut staged = self.stage_strategies(&[source.to_owned()], Some(name), true)?;
        Ok(staged.remove(0))
    }

    fn stage_strategies(
        &self,
        sources: &[String],
        update: Option<&str>,
        apply: bool,
    ) -> Result<Vec<Strategy>> {
        use crate::strategy::{BUILTIN_STRATEGY_SOURCES, load_custom_strategy_from_str};
        if sources.is_empty() {
            return Err(ScreeningError::Validation(
                "sources must not be empty".into(),
            ));
        }
        let mut parsed = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        for source in sources {
            let strategy =
                load_custom_strategy_from_str(source).map_err(ScreeningError::Validation)?;
            if BUILTIN_STRATEGY_SOURCES
                .iter()
                .any(|(name, _)| *name == strategy.name)
            {
                return Err(ScreeningError::Conflict(
                    "built-in strategies cannot be overridden".into(),
                ));
            }
            if !names.insert(strategy.name.clone()) {
                return Err(ScreeningError::Validation(
                    "duplicate strategy name in batch".into(),
                ));
            }
            if update.is_some_and(|name| name != strategy.name) {
                return Err(ScreeningError::Validation(
                    "strategy name must match update path".into(),
                ));
            }
            parsed.push(strategy);
        }
        let mut connection = self.database.connection().map_err(storage_error)?;
        // Serialize revision allocation and commit even across separate SQLite handles.
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        let mut candidate = read_strategy_registry(&transaction)?;
        if let Some(name) = update {
            if !candidate.contains_key(name) {
                return Err(ScreeningError::NotFound(format!(
                    "custom strategy not found: {name}"
                )));
            }
        }
        let mut changed = Vec::new();
        for (index, strategy) in parsed.iter_mut().enumerate() {
            let previous = candidate.get(&strategy.name);
            if let Some(previous) = previous.filter(|old| old.checksum == strategy.checksum) {
                *strategy = previous.clone();
            } else {
                let previous_version = previous
                    .map(|old| old.version.parse::<i64>())
                    .transpose()
                    .map_err(storage_error)?
                    .unwrap_or(0);
                let next = previous_version
                    .checked_add(1)
                    .ok_or_else(|| ScreeningError::Storage("strategy revision overflow".into()))?;
                strategy.version = next.to_string();
                changed.push(index);
            }
            candidate.insert(strategy.name.clone(), strategy.clone());
        }
        // `candidate` is now a fully validated registry, including disabled custom
        // definitions. Dry-run drops the transaction without schema or data writes.
        if apply {
            transaction
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS screening_strategy_revisions (
                    name TEXT NOT NULL,
                    version INTEGER NOT NULL CHECK(version > 0),
                    source TEXT NOT NULL,
                    checksum TEXT NOT NULL,
                    PRIMARY KEY(name, version)
                );",
                )
                .map_err(storage_error)?;
            for index in changed {
                let strategy = &parsed[index];
                transaction.execute(
                    "INSERT INTO screening_strategy_revisions (name, version, source, checksum) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![strategy.name, strategy.version.parse::<i64>().map_err(storage_error)?, sources[index], strategy.checksum],
                ).map_err(storage_error)?;
            }
            transaction.commit().map_err(storage_error)?;
        }
        Ok(parsed)
    }

    pub(crate) fn resolve_strategy(&self, request: &ScreenRequest) -> Result<(Strategy, String)> {
        let strategies = self.try_strategies()?;
        let strategy = strategies.get(&request.strategy).ok_or_else(|| {
            ScreeningError::NotFound(format!("strategy not found: {}", request.strategy))
        })?;
        let market = request.market.trim().to_lowercase();
        if market.is_empty() {
            return Err(ScreeningError::Validation("market is required".into()));
        }
        let scope: Vec<String> = strategy
            .screening
            .market_scope
            .iter()
            .map(|item| item.trim().to_lowercase())
            .collect();
        if !scope.is_empty() && !scope.iter().any(|item| item == &market) {
            return Err(ScreeningError::Validation(format!(
                "strategy {} does not support market {}",
                request.strategy, market
            )));
        }

        Ok((strategy.clone(), market))
    }

    /// Run full L1 → L2 → overlays → L3 → selection variant over supplied
    /// rows. No market data is fetched; absent required daily features fail closed.
    pub fn screen(&self, request: &ScreenRequest) -> Result<ScreenResult> {
        let (strategy, market) = self.resolve_strategy(request)?;
        self.screen_resolved(request, &strategy, market)
    }

    /// Evaluate the already-resolved immutable definition, including after await.
    pub(crate) fn screen_resolved(
        &self,
        request: &ScreenRequest,
        strategy: &Strategy,
        market: String,
    ) -> Result<ScreenResult> {
        let screening = &strategy.screening;
        let effective_filters = filters_for_market(&screening.hard_filters, &market);
        // This is the final eligibility gate, including for caller-supplied daily
        // features. Coarse snapshot filters are only for the enrichment shortlist.
        let snapshot_count = request.rows.len();
        let matched = matching_indices(&request.rows, &effective_filters);
        let after_filter_count = matched.len();
        let analyzer_names = normalize_post_analyzers(&request.post_analyzers)
            .map_err(ScreeningError::Validation)?;
        let output_count = request.max_output.unwrap_or(screening.max_output).max(1) as usize;
        let degradation = Vec::new();

        if matched.is_empty() {
            return Ok(ScreenResult {
                strategy: strategy.name.clone(),
                market: market.clone(),
                strategy_version: strategy.version.clone(),
                strategy_checksum: strategy.checksum.clone(),
                strategy_definition: Some(strategy.clone()),
                strategy_category: strategy.category.clone(),
                analysis_skills: strategy.analysis_skills.clone(),
                effective_factor_weights: normalized_factor_weights(screening),
                snapshot_count,
                after_filter_count: 0,
                picks: Vec::new(),
                run_id: String::new(),
                llm_ranked: false,
                ranking_mode: "rule".into(),
                degradation: vec!["No candidates after hard filter".into()],
                snapshot_source: "request".into(),
                source_errors: Vec::new(),
                post_analyzers: analyzer_names,
                daily_enriched: false,
                daily_enrich_count: 0,
                risk_enabled: request.risk_enabled,
                portfolio_diversity_enabled: request.portfolio_diversity_enabled && market == "cn",
                portfolio_concentration_notes: Vec::new(),
                result_variant_applied: false,
                result_variant_pool_size: 0,
                result_variant_rotated_slots: 0,
            });
        }

        let rows: Vec<Value> = matched
            .iter()
            .map(|index| request.rows[*index].clone())
            .collect();
        let scored = compute_screen_scores(&rows, screening);
        let sorted_indices = sort_screened_indices(&rows, &scored, screening);
        let weights = normalized_factor_weights(screening);

        let top_k = output_count.min(sorted_indices.len());
        let mut picks: Vec<Pick> = sorted_indices
            .iter()
            .take(top_k)
            .enumerate()
            .map(|(rank, index)| pick_from_row(&rows[*index], &scored[*index], rank + 1))
            .collect();

        let mut degradation = degradation;
        if request.risk_enabled {
            let (kept, notes) = apply_risk_overlay(
                picks,
                risk_max_penalty(),
                false,
                (!screening.risk_profile.is_empty()).then_some(&screening.risk_profile),
            );
            degradation.extend(notes);
            picks = kept;
        }
        let mut concentration_notes = Vec::new();
        if request.portfolio_diversity_enabled && market == "cn" {
            let (kept, notes) = apply_portfolio_overlay(
                picks,
                2,
                2.0,
                (!screening.portfolio_profile.is_empty()).then_some(&screening.portfolio_profile),
            );
            degradation.extend(notes.iter().cloned());
            concentration_notes = notes;
            picks = kept;
        }
        if analyzer_names.iter().any(|name| name == "scorecard") {
            let notes = run_scorecard(
                &mut picks,
                (!screening.scorecard_profile.is_empty()).then_some(&screening.scorecard_profile),
            );
            degradation.extend(notes);
        }
        rerank_by_final_score(&mut picks);

        let variant = apply_seeded_selection_variant(
            picks,
            output_count,
            &request.selection_seed,
            &strategy.name,
            5.0,
            0.25,
            (!analyzer_names.is_empty()).then_some(analyzer_names.as_slice()),
        );
        let variant_applied = variant.applied;
        let variant_pool = variant.pool_size as i64;
        let variant_rotated = variant.rotated_slots as i64;
        let picks = variant.picks;

        let diversity_enabled = request.portfolio_diversity_enabled && market == "cn";
        Ok(ScreenResult {
            strategy: strategy.name.clone(),
            market,
            strategy_version: strategy.version.clone(),
            strategy_checksum: strategy.checksum.clone(),
            strategy_definition: Some(strategy.clone()),
            strategy_category: strategy.category.clone(),
            analysis_skills: strategy.analysis_skills.clone(),
            effective_factor_weights: weights,
            snapshot_count,
            after_filter_count,
            picks,
            run_id: String::new(),
            llm_ranked: false,
            ranking_mode: "rule".into(),
            degradation,
            snapshot_source: "request".into(),
            source_errors: Vec::new(),
            post_analyzers: analyzer_names,
            daily_enriched: false,
            daily_enrich_count: 0,
            risk_enabled: request.risk_enabled,
            portfolio_diversity_enabled: diversity_enabled,
            portfolio_concentration_notes: concentration_notes,
            result_variant_applied: variant_applied,
            result_variant_pool_size: variant_pool,
            result_variant_rotated_slots: variant_rotated,
        })
    }
}

fn storage_error(error: impl std::fmt::Display) -> ScreeningError {
    ScreeningError::Storage(error.to_string())
}

/// Read and strictly rebuild ALL latest definitions, not just enabled entries.
/// One SELECT pins the same committed generation for the whole registry.
fn read_strategy_registry(connection: &rusqlite::Connection) -> Result<BTreeMap<String, Strategy>> {
    let mut registry = load_builtin_strategies();
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'screening_strategy_revisions')",
        [], |row| row.get(0),
    ).map_err(storage_error)?;
    if !exists {
        return Ok(registry);
    }
    let mut statement = connection.prepare(
        "SELECT r.name, r.version, r.source, r.checksum FROM screening_strategy_revisions r
         WHERE r.version = (SELECT MAX(v.version) FROM screening_strategy_revisions v WHERE v.name = r.name)
         ORDER BY r.name"
    ).map_err(storage_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(storage_error)?;
    for row in rows {
        let (name, version, source, checksum) = row.map_err(storage_error)?;
        let mut strategy =
            strategy::load_custom_strategy_from_str(&source).map_err(storage_error)?;
        if strategy.name != name
            || strategy.checksum != checksum
            || version < 1
            || strategy::BUILTIN_STRATEGY_SOURCES
                .iter()
                .any(|(builtin, _)| *builtin == name)
        {
            return Err(ScreeningError::Storage(format!(
                "invalid persisted strategy revision: {name}"
            )));
        }
        strategy.version = version.to_string();
        registry.insert(name, strategy);
    }
    Ok(registry)
}

fn risk_max_penalty() -> f64 {
    15.0
}

fn pick_from_row(row: &Value, scored: &scorer::ScoredRow, rank: usize) -> Pick {
    let object: &Map<String, Value> = match row.as_object() {
        Some(map) => map,
        None => return Pick::default(),
    };
    let get = |key: &str| object.get(key);
    let text = |key: &str| safe_text(get(key));
    let code = normalize_code(get("code"), true);
    let screen_score = scored.screen_score;
    Pick {
        rank: rank as i64,
        code,
        name: text("name"),
        final_score: screen_score,
        screen_score,
        price: safe_float(get("price")).unwrap_or(0.0),
        change_pct: safe_float(get("change_pct")).unwrap_or(0.0),
        amount: safe_float(get("amount")).unwrap_or(0.0),
        total_mv: safe_float(get("total_mv")),
        turnover_rate: safe_float(get("turnover_rate")),
        volume_ratio: safe_float(get("volume_ratio")),
        pe_ratio: safe_float(get("pe_ratio")),
        pb_ratio: safe_float(get("pb_ratio")),
        industry: text("industry"),
        concepts: text("concepts"),
        industry_rank: safe_int(get("industry_rank")),
        industry_change_pct: safe_float(get("industry_change_pct")),
        industry_heat_score: safe_float(get("industry_heat_score")),
        concept_heat_score: safe_float(get("concept_heat_score")),
        board_heat_score: safe_float(get("board_heat_score")),
        board_heat_latest_score: safe_float(get("board_heat_latest_score")),
        board_heat_trend_score: safe_float(get("board_heat_trend_score")),
        board_heat_persistence_score: safe_float(get("board_heat_persistence_score")),
        board_heat_cooling_score: safe_float(get("board_heat_cooling_score")),
        board_heat_observations: safe_int(get("board_heat_observations")),
        board_heat_state: text("board_heat_state"),
        board_heat_summary: text("board_heat_summary"),
        change_60d: safe_float(get("change_60d")),
        signal_score: safe_float(get("signal_score")),
        ma_bullish: safe_bool(get("ma_bullish")),
        price_above_ma20: safe_bool(get("price_above_ma20")),
        macd_status: text("macd_status"),
        rsi_status: text("rsi_status"),
        breakout_20d_pct: safe_float(get("breakout_20d_pct")),
        range_20d_pct: safe_float(get("range_20d_pct")),
        volume_ratio_20d: safe_float(get("volume_ratio_20d")),
        body_pct: safe_float(get("body_pct")),
        pullback_to_ma20_pct: safe_float(get("pullback_to_ma20_pct")),
        consolidation_days_20d: safe_int(get("consolidation_days_20d")),
        volatility_20d_pct: safe_float(get("volatility_20d_pct")),
        max_drawdown_20d_pct: safe_float(get("max_drawdown_20d_pct")),
        atr_20_pct: safe_float(get("atr_20_pct")),
        daily_quality_score: safe_float(get("daily_quality_score")),
        daily_quality_flags: text("daily_quality_flags"),
        daily_source: text("daily_source"),
        factor_scores: scored.factor_scores.clone(),
        ..Pick::default()
    }
}

/// Persist a screened run into `screening_runs` and return the run id.
pub fn persist_run(service: &ScreeningService, result: &ScreenResult) -> Result<String> {
    let run_id = format!("run-{}", uuid_like());
    let created_at = chrono::Utc::now().to_rfc3339();
    let connection = service
        .database
        .connection()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    connection
        .execute(
            "INSERT INTO screening_runs \
             (run_id, strategy, market, snapshot_source, snapshot_count, after_filter_count, \
              candidate_count, llm_ranked, daily_enriched, source_errors_json, warnings_json, \
              result_json, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                run_id,
                result.strategy,
                result.market,
                result.snapshot_source,
                result.snapshot_count as i64,
                result.after_filter_count as i64,
                result.picks.len() as i64,
                result.llm_ranked as i64,
                result.daily_enriched as i64,
                serde_json::to_string(&result.source_errors).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(&result.degradation).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(result).unwrap_or_else(|_| "null".into()),
                created_at,
            ],
        )
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    Ok(run_id)
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{:x}", nanos)
}

/// Load the most recent screening runs from `screening_runs`.
pub fn list_runs(service: &ScreeningService, limit: i64) -> Result<Vec<StoredRun>> {
    let limit = limit.clamp(1, 100);
    let connection = service
        .database
        .connection()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let mut statement = connection
        .prepare(
            "SELECT run_id, strategy, market, snapshot_source, snapshot_count, after_filter_count, \
             candidate_count, llm_ranked, daily_enriched, result_json, created_at \
             FROM screening_runs ORDER BY id DESC LIMIT ?1",
        )
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let rows = statement
        .query_map([limit], |row| {
            let result_json: String = row.get(9)?;
            Ok(StoredRun {
                run_id: row.get(0)?,
                strategy: row.get(1)?,
                market: row.get(2)?,
                snapshot_source: row.get(3)?,
                snapshot_count: row.get(4)?,
                after_filter_count: row.get(5)?,
                candidate_count: row.get(6)?,
                llm_ranked: row.get::<_, Option<i64>>(7)?.map(|value| value != 0),
                daily_enriched: row.get::<_, Option<i64>>(8)?.map(|value| value != 0),
                created_at: row.get(10)?,
                result: serde_json::from_str(&result_json).ok(),
            })
        })
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let mut runs = Vec::new();
    for row in rows {
        runs.push(row.map_err(|error| ScreeningError::Storage(error.to_string()))?);
    }
    Ok(runs)
}

/// Load one stored run by `run_id`.
pub fn get_run(service: &ScreeningService, run_id: &str) -> Result<Option<StoredRun>> {
    let connection = service
        .database
        .connection()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let mut statement = connection
        .prepare(
            "SELECT run_id, strategy, market, snapshot_source, snapshot_count, after_filter_count, \
             candidate_count, llm_ranked, daily_enriched, result_json, created_at \
             FROM screening_runs WHERE run_id = ?1",
        )
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let mut rows = statement
        .query_map([run_id], |row| {
            let result_json: String = row.get(9)?;
            Ok(StoredRun {
                run_id: row.get(0)?,
                strategy: row.get(1)?,
                market: row.get(2)?,
                snapshot_source: row.get(3)?,
                snapshot_count: row.get(4)?,
                after_filter_count: row.get(5)?,
                candidate_count: row.get(6)?,
                llm_ranked: row.get::<_, Option<i64>>(7)?.map(|value| value != 0),
                daily_enriched: row.get::<_, Option<i64>>(8)?.map(|value| value != 0),
                created_at: row.get(10)?,
                result: serde_json::from_str(&result_json).ok(),
            })
        })
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    match rows.next() {
        Some(row) => {
            Ok(Some(row.map_err(|error| {
                ScreeningError::Storage(error.to_string())
            })?))
        }
        None => Ok(None),
    }
}

/// A persisted screening saved view (name + strategy/market + params JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedView {
    pub id: i64,
    pub name: String,
    pub strategy: Option<String>,
    pub market: Option<String>,
    pub params: Value,
    pub created_at: String,
    pub updated_at: String,
}

pub struct SavedViewInput {
    pub name: String,
    pub strategy: Option<String>,
    pub market: Option<String>,
    pub params: Value,
}

fn validate_saved_view(input: &SavedViewInput) -> Result<(String, Option<String>, Option<String>)> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(ScreeningError::Validation("name must not be empty".into()));
    }
    let params_empty = match &input.params {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.trim().is_empty(),
        _ => false,
    };
    if params_empty {
        return Err(ScreeningError::Validation(
            "params must not be empty".into(),
        ));
    }
    let strategy = input
        .strategy
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let market = input
        .market
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok((name.to_owned(), strategy, market))
}

pub fn list_saved_views(service: &ScreeningService) -> Result<Vec<SavedView>> {
    let connection = service
        .database
        .connection()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let mut statement = connection
        .prepare(
            "SELECT id, name, strategy, market, params_json, \
             COALESCE(created_at, ''), COALESCE(updated_at, '') \
             FROM screening_saved_views ORDER BY id DESC",
        )
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let rows = statement
        .query_map([], |row| {
            let params_json: String = row.get(4)?;
            Ok(SavedView {
                id: row.get(0)?,
                name: row.get(1)?,
                strategy: row.get(2)?,
                market: row.get(3)?,
                params: serde_json::from_str(&params_json).unwrap_or(Value::Null),
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let mut views = Vec::new();
    for row in rows {
        views.push(row.map_err(|error| ScreeningError::Storage(error.to_string()))?);
    }
    Ok(views)
}

pub fn create_saved_view(service: &ScreeningService, input: SavedViewInput) -> Result<SavedView> {
    let (name, strategy, market) = validate_saved_view(&input)?;
    let params_json = serde_json::to_string(&input.params)
        .map_err(|error| ScreeningError::Validation(format!("invalid params: {error}")))?;
    let now = chrono::Utc::now().to_rfc3339();
    let connection = service
        .database
        .connection()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let existing: Option<i64> = connection
        .query_row(
            "SELECT id FROM screening_saved_views WHERE name = ?1 LIMIT 1",
            [name.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    if existing.is_some() {
        return Err(ScreeningError::Conflict(format!("已存在同名视图：{name}")));
    }
    connection
        .execute(
            "INSERT INTO screening_saved_views \
             (name, strategy, market, params_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            rusqlite::params![name, strategy, market, params_json, now],
        )
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let id = connection.last_insert_rowid();
    Ok(SavedView {
        id,
        name,
        strategy,
        market,
        params: input.params,
        created_at: now.clone(),
        updated_at: now,
    })
}

pub fn delete_saved_view(service: &ScreeningService, id: i64) -> Result<bool> {
    let connection = service
        .database
        .connection()
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    let deleted = connection
        .execute("DELETE FROM screening_saved_views WHERE id = ?1", [id])
        .map_err(|error| ScreeningError::Storage(error.to_string()))?;
    Ok(deleted > 0)
}

#[derive(Clone)]
pub struct ScreeningCore {
    manifest: PluginManifest,
    pub database: Arc<Database>,
}

impl ScreeningCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("screening-core")
                .name("Screening Core")
                .description(
                    "Stock screening strategies, L1 hard filters, L2 scoring, risk overlays, \
                     L3 scorecard and seeded selection variants",
                )
                .provides("screening.core")
                .capability("storage.sqlite:screening")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> ScreeningService {
        ScreeningService::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for ScreeningCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

/// Build a one-off validation error from a filter result (helper for callers).
pub fn filter_error_message(error: FilterError) -> String {
    error.to_string()
}

#[cfg(test)]
mod saved_view_tests {
    use super::*;

    fn service() -> ScreeningService {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        ScreeningService::new(db)
    }

    #[test]
    fn runs_persist_the_executed_definition_not_only_its_version() {
        let service = service();
        let result = service
            .screen(&ScreenRequest {
                strategy: "dual_low".into(),
                market: "cn".into(),
                max_output: None,
                rows: vec![],
                selection_seed: String::new(),
                post_analyzers: vec![],
                risk_enabled: false,
                portfolio_diversity_enabled: false,
            })
            .unwrap();
        let id = persist_run(&service, &result).unwrap();
        let stored = serde_json::to_value(get_run(&service, &id).unwrap().unwrap()).unwrap();
        assert_eq!(stored["result"]["strategy_definition"]["name"], "dual_low");
        assert_eq!(
            stored["result"]["strategy_checksum"].as_str().map(str::len),
            Some(64)
        );
    }

    #[test]
    fn saved_views_crud_and_validation() {
        let service = service();
        assert!(list_saved_views(&service).unwrap().is_empty());
        let empty_name = create_saved_view(
            &service,
            SavedViewInput {
                name: " ".into(),
                strategy: None,
                market: None,
                params: serde_json::json!({"strategy": "momentum"}),
            },
        )
        .unwrap_err();
        assert!(matches!(empty_name, ScreeningError::Validation(_)));
        let empty_params = create_saved_view(
            &service,
            SavedViewInput {
                name: "My view".into(),
                strategy: None,
                market: None,
                params: serde_json::json!({}),
            },
        )
        .unwrap_err();
        assert!(matches!(empty_params, ScreeningError::Validation(_)));
        let view = create_saved_view(
            &service,
            SavedViewInput {
                name: "My view".into(),
                strategy: Some("momentum".into()),
                market: Some("cn".into()),
                params: serde_json::json!({"strategy": "momentum", "max_results": 20}),
            },
        )
        .unwrap();
        assert!(view.id > 0);
        assert_eq!(view.name, "My view");
        assert_eq!(view.strategy.as_deref(), Some("momentum"));
        assert_eq!(view.market.as_deref(), Some("cn"));
        assert_eq!(view.params["max_results"], 20);
        let views = list_saved_views(&service).unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].id, view.id);
        let duplicate = create_saved_view(
            &service,
            SavedViewInput {
                name: " My view ".into(),
                strategy: Some("momentum".into()),
                market: Some("cn".into()),
                params: serde_json::json!({"strategy": "momentum"}),
            },
        )
        .unwrap_err();
        assert!(
            matches!(duplicate, ScreeningError::Conflict(ref message) if message.contains("已存在同名视图"))
        );
        assert_eq!(list_saved_views(&service).unwrap().len(), 1);
        assert!(delete_saved_view(&service, view.id).unwrap());
        assert!(!delete_saved_view(&service, view.id).unwrap());
        assert!(list_saved_views(&service).unwrap().is_empty());
        // Deleting a view frees its name for reuse.
        create_saved_view(
            &service,
            SavedViewInput {
                name: "My view".into(),
                strategy: None,
                market: None,
                params: serde_json::json!({"strategy": "momentum"}),
            },
        )
        .unwrap();
    }
}
