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

    /// Built-in strategy catalog (12 data packages compiled into the crate).
    pub fn strategies(&self) -> BTreeMap<String, models::Strategy> {
        load_builtin_strategies()
    }

    pub fn strategy_infos(&self) -> Vec<StrategyInfo> {
        list_strategies(&self.strategies())
    }

    pub(crate) fn resolve_strategy(&self, request: &ScreenRequest) -> Result<(Strategy, String)> {
        let strategies = self.strategies();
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

fn risk_max_penalty() -> f64 {
    15.0
}

fn pick_from_row(
    row: &Value,
    scored: &scorer::ScoredRow,
    rank: usize,
) -> Pick {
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
        Some(row) => Ok(Some(row.map_err(|error| ScreeningError::Storage(error.to_string()))?)),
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
        return Err(ScreeningError::Validation("params must not be empty".into()));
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
        return Err(ScreeningError::Conflict(format!(
            "已存在同名视图：{name}"
        )));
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
        assert!(matches!(duplicate, ScreeningError::Conflict(ref message) if message.contains("已存在同名视图")));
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
