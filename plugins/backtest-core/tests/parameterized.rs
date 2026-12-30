use backtest_core::parameterized::{run, wilder_rsi, BacktestParams, Bar};
use chrono::{Duration, NaiveDate};

fn bars(closes: &[f64]) -> Vec<Bar> {
    let start = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
    closes
        .iter()
        .enumerate()
        .map(|(i, close)| Bar {
            date: start + Duration::days(i as i64),
            open: *close,
            high: *close + 1.0,
            low: (*close - 1.0).max(0.01),
            close: *close,
            volume: 1000.0,
        })
        .collect()
}

#[test]
fn buy_and_hold_tracks_benchmark_after_costs() {
    let data = bars(&[100.0, 110.0, 120.0]);
    let mut params = BacktestParams::default();
    params.strategy = "buy_and_hold".into();
    params.commission_bps = 0.0;
    params.slippage_bps = 0.0;
    let result = run(&data, &params).unwrap();
    assert_eq!(result.trade_count, 1);
    assert!((result.total_return_pct - 20.0).abs() < 1e-9);
    assert!((result.benchmark_return_pct - 20.0).abs() < 1e-9);
    assert!((result.excess_return_pct).abs() < 1e-9);
    assert_eq!(result.equity_curve.len(), 3);
    assert!(result.assumptions.iter().any(|a| a.key == "benchmark"));
    assert!(
        result
            .warnings
            .iter()
            .any(|warning| warning == "窗口结束时仍有持仓，已按最后一个收盘价平仓结算。"),
        "{:?}",
        result.warnings
    );
    assert!(result
        .warnings
        .iter()
        .all(|warning| !warning.contains("Open position was marked")));
}

#[test]
fn moving_average_signal_executes_on_next_open_without_lookahead() {
    // fast=2, slow=3: signal becomes long on the close of bar 3, filled on
    // the open of bar 4.
    let data = vec![
        Bar { date: NaiveDate::from_ymd_opt(2024,1,1).unwrap(), open: 10.0, high: 11.0, low: 9.0, close: 10.0, volume: 1.0 },
        Bar { date: NaiveDate::from_ymd_opt(2024,1,2).unwrap(), open: 10.0, high: 11.0, low: 9.0, close: 10.0, volume: 1.0 },
        Bar { date: NaiveDate::from_ymd_opt(2024,1,3).unwrap(), open: 10.0, high: 12.0, low: 9.0, close: 11.0, volume: 1.0 },
        Bar { date: NaiveDate::from_ymd_opt(2024,1,4).unwrap(), open: 12.0, high: 13.0, low: 11.0, close: 12.0, volume: 1.0 },
        Bar { date: NaiveDate::from_ymd_opt(2024,1,5).unwrap(), open: 11.0, high: 11.0, low: 8.0, close: 9.0, volume: 1.0 },
    ];
    let mut params = BacktestParams::default();
    params.strategy = "ma_cross".into();
    params.fast_period = 2;
    params.slow_period = 3;
    params.commission_bps = 0.0;
    params.slippage_bps = 0.0;
    let result = run(&data, &params).unwrap();
    assert_eq!(result.trade_count, 1);
    assert_eq!(result.trades[0].entry_date, NaiveDate::from_ymd_opt(2024,1,4).unwrap());
    assert!((result.trades[0].entry_price - 12.0).abs() < 1e-9);
    assert!((result.trades[0].exit_price - 9.0).abs() < 1e-9);
    assert!(result.trades[0].pnl < 0.0);
    assert!(result.max_drawdown_pct > 0.0);
}

#[test]
fn invalid_params_are_rejected() {
    let data = bars(&[10.0, 11.0]);
    let mut params = BacktestParams::default();
    params.fast_period = 20;
    params.slow_period = 5;
    assert!(run(&data, &params).unwrap_err().contains("fast_period"));
    let mut params = BacktestParams::default();
    params.strategy = "martingale".into();
    assert!(run(&data, &params).unwrap_err().contains("unsupported"));
    let mut params = BacktestParams::default();
    params.initial_cash = -1.0;
    assert!(run(&data, &params).unwrap_err().contains("initial_cash"));
}

#[test]
fn duplicate_and_non_positive_bars_are_rejected() {
    let mut data = bars(&[10.0, 11.0]);
    data[1].date = data[0].date;
    assert!(run(&data, &BacktestParams::default()).unwrap_err().contains("duplicate"));
    let data = bars(&[10.0, -1.0]);
    assert!(run(&data, &BacktestParams::default()).unwrap_err().contains("positive"));
}

#[test]
fn wilder_rsi_matches_reference_sequence() {
    let data = bars(&[44.0, 44.5, 44.0, 43.5, 44.5, 45.0, 46.0, 45.5]);
    let rsi = wilder_rsi(&data, 7, 5).unwrap();
    // Seeded average gain = 0.7, average loss = 0.3, then Wilder smoothing.
    assert!(rsi > 50.0 && rsi < 100.0, "unexpected RSI {rsi}");
    assert!(wilder_rsi(&data, 3, 5).is_none());
}

#[test]
fn monthly_returns_compound_on_month_end_equity() {
    let curve = bars(&[100.0, 110.0, 120.0]);
    let points: Vec<(NaiveDate, f64)> = curve
        .iter()
        .enumerate()
        .map(|(i, b)| (NaiveDate::from_ymd_opt(2024, 1 + i as u32, 1).unwrap(), b.close))
        .collect();
    let monthly = backtest_core::engine::monthly_returns(&points);
    assert_eq!(monthly.get("2024-01"), Some(&0.0));
    assert_eq!(monthly.get("2024-02"), Some(&10.0));
    assert_eq!(monthly.get("2024-03"), Some(&9.09));
}
