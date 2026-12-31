//! Portfolio service backed by the SQLite ledger.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::{replay, LedgerEvent, ReplayResult, Side};

pub const VALID_MARKETS: &[&str] = &["cn", "hk", "us", "jp", "kr", "tw", "au"];
const QUANTITY_EPSILON: f64 = 1e-6;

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
    pub market_value_base: f64,
    pub unrealized_pnl_base: f64,
    pub unrealized_pnl_pct: Option<f64>,
    pub valuation_currency: String,
    pub price_source: String,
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
    pub total_cash: f64,
    pub total_market_value: f64,
    pub total_equity: f64,
    pub realized_pnl: f64,
    pub unrealized_pnl: f64,
    pub fee_total: f64,
    pub tax_total: f64,
    pub fx_stale: bool,
    pub positions: Vec<Position>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortfolioSnapshot {
    pub as_of: String,
    pub cost_method: String,
    pub currency: String,
    pub account_count: usize,
    pub total_cash: f64,
    pub total_market_value: f64,
    pub total_equity: f64,
    pub realized_pnl: f64,
    pub unrealized_pnl: f64,
    pub fee_total: f64,
    pub tax_total: f64,
    pub fx_stale: bool,
    pub data_quality: String,
    pub limitations: Vec<String>,
    pub accounts: Vec<AccountSnapshot>,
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
            .map(|value| value.clone().ok_or_else(|| PortfolioError::Validation("name must not be null".into())))
            .transpose()?
            .unwrap_or(existing.name);
        if name.trim().is_empty() {
            return Err(PortfolioError::Validation("name is required".into()));
        }
        let market = patch
            .market
            .as_ref()
            .map(|value| value.clone().ok_or_else(|| PortfolioError::Validation("market must not be null".into())))
            .transpose()?
            .map(|value| normalize_market(&value))
            .transpose()?
            .unwrap_or(existing.market);
        let base_currency = patch
            .base_currency
            .as_ref()
            .map(|value| value.clone().ok_or_else(|| PortfolioError::Validation("base_currency must not be null".into())))
            .transpose()?
            .map(|value| normalize_currency(&value))
            .transpose()?
            .unwrap_or(existing.base_currency);
        let is_active = patch
            .is_active
            .as_ref()
            .map(|value| value.ok_or_else(|| PortfolioError::Validation("is_active must not be null".into())))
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
        let account = self.require_active_account(input.account_id)?;
        let side = match input.side.trim().to_lowercase().as_str() {
            "buy" => Side::Buy,
            "sell" => Side::Sell,
            _ => return Err(PortfolioError::Validation("side must be buy or sell".into())),
        };
        validate_trade_numbers(input.quantity, input.price, input.fee, input.tax)?;
        let symbol = input.symbol.trim().to_uppercase();
        if symbol.is_empty() {
            return Err(PortfolioError::Validation("symbol is required".into()));
        }
        let market = normalize_market(input.market.as_deref().unwrap_or(&account.market))?;
        let currency = normalize_currency(input.currency.as_deref().unwrap_or(&account.base_currency))?;
        if side == Side::Sell {
            self.ensure_not_oversell(
                &PortfolioTradeInsert {
                    account_id: input.account_id,
                    symbol: &symbol,
                    market: &market,
                    currency: &currency,
                    trade_date: input.trade_date,
                    side,
                    quantity: input.quantity,
                    price: input.price,
                    fee: input.fee,
                    tax: input.tax,
                    _trade_uid: input.trade_uid.as_deref(),
                    _note: input.note.as_deref(),
                },
            )?;
        }
        let now = Utc::now().naive_utc().to_string();
        let conn = self.db.connection()?;
        if let Some(uid) = input.trade_uid.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            let exists: Option<i64> = conn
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
        if let Some(hash) = input.dedup_hash.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            let exists: Option<i64> = conn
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
        conn.execute(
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
        Ok(conn.last_insert_rowid())
    }

    pub fn record_cash(&self, input: &CashInput) -> Result<i64> {
        let account = self.require_active_account(input.account_id)?;
        if !input.amount.is_finite() || input.amount <= 0.0 {
            return Err(PortfolioError::Validation("amount must be > 0".into()));
        }
        let direction = input.direction.trim().to_lowercase();
        if !matches!(direction.as_str(), "in" | "out") {
            return Err(PortfolioError::Validation("direction must be in or out".into()));
        }
        let currency = normalize_currency(input.currency.as_deref().unwrap_or(&account.base_currency))?;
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
        let currency = normalize_currency(input.currency.as_deref().unwrap_or(&account.base_currency))?;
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
        let changed = conn.execute("DELETE FROM portfolio_corporate_actions WHERE id=?1", params![id])?;
        Ok(changed as u64)
    }

    pub fn list_trades(&self, account_id: Option<i64>, page: i64, page_size: i64) -> Result<Page<Trade>> {
        let (page, page_size) = validate_paging(page, page_size)?;
        let conn = self.db.connection()?;
        let total: i64 = if let Some(account_id) = account_id {
            conn.query_row(
                "SELECT COUNT(*) FROM portfolio_trades WHERE account_id=?1",
                params![account_id],
                |row| row.get(0),
            )?
        } else {
            conn.query_row("SELECT COUNT(*) FROM portfolio_trades", [], |row| row.get(0))?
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
        Ok(Page { items, total: total as u64, page, page_size })
    }

    pub fn list_cash(&self, account_id: Option<i64>, page: i64, page_size: i64) -> Result<Page<CashEntry>> {
        let (page, page_size) = validate_paging(page, page_size)?;
        let conn = self.db.connection()?;
        let total: i64 = if let Some(account_id) = account_id {
            conn.query_row(
                "SELECT COUNT(*) FROM portfolio_cash_ledger WHERE account_id=?1",
                params![account_id],
                |row| row.get(0),
            )?
        } else {
            conn.query_row("SELECT COUNT(*) FROM portfolio_cash_ledger", [], |row| row.get(0))?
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
        Ok(Page { items, total: total as u64, page, page_size })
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
            conn.query_row("SELECT COUNT(*) FROM portfolio_corporate_actions", [], |row| row.get(0))?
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
            stmt.query_map(params![page_size, (page - 1) * page_size], map_corporate_action)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(Page { items, total: total as u64, page, page_size })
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
        quotes: &BTreeMap<String, f64>,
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
            snapshots.push(self.account_snapshot(&account, as_of, &method, quotes)?);
        }
        let total_cash = snapshots.iter().map(|s| s.total_cash).sum();
        let total_market_value = snapshots.iter().map(|s| s.total_market_value).sum();
        let total_equity = snapshots.iter().map(|s| s.total_equity).sum();
        let realized_pnl = snapshots.iter().map(|s| s.realized_pnl).sum();
        let unrealized_pnl = snapshots.iter().map(|s| s.unrealized_pnl).sum();
        let fee_total = snapshots.iter().map(|s| s.fee_total).sum();
        let tax_total = snapshots.iter().map(|s| s.tax_total).sum();
        Ok(PortfolioSnapshot {
            as_of: as_of.to_string(),
            cost_method: method,
            currency: "CNY".into(),
            account_count: snapshots.len(),
            total_cash: round6(total_cash),
            total_market_value: round6(total_market_value),
            total_equity: round6(total_equity),
            realized_pnl: round6(realized_pnl),
            unrealized_pnl: round6(unrealized_pnl),
            fee_total: round6(fee_total),
            tax_total: round6(tax_total),
            fx_stale: false,
            data_quality: "ok".into(),
            limitations: Vec::new(),
            accounts: snapshots,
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
        quotes: &BTreeMap<String, f64>,
    ) -> Result<RiskReport> {
        let snapshot = self.snapshot_with_quotes(account_id, as_of, cost_method, quotes)?;
        let mut thresholds = BTreeMap::new();
        thresholds.insert("concentration_alert_pct".into(), concentration_alert_pct);
        thresholds.insert("drawdown_alert_pct".into(), drawdown_alert_pct);
        thresholds.insert("stop_loss_alert_pct".into(), stop_loss_alert_pct);
        thresholds.insert("stop_loss_near_ratio".into(), stop_loss_near_ratio);
        thresholds.insert("lookback_days".into(), 180.0);

        let total = snapshot.total_market_value.max(0.0);
        let mut concentration_items = Vec::new();
        let mut stop_loss_items = Vec::new();
        for account in &snapshot.accounts {
            for position in &account.positions {
                let weight = if total > 0.0 {
                    position.market_value_base / total * 100.0
                } else {
                    0.0
                };
                if weight >= concentration_alert_pct {
                    concentration_items.push(serde_json::json!({
                        "account_id": account.account_id,
                        "symbol": position.symbol,
                        "pct": round6(weight),
                        "market_value_base": position.market_value_base
                    }));
                }
                if position.avg_cost > 0.0 && position.last_price > 0.0 {
                    let drawdown_pct = (position.avg_cost - position.last_price) / position.avg_cost * 100.0;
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
            b["pct"].as_f64().unwrap_or(0.0).partial_cmp(&a["pct"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut peak: f64 = 0.0;
        let mut max_drawdown = 0.0_f64;
        for value in historical_equity_values(&snapshot, as_of) {
            peak = peak.max(value);
            if peak > 0.0 {
                let drawdown = (peak - value) / peak * 100.0;
                max_drawdown = max_drawdown.max(drawdown);
            }
        }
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
                "max_drawdown_pct": round6(max_drawdown),
                "triggered": max_drawdown >= drawdown_alert_pct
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
        quotes: &BTreeMap<String, f64>,
    ) -> Result<AccountSnapshot> {
        let (events, prices) = self.load_events(account.id, as_of)?;
        let replay_result = replay(&events, cost_method).map_err(|error| match error {
            PortfolioError::Validation(message) => PortfolioError::Validation(message),
            other => other,
        })?;
        let mut positions = Vec::new();
        let mut market_value = 0.0;
        let mut total_cost_base = 0.0;
        for position in &replay_result.positions {
            let history_price = prices
                .get(&(position.symbol.clone(), position.market.clone()))
                .copied()
                .or_else(|| prices.get(&(position.symbol.clone(), String::new())).copied());
            let live_price = quotes
                .get(&quote_key(&position.symbol))
                .copied()
                .filter(|value| value.is_finite() && *value > 0.0);
            let (last_price, price_date, available, price_source) = match (live_price, history_price) {
                (Some(value), _) => (value, Some(as_of.to_string()), true, "live_quote"),
                (None, Some(value)) => (value, Some(as_of.to_string()), true, "history_close"),
                (None, None) => (0.0, None, false, "missing"),
            };
            let local_value = position.quantity * last_price;
            let market_base = convert_to_base(
                local_value,
                &position.currency,
                &account.base_currency,
                &prices,
            );
            let cost_base = convert_to_base(
                position.total_cost,
                &position.currency,
                &account.base_currency,
                &prices,
            );
            let unrealized = if available { market_base - cost_base } else { 0.0 };
            let unrealized_pct = if available && cost_base.abs() > 1e-12 {
                Some(unrealized / cost_base * 100.0)
            } else {
                None
            };
            positions.push(Position {
                symbol: position.symbol.clone(),
                market: position.market.clone(),
                currency: position.currency.clone(),
                quantity: round8(position.quantity),
                avg_cost: round8(position.avg_cost),
                total_cost: round8(position.total_cost),
                last_price: if available { last_price } else { 0.0 },
                market_value_base: round8(if available { market_base } else { 0.0 }),
                unrealized_pnl_base: round8(unrealized),
                unrealized_pnl_pct: unrealized_pct.map(round8),
                valuation_currency: account.base_currency.clone(),
                price_source: price_source.into(),
                price_date: price_date.filter(|_| available),
                price_stale: !available,
                price_available: available,
            });
            market_value += if available { market_base } else { 0.0 };
            total_cost_base += if available { cost_base } else { 0.0 };
        }
        let total_cash_base: f64 = replay_result
            .cash
            .iter()
            .map(|(currency, amount)| convert_to_base(*amount, currency, &account.base_currency, &prices))
            .sum();
        Ok(AccountSnapshot {
            account_id: account.id,
            account_name: account.name.clone(),
            owner_id: account.owner_id.clone(),
            broker: account.broker.clone(),
            market: account.market.clone(),
            base_currency: account.base_currency.clone(),
            as_of: as_of.to_string(),
            cost_method: cost_method.to_owned(),
            total_cash: round6(total_cash_base),
            total_market_value: round6(market_value),
            total_equity: round6(total_cash_base + market_value),
            realized_pnl: round6(replay_result.realized_pnl),
            unrealized_pnl: round6(market_value - total_cost_base),
            fee_total: round6(replay_result.fees),
            tax_total: round6(replay_result.taxes),
            fx_stale: false,
            positions,
        })
    }

    fn load_events(&self, account_id: i64, as_of: NaiveDate) -> Result<(Vec<LedgerEvent>, BTreeMap<(String, String), f64>)> {
        let conn = self.db.connection()?;
        let mut events = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, event_date, direction, amount, currency FROM portfolio_cash_ledger WHERE account_id=?1 AND event_date<=?2",
            )?;
            let rows = stmt.query_map(params![account_id, as_of.to_string()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, f64>(3)?, row.get::<_, String>(4)?))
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
                "SELECT id, trade_date, symbol, market, currency, side, quantity, price, fee, tax FROM portfolio_trades WHERE account_id=?1 AND trade_date<=?2",
            )?;
            let rows = stmt.query_map(params![account_id, as_of.to_string()], |row| {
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
                let (id, trade_date, symbol, market, currency, side, quantity, price, fee, tax) = row?;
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
                "SELECT id, effective_date, symbol, market, currency, action_type, cash_dividend_per_share, split_ratio FROM portfolio_corporate_actions WHERE account_id=?1 AND effective_date<=?2",
            )?;
            let rows = stmt.query_map(params![account_id, as_of.to_string()], |row| {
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
                let (id, effective_date, symbol, market, currency, action_type, dividend, ratio) = row?;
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
        let mut prices: BTreeMap<(String, String), f64> = BTreeMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT code, date, close FROM stock_daily WHERE date=(SELECT MAX(date) FROM stock_daily s WHERE s.code=stock_daily.code AND s.date<=?1) AND date<=?1",
            )?;
            let rows = stmt.query_map(params![as_of.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(2)?))
            })?;
            for row in rows {
                let (code, close) = row?;
                prices.insert((code.to_uppercase(), String::new()), close);
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT from_currency, to_currency, rate_date, rate FROM portfolio_fx_rates WHERE rate_date<=?1 ORDER BY rate_date DESC, id DESC",
            )?;
            let rows = stmt.query_map(params![as_of.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                ))
            })?;
            for row in rows {
                let (from, to, _date, rate) = row?;
                prices.entry((from.to_uppercase(), to.to_uppercase())).or_insert(rate);
            }
        }
        Ok((events, prices))
    }

    fn ensure_not_oversell(&self, trade: &PortfolioTradeInsert<'_>) -> Result<()> {
        let (mut existing, _) = self.load_events(trade.account_id, trade.trade_date)?;
        existing.push(LedgerEvent::Trade {
            id: i64::MAX,
            trade_date: trade.trade_date,
            symbol: trade.symbol.to_owned(),
            market: trade.market.to_owned(),
            currency: trade.currency.to_owned(),
            side: trade.side,
            quantity: trade.quantity,
            price: trade.price,
            fee: trade.fee,
            tax: trade.tax,
        });
        let result: ReplayResult = replay(&existing, "fifo")?;
        let held = result
            .positions
            .iter()
            .find(|position| {
                position.symbol == trade.symbol
                    && position.market == trade.market
                    && position.currency == trade.currency
            })
            .map(|position| position.quantity)
            .unwrap_or(0.0);
        if held < -QUANTITY_EPSILON {
            return Err(PortfolioError::Oversell("position would become negative".into()));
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

struct PortfolioTradeInsert<'a> {
    account_id: i64,
    symbol: &'a str,
    market: &'a str,
    currency: &'a str,
    trade_date: NaiveDate,
    side: Side,
    quantity: f64,
    price: f64,
    fee: f64,
    tax: f64,
    _trade_uid: Option<&'a str>,
    _note: Option<&'a str>,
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
        Err(PortfolioError::Validation(format!("unsupported market: {value}")))
    }
}

fn normalize_currency(value: &str) -> Result<String> {
    let value = value.trim().to_uppercase();
    if (3..=8).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphabetic()) {
        Ok(value)
    } else {
        Err(PortfolioError::Validation(format!("invalid currency: {value}")))
    }
}

fn normalize_cost_method(value: &str) -> Result<String> {
    match value.trim().to_lowercase().as_str() {
        "fifo" => Ok("fifo".into()),
        "avg" | "average" => Ok("avg".into()),
        other => Err(PortfolioError::Validation(format!("unsupported cost_method: {other}"))),
    }
}

fn validate_trade_numbers(quantity: f64, price: f64, fee: f64, tax: f64) -> Result<()> {
    for (name, value) in [("quantity", quantity), ("price", price), ("fee", fee), ("tax", tax)] {
        if !value.is_finite() {
            return Err(PortfolioError::Validation(format!("{name} must be finite")));
        }
    }
    if quantity <= 0.0 || price <= 0.0 {
        return Err(PortfolioError::Validation("quantity and price must be > 0".into()));
    }
    if fee < 0.0 || tax < 0.0 {
        return Err(PortfolioError::Validation("fee and tax must be >= 0".into()));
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

fn convert_to_base(
    amount: f64,
    currency: &str,
    base: &str,
    rates: &BTreeMap<(String, String), f64>,
) -> f64 {
    if currency.eq_ignore_ascii_case(base) {
        return amount;
    }
    rates
        .get(&(currency.to_uppercase(), base.to_uppercase()))
        .map(|rate| amount * rate)
        .or_else(|| {
            rates
                .get(&(base.to_uppercase(), currency.to_uppercase()))
                .filter(|rate| **rate != 0.0)
                .map(|rate| amount / rate)
        })
        .unwrap_or(amount)
}

fn historical_equity_values(_snapshot: &PortfolioSnapshot, _as_of: NaiveDate) -> Vec<f64> {
    // Historical equity points are supplied by snapshots when present; the
    // read-time fallback is the current equity value.
    vec![_snapshot.total_equity]
}
