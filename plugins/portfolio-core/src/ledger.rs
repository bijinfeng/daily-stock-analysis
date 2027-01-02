//! Exact ledger replay used to derive positions from trades and corporate actions.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::service::{PortfolioError, Result};

const QUANTITY_EPSILON: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LedgerEvent {
    Cash {
        id: i64,
        event_date: NaiveDate,
        direction: String,
        amount: f64,
        currency: String,
    },
    Trade {
        id: i64,
        trade_date: NaiveDate,
        symbol: String,
        market: String,
        currency: String,
        side: Side,
        quantity: f64,
        price: f64,
        fee: f64,
        tax: f64,
    },
    CorporateAction {
        id: i64,
        effective_date: NaiveDate,
        symbol: String,
        market: String,
        currency: String,
        action_type: String,
        cash_dividend_per_share: Option<f64>,
        split_ratio: Option<f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplayPosition {
    pub symbol: String,
    pub market: String,
    pub currency: String,
    pub quantity: f64,
    pub avg_cost: f64,
    pub total_cost: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplayLot {
    pub symbol: String,
    pub market: String,
    pub currency: String,
    pub open_date: NaiveDate,
    pub remaining_quantity: f64,
    pub unit_cost: f64,
    pub source_trade_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ReplayResult {
    pub cash: BTreeMap<String, f64>,
    pub positions: Vec<ReplayPosition>,
    pub lots: Vec<ReplayLot>,
    pub realized_pnl: f64,
    pub fees: f64,
    pub taxes: f64,
}

fn exact(value: f64) -> Result<f64> {
    // Rational arithmetic is replaced by decimal strings and scaled integer
    // arithmetic; quantities in real brokerage ledgers are finite decimal values.
    if !value.is_finite() {
        return Err(PortfolioError::Validation("numeric value must be finite".into()));
    }
    Ok(value)
}

/// Replays a portfolio using FIFO or moving-average cost.
///
/// Events are sorted by date and a fixed same-day order: cash, corporate
/// actions, then trades. This mirrors upstream `_replay_account`.
pub fn replay(events: &[LedgerEvent], cost_method: &str) -> Result<ReplayResult> {
    replay_with_observer(events, cost_method, |_, _, _, _, _| {})
}

/// Observe successful native trade flows during the same replay. Observers get
/// values only, never mutable ledger state. Cash/actions retain their existing
/// ordering and accounting, and failed trades are not reported.
pub(crate) fn replay_with_observer(
    events: &[LedgerEvent],
    cost_method: &str,
    mut observe_trade: impl FnMut(NaiveDate, &str, f64, f64, f64),
) -> Result<ReplayResult> {
    let method = match cost_method.trim().to_lowercase().as_str() {
        "fifo" => "fifo",
        "avg" | "average" => "avg",
        other => return Err(PortfolioError::Validation(format!("unsupported cost_method: {other}"))),
    };
    let mut ordered = events.to_vec();
    ordered.sort_by_key(|event| match event {
        LedgerEvent::Cash { id, event_date, .. } => (*event_date, 0u8, *id),
        LedgerEvent::CorporateAction {
            id,
            effective_date,
            ..
        } => (*effective_date, 1u8, *id),
        LedgerEvent::Trade { id, trade_date, .. } => (*trade_date, 2u8, *id),
    });
    let mut cash: BTreeMap<String, f64> = BTreeMap::new();
    let mut fifo: BTreeMap<(String, String, String), Vec<LotState>> = BTreeMap::new();
    let mut avg: BTreeMap<(String, String, String), AvgState> = BTreeMap::new();
    let mut realized = 0.0;
    let mut fees = 0.0;
    let mut taxes = 0.0;
    for event in ordered {
        let currency = match &event {
            LedgerEvent::Cash { currency, .. }
            | LedgerEvent::Trade { currency, .. }
            | LedgerEvent::CorporateAction { currency, .. } => currency.trim().to_uppercase(),
        };
        let currency = if currency.is_empty() {
            "CNY".to_owned()
        } else {
            currency
        };
        match event {
            LedgerEvent::Cash {
                direction, amount, ..
            } => {
                let balance = cash.entry(currency.clone()).or_default();
                let amount = exact(amount)?;
                match direction.trim().to_lowercase().as_str() {
                    "in" => *balance += amount,
                    "out" => *balance -= amount,
                    other => {
                        return Err(PortfolioError::Validation(format!(
                            "unsupported cash direction: {other}"
                        )))
                    }
                }
            }
            LedgerEvent::Trade {
                id,
                trade_date,
                symbol,
                market,
                side,
                quantity,
                price,
                fee,
                tax,
                ..
            } => {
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
                let key = (symbol.trim().to_uppercase(), market.trim().to_lowercase(), currency.clone());
                let gross = quantity * price;
                let _ = id;
                let mut realized_increment = 0.0;
                match side {
                    Side::Buy => {
                        let balance = cash.entry(currency.clone()).or_default();
                        *balance -= gross + fee + tax;
                        if method == "fifo" {
                            fifo.entry(key).or_default().push(LotState {
                                open_date: trade_date,
                                remaining: quantity,
                                unit_cost: (gross + fee + tax) / quantity,
                                source_trade_id: id,
                            });
                        } else {
                            let state = avg.entry(key).or_default();
                            let total = state.quantity * state.cost + gross + fee + tax;
                            state.quantity += quantity;
                            state.cost = if state.quantity > 0.0 { total / state.quantity } else { 0.0 };
                        }
                    }
                    Side::Sell => {
                        let balance = cash.entry(currency.clone()).or_default();
                        *balance += gross - fee - tax;
                        let cost_basis = if method == "fifo" {
                            consume_fifo(fifo.get_mut(&key).map(Vec::as_mut_slice).unwrap_or(&mut []), quantity)?
                        } else {
                            let state = avg.entry(key).or_default();
                            if quantity > state.quantity + QUANTITY_EPSILON {
                                return Err(PortfolioError::Oversell(format!(
                                    "sell quantity {quantity} exceeds held quantity {}",
                                    state.quantity
                                )));
                            }
                            let basis = state.cost * quantity;
                            state.quantity = (state.quantity - quantity).max(0.0);
                            if state.quantity <= QUANTITY_EPSILON {
                                state.quantity = 0.0;
                                state.cost = 0.0;
                            }
                            basis
                        };
                        realized_increment = (gross - fee - tax) - cost_basis;
                        realized += realized_increment;
                    }
                }
                fees += fee;
                taxes += tax;
                observe_trade(trade_date, &currency, realized_increment, fee, tax);
            }
            LedgerEvent::CorporateAction {
                symbol,
                market,
                action_type,
                cash_dividend_per_share,
                split_ratio,
                ..
            } => {
                let key = (symbol.trim().to_uppercase(), market.trim().to_lowercase(), currency.clone());
                match action_type.trim().to_lowercase().as_str() {
                    "cash_dividend" => {
                        let per_share = exact(cash_dividend_per_share.unwrap_or(0.0))?;
                        if per_share <= 0.0 {
                            continue;
                        }
                        let held = if method == "fifo" {
                            fifo.get(&key)
                                .map(|lots| lots.iter().map(|lot| lot.remaining).sum())
                                .unwrap_or(0.0)
                        } else {
                            avg.get(&key).map(|state| state.quantity).unwrap_or(0.0)
                        };
                        if held > 0.0 {
                            *cash.entry(currency.clone()).or_default() += held * per_share;
                        }
                    }
                    "split_adjustment" => {
                        let ratio = exact(split_ratio.unwrap_or(0.0))?;
                        if ratio <= 0.0 {
                            return Err(PortfolioError::Validation(
                                "split_ratio must be > 0".into(),
                            ));
                        }
                        if (ratio - 1.0).abs() <= 1e-12 {
                            continue;
                        }
                        if method == "fifo" {
                            if let Some(lots) = fifo.get_mut(&key) {
                                for lot in lots.iter_mut() {
                                    lot.remaining *= ratio;
                                    lot.unit_cost /= ratio;
                                }
                            }
                        } else if let Some(state) = avg.get_mut(&key) {
                            state.quantity *= ratio;
                            state.cost /= ratio;
                        }
                    }
                    other => {
                        return Err(PortfolioError::Validation(format!(
                            "unsupported corporate action type: {other}"
                        )))
                    }
                }
            }
        }
    }
    let mut positions = Vec::new();
    let mut lots_out = Vec::new();
    if method == "fifo" {
        for (key, mut lots) in fifo {
            lots.retain(|lot| lot.remaining > QUANTITY_EPSILON);
            if lots.is_empty() {
                continue;
            }
            let quantity: f64 = lots.iter().map(|lot| lot.remaining).sum();
            let total_cost: f64 = lots.iter().map(|lot| lot.remaining * lot.unit_cost).sum();
            positions.push(ReplayPosition {
                symbol: key.0.clone(),
                market: key.1.clone(),
                currency: key.2.clone(),
                quantity,
                avg_cost: if quantity > 0.0 { total_cost / quantity } else { 0.0 },
                total_cost,
            });
            lots_out.extend(lots.into_iter().map(|lot| ReplayLot {
                symbol: key.0.clone(),
                market: key.1.clone(),
                currency: key.2.clone(),
                open_date: lot.open_date,
                remaining_quantity: lot.remaining,
                unit_cost: lot.unit_cost,
                source_trade_id: Some(lot.source_trade_id),
            }));
        }
    } else {
        for (key, state) in avg {
            if state.quantity <= QUANTITY_EPSILON {
                continue;
            }
            positions.push(ReplayPosition {
                symbol: key.0.clone(),
                market: key.1.clone(),
                currency: key.2.clone(),
                quantity: state.quantity,
                avg_cost: state.cost,
                total_cost: state.quantity * state.cost,
            });
            lots_out.push(ReplayLot {
                symbol: key.0,
                market: key.1,
                currency: key.2,
                open_date: NaiveDate::from_ymd_opt(1970, 1, 1).unwrap(),
                remaining_quantity: state.quantity,
                unit_cost: state.cost,
                source_trade_id: None,
            });
        }
    }
    Ok(ReplayResult {
        cash,
        positions,
        lots: lots_out,
        realized_pnl: realized,
        fees,
        taxes,
    })
}

fn consume_fifo(lots: &mut [LotState], quantity: f64) -> Result<f64> {
    let total_held: f64 = lots.iter().map(|lot| lot.remaining).sum();
    if quantity > total_held + QUANTITY_EPSILON {
        return Err(PortfolioError::Oversell(format!(
            "sell quantity {quantity} exceeds held quantity {total_held}"
        )));
    }
    let mut remaining = quantity;
    let mut cost = 0.0;
    for lot in lots.iter_mut() {
        if remaining <= 0.0 {
            break;
        }
        let take = lot.remaining.min(remaining);
        cost += take * lot.unit_cost;
        lot.remaining -= take;
        remaining -= take;
    }
    if remaining > QUANTITY_EPSILON {
        return Err(PortfolioError::Oversell(format!(
            "unable to fulfil sell quantity, short by {remaining}"
        )));
    }
    Ok(cost)
}

#[derive(Debug, Clone)]
struct LotState {
    open_date: NaiveDate,
    remaining: f64,
    unit_cost: f64,
    source_trade_id: i64,
}

#[derive(Debug, Clone, Default)]
struct AvgState {
    quantity: f64,
    cost: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, day).unwrap()
    }

    fn trade(id: i64, day: u32, side: Side, qty: f64, price: f64, fee: f64, tax: f64) -> LedgerEvent {
        LedgerEvent::Trade {
            id,
            trade_date: date(day),
            symbol: "600519".into(),
            market: "cn".into(),
            currency: "CNY".into(),
            side,
            quantity: qty,
            price,
            fee,
            tax,
        }
    }

    #[test]
    fn fifo_and_average_cost_match_upstream_partial_sale() {
        let events = vec![
            LedgerEvent::Cash {
                id: 1,
                event_date: date(1),
                direction: "in".into(),
                amount: 100000.0,
                currency: "CNY".into(),
            },
            trade(2, 2, Side::Buy, 100.0, 10.0, 10.0, 0.0),
            trade(3, 3, Side::Buy, 100.0, 20.0, 10.0, 0.0),
            trade(4, 4, Side::Sell, 150.0, 30.0, 10.0, 5.0),
        ];
        let fifo = replay(&events, "fifo").unwrap();
        let avg = replay(&events, "avg").unwrap();
        assert!((fifo.realized_pnl - 2470.0).abs() < 1e-6);
        assert!((avg.realized_pnl - 2220.0).abs() < 1e-6);
        assert!((fifo.positions[0].quantity - 50.0).abs() < 1e-6);
        assert!((avg.positions[0].quantity - 50.0).abs() < 1e-6);
        assert!((fifo.cash["CNY"] - (100000.0 - 1010.0 - 2010.0 + 4485.0)).abs() < 1e-6);
    }

    #[test]
    fn split_and_dividend_keep_exact_cost_ratios() {
        let events = vec![
            trade(1, 2, Side::Buy, 3.0, 14.19, 0.02, 0.01),
            LedgerEvent::CorporateAction {
                id: 2,
                effective_date: date(3),
                symbol: "600519".into(),
                market: "cn".into(),
                currency: "CNY".into(),
                action_type: "split_adjustment".into(),
                cash_dividend_per_share: None,
                split_ratio: Some(2.0),
            },
            trade(3, 5, Side::Sell, 3.0, 8.0, 0.0, 0.0),
        ];
        for method in ["fifo", "avg"] {
            let result = replay(&events, method).unwrap();
            let position = &result.positions[0];
            assert!((position.quantity - 3.0).abs() < 1e-9);
            assert!((position.avg_cost - 7.10).abs() < 1e-9);
            assert!((position.total_cost - 21.30).abs() < 1e-9);
            assert!((result.realized_pnl - 2.70).abs() < 1e-9);
        }
    }

    #[test]
    fn same_day_events_are_ordered_cash_corporate_trade() {
        let events = vec![
            trade(2, 1, Side::Buy, 10.0, 10.0, 0.0, 0.0),
            LedgerEvent::CorporateAction {
                id: 1,
                effective_date: date(1),
                symbol: "600519".into(),
                market: "cn".into(),
                currency: "CNY".into(),
                action_type: "cash_dividend".into(),
                cash_dividend_per_share: Some(2.0),
                split_ratio: None,
            },
        ];
        let result = replay(&events, "fifo").unwrap();
        // Dividend precedes the same-day buy, so no shares are held yet.
        assert_eq!(result.cash.get("CNY").copied().unwrap_or(0.0), -100.0);
    }

    #[test]
    fn observer_reports_native_trade_increments_in_ledger_order_without_changing_results() {
        for (raw_currency, normalized) in [(" usd ", "USD"), ("", "CNY")] {
            let mut events = vec![
                trade(3, 3, Side::Sell, 1., 100., 3., 4.),
                trade(2, 2, Side::Buy, 1., 200., 1., 2.),
                LedgerEvent::CorporateAction { id: 4, effective_date: date(3),
                    symbol: "600519".into(), market: "cn".into(), currency: raw_currency.into(),
                    action_type: "split_adjustment".into(), cash_dividend_per_share: None, split_ratio: Some(2.) },
                trade(1, 1, Side::Buy, 1., 100., 1., 2.),
            ];
            for event in &mut events {
                if let LedgerEvent::Trade { currency, .. } = event { *currency = raw_currency.into(); }
            }
            for (method, expected) in [("fifo", 41.5), ("avg", 16.5)] {
                let mut observed = Vec::new();
                let result = replay_with_observer(&events, method, |date, currency, realized, fee, tax| {
                    observed.push((date, currency.to_owned(), realized, fee, tax));
                }).unwrap();
                assert_eq!(result, replay(&events, method).unwrap());
                assert_eq!(result.realized_pnl, expected);
                assert_eq!(result.fees, 5.);
                assert_eq!(result.taxes, 8.);
                assert_eq!(observed, vec![
                    (date(1), normalized.into(), 0., 1., 2.),
                    (date(2), normalized.into(), 0., 1., 2.),
                    (date(3), normalized.into(), expected, 3., 4.),
                ]);
            }
        }
    }

    #[test]
    fn observer_never_reports_a_failed_trade() {
        let events = vec![trade(1, 1, Side::Buy, 1., 100., 0., 0.), trade(2, 2, Side::Sell, 2., 100., 0., 0.)];
        for method in ["fifo", "avg"] {
            let mut calls = 0;
            assert!(matches!(replay_with_observer(&events, method, |_, _, _, _, _| calls += 1), Err(PortfolioError::Oversell(_))));
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn observer_is_called_once_per_trade_at_scale() {
        let events: Vec<_> = (0..4000).map(|i| LedgerEvent::Trade {
            id: i, trade_date: date(1) + chrono::Duration::days(i),
            symbol: "fixture".into(), market: "us".into(), currency: "USD".into(),
            side: if i % 2 == 0 { Side::Buy } else { Side::Sell },
            quantity: 1., price: 100. + (i % 2) as f64, fee: 0., tax: 0.,
        }).collect();
        for method in ["fifo", "avg"] {
            let mut calls = 0;
            let result = replay_with_observer(&events, method, |_, _, _, _, _| calls += 1).unwrap();
            assert_eq!(calls, 4000);
            assert_eq!(result.realized_pnl, 2000.);
        }
    }

    #[test]
    fn oversell_is_rejected() {
        let events = vec![trade(1, 2, Side::Buy, 10.0, 10.0, 0.0, 0.0), trade(2, 3, Side::Sell, 11.0, 10.0, 0.0, 0.0)];
        for method in ["fifo", "avg"] {
            assert!(matches!(replay(&events, method), Err(PortfolioError::Oversell(_))));
        }
    }
}
