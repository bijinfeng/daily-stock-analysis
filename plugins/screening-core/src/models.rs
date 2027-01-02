//! Data models ported from upstream `src/services/screening/models.py`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Stable factor order used by `_df_to_picks` and the API candidate payload.
pub const FACTOR_ORDER: [&str; 9] = [
    "value",
    "liquidity",
    "momentum",
    "reversal",
    "activity",
    "stability",
    "size",
    "theme_heat",
    "topic_alignment",
];

pub fn factor_score_column(factor: &str) -> Option<&'static str> {
    Some(match factor {
        "value" => "factor_value_score",
        "liquidity" => "factor_liquidity_score",
        "momentum" => "factor_momentum_score",
        "reversal" => "factor_reversal_score",
        "activity" => "factor_activity_score",
        "stability" => "factor_stability_score",
        "size" => "factor_size_score",
        "theme_heat" => "factor_theme_heat_score",
        "topic_alignment" => "factor_topic_alignment_score",
        _ => return None,
    })
}

/// Hard filter configuration. Field order mirrors the upstream dataclass so
/// snapshot checks are reported in the same deterministic order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HardFilterConfig {
    pub exclude_st: bool,
    pub price_min: Option<f64>,
    pub price_max: Option<f64>,
    pub amount_min: Option<f64>,
    pub market_cap_min: Option<f64>,
    pub market_cap_max: Option<f64>,
    pub pe_ttm_min: Option<f64>,
    pub pe_ttm_max: Option<f64>,
    pub pb_min: Option<f64>,
    pub pb_max: Option<f64>,
    pub volume_ratio_min: Option<f64>,
    pub turnover_rate_min: Option<f64>,
    pub change_pct_min: Option<f64>,
    pub change_pct_max: Option<f64>,
    pub change_60d_min: Option<f64>,
    pub change_60d_max: Option<f64>,
    pub require_ma_bullish: bool,
    pub require_price_above_ma20: bool,
    pub signal_score_min: Option<f64>,
    pub macd_status_whitelist: Option<Vec<String>>,
    pub rsi_status_whitelist: Option<Vec<String>>,
    pub breakout_20d_pct_min: Option<f64>,
    pub breakout_20d_pct_max: Option<f64>,
    pub range_20d_pct_max: Option<f64>,
    pub volume_ratio_20d_min: Option<f64>,
    pub volume_ratio_20d_max: Option<f64>,
    pub body_pct_min: Option<f64>,
    pub body_pct_max: Option<f64>,
    pub pullback_to_ma20_pct_min: Option<f64>,
    pub pullback_to_ma20_pct_max: Option<f64>,
    pub consolidation_days_20d_min: Option<f64>,
    pub consolidation_days_20d_max: Option<f64>,
    pub volatility_20d_pct_min: Option<f64>,
    pub volatility_20d_pct_max: Option<f64>,
    pub max_drawdown_20d_pct_min: Option<f64>,
    pub max_drawdown_20d_pct_max: Option<f64>,
    pub atr_20_pct_min: Option<f64>,
    pub atr_20_pct_max: Option<f64>,
}

impl Default for HardFilterConfig {
    fn default() -> Self {
        Self {
            exclude_st: true,
            price_min: None,
            price_max: None,
            amount_min: None,
            market_cap_min: None,
            market_cap_max: None,
            pe_ttm_min: None,
            pe_ttm_max: None,
            pb_min: None,
            pb_max: None,
            volume_ratio_min: None,
            turnover_rate_min: None,
            change_pct_min: None,
            change_pct_max: None,
            change_60d_min: None,
            change_60d_max: None,
            require_ma_bullish: false,
            require_price_above_ma20: false,
            signal_score_min: None,
            macd_status_whitelist: None,
            rsi_status_whitelist: None,
            breakout_20d_pct_min: None,
            breakout_20d_pct_max: None,
            range_20d_pct_max: None,
            volume_ratio_20d_min: None,
            volume_ratio_20d_max: None,
            body_pct_min: None,
            body_pct_max: None,
            pullback_to_ma20_pct_min: None,
            pullback_to_ma20_pct_max: None,
            consolidation_days_20d_min: None,
            consolidation_days_20d_max: None,
            volatility_20d_pct_min: None,
            volatility_20d_pct_max: None,
            max_drawdown_20d_pct_min: None,
            max_drawdown_20d_pct_max: None,
            atr_20_pct_min: None,
            atr_20_pct_max: None,
        }
    }
}

pub const HARD_FILTER_FIELDS: [&str; 38] = [
    "exclude_st",
    "price_min",
    "price_max",
    "amount_min",
    "market_cap_min",
    "market_cap_max",
    "pe_ttm_min",
    "pe_ttm_max",
    "pb_min",
    "pb_max",
    "volume_ratio_min",
    "turnover_rate_min",
    "change_pct_min",
    "change_pct_max",
    "change_60d_min",
    "change_60d_max",
    "require_ma_bullish",
    "require_price_above_ma20",
    "signal_score_min",
    "macd_status_whitelist",
    "rsi_status_whitelist",
    "breakout_20d_pct_min",
    "breakout_20d_pct_max",
    "range_20d_pct_max",
    "volume_ratio_20d_min",
    "volume_ratio_20d_max",
    "body_pct_min",
    "body_pct_max",
    "pullback_to_ma20_pct_min",
    "pullback_to_ma20_pct_max",
    "consolidation_days_20d_min",
    "consolidation_days_20d_max",
    "volatility_20d_pct_min",
    "volatility_20d_pct_max",
    "max_drawdown_20d_pct_min",
    "max_drawdown_20d_pct_max",
    "atr_20_pct_min",
    "atr_20_pct_max",
];

/// Daily K-line feature columns. The pipeline fills absent columns with
/// `null` once daily enrichment has been attempted, mirroring upstream
/// `daily.py`'s default feature matrix so filters fail instead of raising.
pub const DAILY_FEATURE_FIELDS: [&str; 16] = [
    "change_60d",
    "ma_bullish",
    "price_above_ma20",
    "signal_score",
    "macd_status",
    "rsi_status",
    "breakout_20d_pct",
    "range_20d_pct",
    "volume_ratio_20d",
    "body_pct",
    "pullback_to_ma20_pct",
    "consolidation_days_20d",
    "volatility_20d_pct",
    "max_drawdown_20d_pct",
    "atr_20_pct",
    "daily_quality_score",
];

impl HardFilterConfig {
    /// Treat absent (`None`), `false` and empty whitelists as inactive,
    /// exactly like `check_hard_filters`.
    pub fn is_active(&self, name: &str) -> bool {
        match name {
            "exclude_st" => self.exclude_st,
            "require_ma_bullish" => self.require_ma_bullish,
            "require_price_above_ma20" => self.require_price_above_ma20,
            "macd_status_whitelist" => self
                .macd_status_whitelist
                .as_ref()
                .is_some_and(|items| !items.is_empty()),
            "rsi_status_whitelist" => self
                .rsi_status_whitelist
                .as_ref()
                .is_some_and(|items| !items.is_empty()),
            other => self.numeric(other).is_some(),
        }
    }

    /// Active condition names in dataclass order.
    pub fn active_filter_names(&self) -> Vec<&'static str> {
        HARD_FILTER_FIELDS
            .iter()
            .copied()
            .filter(|name| self.is_active(name))
            .collect()
    }

    pub fn numeric(&self, name: &str) -> Option<f64> {
        Some(match name {
            "price_min" => self.price_min?,
            "price_max" => self.price_max?,
            "amount_min" => self.amount_min?,
            "market_cap_min" => self.market_cap_min?,
            "market_cap_max" => self.market_cap_max?,
            "pe_ttm_min" => self.pe_ttm_min?,
            "pe_ttm_max" => self.pe_ttm_max?,
            "pb_min" => self.pb_min?,
            "pb_max" => self.pb_max?,
            "volume_ratio_min" => self.volume_ratio_min?,
            "turnover_rate_min" => self.turnover_rate_min?,
            "change_pct_min" => self.change_pct_min?,
            "change_pct_max" => self.change_pct_max?,
            "change_60d_min" => self.change_60d_min?,
            "change_60d_max" => self.change_60d_max?,
            "signal_score_min" => self.signal_score_min?,
            "breakout_20d_pct_min" => self.breakout_20d_pct_min?,
            "breakout_20d_pct_max" => self.breakout_20d_pct_max?,
            "range_20d_pct_max" => self.range_20d_pct_max?,
            "volume_ratio_20d_min" => self.volume_ratio_20d_min?,
            "volume_ratio_20d_max" => self.volume_ratio_20d_max?,
            "body_pct_min" => self.body_pct_min?,
            "body_pct_max" => self.body_pct_max?,
            "pullback_to_ma20_pct_min" => self.pullback_to_ma20_pct_min?,
            "pullback_to_ma20_pct_max" => self.pullback_to_ma20_pct_max?,
            "consolidation_days_20d_min" => self.consolidation_days_20d_min?,
            "consolidation_days_20d_max" => self.consolidation_days_20d_max?,
            "volatility_20d_pct_min" => self.volatility_20d_pct_min?,
            "volatility_20d_pct_max" => self.volatility_20d_pct_max?,
            "max_drawdown_20d_pct_min" => self.max_drawdown_20d_pct_min?,
            "max_drawdown_20d_pct_max" => self.max_drawdown_20d_pct_max?,
            "atr_20_pct_min" => self.atr_20_pct_min?,
            "atr_20_pct_max" => self.atr_20_pct_max?,
            _ => return None,
        })
    }

    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "hard_filters must be an object".to_owned())?;
        for key in object.keys() {
            if !HARD_FILTER_FIELDS.contains(&key.as_str()) {
                return Err(format!("Unknown keys in hard_filters: {key}"));
            }
        }
        let mut filters = HardFilterConfig::default();
        for (key, raw) in object {
            filters.set_value(key, raw)?;
        }
        Ok(filters)
    }

    fn set_value(&mut self, key: &str, raw: &Value) -> Result<(), String> {
        let number = || -> Result<Option<f64>, String> {
            match raw {
                Value::Null => Ok(None),
                Value::Number(n) => n
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .map(Some)
                    .ok_or_else(|| format!("Invalid {key}: expected finite number")),
                Value::String(s) => s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(Some)
                    .ok_or_else(|| format!("Invalid {key}: expected finite number")),
                _ => Err(format!("Invalid {key}: expected finite number")),
            }
        };
        let boolean = || -> Result<bool, String> {
            match raw {
                Value::Bool(v) => Ok(*v),
                Value::Null => Ok(false),
                _ => Err(format!("Invalid {key}: expected boolean")),
            }
        };
        let whitelist = || -> Result<Option<Vec<String>>, String> {
            match raw {
                Value::Null => Ok(None),
                Value::Array(items) => Ok(Some(
                    items
                        .iter()
                        .map(|item| match item {
                            Value::String(s) => Ok(s.clone()),
                            other => Ok(other.to_string()),
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                )),
                _ => Err(format!("Invalid {key}: expected list")),
            }
        };
        match key {
            "exclude_st" => self.exclude_st = boolean()?,
            "require_ma_bullish" => self.require_ma_bullish = boolean()?,
            "require_price_above_ma20" => self.require_price_above_ma20 = boolean()?,
            "macd_status_whitelist" => self.macd_status_whitelist = whitelist()?,
            "rsi_status_whitelist" => self.rsi_status_whitelist = whitelist()?,
            other => {
                let value = number()?;
                let slot = match other {
                    "price_min" => &mut self.price_min,
                    "price_max" => &mut self.price_max,
                    "amount_min" => &mut self.amount_min,
                    "market_cap_min" => &mut self.market_cap_min,
                    "market_cap_max" => &mut self.market_cap_max,
                    "pe_ttm_min" => &mut self.pe_ttm_min,
                    "pe_ttm_max" => &mut self.pe_ttm_max,
                    "pb_min" => &mut self.pb_min,
                    "pb_max" => &mut self.pb_max,
                    "volume_ratio_min" => &mut self.volume_ratio_min,
                    "turnover_rate_min" => &mut self.turnover_rate_min,
                    "change_pct_min" => &mut self.change_pct_min,
                    "change_pct_max" => &mut self.change_pct_max,
                    "change_60d_min" => &mut self.change_60d_min,
                    "change_60d_max" => &mut self.change_60d_max,
                    "signal_score_min" => &mut self.signal_score_min,
                    "breakout_20d_pct_min" => &mut self.breakout_20d_pct_min,
                    "breakout_20d_pct_max" => &mut self.breakout_20d_pct_max,
                    "range_20d_pct_max" => &mut self.range_20d_pct_max,
                    "volume_ratio_20d_min" => &mut self.volume_ratio_20d_min,
                    "volume_ratio_20d_max" => &mut self.volume_ratio_20d_max,
                    "body_pct_min" => &mut self.body_pct_min,
                    "body_pct_max" => &mut self.body_pct_max,
                    "pullback_to_ma20_pct_min" => &mut self.pullback_to_ma20_pct_min,
                    "pullback_to_ma20_pct_max" => &mut self.pullback_to_ma20_pct_max,
                    "consolidation_days_20d_min" => &mut self.consolidation_days_20d_min,
                    "consolidation_days_20d_max" => &mut self.consolidation_days_20d_max,
                    "volatility_20d_pct_min" => &mut self.volatility_20d_pct_min,
                    "volatility_20d_pct_max" => &mut self.volatility_20d_pct_max,
                    "max_drawdown_20d_pct_min" => &mut self.max_drawdown_20d_pct_min,
                    "max_drawdown_20d_pct_max" => &mut self.max_drawdown_20d_pct_max,
                    "atr_20_pct_min" => &mut self.atr_20_pct_min,
                    "atr_20_pct_max" => &mut self.atr_20_pct_max,
                    _ => return Err(format!("Unknown keys in hard_filters: {other}")),
                };
                *slot = value;
            }
        }
        Ok(())
    }
}

/// Mirror upstream `filters_for_market`: US runs never apply `exclude_st`
/// (tickers such as COST/FAST would otherwise match `ST`).
pub fn filters_for_market(filters: &HardFilterConfig, market: &str) -> HardFilterConfig {
    let normalized = market.trim().to_lowercase();
    if normalized == "us" && filters.exclude_st {
        let mut copy = filters.clone();
        copy.exclude_st = false;
        copy
    } else {
        filters.clone()
    }
}

/// Mirror upstream `without_daily_filters`.
pub fn without_daily_filters(filters: &HardFilterConfig) -> HardFilterConfig {
    HardFilterConfig {
        change_60d_min: None,
        change_60d_max: None,
        require_ma_bullish: false,
        require_price_above_ma20: false,
        signal_score_min: None,
        macd_status_whitelist: None,
        rsi_status_whitelist: None,
        breakout_20d_pct_min: None,
        breakout_20d_pct_max: None,
        range_20d_pct_max: None,
        volume_ratio_20d_min: None,
        volume_ratio_20d_max: None,
        body_pct_min: None,
        body_pct_max: None,
        pullback_to_ma20_pct_min: None,
        pullback_to_ma20_pct_max: None,
        consolidation_days_20d_min: None,
        consolidation_days_20d_max: None,
        volatility_20d_pct_min: None,
        volatility_20d_pct_max: None,
        max_drawdown_20d_pct_min: None,
        max_drawdown_20d_pct_max: None,
        atr_20_pct_min: None,
        atr_20_pct_max: None,
        ..filters.clone()
    }
}

/// Mirror upstream `requires_daily_features`.
pub fn requires_daily_features(filters: &HardFilterConfig) -> bool {
    filters.change_60d_min.is_some()
        || filters.change_60d_max.is_some()
        || filters.require_ma_bullish
        || filters.require_price_above_ma20
        || filters.signal_score_min.is_some()
        || filters
            .macd_status_whitelist
            .as_ref()
            .is_some_and(|v| !v.is_empty())
        || filters
            .rsi_status_whitelist
            .as_ref()
            .is_some_and(|v| !v.is_empty())
        || filters.breakout_20d_pct_min.is_some()
        || filters.breakout_20d_pct_max.is_some()
        || filters.range_20d_pct_max.is_some()
        || filters.volume_ratio_20d_min.is_some()
        || filters.volume_ratio_20d_max.is_some()
        || filters.body_pct_min.is_some()
        || filters.body_pct_max.is_some()
        || filters.pullback_to_ma20_pct_min.is_some()
        || filters.pullback_to_ma20_pct_max.is_some()
        || filters.consolidation_days_20d_min.is_some()
        || filters.consolidation_days_20d_max.is_some()
        || filters.volatility_20d_pct_min.is_some()
        || filters.volatility_20d_pct_max.is_some()
        || filters.max_drawdown_20d_pct_min.is_some()
        || filters.max_drawdown_20d_pct_max.is_some()
        || filters.atr_20_pct_min.is_some()
        || filters.atr_20_pct_max.is_some()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreeningConfig {
    pub enabled: bool,
    pub market_scope: Vec<String>,
    pub hard_filters: HardFilterConfig,
    pub tech_weight: f64,
    /// Ordered factor weights (insertion order preserved for float summation).
    pub factor_weights: Vec<(String, f64)>,
    pub scoring_profile: Map<String, Value>,
    pub risk_profile: Map<String, Value>,
    pub portfolio_profile: Map<String, Value>,
    pub scorecard_profile: Map<String, Value>,
    pub event_profile: Map<String, Value>,
    pub ranking_hints: String,
    pub max_output: i64,
}

impl Default for ScreeningConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            market_scope: vec!["cn".to_owned()],
            hard_filters: HardFilterConfig::default(),
            tech_weight: 0.35,
            factor_weights: Vec::new(),
            scoring_profile: Map::new(),
            risk_profile: Map::new(),
            portfolio_profile: Map::new(),
            scorecard_profile: Map::new(),
            event_profile: Map::new(),
            ranking_hints: String::new(),
            max_output: 5,
        }
    }
}

impl ScreeningConfig {
    pub fn factor_weight(&self, factor: &str) -> f64 {
        self.factor_weights
            .iter()
            .find(|(name, _)| name == factor)
            .map(|(_, value)| *value)
            .unwrap_or(0.0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategyStyle {
    pub risk_profile: String,
    pub holding_period: String,
    pub execution_style: String,
    pub market_regime: Vec<String>,
    pub capital_profile: String,
    pub ui_badge: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Strategy {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub version: String,
    /// SHA-256 of the canonical parsed definition before service revision assignment.
    #[serde(default)]
    pub checksum: String,
    /// YAML-declared version, distinct from a custom service-controlled revision.
    #[serde(default)]
    pub declared_version: Option<String>,
    pub category: String,
    pub tags: Vec<String>,
    pub analysis_skills: Vec<String>,
    pub style: StrategyStyle,
    pub screening: ScreeningConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrategyInfo {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub version: String,
    /// SHA-256 of the canonical parsed definition before service revision assignment.
    #[serde(default)]
    pub checksum: String,
    /// YAML-declared version, distinct from a custom service-controlled revision.
    #[serde(default)]
    pub declared_version: Option<String>,
    pub category: String,
    pub tags: Vec<String>,
    pub market_scope: Vec<String>,
    pub analysis_skills: Vec<String>,
    pub requires_daily_features: bool,
    pub data_requirements: Vec<String>,
    pub required_snapshot_fields: Vec<String>,
    pub required_daily_fields: Vec<String>,
    pub active_filters: Vec<String>,
    pub factor_weights: Vec<(String, f64)>,
    pub profile_keys: BTreeMap<String, Vec<String>>,
    pub style: StrategyStyle,
}

/// Ordered factor-score map. Serializes as a regular JSON object while
/// preserving insertion order for deterministic explanation text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FactorScores(pub Vec<(String, f64)>);

impl FactorScores {
    pub fn get(&self, name: &str) -> Option<f64> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| *value)
    }

    pub fn set(&mut self, name: &str, value: f64) {
        if let Some(slot) = self.0.iter_mut().find(|(key, _)| key == name) {
            slot.1 = value;
        } else {
            self.0.push((name.to_owned(), value));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for FactorScores {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for FactorScores {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = BTreeMap::<String, f64>::deserialize(deserializer)?;
        Ok(FactorScores(map.into_iter().collect()))
    }
}

/// One ranked screening candidate. Mirrors the upstream `Pick` dataclass for
/// every field the factor pipeline, risk/portfolio overlays, scorecard and
/// output normalization touch.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pick {
    pub rank: i64,
    pub code: String,
    pub name: String,
    pub final_score: f64,
    pub screen_score: f64,
    pub llm_score: Option<f64>,
    pub ranking_reason: String,
    pub risk_summary: String,
    pub price: f64,
    pub change_pct: f64,
    pub amount: f64,
    pub total_mv: Option<f64>,
    pub turnover_rate: Option<f64>,
    pub volume_ratio: Option<f64>,
    pub pe_ratio: Option<f64>,
    pub pb_ratio: Option<f64>,
    pub industry: String,
    pub concepts: String,
    pub industry_rank: Option<i64>,
    pub industry_change_pct: Option<f64>,
    pub industry_heat_score: Option<f64>,
    pub concept_heat_score: Option<f64>,
    pub board_heat_score: Option<f64>,
    pub board_heat_latest_score: Option<f64>,
    pub board_heat_trend_score: Option<f64>,
    pub board_heat_persistence_score: Option<f64>,
    pub board_heat_cooling_score: Option<f64>,
    pub board_heat_observations: Option<i64>,
    pub board_heat_state: String,
    pub board_heat_summary: String,
    pub change_60d: Option<f64>,
    pub signal_score: Option<f64>,
    pub ma_bullish: Option<bool>,
    pub price_above_ma20: Option<bool>,
    pub macd_status: String,
    pub rsi_status: String,
    pub breakout_20d_pct: Option<f64>,
    pub range_20d_pct: Option<f64>,
    pub volume_ratio_20d: Option<f64>,
    pub body_pct: Option<f64>,
    pub pullback_to_ma20_pct: Option<f64>,
    pub consolidation_days_20d: Option<i64>,
    pub volatility_20d_pct: Option<f64>,
    pub max_drawdown_20d_pct: Option<f64>,
    pub atr_20_pct: Option<f64>,
    pub daily_quality_score: Option<f64>,
    pub daily_quality_flags: String,
    pub daily_source: String,
    pub factor_scores: FactorScores,
    pub llm_confidence: Option<f64>,
    pub llm_sector: String,
    pub llm_theme: String,
    pub llm_tags: Vec<String>,
    pub llm_catalysts: Vec<String>,
    pub llm_risks: Vec<String>,
    pub llm_thesis: String,
    pub llm_style_fit: String,
    pub llm_watch_items: Vec<String>,
    pub llm_invalidators: Vec<String>,
    pub risk_score: Option<f64>,
    pub risk_level: String,
    pub risk_penalty: f64,
    pub risk_flags: Vec<String>,
    pub excluded_by_risk: bool,
    pub portfolio_penalty: f64,
    pub portfolio_flags: Vec<String>,
    pub post_analysis_status: BTreeMap<String, String>,
    pub post_analysis_summaries: BTreeMap<String, String>,
    pub post_analysis_score_deltas: BTreeMap<String, f64>,
    pub post_analysis_tags: Vec<String>,
    pub deep_analysis_status: String,
    pub deep_analysis_risk_flags: Vec<String>,
}

/// Embedded golden fixture folder is development-only; runtime loading is
/// from `assets/strategies` via `include_str!` in `strategy.rs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenResult {
    pub strategy: String,
    pub market: String,
    pub strategy_version: String,
    #[serde(default)]
    pub strategy_checksum: String,
    /// The exact resolved definition executed by this run, never a catalog lookup.
    #[serde(default)]
    pub strategy_definition: Option<Strategy>,
    pub strategy_category: String,
    pub analysis_skills: Vec<String>,
    pub effective_factor_weights: Vec<(String, f64)>,
    pub snapshot_count: usize,
    pub after_filter_count: usize,
    pub picks: Vec<Pick>,
    pub run_id: String,
    pub llm_ranked: bool,
    pub ranking_mode: String,
    pub degradation: Vec<String>,
    pub snapshot_source: String,
    pub source_errors: Vec<String>,
    pub post_analyzers: Vec<String>,
    pub daily_enriched: bool,
    pub daily_enrich_count: i64,
    pub risk_enabled: bool,
    pub portfolio_diversity_enabled: bool,
    pub portfolio_concentration_notes: Vec<String>,
    pub result_variant_applied: bool,
    pub result_variant_pool_size: i64,
    pub result_variant_rotated_slots: i64,
}
