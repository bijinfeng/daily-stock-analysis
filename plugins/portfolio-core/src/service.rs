//! Portfolio service backed by the SQLite ledger.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::{LedgerEvent, Side, replay, replay_with_observer};

pub const VALID_MARKETS: &[&str] = &["cn", "hk", "us", "jp", "kr", "tw", "au"];
pub type Result<T> = std::result::Result<T, PortfolioError>;

#[derive(Debug, thiserror::Error)]
pub enum PortfolioError {
    #[error("validation_error: {0}")]
    Validation(String),
    #[error("not_found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("oversell: {0}")]
    Oversell(String),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("storage error: {0}")]
    Storage(String),
}

impl From<dsa_service_storage::StorageError> for PortfolioError {
    fn from(value: dsa_service_storage::StorageError) -> Self {
        Self::Storage(value.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub owner_id: Option<String>,
    pub name: String,
    pub broker: Option<String>,
    pub market: String,
    pub base_currency: String,
    pub is_active: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountInput {
    pub name: Option<String>,
    pub broker: Option<String>,
    pub market: Option<String>,
    pub base_currency: Option<String>,
    pub owner_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountPatch {
    pub name: Option<Option<String>>,
    pub broker: Option<Option<String>>,
    pub market: Option<Option<String>>,
    pub base_currency: Option<Option<String>>,
    pub owner_id: Option<Option<String>>,
    pub is_active: Option<Option<bool>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeInput {
    pub account_id: i64,
    pub symbol: String,
    pub trade_date: NaiveDate,
    pub side: String,
    pub quantity: f64,
    pub price: f64,
    #[serde(default)]
    pub fee: f64,
    #[serde(default)]
    pub tax: f64,
    pub market: Option<String>,
    pub currency: Option<String>,
    pub trade_uid: Option<String>,
    pub note: Option<String>,
    #[serde(default)]
    pub dedup_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashInput {
    pub account_id: i64,
    pub event_date: NaiveDate,
    pub direction: String,
    pub amount: f64,
    pub currency: Option<String>,
    pub note: Option<String>,
    pub source_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorporateActionInput {
    pub account_id: i64,
    pub symbol: String,
    pub effective_date: NaiveDate,
    pub action_type: String,
    pub market: Option<String>,
    pub currency: Option<String>,
    pub cash_dividend_per_share: Option<f64>,
    pub split_ratio: Option<f64>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trade {
    pub id: i64,
    pub account_id: i64,
    pub trade_uid: Option<String>,
    pub symbol: String,
    pub market: String,
    pub currency: String,
    pub trade_date: String,
    pub side: String,
    pub quantity: f64,
    pub price: f64,
    pub fee: f64,
    pub tax: f64,
    pub note: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashEntry {
    pub id: i64,
    pub account_id: i64,
    pub event_date: String,
    pub direction: String,
    pub amount: f64,
    pub currency: String,
    pub note: Option<String>,
    pub source_uid: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorporateAction {
    pub id: i64,
    pub account_id: i64,
    pub symbol: String,
    pub market: String,
    pub currency: String,
    pub effective_date: String,
    pub action_type: String,
    pub cash_dividend_per_share: Option<f64>,
    pub split_ratio: Option<f64>,
    pub note: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub symbol: String,
    pub market: String,
    pub currency: String,
    pub quantity: f64,
    pub avg_cost: f64,
    pub total_cost: f64,
    pub last_price: f64,
    pub market_value_base: Option<f64>,
    pub unrealized_pnl_base: Option<f64>,
    pub unrealized_pnl_pct: Option<f64>,
    pub valuation_currency: String,
    pub price_source: String,
    pub price_provider: Option<String>,
    pub price_timestamp: Option<String>,
    pub price_date: Option<String>,
    pub price_stale: bool,
    pub price_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSnapshot {
    pub account_id: i64,
    pub account_name: String,
    pub owner_id: Option<String>,
    pub broker: Option<String>,
    pub market: String,
    pub base_currency: String,
    pub as_of: String,
    pub cost_method: String,
    pub total_cash: Option<f64>,
    pub total_market_value: Option<f64>,
    pub total_equity: Option<f64>,
    pub realized_pnl: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub fee_total: Option<f64>,
    pub tax_total: Option<f64>,
    pub fx_stale: bool,
    pub positions: Vec<Position>,
    pub fx_rates: Vec<FxValuation>,
    /// Recognition inputs are separate from balance valuation inputs.
    #[serde(default)]
    pub event_fx_rates: Vec<EventFxValuation>,
    /// Balance-only quality, independent of historical recognition inputs.
    #[serde(default)]
    pub valuation_quality: String,
    pub data_quality: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventFxValuation {
    pub event_date: String,
    #[serde(flatten)]
    pub quote: FxValuation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortfolioSnapshot {
    pub as_of: String,
    pub cost_method: String,
    pub currency: String,
    pub account_count: usize,
    pub total_cash: Option<f64>,
    pub total_market_value: Option<f64>,
    pub total_equity: Option<f64>,
    pub realized_pnl: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub fee_total: Option<f64>,
    pub tax_total: Option<f64>,
    pub fx_stale: bool,
    #[serde(default)]
    pub valuation_quality: String,
    pub data_quality: String,
    pub limitations: Vec<String>,
    pub accounts: Vec<AccountSnapshot>,
}

/// Actual dated inputs used for valuation; absent FX is explicit, never 1:1.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FxValuation {
    pub from_currency: String,
    pub to_currency: String,
    pub rate: Option<f64>,
    pub date: Option<String>,
    pub source: Option<String>,
    pub updated_at: Option<String>,
    pub stale: bool,
    pub inverse: bool,
    pub quoted_from_currency: Option<String>,
    pub quoted_to_currency: Option<String>,
    pub quoted_rate: Option<f64>,
}

#[derive(Debug, Clone)]
struct DatedValue {
    value: f64,
    date: String,
    source: String,
    updated_at: Option<String>,
    stale: bool,
}
/// Live input with provider metadata; it is never used by equity history.
#[derive(Debug, Clone)]
pub struct QuotePrice {
    pub price: f64,
    pub source: String,
    pub as_of: String,
}

type ValuationInputs = BTreeMap<(String, String), DatedValue>;
type FxHistory = BTreeMap<(String, String), BTreeMap<NaiveDate, DatedValue>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquityHistory {
    pub scope: String,
    pub points: Vec<PortfolioSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskReport {
    pub as_of: String,
    pub account_id: Option<i64>,
    pub cost_method: String,
    pub currency: String,
    pub thresholds: BTreeMap<String, f64>,
    pub concentration: Value,
    pub drawdown: Value,
    pub stop_loss: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Clone)]
pub struct PortfolioService {
    pub db: Arc<dsa_service_storage::Database>,
}

impl PortfolioService {
    pub fn new(db: Arc<dsa_service_storage::Database>) -> Self {
        Self { db }
    }

    pub fn create_account(&self, input: &AccountInput) -> Result<Account> {
        let name = input.name.as_deref().map(str::trim).unwrap_or("");
        if name.is_empty() {
            return Err(PortfolioError::Validation("name is required".into()));
        }
        let market = normalize_market(input.market.as_deref().unwrap_or("cn"))?;
        let base_currency = normalize_currency(input.base_currency.as_deref().unwrap_or("CNY"))?;
        let now = Utc::now().naive_utc().to_string();
        let conn = self.db.connection()?;
        conn.execute(
            "INSERT INTO portfolio_accounts (owner_id, name, broker, market, base_currency, is_active, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,1,?6,?7)",
            params![
                input.owner_id.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                name,
                input.broker.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                market,
                base_currency,
                now,
                now
            ],
        )?;
        let id = conn.last_insert_rowid();
        drop(conn);
        self.get_account(id)
    }

    pub fn get_account(&self, id: i64) -> Result<Account> {
        let conn = self.db.connection()?;
        conn.query_row(
            "SELECT id, owner_id, name, broker, market, base_currency, is_active, created_at, updated_at FROM portfolio_accounts WHERE id=?1",
            params![id],
            |row| {
                Ok(Account {
                    id: row.get(0)?,
                    owner_id: row.get(1)?,
                    name: row.get(2)?,
                    broker: row.get(3)?,
                    market: row.get(4)?,
                    base_currency: row.get(5)?,
                    is_active: row.get::<_, i64>(6)? != 0,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| PortfolioError::NotFound(format!("portfolio account not found: {id}")))
    }

    pub fn list_accounts(&self, include_inactive: bool) -> Result<Vec<Account>> {
        let conn = self.db.connection()?;
        let mut stmt = conn.prepare(
            "SELECT id, owner_id, name, broker, market, base_currency, is_active, created_at, updated_at FROM portfolio_accounts ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Account {
                id: row.get(0)?,
                owner_id: row.get(1)?,
                name: row.get(2)?,
                broker: row.get(3)?,
                market: row.get(4)?,
                base_currency: row.get(5)?,
                is_active: row.get::<_, i64>(6)? != 0,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
            })
        })?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|account| include_inactive || account.is_active)
            .collect())
    }

    pub fn update_account(&self, id: i64, patch: &AccountPatch) -> Result<Account> {
        let existing = self.get_account(id)?;
        let name = patch
            .name
            .as_ref()
            .map(|value| {
                value
                    .clone()
                    .ok_or_else(|| PortfolioError::Validation("name must not be null".into()))
            })
            .transpose()?
            .unwrap_or(existing.name);
        if name.trim().is_empty() {
            return Err(PortfolioError::Validation("name is required".into()));
        }
        let market = patch
            .market
            .as_ref()
            .map(|value| {
                value
                    .clone()
                    .ok_or_else(|| PortfolioError::Validation("market must not be null".into()))
            })
            .transpose()?
            .map(|value| normalize_market(&value))
            .transpose()?
            .unwrap_or(existing.market);
        let base_currency = patch
            .base_currency
            .as_ref()
            .map(|value| {
                value.clone().ok_or_else(|| {
                    PortfolioError::Validation("base_currency must not be null".into())
                })
            })
            .transpose()?
            .map(|value| normalize_currency(&value))
            .transpose()?
            .unwrap_or(existing.base_currency);
        let is_active = patch
            .is_active
            .as_ref()
            .map(|value| {
                value.ok_or_else(|| PortfolioError::Validation("is_active must not be null".into()))
            })
            .transpose()?
            .unwrap_or(existing.is_active);
        let broker = match &patch.broker {
            Some(Some(value)) => Some(value.trim().to_owned()).filter(|v| !v.is_empty()),
            Some(None) => None,
            None => existing.broker,
        };
        let owner_id = match &patch.owner_id {
            Some(Some(value)) => Some(value.trim().to_owned()).filter(|v| !v.is_empty()),
            Some(None) => None,
            None => existing.owner_id,
        };
        let now = Utc::now().naive_utc().to_string();
        let conn = self.db.connection()?;
        conn.execute(
            "UPDATE portfolio_accounts SET owner_id=?1, name=?2, broker=?3, market=?4, base_currency=?5, is_active=?6, updated_at=?7 WHERE id=?8",
            params![
                owner_id,
                name.trim(),
                broker,
                market,
                base_currency,
                if is_active { 1 } else { 0 },
                now,
                id
            ],
        )?;
        drop(conn);
        self.get_account(id)
    }

    pub fn deactivate_account(&self, id: i64) -> Result<bool> {
        let conn = self.db.connection()?;
        let changed = conn.execute(
            "UPDATE portfolio_accounts SET is_active=0, updated_at=?1 WHERE id=?2",
            params![Utc::now().naive_utc().to_string(), id],
        )?;
        Ok(changed > 0)
    }

    pub fn record_trade(&self, input: &TradeInput) -> Result<i64> {
        // Serialize validation and insertion across both shared mutex owners and
        // independently opened SQLite connections. Every error rolls back.
        let mut conn = self.db.connection()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (account_market, account_base, active): (String, String, bool) = tx
            .query_row(
                "SELECT market, base_currency, is_active FROM portfolio_accounts WHERE id=?1",
                params![input.account_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? != 0)),
            )
            .optional()?
            .ok_or_else(|| {
                PortfolioError::NotFound(format!(
                    "portfolio account not found: {}",
                    input.account_id
                ))
            })?;
        if !active {
            return Err(PortfolioError::NotFound(format!(
                "portfolio account is inactive: {}",
                input.account_id
            )));
        }
        let side = match input.side.trim().to_lowercase().as_str() {
            "buy" => Side::Buy,
            "sell" => Side::Sell,
            _ => {
                return Err(PortfolioError::Validation(
                    "side must be buy or sell".into(),
                ));
            }
        };
        validate_trade_numbers(input.quantity, input.price, input.fee, input.tax)?;
        let symbol = input.symbol.trim().to_uppercase();
        if symbol.is_empty() {
            return Err(PortfolioError::Validation("symbol is required".into()));
        }
        let market = normalize_market(input.market.as_deref().unwrap_or(&account_market))?;
        let currency = normalize_currency(input.currency.as_deref().unwrap_or(&account_base))?;
        let now = Utc::now().naive_utc().to_string();
        if let Some(uid) = input
            .trade_uid
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT id FROM portfolio_trades WHERE account_id=?1 AND trade_uid=?2",
                    params![input.account_id, uid],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Err(PortfolioError::Conflict("duplicate trade_uid".into()));
            }
        }
        if let Some(hash) = input
            .dedup_hash
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT id FROM portfolio_trades WHERE account_id=?1 AND dedup_hash=?2",
                    params![input.account_id, hash],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Err(PortfolioError::Conflict("duplicate dedup_hash".into()));
            }
        }
        tx.execute(
            "INSERT INTO portfolio_trades (account_id, trade_uid, symbol, market, currency, trade_date, side, quantity, price, fee, tax, note, created_at, dedup_hash) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                input.account_id,
                input.trade_uid.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                symbol,
                market,
                currency,
                input.trade_date.to_string(),
                if side == Side::Buy { "buy" } else { "sell" },
                input.quantity,
                input.price,
                input.fee,
                input.tax,
                input.note.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                now,
                input.dedup_hash.as_deref().map(str::trim).filter(|v| !v.is_empty())
            ],
        )?;
        let id = tx.last_insert_rowid();
        if side == Side::Sell {
            Self::validate_future_position(&tx, input.account_id, &symbol, &market, &currency)?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn record_cash(&self, input: &CashInput) -> Result<i64> {
        let account = self.require_active_account(input.account_id)?;
        if !input.amount.is_finite() || input.amount <= 0.0 {
            return Err(PortfolioError::Validation("amount must be > 0".into()));
        }
        let direction = input.direction.trim().to_lowercase();
        if !matches!(direction.as_str(), "in" | "out") {
            return Err(PortfolioError::Validation(
                "direction must be in or out".into(),
            ));
        }
        let currency =
            normalize_currency(input.currency.as_deref().unwrap_or(&account.base_currency))?;
        let conn = self.db.connection()?;
        conn.execute(
            "INSERT INTO portfolio_cash_ledger (account_id, event_date, direction, amount, currency, note, source_uid, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                input.account_id,
                input.event_date.to_string(),
                direction,
                input.amount,
                currency,
                input.note.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                input.source_uid.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                Utc::now().naive_utc().to_string()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn record_corporate_action(&self, input: &CorporateActionInput) -> Result<i64> {
        let account = self.require_active_account(input.account_id)?;
        let action_type = input.action_type.trim().to_lowercase();
        if !matches!(action_type.as_str(), "cash_dividend" | "split_adjustment") {
            return Err(PortfolioError::Validation(
                "action_type must be cash_dividend or split_adjustment".into(),
            ));
        }
        if let Some(value) = input.cash_dividend_per_share {
            if !value.is_finite() || value < 0.0 {
                return Err(PortfolioError::Validation(
                    "cash_dividend_per_share must be >= 0".into(),
                ));
            }
        }
        if let Some(value) = input.split_ratio {
            if !value.is_finite() || value <= 0.0 {
                return Err(PortfolioError::Validation("split_ratio must be > 0".into()));
            }
        }
        if action_type == "split_adjustment" && input.split_ratio.is_none() {
            return Err(PortfolioError::Validation(
                "split_ratio is required for split_adjustment".into(),
            ));
        }
        let market = normalize_market(input.market.as_deref().unwrap_or(&account.market))?;
        let currency =
            normalize_currency(input.currency.as_deref().unwrap_or(&account.base_currency))?;
        let conn = self.db.connection()?;
        conn.execute(
            "INSERT INTO portfolio_corporate_actions (account_id, symbol, market, currency, effective_date, action_type, cash_dividend_per_share, split_ratio, note, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                input.account_id,
                input.symbol.trim().to_uppercase(),
                market,
                currency,
                input.effective_date.to_string(),
                action_type,
                input.cash_dividend_per_share,
                input.split_ratio,
                input.note.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                Utc::now().naive_utc().to_string()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn delete_trade(&self, id: i64) -> Result<u64> {
        let conn = self.db.connection()?;
        let changed = conn.execute("DELETE FROM portfolio_trades WHERE id=?1", params![id])?;
        Ok(changed as u64)
    }

    pub fn delete_cash(&self, id: i64) -> Result<u64> {
        let conn = self.db.connection()?;
        let changed = conn.execute("DELETE FROM portfolio_cash_ledger WHERE id=?1", params![id])?;
        Ok(changed as u64)
    }

    pub fn delete_corporate_action(&self, id: i64) -> Result<u64> {
        let conn = self.db.connection()?;
        let changed = conn.execute(
            "DELETE FROM portfolio_corporate_actions WHERE id=?1",
            params![id],
        )?;
        Ok(changed as u64)
    }

    pub fn list_trades(
        &self,
        account_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Page<Trade>> {
        let (page, page_size) = validate_paging(page, page_size)?;
        let conn = self.db.connection()?;
        let total: i64 = if let Some(account_id) = account_id {
            conn.query_row(
                "SELECT COUNT(*) FROM portfolio_trades WHERE account_id=?1",
                params![account_id],
                |row| row.get(0),
            )?
        } else {
            conn.query_row("SELECT COUNT(*) FROM portfolio_trades", [], |row| {
                row.get(0)
            })?
        };
        let sql = if account_id.is_some() {
            "SELECT id, account_id, trade_uid, symbol, market, currency, trade_date, side, quantity, price, fee, tax, note, created_at FROM portfolio_trades WHERE account_id=?1 ORDER BY trade_date DESC, id DESC LIMIT ?2 OFFSET ?3"
        } else {
            "SELECT id, account_id, trade_uid, symbol, market, currency, trade_date, side, quantity, price, fee, tax, note, created_at FROM portfolio_trades ORDER BY trade_date DESC, id DESC LIMIT ?1 OFFSET ?2"
        };
        let mut stmt = conn.prepare(sql)?;
        let items = if let Some(account_id) = account_id {
            stmt.query_map(
                params![account_id, page_size, (page - 1) * page_size],
                map_trade,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map(params![page_size, (page - 1) * page_size], map_trade)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(Page {
            items,
            total: total as u64,
            page,
            page_size,
        })
    }

    pub fn list_cash(
        &self,
        account_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Page<CashEntry>> {
        let (page, page_size) = validate_paging(page, page_size)?;
        let conn = self.db.connection()?;
        let total: i64 = if let Some(account_id) = account_id {
            conn.query_row(
                "SELECT COUNT(*) FROM portfolio_cash_ledger WHERE account_id=?1",
                params![account_id],
                |row| row.get(0),
            )?
        } else {
            conn.query_row("SELECT COUNT(*) FROM portfolio_cash_ledger", [], |row| {
                row.get(0)
            })?
        };
        let sql = if account_id.is_some() {
            "SELECT id, account_id, event_date, direction, amount, currency, note, source_uid, created_at FROM portfolio_cash_ledger WHERE account_id=?1 ORDER BY event_date DESC, id DESC LIMIT ?2 OFFSET ?3"
        } else {
            "SELECT id, account_id, event_date, direction, amount, currency, note, source_uid, created_at FROM portfolio_cash_ledger ORDER BY event_date DESC, id DESC LIMIT ?1 OFFSET ?2"
        };
        let mut stmt = conn.prepare(sql)?;
        let items = if let Some(account_id) = account_id {
            stmt.query_map(
                params![account_id, page_size, (page - 1) * page_size],
                map_cash,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map(params![page_size, (page - 1) * page_size], map_cash)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(Page {
            items,
            total: total as u64,
            page,
            page_size,
        })
    }

    pub fn list_corporate_actions(
        &self,
        account_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Page<CorporateAction>> {
        let (page, page_size) = validate_paging(page, page_size)?;
        let conn = self.db.connection()?;
        let total: i64 = if let Some(account_id) = account_id {
            conn.query_row(
                "SELECT COUNT(*) FROM portfolio_corporate_actions WHERE account_id=?1",
                params![account_id],
                |row| row.get(0),
            )?
        } else {
            conn.query_row(
                "SELECT COUNT(*) FROM portfolio_corporate_actions",
                [],
                |row| row.get(0),
            )?
        };
        let sql = if account_id.is_some() {
            "SELECT id, account_id, symbol, market, currency, effective_date, action_type, cash_dividend_per_share, split_ratio, note, created_at FROM portfolio_corporate_actions WHERE account_id=?1 ORDER BY effective_date DESC, id DESC LIMIT ?2 OFFSET ?3"
        } else {
            "SELECT id, account_id, symbol, market, currency, effective_date, action_type, cash_dividend_per_share, split_ratio, note, created_at FROM portfolio_corporate_actions ORDER BY effective_date DESC, id DESC LIMIT ?1 OFFSET ?2"
        };
        let mut stmt = conn.prepare(sql)?;
        let items = if let Some(account_id) = account_id {
            stmt.query_map(
                params![account_id, page_size, (page - 1) * page_size],
                map_corporate_action,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map(
                params![page_size, (page - 1) * page_size],
                map_corporate_action,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(Page {
            items,
            total: total as u64,
            page,
            page_size,
        })
    }

    pub fn snapshot(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
    ) -> Result<PortfolioSnapshot> {
        self.snapshot_with_quotes(account_id, as_of, cost_method, &BTreeMap::new())
    }

    /// Snapshot with live quote prices layered over the cached `stock_daily`
    /// closes. Keys are upper-case symbols; positions without a live quote keep
    /// falling back to the cached history close.
    pub fn snapshot_with_quotes(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
        quotes: &BTreeMap<String, QuotePrice>,
    ) -> Result<PortfolioSnapshot> {
        let fx_history = self.load_fx_history(as_of)?;
        self.snapshot_with_fx_history(account_id, as_of, cost_method, quotes, &fx_history)
    }

    fn snapshot_with_fx_history(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
        quotes: &BTreeMap<String, QuotePrice>,
        fx_history: &FxHistory,
    ) -> Result<PortfolioSnapshot> {
        let method = normalize_cost_method(cost_method)?;
        let accounts = if let Some(account_id) = account_id {
            let account = self.require_active_account(account_id)?;
            vec![account]
        } else {
            self.list_accounts(false)?
        };
        let mut snapshots = Vec::new();
        for account in accounts {
            snapshots.push(self.account_snapshot(&account, as_of, &method, quotes, fx_history)?);
        }
        let bases: std::collections::BTreeSet<_> =
            snapshots.iter().map(|s| s.base_currency.clone()).collect();
        let mixed = bases.len() > 1;
        let currency = if mixed {
            "MIXED".into()
        } else {
            bases.into_iter().next().unwrap_or_else(|| "CNY".into())
        };
        let sum = |select: fn(&AccountSnapshot) -> Option<f64>| -> Option<f64> {
            if mixed {
                None
            } else {
                snapshots
                    .iter()
                    .map(select)
                    .sum::<Option<f64>>()
                    .filter(|v| v.is_finite())
                    .map(round6)
            }
        };
        let incomplete = mixed || snapshots.iter().any(|s| s.data_quality == "incomplete");
        let stale = snapshots.iter().any(|s| s.data_quality == "stale");
        Ok(PortfolioSnapshot {
            as_of: as_of.to_string(), cost_method: method, currency,
            account_count: snapshots.len(),
            total_cash: sum(|s| s.total_cash),
            total_market_value: sum(|s| s.total_market_value),
            total_equity: sum(|s| s.total_equity),
            realized_pnl: sum(|s| s.realized_pnl), unrealized_pnl: sum(|s| s.unrealized_pnl),
            fee_total: sum(|s| s.fee_total), tax_total: sum(|s| s.tax_total),
            fx_stale: snapshots.iter().any(|s| s.fx_stale),
            valuation_quality: if mixed || snapshots.iter().any(|s| s.valuation_quality == "incomplete") {
                "incomplete"
            } else if snapshots.iter().any(|s| s.valuation_quality == "stale") { "stale" } else { "ok" }.into(),
            data_quality: if incomplete { "incomplete" } else if stale { "stale" } else { "ok" }.into(),
            limitations: vec!["Current active accounts and current account base currencies are replayed; not historical account configuration.".into(),
                "Missing inputs yield null totals; stale balance inputs retain values and quality flags. Recognized flows require non-stale event-date FX; no weekend carry or cross-pair policy is inferred. Mixed bases have no aggregate.".into()],
            accounts: snapshots,
        })
    }

    /// Read-time replay includes all events before each date, with no live quotes.
    pub fn equity_history(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
    ) -> Result<EquityHistory> {
        let fx_history = self.load_fx_history(as_of)?;
        self.equity_history_with_fx_history(account_id, as_of, cost_method, &fx_history)
    }

    fn equity_history_with_fx_history(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
        fx_history: &FxHistory,
    ) -> Result<EquityHistory> {
        let mut points = Vec::with_capacity(180);
        for offset in (0..180).rev() {
            let day = as_of
                .checked_sub_signed(chrono::Duration::days(offset))
                .ok_or_else(|| PortfolioError::Validation("date out of range".into()))?;
            points.push(self.snapshot_with_fx_history(
                account_id,
                day,
                cost_method,
                &BTreeMap::new(),
                fx_history,
            )?);
        }
        Ok(EquityHistory {
            scope: "current_active_accounts_current_base_currency_daily_replay".into(),
            points,
        })
    }

    pub fn risk_report(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
        concentration_alert_pct: f64,
        drawdown_alert_pct: f64,
        stop_loss_alert_pct: f64,
        stop_loss_near_ratio: f64,
    ) -> Result<RiskReport> {
        self.risk_report_with_quotes(
            account_id,
            as_of,
            cost_method,
            concentration_alert_pct,
            drawdown_alert_pct,
            stop_loss_alert_pct,
            stop_loss_near_ratio,
            &BTreeMap::new(),
        )
    }

    pub fn risk_report_with_quotes(
        &self,
        account_id: Option<i64>,
        as_of: NaiveDate,
        cost_method: &str,
        concentration_alert_pct: f64,
        drawdown_alert_pct: f64,
        stop_loss_alert_pct: f64,
        stop_loss_near_ratio: f64,
        quotes: &BTreeMap<String, QuotePrice>,
    ) -> Result<RiskReport> {
        let fx_history = self.load_fx_history(as_of)?;
        let snapshot =
            self.snapshot_with_fx_history(account_id, as_of, cost_method, quotes, &fx_history)?;
        let mut thresholds = BTreeMap::new();
        thresholds.insert("concentration_alert_pct".into(), concentration_alert_pct);
        thresholds.insert("drawdown_alert_pct".into(), drawdown_alert_pct);
        thresholds.insert("stop_loss_alert_pct".into(), stop_loss_alert_pct);
        thresholds.insert("stop_loss_near_ratio".into(), stop_loss_near_ratio);
        thresholds.insert("lookback_days".into(), 180.0);

        let total = snapshot
            .total_market_value
            .filter(|v| *v > 0.0 && snapshot.valuation_quality != "incomplete");
        let mut concentration_items = Vec::new();
        let mut stop_loss_items = Vec::new();
        for account in &snapshot.accounts {
            for position in &account.positions {
                let weight = total
                    .zip(position.market_value_base)
                    .map(|(total, value)| value / total * 100.0)
                    .unwrap_or(0.0);
                if weight >= concentration_alert_pct {
                    concentration_items.push(serde_json::json!({
                        "account_id": account.account_id,
                        "symbol": position.symbol,
                        "pct": round6(weight),
                        "market_value_base": position.market_value_base
                    }));
                }
                if position.avg_cost > 0.0 && position.last_price > 0.0 {
                    let drawdown_pct =
                        (position.avg_cost - position.last_price) / position.avg_cost * 100.0;
                    let near_threshold = stop_loss_alert_pct * stop_loss_near_ratio;
                    if drawdown_pct >= near_threshold {
                        stop_loss_items.push(serde_json::json!({
                            "account_id": account.account_id,
                            "symbol": position.symbol,
                            "drawdown_pct": round6(drawdown_pct),
                            "status": if drawdown_pct >= stop_loss_alert_pct { "breach" } else { "near" },
                            "avg_cost": position.avg_cost,
                            "last_price": position.last_price
                        }));
                    }
                }
            }
        }
        concentration_items.sort_by(|a, b| {
            b["pct"]
                .as_f64()
                .unwrap_or(0.0)
                .partial_cmp(&a["pct"].as_f64().unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let history =
            self.equity_history_with_fx_history(account_id, as_of, cost_method, &fx_history)?;
        let mut peak = 0.0_f64;
        let mut max_drawdown = 0.0_f64;
        let mut observations = 0;
        let mut invalid = snapshot.currency == "MIXED";
        for point in &history.points {
            match point
                .total_equity
                .filter(|v| v.is_finite() && *v > 0.0 && point.valuation_quality == "ok")
            {
                Some(value) => {
                    observations += 1;
                    peak = peak.max(value);
                    max_drawdown = max_drawdown.max((peak - value) / peak * 100.0);
                }
                None => {
                    // Empty pre-funding dates are not observations. Never bridge a gap once funded.
                    if observations > 0
                        || point.valuation_quality != "ok"
                        || point.total_equity.is_some_and(|v| v < 0.0)
                    {
                        invalid = true;
                    }
                }
            }
        }
        let max_drawdown = if !invalid && observations >= 2 {
            Some(round6(max_drawdown))
        } else {
            None
        };
        Ok(RiskReport {
            as_of: as_of.to_string(),
            account_id,
            cost_method: normalize_cost_method(cost_method)?,
            currency: snapshot.currency.clone(),
            thresholds,
            concentration: serde_json::json!({
                "alert_pct": concentration_alert_pct,
                "items": concentration_items,
                "triggered": !concentration_items.is_empty(),
                "total_market_value": total
            }),
            drawdown: serde_json::json!({
                "alert_pct": drawdown_alert_pct,
                "max_drawdown_pct": max_drawdown,
                "triggered": max_drawdown.map(|v| v >= drawdown_alert_pct).unwrap_or(false),
                "denominator": "positive_running_peak_equity",
                "data_quality": if max_drawdown.is_some() { "ok" } else { "insufficient_or_incomparable" },
                "limitations": ["Unadjusted equity includes external cash flows; this is not investment return.", "Missing/stale inputs, nonpositive equity after funding, mixed bases or fewer than two positive observations yield null."]
            }),
            stop_loss: serde_json::json!({
                "alert_pct": stop_loss_alert_pct,
                "near_ratio": stop_loss_near_ratio,
                "items": stop_loss_items,
                "triggered": stop_loss_items.iter().any(|item| item["status"] == "breach")
            }),
        })
    }

    fn account_snapshot(
        &self,
        account: &Account,
        as_of: NaiveDate,
        cost_method: &str,
        quotes: &BTreeMap<String, QuotePrice>,
        fx_history: &FxHistory,
    ) -> Result<AccountSnapshot> {
        let (events, prices) = self.load_events(account.id, as_of)?;
        let mut native_flows: BTreeMap<String, BTreeMap<NaiveDate, [f64; 3]>> = BTreeMap::new();
        let replay_result = replay_with_observer(
            &events,
            cost_method,
            |date, currency, realized, fee, tax| {
                let flows = native_flows
                    .entry(currency.to_owned())
                    .or_default()
                    .entry(date)
                    .or_default();
                for (total, amount) in flows.iter_mut().zip([realized, fee, tax]) {
                    *total += amount;
                }
            },
        )?;
        let mut positions = Vec::new();
        let mut fx_rates = BTreeMap::new();
        let mut market_values = Vec::new();
        let mut costs = Vec::new();
        let mut convert = |amount: f64, currency: &str| -> Option<f64> {
            if amount == 0.0 || currency.eq_ignore_ascii_case(&account.base_currency) {
                return Some(amount);
            }
            let fx = fx_valuation(currency, &account.base_currency, &fx_history, as_of);
            let value = fx.rate.map(|rate| amount * rate).filter(|v| v.is_finite());
            fx_rates.insert(currency.to_owned(), fx);
            value
        };
        for position in &replay_result.positions {
            let history_symbol = history_symbol_key(&position.symbol, &position.market)
                .unwrap_or_else(|| position.symbol.clone());
            let history_price = prices
                .get(&(history_symbol, position.market.clone()))
                .or_else(|| prices.get(&(position.symbol.clone(), String::new())));
            let live_quote = quotes.get(&quote_key(&position.symbol)).filter(|v| {
                v.price.is_finite()
                    && v.price > 0.0
                    && v.as_of
                        .get(..10)
                        .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
                        .map(|day| day <= as_of)
                        .unwrap_or(false)
            });
            let live_price = live_quote.map(|v| v.price);
            let last_price = live_price.or_else(|| history_price.map(|v| v.value));
            let available = last_price.is_some();
            let price_date = if let Some(quote) = live_quote {
                Some(quote.as_of[..10].to_owned())
            } else {
                history_price.map(|v| v.date.clone())
            };
            let price_source = if live_price.is_some() {
                "live_quote".into()
            } else {
                history_price
                    .map(|v| v.source.clone())
                    .unwrap_or_else(|| "missing".into())
            };
            let market_base =
                last_price.and_then(|price| convert(position.quantity * price, &position.currency));
            let cost_base = convert(position.total_cost, &position.currency);
            let unrealized = market_base.zip(cost_base).map(|(value, cost)| value - cost);
            let unrealized_pct = unrealized
                .zip(cost_base)
                .filter(|(_, cost)| cost.abs() > 1e-12)
                .map(|(pnl, cost)| round8(pnl / cost * 100.0));
            positions.push(Position {
                symbol: position.symbol.clone(),
                market: position.market.clone(),
                currency: position.currency.clone(),
                quantity: round8(position.quantity),
                avg_cost: round8(position.avg_cost),
                total_cost: round8(position.total_cost),
                last_price: last_price.unwrap_or(0.0),
                market_value_base: market_base.map(round8),
                unrealized_pnl_base: unrealized.map(round8),
                unrealized_pnl_pct: unrealized_pct,
                valuation_currency: account.base_currency.clone(),
                price_source,
                price_provider: live_quote
                    .map(|v| v.source.clone())
                    .or_else(|| history_price.map(|v| v.source.clone())),
                price_timestamp: live_quote
                    .map(|v| v.as_of.clone())
                    .or_else(|| history_price.map(|v| v.date.clone())),
                price_stale: price_date.as_deref() != Some(as_of.to_string().as_str()),
                price_date,
                price_available: available,
            });
            market_values.push(market_base);
            costs.push(cost_base);
        }
        // Conversion also discovers required FX pairs. Visit every cash balance even
        // when an earlier currency is missing a rate; Option::sum short-circuits.
        let total_cash = replay_result
            .cash
            .iter()
            .fold(Some(0.0), |total, (currency, amount)| {
                add_values(total, convert(*amount, currency))
            });
        // Observe native trade increments in one replay; convert before summing
        // across recognition dates. The same FX index serves balances and flows.
        let mut realized = Some(0.0);
        let mut fees = Some(0.0);
        let mut taxes = Some(0.0);
        let mut event_fx_rates = Vec::new();
        for (currency, dates) in native_flows {
            for (date, flows) in dates {
                let needs_fx = !currency.eq_ignore_ascii_case(&account.base_currency)
                    && flows.iter().any(|amount| *amount != 0.0);
                let rate = if needs_fx {
                    let mut quote =
                        fx_valuation(&currency, &account.base_currency, &fx_history, date);
                    // No weekend/holiday carry policy is established. Older or
                    // explicitly stale quotes cannot recognize historical flows.
                    if quote.stale {
                        quote.rate = None;
                    }
                    let rate = quote.rate;
                    event_fx_rates.push(EventFxValuation {
                        event_date: date.to_string(),
                        quote,
                    });
                    rate
                } else {
                    Some(1.0)
                };
                let converted = flows.map(|amount| {
                    if amount == 0.0 {
                        Some(0.0)
                    } else {
                        rate.map(|r| amount * r).filter(|v| v.is_finite())
                    }
                });
                realized = add_values(realized, converted[0]);
                fees = add_values(fees, converted[1]);
                taxes = add_values(taxes, converted[2]);
            }
        }
        let market_value = market_values.into_iter().sum::<Option<f64>>();
        let total_cost = costs.into_iter().sum::<Option<f64>>();
        let total_equity = add_values(total_cash, market_value);
        // Compute balance quality before adding recognition-only pair requirements.
        // The refresh endpoint discovers requested pairs through fx_rates even
        // after positions close and foreign cash becomes zero.
        let balance_fx_stale = fx_rates.values().any(|fx| fx.stale);
        let valuation_quality = if total_equity.is_none()
            || fx_rates.values().any(|fx| fx.rate.is_none())
        {
            "incomplete"
        } else if fx_rates.values().any(|fx| fx.stale) || positions.iter().any(|p| p.price_stale) {
            "stale"
        } else {
            "ok"
        }
        .to_owned();
        for fx in &event_fx_rates {
            fx_rates
                .entry(fx.quote.from_currency.clone())
                .or_insert_with(|| {
                    fx_valuation(
                        &fx.quote.from_currency,
                        &account.base_currency,
                        &fx_history,
                        as_of,
                    )
                });
        }
        let fx_rates: Vec<_> = fx_rates.into_values().collect();
        let incomplete = valuation_quality == "incomplete"
            || realized.is_none()
            || fees.is_none()
            || taxes.is_none();
        let fx_stale = balance_fx_stale || event_fx_rates.iter().any(|fx| fx.quote.stale);
        let stale = fx_stale || positions.iter().any(|p| p.price_stale);
        Ok(AccountSnapshot {
            account_id: account.id,
            account_name: account.name.clone(),
            owner_id: account.owner_id.clone(),
            broker: account.broker.clone(),
            market: account.market.clone(),
            base_currency: account.base_currency.clone(),
            as_of: as_of.to_string(),
            cost_method: cost_method.to_owned(),
            total_cash: total_cash.map(round6),
            total_market_value: market_value.map(round6),
            total_equity: total_equity.map(round6),
            realized_pnl: realized.map(round6),
            unrealized_pnl: market_value.zip(total_cost).map(|(v, c)| round6(v - c)),
            fee_total: fees.map(round6),
            tax_total: taxes.map(round6),
            fx_stale,
            positions,
            fx_rates,
            event_fx_rates,
            valuation_quality,
            data_quality: if incomplete {
                "incomplete"
            } else if stale {
                "stale"
            } else {
                "ok"
            }
            .into(),
        })
    }

    /// None reads the full future timeline; do not compare ISO text with
    /// NaiveDate::MAX's signed, six-digit year representation.
    fn load_ledger_events(
        conn: &rusqlite::Connection,
        account_id: i64,
        as_of: Option<NaiveDate>,
    ) -> Result<Vec<LedgerEvent>> {
        let as_of = as_of.map(|date| date.to_string());
        let mut events = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, event_date, direction, amount, currency FROM portfolio_cash_ledger WHERE account_id=?1 AND (?2 IS NULL OR event_date<=?2)",
            )?;
            let rows = stmt.query_map(params![account_id, as_of], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            for row in rows {
                let (id, event_date, direction, amount, currency) = row?;
                events.push(LedgerEvent::Cash {
                    id,
                    event_date: parse_date(&event_date)?,
                    direction,
                    amount,
                    currency,
                });
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT id, trade_date, symbol, market, currency, side, quantity, price, fee, tax FROM portfolio_trades WHERE account_id=?1 AND (?2 IS NULL OR trade_date<=?2)",
            )?;
            let rows = stmt.query_map(params![account_id, as_of], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, f64>(6)?,
                    row.get::<_, f64>(7)?,
                    row.get::<_, f64>(8)?,
                    row.get::<_, f64>(9)?,
                ))
            })?;
            for row in rows {
                let (id, trade_date, symbol, market, currency, side, quantity, price, fee, tax) =
                    row?;
                events.push(LedgerEvent::Trade {
                    id,
                    trade_date: parse_date(&trade_date)?,
                    symbol,
                    market,
                    currency,
                    side: if side == "buy" { Side::Buy } else { Side::Sell },
                    quantity,
                    price,
                    fee,
                    tax,
                });
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT id, effective_date, symbol, market, currency, action_type, cash_dividend_per_share, split_ratio FROM portfolio_corporate_actions WHERE account_id=?1 AND (?2 IS NULL OR effective_date<=?2)",
            )?;
            let rows = stmt.query_map(params![account_id, as_of], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<f64>>(6)?,
                    row.get::<_, Option<f64>>(7)?,
                ))
            })?;
            for row in rows {
                let (id, effective_date, symbol, market, currency, action_type, dividend, ratio) =
                    row?;
                events.push(LedgerEvent::CorporateAction {
                    id,
                    effective_date: parse_date(&effective_date)?,
                    symbol,
                    market,
                    currency,
                    action_type,
                    cash_dividend_per_share: dividend,
                    split_ratio: ratio,
                });
            }
        }
        Ok(events)
    }

    fn load_events(
        &self,
        account_id: i64,
        as_of: NaiveDate,
    ) -> Result<(Vec<LedgerEvent>, ValuationInputs)> {
        let conn = self.db.connection()?;
        let events = Self::load_ledger_events(&conn, account_id, Some(as_of))?;
        let mut prices = ValuationInputs::new();
        {
            let mut stmt = conn.prepare(
                "SELECT code, date, close, data_source FROM stock_daily WHERE close > 0 AND close IS NOT NULL AND date=(SELECT MAX(date) FROM stock_daily s WHERE s.code=stock_daily.code AND s.close > 0 AND s.date<=?1) AND date<=?1",
            )?;
            let rows = stmt.query_map(params![as_of.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    DatedValue {
                        value: row.get(2)?,
                        date: row.get(1)?,
                        source: row
                            .get::<_, Option<String>>(3)?
                            .unwrap_or_else(|| "history_close".into()),
                        updated_at: None,
                        stale: false,
                    },
                ))
            })?;
            for row in rows {
                let (code, close) = row?;
                if close.value.is_finite() {
                    for market in ["cn", "hk"] {
                        if let Some(symbol) = history_symbol_key(&code, market) {
                            // Legacy and current cache rows can name the same security.
                            // Keep the newest eligible observation across aliases.
                            prices
                                .entry((symbol, market.to_owned()))
                                .and_modify(|existing| {
                                    if close.date > existing.date {
                                        *existing = close.clone();
                                    }
                                })
                                .or_insert_with(|| close.clone());
                        }
                    }
                    prices.insert((code.to_uppercase(), String::new()), close);
                }
            }
        }
        Ok((events, prices))
    }

    /// Read eligible FX once, retaining dates for logarithmic pair/date lookup.
    /// Descending IDs preserve the existing first-valid observation preference.
    fn load_fx_history(&self, as_of: NaiveDate) -> Result<FxHistory> {
        let conn = self.db.connection()?;
        let mut rates = FxHistory::new();
        let mut stmt = conn.prepare(
            "SELECT from_currency, to_currency, rate_date, rate, source, is_stale, updated_at FROM portfolio_fx_rates WHERE rate_date<=?1 ORDER BY rate_date DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![as_of.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                DatedValue {
                    date: row.get(2)?,
                    value: row.get(3)?,
                    source: row.get(4)?,
                    stale: row.get::<_, i64>(5)? != 0,
                    updated_at: row.get(6)?,
                },
            ))
        })?;
        for row in rows {
            let (from, to, rate) = row?;
            if rate.value.is_finite() && rate.value > 0.0 {
                if let Ok(date) = parse_date(&rate.date) {
                    rates
                        .entry((from.to_uppercase(), to.to_uppercase()))
                        .or_default()
                        .entry(date)
                        .or_insert(rate);
                }
            }
        }
        Ok(rates)
    }

    fn validate_future_position(
        conn: &rusqlite::Connection,
        account_id: i64,
        symbol: &str,
        market: &str,
        currency: &str,
    ) -> Result<()> {
        // The candidate is already staged with its actual ID. Validate the
        // affected position through every future sale, not just the final balance.
        let mut events = Self::load_ledger_events(conn, account_id, None)?;
        events.retain(|event| match event {
            LedgerEvent::Cash { .. } => false,
            LedgerEvent::Trade {
                symbol: s,
                market: m,
                currency: c,
                ..
            }
            | LedgerEvent::CorporateAction {
                symbol: s,
                market: m,
                currency: c,
                ..
            } => {
                s.trim().to_uppercase() == symbol
                    && m.trim().to_lowercase() == market
                    && (if c.trim().is_empty() { "CNY" } else { c.trim() }).to_uppercase()
                        == currency
            }
        });
        for method in ["fifo", "avg"] {
            replay(&events, method)?;
        }
        Ok(())
    }

    fn require_active_account(&self, id: i64) -> Result<Account> {
        let account = self.get_account(id)?;
        if !account.is_active {
            return Err(PortfolioError::NotFound(format!(
                "portfolio account is inactive: {id}"
            )));
        }
        Ok(account)
    }
}

fn map_trade(row: &rusqlite::Row<'_>) -> rusqlite::Result<Trade> {
    Ok(Trade {
        id: row.get(0)?,
        account_id: row.get(1)?,
        trade_uid: row.get(2)?,
        symbol: row.get(3)?,
        market: row.get(4)?,
        currency: row.get(5)?,
        trade_date: row.get(6)?,
        side: row.get(7)?,
        quantity: row.get(8)?,
        price: row.get(9)?,
        fee: row.get(10)?,
        tax: row.get(11)?,
        note: row.get(12)?,
        created_at: row.get(13)?,
    })
}

fn map_cash(row: &rusqlite::Row<'_>) -> rusqlite::Result<CashEntry> {
    Ok(CashEntry {
        id: row.get(0)?,
        account_id: row.get(1)?,
        event_date: row.get(2)?,
        direction: row.get(3)?,
        amount: row.get(4)?,
        currency: row.get(5)?,
        note: row.get(6)?,
        source_uid: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn map_corporate_action(row: &rusqlite::Row<'_>) -> rusqlite::Result<CorporateAction> {
    Ok(CorporateAction {
        id: row.get(0)?,
        account_id: row.get(1)?,
        symbol: row.get(2)?,
        market: row.get(3)?,
        currency: row.get(4)?,
        effective_date: row.get(5)?,
        action_type: row.get(6)?,
        cash_dividend_per_share: row.get(7)?,
        split_ratio: row.get(8)?,
        note: row.get(9)?,
        created_at: row.get(10)?,
    })
}

fn normalize_market(value: &str) -> Result<String> {
    let value = value.trim().to_lowercase();
    if VALID_MARKETS.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(PortfolioError::Validation(format!(
            "unsupported market: {value}"
        )))
    }
}

fn normalize_currency(value: &str) -> Result<String> {
    let value = value.trim().to_uppercase();
    if (3..=8).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphabetic()) {
        Ok(value)
    } else {
        Err(PortfolioError::Validation(format!(
            "invalid currency: {value}"
        )))
    }
}

fn normalize_cost_method(value: &str) -> Result<String> {
    match value.trim().to_lowercase().as_str() {
        "fifo" => Ok("fifo".into()),
        "avg" | "average" => Ok("avg".into()),
        other => Err(PortfolioError::Validation(format!(
            "unsupported cost_method: {other}"
        ))),
    }
}

fn validate_trade_numbers(quantity: f64, price: f64, fee: f64, tax: f64) -> Result<()> {
    for (name, value) in [
        ("quantity", quantity),
        ("price", price),
        ("fee", fee),
        ("tax", tax),
    ] {
        if !value.is_finite() {
            return Err(PortfolioError::Validation(format!("{name} must be finite")));
        }
    }
    if quantity <= 0.0 || price <= 0.0 {
        return Err(PortfolioError::Validation(
            "quantity and price must be > 0".into(),
        ));
    }
    if fee < 0.0 || tax < 0.0 {
        return Err(PortfolioError::Validation(
            "fee and tax must be >= 0".into(),
        ));
    }
    Ok(())
}

fn validate_paging(page: i64, page_size: i64) -> Result<(i64, i64)> {
    if page < 1 {
        return Err(PortfolioError::Validation("page must be >= 1".into()));
    }
    if !(1..=100).contains(&page_size) {
        return Err(PortfolioError::Validation(
            "page_size must be between 1 and 100".into(),
        ));
    }
    Ok((page, page_size))
}

// Read-only CN/HK aliases follow market_core::symbol::normalize, the contract
// used by SqliteHistoryStore. Keep this adapter local to avoid a market-provider
// dependency in the ledger service, and never rewrite ledger security identities.
fn history_symbol_key(symbol: &str, market: &str) -> Option<String> {
    let upper = symbol.trim().to_ascii_uppercase();
    let digits = |value: &str| !value.is_empty() && value.chars().all(|c| c.is_ascii_digit());
    match market {
        "cn" => {
            for prefix in ["SH.", "SZ.", "SS.", "BJ.", "SH", "SZ", "SS", "BJ"] {
                if let Some(base) = upper.strip_prefix(prefix) {
                    let valid_len = if prefix.starts_with("BJ") {
                        base.len() == 6
                    } else {
                        (5..=6).contains(&base.len())
                    };
                    if valid_len && digits(base) {
                        return Some(base.to_owned());
                    }
                }
            }
            if let Some((base, suffix)) = upper.rsplit_once('.') {
                if matches!(suffix, "SH" | "SZ" | "SS" | "BJ") && digits(base) {
                    return Some(base.to_owned());
                }
            }
            (upper.len() == 6 && digits(&upper)).then_some(upper)
        }
        "hk" => {
            let base = upper
                .strip_prefix("HK")
                .or_else(|| upper.strip_suffix(".HK"))
                .unwrap_or(&upper);
            (base.len() <= 5 && digits(base)).then(|| format!("HK{base:0>5}"))
        }
        _ => None,
    }
}

fn quote_key(symbol: &str) -> String {
    symbol.trim().to_ascii_uppercase()
}

fn parse_date(raw: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .map_err(|_| PortfolioError::Validation(format!("invalid date: {raw}")))
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn round8(value: f64) -> f64 {
    (value * 100_000_000.0).round() / 100_000_000.0
}

fn add_values(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    a.zip(b).map(|(a, b)| a + b).filter(|v| v.is_finite())
}

fn fx_valuation(currency: &str, base: &str, rates: &FxHistory, as_of: NaiveDate) -> FxValuation {
    let latest = |from: &str, to: &str| {
        rates
            .get(&(from.to_uppercase(), to.to_uppercase()))
            .and_then(|history| history.range(..=as_of).next_back().map(|(_, value)| value))
    };
    let direct = latest(currency, base);
    let reverse = latest(base, currency);
    let inverse = match (direct, reverse) {
        (Some(direct), Some(reverse)) => {
            (reverse.date.as_str(), !reverse.stale) > (direct.date.as_str(), !direct.stale)
        }
        (None, Some(_)) => true,
        _ => false,
    };
    let input = if inverse { reverse } else { direct };
    FxValuation {
        from_currency: currency.to_owned(),
        to_currency: base.to_owned(),
        rate: input
            .map(|v| if inverse { 1.0 / v.value } else { v.value })
            .filter(|v| v.is_finite() && *v > 0.0),
        date: input.map(|v| v.date.clone()),
        source: input.map(|v| v.source.clone()),
        updated_at: input.and_then(|v| v.updated_at.clone()),
        stale: input
            .map(|v| v.stale || v.date != as_of.to_string())
            .unwrap_or(true),
        inverse: input.is_some() && inverse,
        quoted_from_currency: input.map(|_| if inverse { base } else { currency }.to_owned()),
        quoted_to_currency: input.map(|_| if inverse { currency } else { base }.to_owned()),
        quoted_rate: input.map(|v| v.value),
    }
}
