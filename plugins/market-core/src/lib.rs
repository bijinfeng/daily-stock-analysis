//! Domain kernel for market data. It knows finance DTOs and provider contracts, never the host.

pub mod stock_input;
pub mod symbol;
pub mod vision;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, PluginState, Result};
use dsa_service_storage::Database;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// Sent to providers by [`MarketRegistry::lookup_quote`] so one provider's
/// failed or slow response never blocks the whole fallback chain.
pub const DEFAULT_PROVIDER_TIMEOUT: Duration = Duration::from_secs(8);
/// End-to-end budget, shared by every provider and persistent cache operation.
pub const DEFAULT_LOOKUP_TIMEOUT: Duration = Duration::from_secs(16);
pub const DEFAULT_HISTORY_MAX_AGE_SECONDS: u64 = 86_400;
const SQLITE_RESERVE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Freshness {
    pub source: String,
    pub fetched_at: Option<i64>,
    pub age_seconds: Option<u64>,
    pub stale: bool,
    pub max_age_seconds: u64,
    pub cache: String,
}

impl Freshness {
    fn at(source: String, fetched_at: Option<i64>, max_age_seconds: u64, cache: &str) -> Self {
        Self::at_time(
            source,
            fetched_at,
            max_age_seconds,
            cache,
            chrono::Utc::now().timestamp(),
        )
    }

    fn at_time(
        source: String,
        fetched_at: Option<i64>,
        max_age_seconds: u64,
        cache: &str,
        now: i64,
    ) -> Self {
        let age_seconds = fetched_at
            .filter(|at| *at >= 0 && *at <= now)
            .map(|at| (now - at) as u64);
        Self {
            source,
            fetched_at,
            age_seconds,
            stale: age_seconds.is_none_or(|age| age > max_age_seconds),
            max_age_seconds,
            cache: cache.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketData<T> {
    pub data: T,
    pub freshness: Freshness,
}

/// Acquisition timestamp of the oldest returned row; unknown if any row is unknown.
#[derive(Debug, Clone)]
pub struct HistorySnapshot {
    pub bars: Vec<DailyBar>,
    pub fetched_at: Option<i64>,
}

#[derive(Clone)]
struct CacheEntry<T> {
    at: tokio::time::Instant,
    value: MarketData<T>,
}

impl<T: Clone> CacheEntry<T> {
    fn get(&self, ttl: Duration, max_age: u64) -> Option<MarketData<T>> {
        if self.at.elapsed() >= ttl {
            return None;
        }
        let mut value = self.value.clone();
        let mut freshness = Freshness::at(
            value.freshness.source.clone(),
            value.freshness.fetched_at,
            max_age,
            "memory",
        );
        // Monotonic elapsed time also prevents a backwards wall-clock adjustment
        // from rejuvenating a value already held in memory.
        if let (Some(age), Some(initial)) = (freshness.age_seconds, value.freshness.age_seconds) {
            freshness.age_seconds =
                Some(age.max(initial.saturating_add(self.at.elapsed().as_secs())));
            freshness.stale = freshness.age_seconds.is_none_or(|age| age > max_age);
        }
        if freshness.stale {
            return None;
        }
        value.freshness = freshness;
        Some(value)
    }
}

fn lookup_error(message: impl Into<String>) -> dsa_plugin_api::PluginError {
    dsa_plugin_api::PluginError::Lifecycle {
        plugin: "market-core".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: message.into(),
    }
}

/// Default provider priority, matching upstream `data_provider`.
/// Lower numbers are tried first; `DSA_MARKET_PROVIDER_ORDER` still wins.
pub const DEFAULT_PROVIDER_PRIORITY: &[(&str, u8)] = &[
    ("market.efinance", 0),
    ("market.akshare", 1),
    ("market.tushare", 2),
    ("market.pytdx", 2),
    ("market.tickflow", 2),
    ("market.finnhub", 2),
    ("market.futu", 2),
    ("market.baostock", 3),
    ("market.alphavantage", 3),
    ("market.yfinance", 4),
    ("market.longbridge", 5),
    ("market.tencent", 5),
    ("market.sina", 6),
    ("market.eastmoney", 6),
    ("market.stooq", 7),
    ("market.tw_institutional", 8),
    ("market.tickplus", 8),
    ("market.miaoxiang", 90),
    ("market.hithink", 100),
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub symbol: String,
    pub name: String,
    pub price: f64,
    pub prev_close: f64,
    pub change: f64,
    pub change_percent: f64,
    #[serde(default)]
    pub open: Option<f64>,
    #[serde(default)]
    pub high: Option<f64>,
    #[serde(default)]
    pub low: Option<f64>,
    pub volume: f64,
    pub amount: Option<f64>,
    pub source: String,
    #[serde(default)]
    pub market: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    pub as_of: String,
}

impl Quote {
    /// Timestamp surfaced as `update_time`. Providers that do not report a
    /// usable as-of value fall back to the fetch time so the UI never renders
    /// an empty "更新于 —" label.
    pub fn effective_as_of(&self) -> String {
        let trimmed = self.as_of.trim();
        let unusable = trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("nan")
            || trimmed.eq_ignore_ascii_case("null")
            || trimmed == "0";
        if unusable {
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
        } else {
            trimmed.to_owned()
        }
    }

    /// Projects the internal quote onto the original `/api/v1/stocks/{code}/quote`
    /// response shape (`StockQuote` in the upstream Pydantic schema).
    pub fn to_legacy_json(&self) -> serde_json::Value {
        serde_json::json!({
            "stock_code": self.symbol,
            "stock_name": self.name,
            "current_price": self.price,
            "change": self.change,
            "change_percent": self.change_percent,
            "open": self.open,
            "high": self.high,
            "low": self.low,
            "prev_close": self.prev_close,
            "volume": self.volume,
            "amount": self.amount,
            "update_time": self.effective_as_of(),
        })
    }
}

/// Institutional net buying/selling, in signed shares. This is not a price
/// quote or OHLC bar and must never enter the price fallback/cache path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstitutionalFlow {
    pub symbol: String,
    pub name: String,
    pub trade_date: String,
    pub foreign_net: i64,
    pub trust_net: i64,
    pub dealer_net: i64,
    pub total_net: i64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DailyBar {
    pub symbol: String,
    pub trade_date: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: Option<f64>,
    pub source: String,
    #[serde(default)]
    pub prev_close: Option<f64>,
}

impl DailyBar {
    /// Projects a bar onto the original `KLineData` response shape.
    pub fn to_legacy_json(&self) -> serde_json::Value {
        serde_json::json!({
            "date": self.trade_date,
            "open": self.open,
            "high": self.high,
            "low": self.low,
            "close": self.close,
            "volume": self.volume,
            "amount": self.amount,
            "change_percent": self.change_percent(),
        })
    }

    /// Percent change against the previous bar, when a previous close is known.
    pub fn change_percent(&self) -> Option<f64> {
        self.prev_close
            .filter(|value| *value != 0.0)
            .map(|value| (self.close - value) / value * 100.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderHealth {
    pub id: String,
    pub healthy: bool,
    pub latency_ms: Option<u64>,
    pub last_error: Option<String>,
}

/// Capability-bound operations a provider declares it can serve. A provider
/// that only returns quotes is skipped during history fallback instead of
/// spending a timeout budget first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOperation {
    Quote,
    History,
}

/// Why a provider cannot serve a capability. This is deliberately separate
/// from transport errors so callers can distinguish an unavailable route from
/// a failed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityUnavailable {
    UnsupportedMarket,
    UnsupportedOperation,
    MissingConfiguration,
    NotImplemented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityAvailability {
    Available,
    Unavailable(CapabilityUnavailable),
}

impl CapabilityAvailability {
    pub fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeUnit {
    Shares,
    Lots,
    Native,
}

impl VolumeUnit {
    /// Converts a protocol lot count to shares. Shares and native values are
    /// intentionally passed through because native protocols define their own
    /// unit and must not inherit a mainland lot convention.
    pub fn to_shares(self, value: f64) -> f64 {
        match self {
            Self::Lots => value * 100.0,
            Self::Shares | Self::Native => value,
        }
    }
}

/// Pure conversion helper for providers whose protocol explicitly reports lots.
pub fn convert_volume(value: f64, unit: VolumeUnit) -> f64 {
    unit.to_shares(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmountUnit {
    Currency,
    Native,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdjustmentMode {
    None,
    Forward,
    Qfq,
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AdjustmentSpec {
    pub mode: AdjustmentMode,
    pub factor: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataUnits {
    pub volume: VolumeUnit,
    pub amount: AmountUnit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderCapability {
    pub provider: String,
    pub market: symbol::Market,
    pub operation: ProviderOperation,
    pub availability: CapabilityAvailability,
    pub units: DataUnits,
    pub adjustment: AdjustmentSpec,
}

impl ProviderCapability {
    pub fn is_available(&self) -> bool {
        self.availability.is_available()
    }
}

/// Explicit FX contract. Stock symbol support does not imply FX support.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FxRate {
    pub from_currency: String,
    pub to_currency: String,
    pub rate: f64,
    pub rate_date: String,
    pub source: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub enum FxLookup {
    Unsupported,
    Failed(String),
    Rate(FxRate),
}

#[async_trait]
pub trait MarketDataProvider: Send + Sync {
    /// Supplementary signed-share data is opt-in, independent of price support.
    fn supports_institutional_flow(&self, _symbol: &str) -> bool {
        false
    }

    async fn institutional_flow(&self, _symbol: &str) -> Result<Option<InstitutionalFlow>> {
        Ok(None)
    }

    fn supports_fx(&self, _from: &str, _to: &str) -> bool {
        false
    }

    async fn fx_rate(&self, _from: &str, _to: &str, _as_of: &str) -> Result<Option<FxRate>> {
        Ok(None)
    }

    /// Optional response-level availability. Legacy providers retain the original
    /// `None` => failed semantics; reference feeds can explicitly distinguish an
    /// unavailable date/currency from transport or malformed-response failures.
    async fn fx_lookup(&self, from: &str, to: &str, as_of: &str) -> Result<FxLookup> {
        Ok(match self.fx_rate(from, to, as_of).await? {
            Some(rate) => FxLookup::Rate(rate),
            None => FxLookup::Failed("FX provider returned no rate".into()),
        })
    }

    fn id(&self) -> &str;
    async fn quote(&self, symbol: &str) -> Result<Quote>;
    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>>;
    fn health(&self) -> ProviderHealth;

    /// Whether this provider can serve the operation for the symbol's market.
    /// Defaults to true; adapters narrow it where their upstream API does.
    fn supports(&self, _symbol: &str, _operation: ProviderOperation) -> bool {
        true
    }

    /// Typed capability metadata for a symbol and operation. The default keeps
    /// legacy providers source-compatible and maps their boolean support into
    /// an explicit availability result.
    fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
        let availability = if self.supports(symbol, operation) {
            CapabilityAvailability::Available
        } else {
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        };
        ProviderCapability {
            provider: self.id().to_owned(),
            market: symbol::market_of(symbol),
            operation,
            availability,
            units: DataUnits {
                volume: VolumeUnit::Native,
                amount: AmountUnit::Native,
            },
            adjustment: AdjustmentSpec {
                mode: AdjustmentMode::Native,
                factor: None,
            },
        }
    }
}

/// Persistent fallback for daily bars. Implementations belong in the plugin
/// layer; the generic storage crate only owns the SQLite connection and ledger.
pub trait HistoryStore: Send + Sync {
    fn load(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>>;
    fn save(&self, bars: &[DailyBar]) -> Result<()>;
    /// Preserve acquisition time even when persistence starts after a queue wait.
    /// Legacy stores remain compatible and report unknown age via `load_snapshot`.
    fn save_with_fetched_at(&self, bars: &[DailyBar], _fetched_at: Option<i64>) -> Result<()> {
        self.save(bars)
    }
    fn load_snapshot(&self, symbol: &str, days: usize) -> Result<HistorySnapshot> {
        Ok(HistorySnapshot {
            bars: self.load(symbol, days)?,
            fetched_at: None,
        })
    }
}

/// SQLite-backed `stock_daily` cache. Mirrors the upstream column names so an
/// imported legacy database can be read without a second conversion layer.
pub struct SqliteHistoryStore {
    db: Arc<Database>,
}

impl SqliteHistoryStore {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

impl HistoryStore for SqliteHistoryStore {
    fn load(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        Ok(self.load_snapshot(symbol, days)?.bars)
    }

    fn load_snapshot(&self, symbol: &str, days: usize) -> Result<HistorySnapshot> {
        let code = symbol::normalize(symbol);
        let conn = self.db.connection().map_err(storage_error)?;
        let sqlite_error = |error: rusqlite::Error| storage_error(error.into());
        let mut stmt = conn
            .prepare(
                "SELECT date, open, high, low, close, volume, amount, pct_chg, data_source, fetched_at \
                 FROM stock_daily WHERE code = ?1 AND close IS NOT NULL \
                 ORDER BY date DESC LIMIT ?2",
            )
            .map_err(sqlite_error)?;
        let row_code = code.clone();
        let rows = stmt
            .query_map(rusqlite::params![code, days as i64], |row| {
                Ok((
                    DailyBar {
                        symbol: row_code.clone(),
                        trade_date: row.get::<_, String>(0)?,
                        open: row.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
                        high: row.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                        low: row.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                        close: row.get::<_, f64>(4)?,
                        volume: row.get::<_, Option<f64>>(5)?.unwrap_or(0.0),
                        amount: row.get(6)?,
                        source: row
                            .get::<_, Option<String>>(8)?
                            .unwrap_or_else(|| "stock_daily".into()),
                        prev_close: None,
                    },
                    row.get::<_, Option<i64>>(9)?,
                ))
            })
            .map_err(sqlite_error)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(sqlite_error)?;
        let now = chrono::Utc::now().timestamp();
        let fetched_at = if rows.iter().any(|(_, at)| at.is_none()) {
            None
        } else if let Some(invalid) = rows
            .iter()
            .filter_map(|(_, at)| *at)
            .find(|at| *at < 0 || *at > now)
        {
            Some(invalid)
        } else {
            rows.iter().filter_map(|(_, at)| *at).min()
        };
        let mut bars: Vec<_> = rows.into_iter().map(|(bar, _)| bar).collect();
        bars.reverse();
        for index in 1..bars.len() {
            bars[index].prev_close = Some(bars[index - 1].close);
        }
        Ok(HistorySnapshot { bars, fetched_at })
    }

    fn save(&self, bars: &[DailyBar]) -> Result<()> {
        self.save_with_fetched_at(bars, Some(chrono::Utc::now().timestamp()))
    }

    fn save_with_fetched_at(&self, bars: &[DailyBar], fetched_at: Option<i64>) -> Result<()> {
        let mut conn = self.db.connection().map_err(storage_error)?;
        let sqlite_error = |error: rusqlite::Error| storage_error(error.into());
        let tx = conn.transaction().map_err(sqlite_error)?;
        for bar in bars {
            tx.execute(
                "INSERT INTO stock_daily \
                 (code, date, open, high, low, close, volume, amount, pct_chg, data_source, canonical_id, fetched_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?1, ?11) \
                 ON CONFLICT(code, date) DO UPDATE SET \
                 open=excluded.open, high=excluded.high, low=excluded.low, close=excluded.close, \
                 volume=excluded.volume, amount=excluded.amount, pct_chg=excluded.pct_chg, \
                 data_source=excluded.data_source, fetched_at=excluded.fetched_at",
                (
                    symbol::normalize(&bar.symbol),
                    &bar.trade_date,
                    bar.open,
                    bar.high,
                    bar.low,
                    bar.close,
                    bar.volume,
                    bar.amount,
                    bar.change_percent(),
                    &bar.source,
                    fetched_at,
                ),
            )
            .map_err(sqlite_error)?;
        }
        tx.commit().map_err(sqlite_error)?;
        Ok(())
    }
}

fn storage_error(error: dsa_service_storage::StorageError) -> dsa_plugin_api::PluginError {
    dsa_plugin_api::PluginError::Lifecycle {
        plugin: "market-core".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: format!("history cache: {error}"),
    }
}

#[derive(Default)]
pub struct MarketRegistry {
    providers: RwLock<BTreeMap<String, Arc<dyn MarketDataProvider>>>,
    disabled: RwLock<std::collections::BTreeSet<String>>,
    history_store: RwLock<Option<Arc<dyn HistoryStore>>>,
    health: RwLock<BTreeMap<String, ProviderHealth>>,
    quote_cache: RwLock<BTreeMap<String, CacheEntry<Quote>>>,
    history_cache: RwLock<BTreeMap<String, CacheEntry<Vec<DailyBar>>>>,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
}

impl MarketRegistry {
    /// Only explicitly opted-in providers are queried. Invalid responses never reach storage.
    pub async fn lookup_fx(&self, from: &str, to: &str, as_of: &str) -> FxLookup {
        self.lookup_fx_until(
            from,
            to,
            as_of,
            tokio::time::Instant::now() + DEFAULT_LOOKUP_TIMEOUT,
        )
        .await
    }

    /// A refresh shares one provider-lookup budget across every requested pair.
    /// Persistence is performed by the caller after this network phase.
    pub async fn lookup_fx_pairs(&self, pairs: &[(String, String)], as_of: &str) -> Vec<FxLookup> {
        let deadline = tokio::time::Instant::now() + DEFAULT_LOOKUP_TIMEOUT;
        let mut results = Vec::with_capacity(pairs.len());
        for (from, to) in pairs {
            results.push(self.lookup_fx_until(from, to, as_of, deadline).await);
        }
        results
    }

    async fn lookup_fx_until(
        &self,
        from: &str,
        to: &str,
        as_of: &str,
        deadline: tokio::time::Instant,
    ) -> FxLookup {
        if tokio::time::Instant::now() >= deadline {
            return FxLookup::Failed("FX lookup timed out (shared lookup budget)".into());
        }
        let from = from.trim().to_ascii_uppercase();
        let to = to.trim().to_ascii_uppercase();
        let mut error = None;
        for (from, to) in [(from.as_str(), to.as_str()), (to.as_str(), from.as_str())] {
            for id in self.default_order() {
                let Some(provider) = self.provider(&id) else {
                    continue;
                };
                if !provider.supports_fx(from, to) {
                    continue;
                }
                let started = tokio::time::Instant::now();
                if started >= deadline {
                    return FxLookup::Failed("FX lookup timed out (shared lookup budget)".into());
                }
                let result = tokio::time::timeout_at(
                    deadline.min(started + DEFAULT_PROVIDER_TIMEOUT),
                    provider.fx_lookup(from, to, as_of),
                )
                .await;
                let message = match result {
                    Ok(Ok(FxLookup::Unsupported)) => {
                        self.record(&id, true, started.elapsed().as_millis() as u64, None);
                        continue;
                    }
                    Ok(Ok(FxLookup::Failed(message))) => message,
                    Ok(Ok(FxLookup::Rate(rate)))
                        if rate.rate.is_finite()
                            && rate.rate > 0.0
                            && rate.from_currency == from
                            && rate.to_currency == to
                            && chrono::NaiveDate::parse_from_str(&rate.rate_date, "%Y-%m-%d")
                                .is_ok()
                            && rate.rate_date.as_str() <= as_of
                            && !rate.source.trim().is_empty()
                            && chrono::DateTime::parse_from_rfc3339(&rate.updated_at).is_ok() =>
                    {
                        self.record(&id, true, started.elapsed().as_millis() as u64, None);
                        return FxLookup::Rate(rate);
                    }
                    Ok(Ok(FxLookup::Rate(_))) => "invalid FX response".into(),
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "FX provider timed out".into(),
                };
                self.record(
                    &id,
                    false,
                    started.elapsed().as_millis() as u64,
                    Some(message.clone()),
                );
                error = Some(message);
            }
        }
        error.map(FxLookup::Failed).unwrap_or(FxLookup::Unsupported)
    }

    pub fn attach_history_store(&self, store: Arc<dyn HistoryStore>) {
        *self
            .history_store
            .write()
            .expect("market history store poisoned") = Some(store);
    }

    pub fn register(&self, provider: Arc<dyn MarketDataProvider>) {
        let id = provider.id().to_owned();
        let health = provider.health();
        self.providers
            .write()
            .expect("market registry poisoned")
            .insert(id.clone(), provider);
        self.health
            .write()
            .expect("market health poisoned")
            .insert(id, health);
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) {
        if enabled {
            self.disabled
                .write()
                .expect("market disabled poisoned")
                .remove(id);
        } else {
            self.disabled
                .write()
                .expect("market disabled poisoned")
                .insert(id.to_owned());
            self.clear_cache();
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        !self
            .disabled
            .read()
            .expect("market disabled poisoned")
            .contains(id)
    }

    pub fn provider(&self, id: &str) -> Option<Arc<dyn MarketDataProvider>> {
        if !self.is_enabled(id) {
            return None;
        }
        self.providers
            .read()
            .expect("market registry poisoned")
            .get(id)
            .cloned()
    }

    /// Returns typed capability metadata for an enabled provider.
    pub fn capability(
        &self,
        provider: &str,
        symbol: &str,
        operation: ProviderOperation,
    ) -> Option<ProviderCapability> {
        self.provider(provider)
            .map(|provider| provider.capability(symbol, operation))
    }

    pub fn ids(&self) -> Vec<String> {
        self.providers
            .read()
            .expect("market registry poisoned")
            .keys()
            .cloned()
            .collect()
    }

    /// Default fallback order: configured providers first, then providers by
    /// upstream priority, then any remaining provider in id order.
    pub fn default_order(&self) -> Vec<String> {
        let configured = std::env::var("DSA_MARKET_PROVIDER_ORDER").unwrap_or_default();
        self.default_order_with(&configured)
    }

    fn default_order_with(&self, configured: &str) -> Vec<String> {
        let mut order: Vec<String> = configured
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| {
                if id.starts_with("market.") {
                    id.to_owned()
                } else {
                    format!("market.{id}")
                }
            })
            .filter(|id| self.provider(id).is_some())
            .collect();
        let mut enabled = self.ids();
        enabled.sort_by_key(|id| {
            DEFAULT_PROVIDER_PRIORITY
                .iter()
                .position(|(name, _)| *name == id)
                .unwrap_or(usize::MAX)
        });
        for id in enabled {
            if !order.contains(&id) {
                order.push(id);
            }
        }
        order
    }

    fn record(&self, id: &str, healthy: bool, latency_ms: u64, error: Option<String>) {
        self.health
            .write()
            .expect("market health poisoned")
            .insert(
                id.to_owned(),
                ProviderHealth {
                    id: id.to_owned(),
                    healthy,
                    latency_ms: Some(latency_ms),
                    last_error: error,
                },
            );
    }

    pub fn health_snapshot(&self) -> Vec<ProviderHealth> {
        self.health
            .read()
            .expect("market health poisoned")
            .values()
            .cloned()
            .collect()
    }

    pub fn cache_stats(&self) -> (u64, u64) {
        (
            self.cache_hits.load(Ordering::Relaxed),
            self.cache_misses.load(Ordering::Relaxed),
        )
    }

    pub fn clear_cache(&self) {
        self.quote_cache.write().expect("market cache poisoned").clear();
        self.history_cache.write().expect("market cache poisoned").clear();
    }

    pub fn has_history_store(&self) -> bool {
        self.history_store
            .read()
            .expect("market history store poisoned")
            .is_some()
    }

    pub fn supports_operation(&self, symbol: &str, operation: ProviderOperation) -> bool {
        self.ids()
            .iter()
            .filter_map(|id| self.provider(id))
            .any(|provider| provider.capability(symbol, operation).is_available())
    }

    pub fn cached_quote(&self, symbol: &str) -> Option<Quote> {
        self.cached_quote_data(symbol).map(|value| value.data)
    }

    fn cached_quote_data(&self, symbol: &str) -> Option<MarketData<Quote>> {
        self.quote_cache
            .read()
            .expect("market cache poisoned")
            .get(&symbol_key(symbol))?
            .get(quote_ttl(), quote_ttl().as_secs())
    }

    pub async fn lookup_quote(&self, symbol: &str) -> Result<Quote> {
        Ok(self.lookup_quote_with_metadata(symbol).await?.data)
    }

    pub async fn lookup_quote_with_metadata(&self, symbol: &str) -> Result<MarketData<Quote>> {
        if let Some(value) = self.cached_quote_data(symbol) {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(value);
        }
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
        self.quote_in_order(&self.default_order(), symbol).await
    }

    pub async fn lookup_quote_in_order(&self, order: &[String], symbol: &str) -> Result<Quote> {
        Ok(self.quote_in_order(order, symbol).await?.data)
    }

    async fn quote_in_order(&self, order: &[String], symbol: &str) -> Result<MarketData<Quote>> {
        if order.is_empty() {
            return Err(dsa_plugin_api::PluginError::MissingProvision {
                plugin: "market-core".into(),
                provision: "market.provider".into(),
            });
        }
        let deadline = tokio::time::Instant::now() + DEFAULT_LOOKUP_TIMEOUT;
        let mut last_error = "no provider available or operation unsupported".to_owned();
        for id in order {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let Some(provider) = self.provider(id) else {
                continue;
            };
            if !provider
                .capability(symbol, ProviderOperation::Quote)
                .is_available()
            {
                continue;
            }
            let started = tokio::time::Instant::now();
            let attempt_deadline = deadline.min(started + DEFAULT_PROVIDER_TIMEOUT);
            match tokio::time::timeout_at(attempt_deadline, provider.quote(symbol)).await {
                Ok(Ok(quote)) => {
                    self.record(id, true, started.elapsed().as_millis() as u64, None);
                    let value = MarketData {
                        data: quote,
                        freshness: Freshness::at(
                            id.clone(),
                            Some(chrono::Utc::now().timestamp()),
                            quote_ttl().as_secs(),
                            "none",
                        ),
                    };
                    self.quote_cache
                        .write()
                        .expect("market cache poisoned")
                        .insert(
                            symbol_key(symbol),
                            CacheEntry {
                                at: tokio::time::Instant::now(),
                                value: value.clone(),
                            },
                        );
                    return Ok(value);
                }
                Ok(Err(error)) => last_error = error.to_string(),
                Err(_) => last_error = format!("provider {id} timed out (shared lookup budget)"),
            }
            self.record(
                id,
                false,
                started.elapsed().as_millis() as u64,
                Some(last_error.clone()),
            );
        }
        Err(lookup_error(last_error))
    }

    /// Legacy consumers cannot silently use stale persistent history.
    pub async fn lookup_history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let value = self.lookup_history_with_metadata(symbol, days).await?;
        if value.freshness.stale {
            return Err(lookup_error(
                "stale history fallback: acquisition age unknown or exceeds maximum",
            ));
        }
        Ok(value.data)
    }

    pub async fn lookup_history_with_metadata(
        &self,
        symbol: &str,
        days: usize,
    ) -> Result<MarketData<Vec<DailyBar>>> {
        let key = format!("{}:{days}", symbol_key(symbol));
        let cached = self
            .history_cache
            .read()
            .expect("market cache poisoned")
            .get(&key)
            .and_then(|entry| entry.get(history_ttl(), DEFAULT_HISTORY_MAX_AGE_SECONDS));
        if let Some(value) = cached {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(value);
        }
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
        let store = self
            .history_store
            .read()
            .expect("market history store poisoned")
            .clone();
        let deadline = tokio::time::Instant::now() + DEFAULT_LOOKUP_TIMEOUT;
        let provider_deadline = if store.is_some() {
            deadline - SQLITE_RESERVE
        } else {
            deadline
        };
        let mut last_error = "no provider available or operation unsupported".to_owned();
        for id in self.default_order() {
            if tokio::time::Instant::now() >= provider_deadline {
                break;
            }
            let Some(provider) = self.provider(&id) else {
                continue;
            };
            if !provider
                .capability(symbol, ProviderOperation::History)
                .is_available()
            {
                continue;
            }
            let started = tokio::time::Instant::now();
            let attempt_deadline = provider_deadline.min(started + DEFAULT_PROVIDER_TIMEOUT);
            match tokio::time::timeout_at(attempt_deadline, provider.history(symbol, days)).await {
                Ok(Ok(bars)) if !bars.is_empty() => {
                    self.record(&id, true, started.elapsed().as_millis() as u64, None);
                    let value = MarketData {
                        data: bars,
                        freshness: Freshness::at(
                            id.clone(),
                            Some(chrono::Utc::now().timestamp()),
                            DEFAULT_HISTORY_MAX_AGE_SECONDS,
                            "none",
                        ),
                    };
                    if let Some(store) = store {
                        let bars = value.data.clone();
                        let fetched_at = value.freshness.fetched_at;
                        // A write failure/timeout must not turn a live success into an error.
                        match tokio::time::timeout_at(
                            deadline,
                            tokio::task::spawn_blocking(move || {
                                store.save_with_fetched_at(&bars, fetched_at)
                            }),
                        )
                        .await
                        {
                            Ok(Ok(Ok(()))) => {}
                            result => {
                                tracing::warn!(?result, provider = %id, "failed to persist history bars")
                            }
                        }
                    }
                    self.store_history(&key, &value);
                    return Ok(value);
                }
                Ok(Ok(_)) => last_error = format!("provider {id} returned no history bars"),
                Ok(Err(error)) => last_error = error.to_string(),
                Err(_) => last_error = format!("provider {id} timed out (shared lookup budget)"),
            }
            self.record(
                &id,
                false,
                started.elapsed().as_millis() as u64,
                Some(last_error.clone()),
            );
        }
        if let Some(store) = store {
            let symbol = symbol.to_owned();
            if tokio::time::Instant::now() < deadline {
                match tokio::time::timeout_at(
                    deadline,
                    tokio::task::spawn_blocking(move || store.load_snapshot(&symbol, days)),
                )
                .await
                {
                    Ok(Ok(Ok(snapshot))) if !snapshot.bars.is_empty() => {
                        let source = snapshot
                            .bars
                            .first()
                            .map(|bar| bar.source.clone())
                            .unwrap_or_default();
                        let source = if snapshot.bars.iter().all(|bar| bar.source == source) {
                            source
                        } else {
                            "stock_daily".into()
                        };
                        let value = MarketData {
                            data: snapshot.bars,
                            freshness: Freshness::at(
                                source,
                                snapshot.fetched_at,
                                DEFAULT_HISTORY_MAX_AGE_SECONDS,
                                "sqlite",
                            ),
                        };
                        if !value.freshness.stale {
                            self.store_history(&key, &value);
                        }
                        return Ok(value);
                    }
                    Ok(Ok(Ok(_))) => {}
                    result => {
                        tracing::warn!(?result, "history cache fallback failed");
                        last_error = "history cache fallback failed or timed out".into();
                    }
                }
            }
        }
        Err(lookup_error(last_error))
    }

    fn store_history(&self, key: &str, value: &MarketData<Vec<DailyBar>>) {
        self.history_cache
            .write()
            .expect("market cache poisoned")
            .insert(
                key.into(),
                CacheEntry {
                    at: tokio::time::Instant::now(),
                    value: value.clone(),
                },
            );
    }

}

fn quote_ttl() -> Duration {
    Duration::from_secs(
        std::env::var("DSA_MARKET_QUOTE_TTL_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(15),
    )
}

fn symbol_key(symbol: &str) -> String {
    symbol::normalize(symbol).trim().to_ascii_uppercase()
}

/// Provider adapters use blocking clients behind an async trait; run each
/// attempt on Tokio's blocking pool so a timeout cannot strand an async worker.
pub async fn run_provider<T, F>(operation: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| dsa_plugin_api::PluginError::Lifecycle {
            plugin: "market-core".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("provider task failed: {error}"),
        })?
}

fn history_ttl() -> Duration {
    Duration::from_secs(
        std::env::var("DSA_MARKET_HISTORY_TTL_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(300),
    )
}

#[derive(Clone)]
pub struct MarketCore {
    manifest: PluginManifest,
    pub registry: Arc<MarketRegistry>,
}

impl Default for MarketCore {
    fn default() -> Self {
        Self {
            manifest: PluginManifest::builder("market-core")
                .name("Market Core")
                .description("Provider contract, fallback order and source health")
                .provides("market.registry")
                .build(),
            registry: Arc::new(MarketRegistry::default()),
        }
    }
}

#[async_trait]
impl Plugin for MarketCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

impl MarketCore {
    pub fn state(&self) -> PluginState {
        PluginState::Registered
    }
}

/// Resolves the first healthy provider by configured fallback order.
pub async fn fallback_quote(
    registry: &MarketRegistry,
    order: &[String],
    symbol: &str,
) -> dsa_plugin_api::Result<Quote> {
    registry.lookup_quote_in_order(order, symbol).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SlowProvider {
        id: &'static str,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MarketDataProvider for SlowProvider {
        fn id(&self) -> &str {
            self.id
        }
        async fn quote(&self, _: &str) -> Result<Quote> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(60)).await;
            Err(lookup_error("offline"))
        }
        async fn history(&self, _: &str, _: usize) -> Result<Vec<DailyBar>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(60)).await;
            Err(lookup_error("offline"))
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id.into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    struct RecoveringFxProvider(AtomicUsize);

    #[async_trait]
    impl MarketDataProvider for RecoveringFxProvider {
        fn id(&self) -> &str {
            "recovering-fx"
        }
        fn supports_fx(&self, _: &str, _: &str) -> bool {
            true
        }
        async fn fx_lookup(&self, _: &str, _: &str, _: &str) -> Result<FxLookup> {
            if self.0.load(Ordering::SeqCst) == 0 {
                Err(lookup_error("upstream offline"))
            } else {
                Ok(FxLookup::Unsupported)
            }
        }
        async fn quote(&self, _: &str) -> Result<Quote> {
            unreachable!()
        }
        async fn history(&self, _: &str, _: usize) -> Result<Vec<DailyBar>> {
            unreachable!()
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id().into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    #[tokio::test]
    async fn valid_unavailable_fx_response_clears_previous_health_failure() {
        let registry = MarketRegistry::default();
        let provider = Arc::new(RecoveringFxProvider(AtomicUsize::new(0)));
        registry.register(provider.clone());
        assert!(matches!(
            registry.lookup_fx("EUR", "USD", "2026-12-30").await,
            FxLookup::Failed(_)
        ));
        assert!(!registry.health_snapshot()[0].healthy);
        provider.0.store(1, Ordering::SeqCst);
        assert!(matches!(
            registry.lookup_fx("EUR", "USD", "2026-12-30").await,
            FxLookup::Unsupported
        ));
        let health = registry.health_snapshot();
        assert!(
            health[0].healthy,
            "valid unavailable response must recover health"
        );
        assert!(health[0].last_error.is_none());
    }

    struct SlowFxProvider {
        id: &'static str,
        calls: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl MarketDataProvider for SlowFxProvider {
        fn id(&self) -> &str {
            self.id
        }
        fn supports_fx(&self, _: &str, _: &str) -> bool {
            true
        }
        async fn fx_rate(&self, from: &str, _: &str, _: &str) -> Result<Option<FxRate>> {
            self.calls.lock().unwrap().push(from.into());
            tokio::time::sleep(Duration::from_secs(if from == "USD" { 3 } else { 60 })).await;
            Ok(None)
        }
        async fn quote(&self, _: &str) -> Result<Quote> {
            unreachable!()
        }
        async fn history(&self, _: &str, _: usize) -> Result<Vec<DailyBar>> {
            unreachable!()
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id.into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fx_direct_and_inverse_providers_share_one_total_budget() {
        let registry = MarketRegistry::default();
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        for id in ["a", "b", "c"] {
            registry.register(Arc::new(SlowFxProvider {
                id,
                calls: calls.clone(),
            }));
        }
        let started = tokio::time::Instant::now();
        assert!(matches!(
            registry.lookup_fx("USD", "CNY", "2026-12-31").await,
            FxLookup::Failed(_)
        ));
        assert!(
            started.elapsed() <= Duration::from_secs(16),
            "elapsed {:?}",
            started.elapsed()
        );
        assert_eq!(*calls.lock().unwrap(), ["USD", "USD", "USD", "CNY"]);
    }

    fn lookup_error(message: &str) -> dsa_plugin_api::PluginError {
        dsa_plugin_api::PluginError::Lifecycle {
            plugin: "fixture".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: message.into(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn slow_quote_chain_has_one_total_budget() {
        let registry = MarketRegistry::default();
        let calls: Vec<_> = (0..3).map(|_| Arc::new(AtomicUsize::new(0))).collect();
        for (id, calls) in ["a", "b", "c"].into_iter().zip(&calls) {
            registry.register(Arc::new(SlowProvider {
                id,
                calls: calls.clone(),
            }));
        }
        let started = tokio::time::Instant::now();
        assert!(registry.lookup_quote("600519").await.is_err());
        assert!(
            started.elapsed() <= Duration::from_secs(16),
            "elapsed {:?}",
            started.elapsed()
        );
        assert_eq!(calls[0].load(Ordering::SeqCst), 1);
        assert_eq!(calls[1].load(Ordering::SeqCst), 1);
        assert_eq!(calls[2].load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn legacy_history_rejects_unknown_age_fallback() {
        let registry = MarketRegistry::default();
        registry.attach_history_store(Arc::new(FixtureHistoryStore {
            bars: vec![test_bar("2026-12-22")],
        }));
        let result = registry.lookup_history("600519", 30).await;
        assert!(
            result.is_err(),
            "unknown acquisition age must not be treated as fresh"
        );
    }

    fn test_bar(date: &str) -> DailyBar {
        DailyBar {
            symbol: "600519".into(),
            trade_date: date.into(),
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 10.0,
            amount: None,
            source: "fixture".into(),
            prev_close: None,
        }
    }

    struct StubProvider {
        id: &'static str,
        fail: bool,
        calls: Arc<AtomicUsize>,
        supported: bool,
    }

    #[async_trait]
    impl MarketDataProvider for StubProvider {
        fn id(&self) -> &str {
            self.id
        }
        fn supports(&self, _symbol: &str, _operation: ProviderOperation) -> bool {
            self.supported
        }
        async fn quote(&self, symbol: &str) -> Result<Quote> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(dsa_plugin_api::PluginError::Lifecycle {
                    plugin: self.id.into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message: "fixture failure".into(),
                });
            }
            Ok(Quote {
                symbol: symbol.into(),
                name: symbol.into(),
                price: 10.0,
                prev_close: 9.0,
                change: 1.0,
                change_percent: 11.11,
                open: None,
                high: None,
                low: None,
                volume: 100.0,
                amount: None,
                source: self.id.into(),
                market: None,
                currency: None,
                as_of: "fixture".into(),
            })
        }
        async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
            Ok(vec![])
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id.into(),
                healthy: !self.fail,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    struct TypedCapabilityProvider {
        id: &'static str,
        availability: CapabilityAvailability,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MarketDataProvider for TypedCapabilityProvider {
        fn id(&self) -> &str {
            self.id
        }

        // Keep the legacy boolean permissive so these tests prove the registry
        // consults typed availability rather than falling back to `supports`.
        fn supports(&self, _symbol: &str, _operation: ProviderOperation) -> bool {
            true
        }

        fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
            ProviderCapability {
                provider: self.id.into(),
                market: symbol::market_of(symbol),
                operation,
                availability: self.availability,
                units: DataUnits {
                    volume: VolumeUnit::Native,
                    amount: AmountUnit::Native,
                },
                adjustment: AdjustmentSpec {
                    mode: AdjustmentMode::Native,
                    factor: None,
                },
            }
        }

        async fn quote(&self, symbol: &str) -> Result<Quote> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Quote {
                symbol: symbol.into(),
                name: self.id.into(),
                price: 20.0,
                prev_close: 19.0,
                change: 1.0,
                change_percent: 5.26,
                open: None,
                high: None,
                low: None,
                volume: 200.0,
                amount: None,
                source: self.id.into(),
                market: None,
                currency: None,
                as_of: "fixture".into(),
            })
        }

        async fn history(&self, symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![test_bar_for(symbol, self.id)])
        }

        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id.into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    fn test_bar_for(symbol: &str, source: &str) -> DailyBar {
        DailyBar {
            symbol: symbol.into(),
            trade_date: "2026-12-25".into(),
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 10.0,
            amount: None,
            source: source.into(),
            prev_close: None,
        }
    }

    #[tokio::test]
    async fn registry_capability_skips_typed_unavailable_provider_for_quote_and_history() {
        let registry = MarketRegistry::default();
        let unavailable_calls = Arc::new(AtomicUsize::new(0));
        let healthy_calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(TypedCapabilityProvider {
            id: "market.efinance",
            availability: CapabilityAvailability::Unavailable(
                CapabilityUnavailable::MissingConfiguration,
            ),
            calls: unavailable_calls.clone(),
        }));
        registry.register(Arc::new(TypedCapabilityProvider {
            id: "market.tencent",
            availability: CapabilityAvailability::Available,
            calls: healthy_calls.clone(),
        }));

        let quote = registry.lookup_quote("600519").await.unwrap();
        assert_eq!(quote.source, "market.tencent");
        assert_eq!(unavailable_calls.load(Ordering::SeqCst), 0);
        assert_eq!(healthy_calls.load(Ordering::SeqCst), 1);

        let history = registry
            .lookup_history_with_metadata("600519", 30)
            .await
            .unwrap();
        assert_eq!(history.freshness.source, "market.tencent");
        assert_eq!(unavailable_calls.load(Ordering::SeqCst), 0);
        assert_eq!(healthy_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn registry_capability_accessor_preserves_typed_reason_and_supports_operation() {
        let registry = MarketRegistry::default();
        registry.register(Arc::new(TypedCapabilityProvider {
            id: "market.efinance",
            availability: CapabilityAvailability::Unavailable(
                CapabilityUnavailable::UnsupportedMarket,
            ),
            calls: Arc::new(AtomicUsize::new(0)),
        }));

        let capability = registry
            .capability("market.efinance", "00700", ProviderOperation::History)
            .unwrap();
        assert_eq!(
            capability.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        );
        assert!(!capability.is_available());
        assert!(!registry.supports_operation("00700", ProviderOperation::History));
    }

    #[tokio::test]
    async fn fallback_uses_next_provider_after_failure() {
        let registry = MarketRegistry::default();
        let first_calls = Arc::new(AtomicUsize::new(0));
        let second_calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "primary",
            fail: true,
            calls: first_calls.clone(),
            supported: true,
        }));
        registry.register(Arc::new(StubProvider {
            id: "backup",
            fail: false,
            calls: second_calls.clone(),
            supported: true,
        }));
        let quote = fallback_quote(
            &registry,
            &["primary".into(), "backup".into()],
            "600519",
        )
        .await
        .unwrap();
        assert_eq!(quote.source, "backup");
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn disabled_provider_is_skipped_and_can_be_reenabled() {
        let registry = MarketRegistry::default();
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let backup_calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "primary",
            fail: false,
            calls: primary_calls.clone(),
            supported: true,
        }));
        registry.register(Arc::new(StubProvider {
            id: "backup",
            fail: false,
            calls: backup_calls.clone(),
            supported: true,
        }));
        registry.set_enabled("primary", false);
        assert!(registry.provider("primary").is_none());
        let order = registry.default_order_with("primary,backup");
        let quote = registry
            .lookup_quote_in_order(&order, "600519")
            .await
            .unwrap();
        assert_eq!(quote.source, "backup");
        assert_eq!(primary_calls.load(Ordering::SeqCst), 0);
        assert_eq!(backup_calls.load(Ordering::SeqCst), 1);

        registry.set_enabled("primary", true);
        registry.clear_cache();
        let quote = registry
            .lookup_quote_in_order(&["primary".into(), "backup".into()], "600519")
            .await
            .unwrap();
        assert_eq!(quote.source, "primary");
        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unsupported_provider_is_not_called() {
        let registry = MarketRegistry::default();
        let unsupported_calls = Arc::new(AtomicUsize::new(0));
        let supported_calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "unsupported",
            fail: false,
            calls: unsupported_calls.clone(),
            supported: false,
        }));
        registry.register(Arc::new(StubProvider {
            id: "supported",
            fail: false,
            calls: supported_calls.clone(),
            supported: true,
        }));
        let quote = registry
            .lookup_quote_in_order(&["unsupported".into(), "supported".into()], "600519")
            .await
            .unwrap();
        assert_eq!(quote.source, "supported");
        assert_eq!(unsupported_calls.load(Ordering::SeqCst), 0);
        assert_eq!(supported_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn default_order_prefers_upstream_priority() {
        let registry = MarketRegistry::default();
        for id in ["market.tencent", "market.efinance", "market.baostock", "market.unknown"] {
            registry.register(Arc::new(StubProvider {
                id,
                fail: false,
                calls: Arc::new(AtomicUsize::new(0)),
                supported: true,
            }));
        }
        assert_eq!(
            registry.default_order_with(""),
            vec![
                "market.efinance",
                "market.baostock",
                "market.tencent",
                "market.unknown"
            ]
        );
        assert_eq!(
            registry.default_order_with("tencent, efinance"),
            vec![
                "market.tencent",
                "market.efinance",
                "market.baostock",
                "market.unknown"
            ]
        );
    }

    #[test]
    fn sqlite_history_store_roundtrips_bars_in_date_order() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let store = SqliteHistoryStore::new(db);
        let bars = vec![
            DailyBar {
                symbol: "600519".into(),
                trade_date: "2026-12-24".into(),
                open: 10.0,
                high: 11.0,
                low: 9.5,
                close: 10.5,
                volume: 1000.0,
                amount: Some(10500.0),
                source: "fixture".into(),
                prev_close: None,
            },
            DailyBar {
                symbol: "600519".into(),
                trade_date: "2026-12-25".into(),
                open: 10.5,
                high: 11.5,
                low: 10.0,
                close: 11.0,
                volume: 1200.0,
                amount: Some(13200.0),
                source: "fixture".into(),
                prev_close: Some(10.5),
            },
        ];
        store.save(&bars).unwrap();
        store.save(&bars[..1]).unwrap();
        let loaded = store.load("SH600519", 30).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].trade_date, "2026-12-24");
        assert_eq!(loaded[1].trade_date, "2026-12-25");
        assert_eq!(loaded[1].prev_close, Some(10.5));
        assert_eq!(loaded[1].change_percent(), Some((11.0 - 10.5) / 10.5 * 100.0));
    }

    struct FixtureHistoryStore {
        bars: Vec<DailyBar>,
    }

    impl HistoryStore for FixtureHistoryStore {
        fn load(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
            Ok(self.bars.clone())
        }
        fn save(&self, _bars: &[DailyBar]) -> Result<()> {
            Ok(())
        }
    }

    struct RecordingHistoryProvider {
        fail: bool,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MarketDataProvider for RecordingHistoryProvider {
        fn id(&self) -> &str {
            "market.history"
        }
        async fn quote(&self, _symbol: &str) -> Result<Quote> {
            unreachable!("history provider is not used for quotes")
        }
        async fn history(&self, symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(dsa_plugin_api::PluginError::Lifecycle {
                    plugin: "market.history".into(),
                    phase: dsa_plugin_api::LifecyclePhase::Start,
                    message: "offline".into(),
                });
            }
            Ok(vec![DailyBar {
                symbol: symbol.into(),
                trade_date: "2026-12-25".into(),
                open: 1.0,
                high: 2.0,
                low: 0.5,
                close: 1.5,
                volume: 10.0,
                amount: None,
                source: "market.history".into(),
                prev_close: None,
            }])
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id().into(),
                healthy: !self.fail,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    #[tokio::test]
    async fn history_falls_back_to_sqlite_when_every_provider_fails() {
        let registry = MarketRegistry::default();
        registry.attach_history_store(Arc::new(FixtureHistoryStore {
            bars: vec![DailyBar {
                symbol: "600519".into(),
                trade_date: "2026-12-22".into(),
                open: 1.0,
                high: 2.0,
                low: 0.5,
                close: 1.5,
                volume: 10.0,
                amount: None,
                source: "cache".into(),
                prev_close: None,
            }],
        }));
        registry.register(Arc::new(RecordingHistoryProvider {
            fail: true,
            calls: Arc::new(AtomicUsize::new(0)),
        }));
        let result = registry
            .lookup_history_with_metadata("sh600519", 30)
            .await
            .unwrap();
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.data[0].source, "cache");
        assert!(result.freshness.stale);
        assert_eq!(result.freshness.age_seconds, None);
        assert_eq!(result.freshness.cache, "sqlite");
        assert!(registry.health_snapshot().iter().any(|health| !health.healthy));
    }

    #[tokio::test]
    async fn quote_cache_normalizes_symbols_and_expires() {
        let registry = MarketRegistry::default();
        let calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "market.primary",
            fail: false,
            calls: calls.clone(),
            supported: true,
        }));
        let first = registry.lookup_quote("sh600519").await.unwrap();
        let second = registry.lookup_quote("600519").await.unwrap();
        assert_eq!(first.price, second.price);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(registry.cache_stats(), (1, 1));
        registry.clear_cache();
        let _ = registry.lookup_quote("SH600519").await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn slow_history_and_legacy_quote_share_total_budgets() {
        for history in [false, true] {
            let registry = MarketRegistry::default();
            let calls: Vec<_> = (0..3).map(|_| Arc::new(AtomicUsize::new(0))).collect();
            for (id, calls) in ["a", "b", "c"].into_iter().zip(&calls) {
                registry.register(Arc::new(SlowProvider {
                    id,
                    calls: calls.clone(),
                }));
            }
            let started = tokio::time::Instant::now();
            if history {
                assert!(
                    registry
                        .lookup_history_with_metadata("600519", 30)
                        .await
                        .is_err()
                );
            } else {
                assert!(
                    fallback_quote(&registry, &["a".into(), "b".into(), "c".into()], "600519")
                        .await
                        .is_err()
                );
            }
            assert_eq!(started.elapsed(), DEFAULT_LOOKUP_TIMEOUT);
            assert_eq!(calls[0].load(Ordering::SeqCst), 1);
            assert_eq!(calls[1].load(Ordering::SeqCst), 1);
            assert_eq!(calls[2].load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn quote_ttl_actually_expires_and_hits_keep_acquisition_time() {
        let registry = MarketRegistry::default();
        let calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "primary",
            fail: false,
            calls: calls.clone(),
            supported: true,
        }));
        let first = registry
            .lookup_quote_with_metadata("sh600519")
            .await
            .unwrap();
        assert_eq!(first.freshness.cache, "none");
        assert_eq!(first.freshness.source, "primary");
        tokio::time::advance(Duration::from_secs(1)).await;
        let hit = registry.lookup_quote_with_metadata("600519").await.unwrap();
        assert_eq!(hit.freshness.fetched_at, first.freshness.fetched_at);
        assert_eq!(hit.freshness.age_seconds, Some(1));
        assert_eq!(hit.freshness.cache, "memory");
        tokio::time::advance(quote_ttl()).await;
        registry
            .lookup_quote_with_metadata("SH600519")
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn history_cache_normalizes_symbol_but_keeps_days_and_ttl() {
        let registry = MarketRegistry::default();
        let calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(RecordingHistoryProvider {
            fail: false,
            calls: calls.clone(),
        }));
        let first = registry
            .lookup_history_with_metadata("sh600519", 30)
            .await
            .unwrap();
        tokio::time::advance(Duration::from_secs(2)).await;
        let hit = registry
            .lookup_history_with_metadata("600519", 30)
            .await
            .unwrap();
        assert_eq!(hit.freshness.fetched_at, first.freshness.fetched_at);
        assert_eq!(hit.freshness.age_seconds, Some(2));
        assert_eq!(hit.freshness.cache, "memory");
        registry.lookup_history("600519", 10).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        tokio::time::advance(history_ttl()).await;
        registry.lookup_history("600519", 30).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn slow_history_chain_reserves_time_for_real_sqlite_fallback() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let store = SqliteHistoryStore::new(db);
        store.save(&[test_bar("2026-12-22")]).unwrap();
        let registry = MarketRegistry::default();
        registry.attach_history_store(Arc::new(store));
        let calls: Vec<_> = (0..3).map(|_| Arc::new(AtomicUsize::new(0))).collect();
        for (id, calls) in ["a", "b", "c"].into_iter().zip(&calls) {
            registry.register(Arc::new(SlowProvider { id, calls: calls.clone() }));
        }
        let started = tokio::time::Instant::now();
        let (result, ()) = tokio::join!(
            biased;
            registry.lookup_history_with_metadata("600519", 30),
            async {
                tokio::time::advance(DEFAULT_PROVIDER_TIMEOUT).await;
                tokio::task::yield_now().await;
                tokio::time::advance(DEFAULT_LOOKUP_TIMEOUT - SQLITE_RESERVE - DEFAULT_PROVIDER_TIMEOUT).await;
            }
        );
        let value = result.unwrap();
        assert_eq!(started.elapsed(), DEFAULT_LOOKUP_TIMEOUT - SQLITE_RESERVE);
        assert_eq!(value.freshness.cache, "sqlite");
        assert!(!value.freshness.stale);
        assert_eq!(calls[0].load(Ordering::SeqCst), 1);
        assert_eq!(calls[1].load(Ordering::SeqCst), 1);
        assert_eq!(calls[2].load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn sqlite_mutex_wait_is_bounded_and_save_timeout_keeps_live_success() {
        for live in [false, true] {
            let db = Arc::new(Database::in_memory().unwrap());
            db.migrate().unwrap();
            let store = SqliteHistoryStore::new(db.clone());
            store.save(&[test_bar("2026-12-22")]).unwrap();
            let registry = MarketRegistry::default();
            registry.attach_history_store(Arc::new(store));
            if live {
                registry.register(Arc::new(RecordingHistoryProvider {
                    fail: false,
                    calls: Arc::new(AtomicUsize::new(0)),
                }));
            }
            let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let holder = std::thread::spawn(move || {
                let _guard = db.connection().unwrap();
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            locked_rx.await.unwrap();
            let started = tokio::time::Instant::now();
            // Blocking pool work inhibits Tokio's automatic paused-clock advance;
            // drive the deadline explicitly while the real SQLite mutex is held.
            let (result, ()) =
                tokio::join!(registry.lookup_history_with_metadata("600519", 30), async {
                    tokio::time::advance(DEFAULT_LOOKUP_TIMEOUT).await;
                });
            release_tx.send(()).unwrap();
            holder.join().unwrap();
            assert_eq!(started.elapsed(), DEFAULT_LOOKUP_TIMEOUT);
            assert_eq!(result.is_ok(), live);
            if let Ok(value) = result {
                assert!(!value.freshness.stale);
                assert_eq!(value.freshness.cache, "none");
            }
        }
    }

    #[test]
    fn queued_sqlite_save_preserves_provider_acquisition_time() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let db = Arc::new(Database::in_memory().unwrap());
            db.migrate().unwrap();
            let store = Arc::new(SqliteHistoryStore::new(db));
            let registry = MarketRegistry::default();
            registry.attach_history_store(store.clone());
            registry.register(Arc::new(RecordingHistoryProvider {
                fail: false,
                calls: Arc::new(AtomicUsize::new(0)),
            }));
            let (occupied_tx, occupied_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let holder = tokio::task::spawn_blocking(move || {
                let _ = occupied_tx.send(());
                // Dropping the sender on a panic also releases this worker.
                let _ = release_rx.recv();
            });
            occupied_rx.await.unwrap();
            let started = tokio::time::Instant::now();
            let (result, ()) = tokio::join!(
                biased;
                registry.lookup_history_with_metadata("600519", 30),
                async { tokio::time::advance(DEFAULT_LOOKUP_TIMEOUT).await }
            );
            // Utc uses real time, not Tokio's paused clock. Keep the write queued
            // past the acquisition second so stamping at worker start is observable.
            std::thread::sleep(Duration::from_millis(1100));
            let _ = release_tx.send(());
            holder.await.unwrap();
            // This read queues behind the detached write on the sole worker.
            let snapshot = tokio::task::spawn_blocking(move || store.load_snapshot("600519", 30))
                .await
                .unwrap()
                .unwrap();
            let live = result.unwrap();
            assert_eq!(started.elapsed(), DEFAULT_LOOKUP_TIMEOUT);
            assert_eq!(live.freshness.cache, "none");
            assert!(!live.freshness.stale);
            assert_eq!(snapshot.bars, live.data);
            assert!(live.freshness.fetched_at.is_some());
            assert_eq!(snapshot.fetched_at, live.freshness.fetched_at);
        });
    }

    #[tokio::test]
    async fn preferred_quote_success_does_not_call_backup_and_all_failures_error() {
        let registry = MarketRegistry::default();
        let primary = Arc::new(AtomicUsize::new(0));
        let backup = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "primary",
            fail: false,
            calls: primary.clone(),
            supported: true,
        }));
        registry.register(Arc::new(StubProvider {
            id: "backup",
            fail: true,
            calls: backup.clone(),
            supported: true,
        }));
        assert_eq!(
            registry
                .lookup_quote_in_order(&["primary".into(), "backup".into()], "600519")
                .await
                .unwrap()
                .source,
            "primary"
        );
        assert_eq!(primary.load(Ordering::SeqCst), 1);
        assert_eq!(backup.load(Ordering::SeqCst), 0);
        assert!(
            registry
                .lookup_quote_in_order(&["backup".into()], "600519")
                .await
                .is_err()
        );
        assert_eq!(backup.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failed_history_provider_uses_next_successful_provider() {
        let registry = MarketRegistry::default();
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(StubProvider {
            id: "a.empty",
            fail: true,
            calls: first,
            supported: true,
        }));
        registry.register(Arc::new(RecordingHistoryProvider {
            fail: false,
            calls: second.clone(),
        }));
        let result = registry
            .lookup_history_with_metadata("600519", 30)
            .await
            .unwrap();
        assert_eq!(result.freshness.source, "market.history");
        assert_eq!(second.load(Ordering::SeqCst), 1);
        assert!(registry.health_snapshot().iter().any(|health| {
            health.id == "a.empty"
                && health
                    .last_error
                    .as_deref()
                    .is_some_and(|error| error.contains("no history bars"))
        }));
    }

    #[test]
    fn freshness_boundaries_and_invalid_timestamps_are_conservative() {
        let now = 1_800_000_000;
        assert!(!Freshness::at_time("fixture".into(), Some(now - 10), 10, "sqlite", now).stale);
        assert!(Freshness::at_time("fixture".into(), Some(now - 11), 10, "sqlite", now).stale);
        for at in [None, Some(-1), Some(now + 3600)] {
            let value = Freshness::at_time("fixture".into(), at, 10, "sqlite", now);
            assert!(value.stale);
            assert_eq!(value.age_seconds, None);
        }
    }

    #[tokio::test]
    async fn sqlite_fallback_reports_persisted_fresh_old_and_unknown_rows() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        SqliteHistoryStore::new(db.clone())
            .save(&[test_bar("2026-12-22")])
            .unwrap();
        let fetched_at = SqliteHistoryStore::new(db.clone())
            .load_snapshot("600519", 30)
            .unwrap()
            .fetched_at;
        assert!(fetched_at.is_some());
        for (timestamp, stale) in [
            (fetched_at, false),
            (Some(chrono::Utc::now().timestamp() - 86_401), true),
            (None, true),
            (Some(-1), true),
            (Some(chrono::Utc::now().timestamp() + 3600), true),
        ] {
            db.connection()
                .unwrap()
                .execute("UPDATE stock_daily SET fetched_at=?1", [timestamp])
                .unwrap();
            let registry = MarketRegistry::default();
            registry.attach_history_store(Arc::new(SqliteHistoryStore::new(db.clone())));
            let value = registry
                .lookup_history_with_metadata("SH600519", 30)
                .await
                .unwrap();
            assert_eq!(value.freshness.stale, stale);
            assert_eq!(value.freshness.fetched_at, timestamp);
            assert_eq!(value.freshness.cache, "sqlite");
            assert_eq!(value.freshness.source, "fixture");
            assert_eq!(registry.lookup_history("600519", 30).await.is_err(), stale);
            if stale {
                assert!(registry.history_cache.read().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn sqlite_partial_upserts_preserve_untouched_row_age_across_reconstruction() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let store = SqliteHistoryStore::new(db.clone());
        store
            .save(&[test_bar("2026-12-22"), test_bar("2026-12-23")])
            .unwrap();
        db.connection()
            .unwrap()
            .execute(
                "UPDATE stock_daily SET fetched_at=1 WHERE date='2026-12-22'",
                [],
            )
            .unwrap();
        store.save(&[test_bar("2026-12-23")]).unwrap();
        drop(store);
        let store = SqliteHistoryStore::new(db.clone());
        assert_eq!(
            store.load_snapshot("600519", 30).unwrap().fetched_at,
            Some(1)
        );
        assert!(
            store
                .load_snapshot("600519", 1)
                .unwrap()
                .fetched_at
                .unwrap()
                > 1
        );
        db.connection()
            .unwrap()
            .execute(
                "UPDATE stock_daily SET fetched_at=NULL WHERE date='2026-12-22'",
                [],
            )
            .unwrap();
        assert_eq!(store.load_snapshot("600519", 30).unwrap().fetched_at, None);
    }

    struct QuoteOnlyProvider(Arc<AtomicUsize>);
    #[async_trait]
    impl MarketDataProvider for QuoteOnlyProvider {
        fn id(&self) -> &str {
            "a.quote_only"
        }
        fn supports(&self, _: &str, operation: ProviderOperation) -> bool {
            operation == ProviderOperation::Quote
        }
        async fn quote(&self, _: &str) -> Result<Quote> {
            Err(lookup_error("offline"))
        }
        async fn history(&self, _: &str, _: usize) -> Result<Vec<DailyBar>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("quote-only provider must not receive history")
        }
        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id().into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    #[tokio::test]
    async fn history_capabilities_only_include_enabled_supporting_providers() {
        let registry = MarketRegistry::default();
        let calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(QuoteOnlyProvider(calls.clone())));
        assert!(registry.supports_operation("600519", ProviderOperation::Quote));
        assert!(!registry.supports_operation("600519", ProviderOperation::History));
        assert!(!registry.has_history_store());
        assert!(registry.lookup_history("600519", 30).await.is_err());
        registry.register(Arc::new(RecordingHistoryProvider {
            fail: false,
            calls: Arc::new(AtomicUsize::new(0)),
        }));
        assert!(registry.supports_operation("600519", ProviderOperation::History));
        registry.lookup_history("600519", 30).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        registry.set_enabled("market.history", false);
        assert!(!registry.supports_operation("600519", ProviderOperation::History));
    }

    #[test]
    fn capability_contract_carries_market_operation_units_and_adjustment() {
        let provider = StubProvider {
            id: "market.fixture",
            fail: false,
            calls: Arc::new(AtomicUsize::new(0)),
            supported: true,
        };

        let cn = provider.capability("600519", ProviderOperation::Quote);
        assert_eq!(cn.provider, "market.fixture");
        assert_eq!(cn.market, symbol::Market::Cn);
        assert_eq!(cn.operation, ProviderOperation::Quote);
        assert_eq!(cn.availability, CapabilityAvailability::Available);
        assert_eq!(cn.units.volume, VolumeUnit::Native);
        assert_eq!(cn.units.amount, AmountUnit::Native);
        assert_eq!(cn.adjustment.mode, AdjustmentMode::Native);
        assert_eq!(cn.adjustment.factor, None);
        assert!(cn.is_available());

        let hk = provider.capability("00700", ProviderOperation::History);
        assert_eq!(hk.market, symbol::Market::Hk);
        assert_eq!(hk.operation, ProviderOperation::History);
    }

    #[test]
    fn capability_volume_conversion_only_expands_lots() {
        assert_eq!(VolumeUnit::Lots.to_shares(2.0), 200.0);
        assert_eq!(VolumeUnit::Shares.to_shares(2.0), 2.0);
        assert_eq!(VolumeUnit::Native.to_shares(2.0), 2.0);
    }

    #[test]
    fn capability_default_maps_legacy_unsupported_to_typed_unavailable() {
        let provider = StubProvider {
            id: "market.fixture",
            fail: false,
            calls: Arc::new(AtomicUsize::new(0)),
            supported: false,
        };

        let capability = provider.capability("600519", ProviderOperation::Quote);
        assert_eq!(
            capability.availability,
            CapabilityAvailability::Unavailable(CapabilityUnavailable::UnsupportedMarket)
        );
        assert!(!capability.is_available());
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct RegistryMatrixRow {
        provider: &'static str,
        symbol: &'static str,
        operation: ProviderOperation,
        availability: CapabilityAvailability,
        volume: VolumeUnit,
        amount: AmountUnit,
        adjustment: AdjustmentMode,
        extension: bool,
    }

    struct RegistryMatrixProvider {
        id: &'static str,
        rows: Vec<RegistryMatrixRow>,
    }

    #[async_trait]
    impl MarketDataProvider for RegistryMatrixProvider {
        fn id(&self) -> &str {
            self.id
        }

        fn capability(&self, symbol: &str, operation: ProviderOperation) -> ProviderCapability {
            let market = symbol::market_of(symbol);
            let row = self
                .rows
                .iter()
                .find(|row| {
                    row.operation == operation
                        && symbol::market_of(row.symbol) == market
                        && row.provider == self.id
                })
                .unwrap_or_else(|| panic!("missing fixture row for {} {:?}", symbol, operation));
            ProviderCapability {
                provider: row.provider.into(),
                market,
                operation,
                availability: row.availability,
                units: DataUnits {
                    volume: row.volume,
                    amount: row.amount,
                },
                adjustment: AdjustmentSpec {
                    mode: row.adjustment,
                    factor: None,
                },
            }
        }

        async fn quote(&self, _symbol: &str) -> Result<Quote> {
            Err(lookup_error("registry matrix fixture has no transport"))
        }

        async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
            Err(lookup_error("registry matrix fixture has no transport"))
        }

        fn health(&self) -> ProviderHealth {
            ProviderHealth {
                id: self.id.into(),
                healthy: true,
                latency_ms: None,
                last_error: None,
            }
        }
    }

    fn matrix_row(
        provider: &'static str,
        symbol: &'static str,
        operation: ProviderOperation,
        availability: CapabilityAvailability,
        volume: VolumeUnit,
        amount: AmountUnit,
        adjustment: AdjustmentMode,
        extension: bool,
    ) -> RegistryMatrixRow {
        RegistryMatrixRow {
            provider,
            symbol,
            operation,
            availability,
            volume,
            amount,
            adjustment,
            extension,
        }
    }

    fn registry_matrix_fixture() -> Vec<RegistryMatrixRow> {
        use CapabilityAvailability::{Available, Unavailable};
        use CapabilityUnavailable::UnsupportedMarket;

        let mut rows = Vec::new();
        for (provider, volume, history_adjustment) in [
            ("market.futu", VolumeUnit::Native, AdjustmentMode::Forward),
            ("market.tencent", VolumeUnit::Shares, AdjustmentMode::Qfq),
        ] {
            for (symbol, symbol_volume, extension) in [
                ("600519", volume, false),
                ("00700", VolumeUnit::Native, false),
            ] {
                rows.push(matrix_row(
                    provider,
                    symbol,
                    ProviderOperation::Quote,
                    Available,
                    symbol_volume,
                    AmountUnit::Currency,
                    AdjustmentMode::Native,
                    extension,
                ));
                rows.push(matrix_row(
                    provider,
                    symbol,
                    ProviderOperation::History,
                    Available,
                    symbol_volume,
                    AmountUnit::Currency,
                    if provider == "market.futu" && symbol == "00700" {
                        AdjustmentMode::None
                    } else {
                        history_adjustment
                    },
                    extension,
                ));
            }
        }
        for provider in ["market.tickflow", "market.tickplus"] {
            for (symbol, availability) in [
                ("600519", Available),
                ("00700", Unavailable(UnsupportedMarket)),
            ] {
                for operation in [ProviderOperation::Quote, ProviderOperation::History] {
                    rows.push(matrix_row(
                        provider,
                        symbol,
                        operation,
                        availability,
                        VolumeUnit::Shares,
                        AmountUnit::Currency,
                        if operation == ProviderOperation::History {
                            AdjustmentMode::None
                        } else {
                            AdjustmentMode::Native
                        },
                        false,
                    ));
                }
            }
        }
        for (symbol, availability) in [
            ("AAPL", Available),
            ("600519", Unavailable(UnsupportedMarket)),
        ] {
            for operation in [ProviderOperation::Quote, ProviderOperation::History] {
                rows.push(matrix_row(
                    "market.stooq",
                    symbol,
                    operation,
                    availability,
                    VolumeUnit::Native,
                    AmountUnit::Unavailable,
                    AdjustmentMode::None,
                    true,
                ));
            }
        }
        for operation in [ProviderOperation::Quote, ProviderOperation::History] {
            rows.push(matrix_row(
                "market.yfinance",
                "AAPL",
                operation,
                Available,
                VolumeUnit::Native,
                AmountUnit::Currency,
                AdjustmentMode::Qfq,
                false,
            ));
        }
        rows
    }

    #[test]
    fn registry_matrix_covers_six_provider_capabilities_without_intraday() {
        let rows = registry_matrix_fixture();
        let provider_ids = [
            "market.futu",
            "market.tencent",
            "market.tickflow",
            "market.tickplus",
            "market.stooq",
            "market.yfinance",
        ];
        let registry = MarketRegistry::default();
        for provider in provider_ids {
            let fixture_rows = rows
                .iter()
                .copied()
                .filter(|row| row.provider == provider)
                .collect::<Vec<_>>();
            assert!(
                !fixture_rows.is_empty(),
                "missing matrix rows for {provider}"
            );
            registry.register(Arc::new(RegistryMatrixProvider {
                id: provider,
                rows: fixture_rows,
            }));
        }

        assert_eq!(
            registry.ids(),
            vec![
                "market.futu",
                "market.stooq",
                "market.tencent",
                "market.tickflow",
                "market.tickplus",
                "market.yfinance",
            ]
        );
        assert_eq!(
            registry.default_order_with(""),
            vec![
                "market.tickflow",
                "market.futu",
                "market.yfinance",
                "market.tencent",
                "market.stooq",
                "market.tickplus",
            ]
        );
        assert_eq!(rows.len(), 22, "only Quote and History rows are in scope");
        assert!(rows.iter().all(|row| matches!(
            row.operation,
            ProviderOperation::Quote | ProviderOperation::History
        )));
        assert!(rows
            .iter()
            .filter(|row| row.provider == "market.stooq")
            .all(|row| row.extension));
        assert!(rows
            .iter()
            .filter(|row| row.provider != "market.stooq")
            .all(|row| !row.extension));

        for row in rows {
            let capability = registry
                .capability(row.provider, row.symbol, row.operation)
                .expect("registered provider capability");
            assert_eq!(capability.provider, row.provider);
            assert_eq!(capability.market, symbol::market_of(row.symbol));
            assert_eq!(capability.operation, row.operation);
            assert_eq!(capability.availability, row.availability);
            assert_eq!(capability.units.volume, row.volume);
            assert_eq!(capability.units.amount, row.amount);
            assert_eq!(capability.adjustment.mode, row.adjustment);
            assert_eq!(capability.adjustment.factor, None);
        }
    }

    #[test]
    fn quote_update_time_falls_back_to_fetch_time_when_provider_as_of_is_empty() {
        let mut quote = Quote {
            symbol: "600519".into(),
            name: "贵州茅台".into(),
            price: 1728.0,
            prev_close: 1699.0,
            change: 29.0,
            change_percent: 1.71,
            open: None,
            high: None,
            low: None,
            volume: 100.0,
            amount: None,
            source: "market.efinance".into(),
            market: Some("cn".into()),
            currency: None,
            as_of: "  ".into(),
        };
        let fallback = quote.effective_as_of();
        assert!(!fallback.is_empty());
        assert!(
            chrono::NaiveDateTime::parse_from_str(&fallback, "%Y-%m-%d %H:%M:%S").is_ok(),
            "fallback timestamp should be a local datetime: {fallback}"
        );
        assert_eq!(quote.to_legacy_json()["update_time"], fallback);

        quote.as_of = "2026-12-28 15:00:00".into();
        assert_eq!(quote.effective_as_of(), "2026-12-28 15:00:00");
        assert_eq!(
            quote.to_legacy_json()["update_time"],
            "2026-12-28 15:00:00"
        );
    }
}

