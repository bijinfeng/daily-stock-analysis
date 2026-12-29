//! Strategy-agnostic daily-bar backtester for the rewritten UI.
//!
//! The upstream project evaluates archived AI advice after the fact. The
//! rewrite also needs a conventional parameter run with fills, an equity
//! curve, drawdown, monthly returns and an explicit benchmark/assumption
//! block. This module deliberately has no indicator/strategy dependency: a
//! strategy is a small trait and the core only executes signals.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::engine::py_round;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub date: NaiveDate,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BacktestParams {
    /// `ma_cross`, `buy_and_hold`, or `rsi_reversion`.
    pub strategy: String,
    pub fast_period: usize,
    pub slow_period: usize,
    pub rsi_period: usize,
    pub rsi_buy_below: f64,
    pub rsi_sell_above: f64,
    pub initial_cash: f64,
    pub commission_bps: f64,
    pub slippage_bps: f64,
    pub position_pct: f64,
    pub risk_free_rate_pct: f64,
    pub symbol: String,
}

impl Default for BacktestParams {
    fn default() -> Self {
        Self {
            strategy: "ma_cross".into(),
            fast_period: 5,
            slow_period: 20,
            rsi_period: 14,
            rsi_buy_below: 30.0,
            rsi_sell_above: 70.0,
            initial_cash: 100_000.0,
            commission_bps: 3.0,
            slippage_bps: 2.0,
            position_pct: 1.0,
            risk_free_rate_pct: 2.0,
            symbol: "".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trade {
    pub entry_date: NaiveDate,
    pub exit_date: NaiveDate,
    pub entry_price: f64,
    pub exit_price: f64,
    pub quantity: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub holding_days: i64,
    pub exit_reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EquityPoint {
    pub date: NaiveDate,
    pub equity: f64,
    pub benchmark: f64,
    pub drawdown_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assumption {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParameterizedResult {
    pub symbol: String,
    pub strategy: String,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub params: BacktestParams,
    pub initial_cash: f64,
    pub final_equity: f64,
    pub total_return_pct: f64,
    pub annualized_return_pct: f64,
    pub benchmark_return_pct: f64,
    pub excess_return_pct: f64,
    pub max_drawdown_pct: f64,
    pub sharpe_ratio: Option<f64>,
    pub sortino_ratio: Option<f64>,
    pub calmar_ratio: Option<f64>,
    pub volatility_pct: f64,
    pub win_rate_pct: Option<f64>,
    pub profit_factor: Option<f64>,
    pub trade_count: usize,
    pub trades: Vec<Trade>,
    pub equity_curve: Vec<EquityPoint>,
    pub monthly_returns: std::collections::BTreeMap<String, f64>,
    pub assumptions: Vec<Assumption>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Long,
    Flat,
}

pub trait Strategy {
    fn signal(&self, bars: &[Bar], index: usize, holding: bool) -> Signal;
}

pub struct MovingAverageCross {
    pub fast: usize,
    pub slow: usize,
}

impl Strategy for MovingAverageCross {
    fn signal(&self, bars: &[Bar], index: usize, holding: bool) -> Signal {
        let fast = sma(bars, index, self.fast);
        let slow = sma(bars, index, self.slow);
        let _ = holding;
        match (fast, slow) {
            (Some(f), Some(s)) if f > s => Signal::Long,
            (Some(_), Some(_)) => Signal::Flat,
            _ => Signal::Flat,
        }
    }
}

pub struct BuyAndHold;

impl Strategy for BuyAndHold {
    fn signal(&self, _bars: &[Bar], index: usize, holding: bool) -> Signal {
        let _ = (index, holding);
        Signal::Long
    }
}

pub struct RsiReversion {
    pub period: usize,
    pub buy_below: f64,
    pub sell_above: f64,
}

impl Strategy for RsiReversion {
    fn signal(&self, bars: &[Bar], index: usize, holding: bool) -> Signal {
        let Some(rsi) = wilder_rsi(bars, index, self.period) else {
            return Signal::Flat;
        };
        if holding {
            if rsi > self.sell_above {
                Signal::Flat
            } else {
                Signal::Long
            }
        } else if rsi < self.buy_below {
            Signal::Long
        } else {
            Signal::Flat
        }
    }
}

pub fn sma(bars: &[Bar], index: usize, window: usize) -> Option<f64> {
    if window == 0 || index + 1 < window {
        return None;
    }
    let sum: f64 = bars[index + 1 - window..=index]
        .iter()
        .map(|b| b.close)
        .sum();
    Some(sum / window as f64)
}

/// Wilder RSI shared with alert-core through the same formula as upstream.
pub fn wilder_rsi(bars: &[Bar], index: usize, period: usize) -> Option<f64> {
    if period == 0 || index < period {
        return None;
    }
    let mut gains = 0.0;
    let mut losses = 0.0;
    // Wilder seeds with the simple average of the first `period` changes,
    // then smooths every subsequent change exponentially.
    for i in 1..=period {
        let delta = bars[i].close - bars[i - 1].close;
        if delta > 0.0 {
            gains += delta;
        } else {
            losses -= delta;
        }
    }
    let mut avg_gain = gains / period as f64;
    let mut avg_loss = losses / period as f64;
    for i in period + 1..=index {
        let delta = bars[i].close - bars[i - 1].close;
        let gain = delta.max(0.0);
        let loss = (-delta).max(0.0);
        avg_gain = (avg_gain * (period as f64 - 1.0) + gain) / period as f64;
        avg_loss = (avg_loss * (period as f64 - 1.0) + loss) / period as f64;
    }
    Some(rsi_value(avg_gain, avg_loss))
}

fn rsi_value(avg_gain: f64, avg_loss: f64) -> f64 {
    if avg_loss == 0.0 {
        if avg_gain == 0.0 {
            50.0
        } else {
            100.0
        }
    } else {
        100.0 - 100.0 / (1.0 + avg_gain / avg_loss)
    }
}

pub fn validate_params(params: &BacktestParams) -> Result<(), String> {
    if !matches!(params.strategy.as_str(), "ma_cross" | "buy_and_hold" | "rsi_reversion") {
        return Err(format!("unsupported strategy '{}'", params.strategy));
    }
    if params.fast_period == 0 || params.slow_period == 0 || params.fast_period >= params.slow_period {
        return Err("fast_period must be positive and less than slow_period".into());
    }
    if params.rsi_period < 2 {
        return Err("rsi_period must be at least 2".into());
    }
    if !(0.0..=100.0).contains(&params.rsi_buy_below) || !(0.0..=100.0).contains(&params.rsi_sell_above) {
        return Err("RSI thresholds must be between 0 and 100".into());
    }
    if params.rsi_buy_below >= params.rsi_sell_above {
        return Err("rsi_buy_below must be less than rsi_sell_above".into());
    }
    if !params.initial_cash.is_finite() || params.initial_cash <= 0.0 {
        return Err("initial_cash must be positive".into());
    }
    if !(0.0..=1.0).contains(&params.position_pct) || params.position_pct == 0.0 {
        return Err("position_pct must be in (0, 1]".into());
    }
    if !params.commission_bps.is_finite() || params.commission_bps < 0.0 || params.commission_bps > 1000.0 {
        return Err("commission_bps must be between 0 and 1000".into());
    }
    if !params.slippage_bps.is_finite() || params.slippage_bps < 0.0 || params.slippage_bps > 1000.0 {
        return Err("slippage_bps must be between 0 and 1000".into());
    }
    Ok(())
}

pub fn run(bars: &[Bar], params: &BacktestParams) -> Result<ParameterizedResult, String> {
    validate_params(params)?;
    if bars.len() < 2 {
        return Err("at least two daily bars are required".into());
    }
    let mut sorted = bars.to_vec();
    sorted.sort_by_key(|b| b.date);
    if sorted
        .windows(2)
        .any(|w| w[0].date >= w[1].date)
    {
        return Err("duplicate trading dates are not allowed".into());
    }
    if sorted.iter().any(|b| {
        !b.open.is_finite()
            || !b.high.is_finite()
            || !b.low.is_finite()
            || !b.close.is_finite()
            || b.close <= 0.0
            || b.open <= 0.0
    }) {
        return Err("prices must be finite and positive".into());
    }
    let strategy: Box<dyn Strategy> = match params.strategy.as_str() {
        "ma_cross" => Box::new(MovingAverageCross {
            fast: params.fast_period,
            slow: params.slow_period,
        }),
        "rsi_reversion" => Box::new(RsiReversion {
            period: params.rsi_period,
            buy_below: params.rsi_buy_below,
            sell_above: params.rsi_sell_above,
        }),
        _ => Box::new(BuyAndHold),
    };
    let commission = params.commission_bps / 10_000.0;
    let slippage = params.slippage_bps / 10_000.0;
    let mut cash = params.initial_cash;
    let mut quantity = 0.0f64;
    let mut entry: Option<(NaiveDate, f64, f64)> = None;
    let mut trades = Vec::new();
    let mut curve = Vec::new();
    let mut peak = params.initial_cash;
    let first_close = sorted[0].close;
    let mut warnings = Vec::new();

    for (index, bar) in sorted.iter().enumerate() {
        let holding = quantity > 0.0;
        // Signals are evaluated on the close of bar N and filled at the next
        // open. This removes the most common close-price look-ahead bias.
        if index == 0 && params.strategy == "buy_and_hold" {
            let fill = bar.open * (1.0 + slippage);
            let budget = cash * params.position_pct;
            let qty = budget / (fill * (1.0 + commission));
            if qty > 0.0 {
                let cost = qty * fill;
                let fee = cost * commission;
                cash -= cost + fee;
                quantity = qty;
                entry = Some((bar.date, fill, cost + fee));
            }
        } else if index > 0 {
            let previous = &sorted[index - 1];
            let signal = strategy.signal(&sorted, index - 1, holding);
            match signal {
                Signal::Long if !holding => {
                    let fill = bar.open * (1.0 + slippage);
                    let budget = cash * params.position_pct;
                    let qty = budget / (fill * (1.0 + commission));
                    if qty > 0.0 {
                        let cost = qty * fill;
                        let fee = cost * commission;
                        cash -= cost + fee;
                        quantity = qty;
                        entry = Some((bar.date, fill, cost + fee));
                    }
                    let _ = previous;
                }
                Signal::Flat if holding => {
                    let fill = bar.open * (1.0 - slippage);
                    let proceeds = quantity * fill;
                    let fee = proceeds * commission;
                    cash += proceeds - fee;
                    if let Some((entry_date, entry_price, cost)) = entry.take() {
                        let pnl = proceeds - fee - cost;
                        trades.push(Trade {
                            entry_date,
                            exit_date: bar.date,
                            entry_price: entry_price,
                            exit_price: fill,
                            quantity,
                            pnl,
                            return_pct: pnl / cost * 100.0,
                            holding_days: (bar.date - entry_date).num_days(),
                            exit_reason: "signal".into(),
                        });
                    }
                    quantity = 0.0;
                }
                _ => {}
            }
        }
        let equity = cash + quantity * bar.close;
        peak = peak.max(equity);
        curve.push(EquityPoint {
            date: bar.date,
            equity,
            benchmark: params.initial_cash * bar.close / first_close,
            drawdown_pct: if peak > 0.0 {
                (1.0 - equity / peak) * 100.0
            } else {
                0.0
            },
        });
    }
    if let Some((entry_date, entry_price, cost)) = entry.take() {
        let last = sorted.last().unwrap();
        let fill = last.close * (1.0 - slippage);
        let proceeds = quantity * fill;
        let fee = proceeds * commission;
        let pnl = proceeds - fee - cost;
        trades.push(Trade {
            entry_date,
            exit_date: last.date,
            entry_price,
            exit_price: fill,
            quantity,
            pnl,
            return_pct: pnl / cost * 100.0,
            holding_days: (last.date - entry_date).num_days(),
            exit_reason: "window_end".into(),
        });
        warnings.push("Open position was marked to the final close at window end.".into());
    }

    let final_equity = curve.last().map(|p| p.equity).unwrap_or(params.initial_cash);
    let total_return_pct = (final_equity / params.initial_cash - 1.0) * 100.0;
    let days = (sorted.last().unwrap().date - sorted[0].date).num_days().max(1) as f64;
    let years = days / 365.25;
    let annualized_return_pct = if final_equity > 0.0 && years > 0.0 {
        ((final_equity / params.initial_cash).powf(1.0 / years) - 1.0) * 100.0
    } else {
        -100.0
    };
    let benchmark_return_pct = (sorted.last().unwrap().close / first_close - 1.0) * 100.0;
    let max_drawdown_pct = curve.iter().map(|p| p.drawdown_pct).fold(0.0, f64::max);
    let daily_returns: Vec<f64> = curve
        .windows(2)
        .map(|w| w[1].equity / w[0].equity - 1.0)
        .collect();
    let rf_daily = params.risk_free_rate_pct / 100.0 / 252.0;
    let mean = daily_returns.iter().sum::<f64>() / daily_returns.len().max(1) as f64;
    let variance = if daily_returns.len() >= 2 {
        daily_returns
            .iter()
            .map(|r| (r - mean).powi(2))
            .sum::<f64>()
            / (daily_returns.len() - 1) as f64
    } else {
        0.0
    };
    let stddev = variance.sqrt();
    let sharpe_ratio = (stddev > 1e-12).then(|| py_round((mean - rf_daily) / stddev * 252f64.sqrt(), 2));
    let downside = (daily_returns.iter().map(|r| (r - rf_daily).min(0.0).powi(2)).sum::<f64>()
        / daily_returns.len().max(1) as f64)
        .sqrt();
    let sortino_ratio = (downside > 1e-12).then(|| py_round((mean - rf_daily) / downside * 252f64.sqrt(), 2));
    let calmar_ratio = (max_drawdown_pct > 1e-9).then(|| py_round(annualized_return_pct / max_drawdown_pct, 2));
    let volatility_pct = stddev * 252f64.sqrt() * 100.0;
    let wins: Vec<&Trade> = trades.iter().filter(|t| t.pnl > 0.0).collect();
    let losses: Vec<&Trade> = trades.iter().filter(|t| t.pnl < 0.0).collect();
    let win_rate_pct = (!trades.is_empty())
        .then(|| py_round(wins.len() as f64 / trades.len() as f64 * 100.0, 2));
    let gross_profit: f64 = wins.iter().map(|t| t.pnl).sum();
    let gross_loss: f64 = losses.iter().map(|t| t.pnl.abs()).sum();
    let profit_factor = (gross_loss > 1e-9).then(|| py_round(gross_profit / gross_loss, 2));
    let monthly_returns = crate::engine::monthly_returns(
        &curve.iter().map(|p| (p.date, p.equity)).collect::<Vec<_>>(),
    );
    let assumptions = vec![
        Assumption { key: "execution".into(), value: "next_open".into() },
        Assumption { key: "commission_bps".into(), value: format!("{:.2}", params.commission_bps) },
        Assumption { key: "slippage_bps".into(), value: format!("{:.2}", params.slippage_bps) },
        Assumption { key: "position_pct".into(), value: format!("{:.2}", params.position_pct) },
        Assumption { key: "benchmark".into(), value: "buy_and_hold_same_symbol".into() },
        Assumption { key: "corporate_actions".into(), value: "adjusted_or_unadjusted_eod_as_supplied".into() },
    ];
    Ok(ParameterizedResult {
        symbol: params.symbol.clone(),
        strategy: params.strategy.clone(),
        start_date: Some(sorted[0].date),
        end_date: Some(sorted.last().unwrap().date),
        params: params.clone(),
        initial_cash: params.initial_cash,
        final_equity: py_round(final_equity, 2),
        total_return_pct: py_round(total_return_pct, 2),
        annualized_return_pct: py_round(annualized_return_pct, 2),
        benchmark_return_pct: py_round(benchmark_return_pct, 2),
        excess_return_pct: py_round(total_return_pct - benchmark_return_pct, 2),
        max_drawdown_pct: py_round(max_drawdown_pct, 2),
        sharpe_ratio,
        sortino_ratio,
        calmar_ratio,
        volatility_pct: py_round(volatility_pct, 2),
        win_rate_pct,
        profit_factor,
        trade_count: trades.len(),
        trades,
        equity_curve: curve,
        monthly_returns,
        assumptions,
        warnings,
    })
}
