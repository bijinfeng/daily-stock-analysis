//! Domain kernel for market data. It knows finance DTOs and provider contracts, never the host.

pub mod symbol;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderOperation {
    Quote,
    History,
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
    fn supports_fx(&self, _from: &str, _to: &str) -> bool {
        false
    }

    async fn fx_rate(&self, _from: &str, _to: &str, _as_of: &str) -> Result<Option<FxRate>> {
        Ok(None)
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
}

/// Persistent fallback for daily bars. Implementations belong in the plugin
/// layer; the generic storage crate only owns the SQLite connection and ledger.
pub trait HistoryStore: Send + Sync {
    fn load(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>>;
    fn save(&self, bars: &[DailyBar]) -> Result<()>;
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
        let code = symbol::normalize(symbol);
        let conn = self.db.connection().map_err(storage_error)?;
        let sqlite_error = |error: rusqlite::Error| storage_error(error.into());
        let mut stmt = conn
            .prepare(
                "SELECT date, open, high, low, close, volume, amount, pct_chg, data_source \
                 FROM stock_daily WHERE code = ?1 AND close IS NOT NULL \
                 ORDER BY date DESC LIMIT ?2",
            )
            .map_err(sqlite_error)?;
        let row_code = code.clone();
        let mut bars: Vec<DailyBar> = stmt
            .query_map(rusqlite::params![code, days as i64], |row| {
                Ok(DailyBar {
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
                })
            })
            .map_err(sqlite_error)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(sqlite_error)?;
        bars.reverse();
        for index in 1..bars.len() {
            bars[index].prev_close = Some(bars[index - 1].close);
        }
        Ok(bars)
    }

    fn save(&self, bars: &[DailyBar]) -> Result<()> {
        let mut conn = self.db.connection().map_err(storage_error)?;
        let sqlite_error = |error: rusqlite::Error| storage_error(error.into());
        let tx = conn.transaction().map_err(sqlite_error)?;
        for bar in bars {
            tx.execute(
                "INSERT INTO stock_daily \
                 (code, date, open, high, low, close, volume, amount, pct_chg, data_source, canonical_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?1) \
                 ON CONFLICT(code, date) DO UPDATE SET \
                 open=excluded.open, high=excluded.high, low=excluded.low, close=excluded.close, \
                 volume=excluded.volume, amount=excluded.amount, pct_chg=excluded.pct_chg, \
                 data_source=excluded.data_source",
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
    quote_cache: RwLock<BTreeMap<String, (std::time::Instant, Quote)>>,
    history_cache: RwLock<BTreeMap<String, (std::time::Instant, Vec<DailyBar>)>>,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
}

impl MarketRegistry {
    /// Only explicitly opted-in providers are queried. Invalid responses never reach storage.
    pub async fn lookup_fx(&self, from: &str, to: &str, as_of: &str) -> FxLookup {
        let mut error = None;
        for (from, to) in [(from, to), (to, from)] {
            for id in self.default_order() {
                let Some(provider) = self.provider(&id) else {
                    continue;
                };
                if !provider.supports_fx(from, to) {
                    continue;
                }
                let started = std::time::Instant::now();
                let result = tokio::time::timeout(
                    DEFAULT_PROVIDER_TIMEOUT,
                    provider.fx_rate(from, to, as_of),
                )
                .await;
                let message = match result {
                    Ok(Ok(Some(rate)))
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
                    Ok(Ok(Some(_))) => "invalid FX response".into(),
                    Ok(Ok(None)) => "FX provider returned no rate".into(),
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

    /// Returns a cached quote if it is younger than [`Self::quote_ttl`] seconds.
    pub fn cached_quote(&self, symbol: &str) -> Option<Quote> {
        let ttl = quote_ttl();
        let key = symbol_key(symbol);
        let guard = self.quote_cache.read().expect("market cache poisoned");
        guard
            .get(&key)
            .filter(|(at, _)| at.elapsed() < ttl)
            .map(|(_, quote)| quote.clone())
    }

    fn store_quote(&self, quote: &Quote) {
        let key = symbol_key(&quote.symbol);
        self.quote_cache
            .write()
            .expect("market cache poisoned")
            .insert(key, (std::time::Instant::now(), quote.clone()));
    }

    /// Quote lookup with cache, timeout per provider, fallback order and health tracking.
    pub async fn lookup_quote(&self, symbol: &str) -> Result<Quote> {
        if let Some(quote) = self.cached_quote(symbol) {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(quote);
        }
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
        let order = self.default_order();
        self.lookup_quote_in_order(&order, symbol).await
    }

    pub async fn lookup_quote_in_order(&self, order: &[String], symbol: &str) -> Result<Quote> {
        if order.is_empty() {
            return Err(dsa_plugin_api::PluginError::MissingProvision {
                plugin: "market-core".into(),
                provision: "market.provider".into(),
            });
        }
        let mut last_error = None;
        for id in order {
            let Some(provider) = self.provider(id) else {
                continue;
            };
            if !provider.supports(symbol, ProviderOperation::Quote) {
                continue;
            }
            let started = std::time::Instant::now();
            let result =
                tokio::time::timeout(DEFAULT_PROVIDER_TIMEOUT, provider.quote(symbol)).await;
            let elapsed = started.elapsed().as_millis() as u64;
            match result {
                Ok(Ok(quote)) => {
                    self.record(id, true, elapsed, None);
                    self.store_quote(&quote);
                    return Ok(quote);
                }
                Ok(Err(error)) => {
                    let message = error.to_string();
                    self.record(id, false, elapsed, Some(message.clone()));
                    last_error = Some(message);
                }
                Err(_) => {
                    let message = format!("provider {id} timed out after {:?}", DEFAULT_PROVIDER_TIMEOUT);
                    self.record(id, false, elapsed, Some(message.clone()));
                    last_error = Some(message);
                }
            }
        }
        Err(dsa_plugin_api::PluginError::Lifecycle {
            plugin: "market-core".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: last_error.unwrap_or_else(|| "no provider available".into()),
        })
    }

    /// History lookup with cache, timeout per provider and fallback order.
    pub async fn lookup_history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let key = format!("{}:{days}", symbol_key(symbol));
        let ttl = history_ttl();
        if let Some(bars) = self.cached_history(&key, ttl) {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(bars);
        }
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
        let order = self.default_order();
        let mut last_error = None;
        for id in &order {
            let Some(provider) = self.provider(id) else {
                continue;
            };
            if !provider.supports(symbol, ProviderOperation::History) {
                continue;
            }
            let started = std::time::Instant::now();
            let result =
                tokio::time::timeout(DEFAULT_PROVIDER_TIMEOUT, provider.history(symbol, days)).await;
            let elapsed = started.elapsed().as_millis() as u64;
            match result {
                Ok(Ok(bars)) if !bars.is_empty() => {
                    self.record(id, true, elapsed, None);
                    self.save_history(&bars, id);
                    self.history_cache
                        .write()
                        .expect("market cache poisoned")
                        .insert(key.clone(), (std::time::Instant::now(), bars.clone()));
                    return Ok(bars);
                }
                Ok(Ok(_)) => {
                    let message = format!("provider {id} returned no history bars");
                    self.record(id, true, elapsed, Some(message.clone()));
                    last_error = Some(message);
                }
                Ok(Err(error)) => {
                    let message = error.to_string();
                    self.record(id, false, elapsed, Some(message.clone()));
                    last_error = Some(message);
                }
                Err(_) => {
                    let message = format!("provider {id} timed out after {:?}", DEFAULT_PROVIDER_TIMEOUT);
                    self.record(id, false, elapsed, Some(message.clone()));
                    last_error = Some(message);
                }
            }
        }
        if let Some(store) = self
            .history_store
            .read()
            .expect("market history store poisoned")
            .clone()
        {
            match store.load(symbol, days) {
                Ok(bars) if !bars.is_empty() => {
                    self.store_history(&key, &bars);
                    return Ok(bars);
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, symbol = %symbol, "history cache fallback failed");
                }
            }
        }
        Err(dsa_plugin_api::PluginError::Lifecycle {
            plugin: "market-core".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: last_error.unwrap_or_else(|| "no provider available".into()),
        })
    }

    fn save_history(&self, bars: &[DailyBar], id: &str) {
        if let Some(store) = self
            .history_store
            .read()
            .expect("market history store poisoned")
            .clone()
        {
            if let Err(error) = store.save(bars) {
                tracing::warn!(%error, provider = %id, "failed to persist history bars");
            }
        }
    }

    fn cached_history(&self, key: &str, ttl: Duration) -> Option<Vec<DailyBar>> {
        let guard = self.history_cache.read().expect("market cache poisoned");
        guard
            .get(key)
            .filter(|(at, _)| at.elapsed() < ttl)
            .map(|(_, bars)| bars.clone())
    }

    fn store_history(&self, key: &str, bars: &[DailyBar]) {
        self.history_cache
            .write()
            .expect("market cache poisoned")
            .insert(key.to_owned(), (std::time::Instant::now(), bars.to_vec()));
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
    if order.is_empty() {
        return Err(dsa_plugin_api::PluginError::MissingProvision {
            plugin: "market-core".into(),
            provision: "market.provider".into(),
        });
    }
    let mut last_error = None;
    for id in order {
        let Some(provider) = registry.provider(id) else {
            continue;
        };
        match provider.quote(symbol).await {
            Ok(quote) => return Ok(quote),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    Err(dsa_plugin_api::PluginError::Lifecycle {
        plugin: "market-core".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: last_error.unwrap_or_else(|| "no provider available".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
        let bars = registry.lookup_history("sh600519", 30).await.unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].source, "cache");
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

