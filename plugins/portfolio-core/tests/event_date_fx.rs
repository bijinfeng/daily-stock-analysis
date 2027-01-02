//! F09: recognized flows use event-date FX; balances keep valuation-date FX.
use chrono::NaiveDate;
use dsa_service_storage::Database;
use portfolio_core::service::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn day(raw: &str) -> NaiveDate {
    raw.parse().unwrap()
}

fn setup() -> (PortfolioService, i64) {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let service = PortfolioService::new(db);
    let account = service
        .create_account(&AccountInput {
            name: Some("FX fixture".into()),
            base_currency: Some("CNY".into()),
            ..Default::default()
        })
        .unwrap();
    (service, account.id)
}

fn trade(
    s: &PortfolioService,
    id: i64,
    date: &str,
    side: &str,
    currency: &str,
    price: f64,
    fee: f64,
    tax: f64,
) {
    s.record_trade(
        &serde_json::from_value(json!({
            "account_id":id, "symbol":"AAPL", "market":"us", "currency":currency,
            "trade_date":date, "side":side, "quantity":1, "price":price, "fee":fee, "tax":tax
        }))
        .unwrap(),
    )
    .unwrap();
}

fn rate(s: &PortfolioService, date: &str, from: &str, to: &str, value: f64, stale: bool) {
    s.db.connection().unwrap().execute(
        "INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES (?1,?2,?3,?4,'fixture',?5,'2026-12-31T12:00:00Z')",
        rusqlite::params![from, to, date, value, stale],
    ).unwrap();
}

fn snap(s: &PortfolioService, id: i64, date: &str, method: &str) -> Value {
    serde_json::to_value(s.snapshot(Some(id), day(date), method).unwrap()).unwrap()
}

#[test]
fn recognized_flows_keep_each_event_date_for_direct_and_inverse_quotes() {
    for inverse in [false, true] {
        let (s, id) = setup();
        trade(&s, id, "2026-12-28", "buy", "USD", 100., 1., 2.);
        trade(&s, id, "2026-12-29", "sell", "USD", 120., 3., 4.);
        for (date, value) in [("2026-12-28", 7.), ("2026-12-29", 8.), ("2026-12-30", 9.)] {
            if inverse {
                rate(&s, date, "CNY", "USD", 1. / value, false);
            } else {
                rate(&s, date, "USD", "CNY", value, false);
            }
        }
        rate(&s, "2026-12-31", "USD", "CNY", 999., false);
        for method in ["fifo", "avg"] {
            let v = snap(&s, id, "2026-12-30", method);
            // Native: cost 103, net proceeds 113, realized 10. Cash 10.
            assert_eq!(v["realized_pnl"], 80., "{inverse} {method}: {v}");
            assert_eq!(v["fee_total"], 31.);
            assert_eq!(v["tax_total"], 46.);
            assert_eq!(v["total_cash"], 90.);
            assert_eq!(v["total_equity"], 90.);
            assert_eq!(v["data_quality"], "ok");
            let account = &v["accounts"][0];
            assert_eq!(account["fx_rates"][0]["date"], "2026-12-30");
            let fx = account["event_fx_rates"].as_array().unwrap();
            for date in ["2026-12-28", "2026-12-29"] {
                assert!(
                    fx.iter().any(|q| q["event_date"] == date
                        && q["date"] == date
                        && q["source"] == "fixture"),
                    "{fx:?}"
                );
            }
        }
    }
}

#[test]
fn same_day_flows_use_same_day_rate() {
    let (s, id) = setup();
    trade(&s, id, "2026-12-28", "buy", "USD", 100., 1., 2.);
    trade(&s, id, "2026-12-28", "sell", "USD", 120., 3., 4.);
    rate(&s, "2026-12-28", "USD", "CNY", 7., false);
    for method in ["fifo", "avg"] {
        let v = snap(&s, id, "2026-12-28", method);
        assert_eq!(v["realized_pnl"], 70.);
        assert_eq!(v["fee_total"], 28.);
        assert_eq!(v["tax_total"], 42.);
        assert_eq!(v["total_cash"], 70.);
    }
}

#[test]
fn missing_weekend_stale_failed_and_unsupported_event_fx_are_unknown_not_latest() {
    for case in [
        "missing",
        "friday_only",
        "stale",
        "invalid",
        "failed",
        "unsupported",
        "cross_only",
    ] {
        let (s, id) = setup();
        let currency = if case == "unsupported" { "ZZZ" } else { "USD" };
        trade(&s, id, "2026-12-26", "buy", currency, 100., 1., 2.);
        trade(&s, id, "2026-12-27", "sell", currency, 120., 3., 4.);
        // A valid Monday snapshot rate must never repair Saturday/Sunday recognition.
        rate(&s, "2026-12-28", currency, "CNY", 9., false);
        match case {
            "friday_only" => rate(&s, "2026-12-25", currency, "CNY", 7., false),
            "stale" => {
                rate(&s, "2026-12-26", currency, "CNY", 7., true);
                rate(&s, "2026-12-27", currency, "CNY", 8., true);
            }
            "invalid" => {
                rate(&s, "2026-12-26", currency, "CNY", -1., false);
                rate(&s, "2026-12-27", currency, "CNY", 0., false);
            }
            "failed" => {
                // A failed refresh may leave the previous valid observation in cache.
                rate(&s, "2026-12-25", currency, "CNY", 7., true);
            }
            "cross_only" => {
                // No graph/path policy exists: two legs must not become 1:1 or Monday FX.
                for date in ["2026-12-26", "2026-12-27"] {
                    rate(&s, date, currency, "EUR", 0.8, false);
                    rate(&s, date, "EUR", "CNY", 10., false);
                }
            }
            _ => {}
        }
        for method in ["fifo", "avg"] {
            let v = snap(&s, id, "2026-12-28", method);
            for field in ["realized_pnl", "fee_total", "tax_total"] {
                assert!(v[field].is_null(), "{case} {method} {field}: {v}");
                assert!(v["accounts"][0][field].is_null(), "{case}: {v}");
            }
            assert_eq!(v["total_cash"], 90., "balance valuation is separate");
            assert_eq!(v["total_equity"], 90.);
            assert_eq!(v["fx_stale"], true);
            assert_eq!(v["data_quality"], "incomplete");
        }
    }
}

#[test]
fn missing_buy_date_does_not_hide_known_sell_realization_or_zero_tax() {
    let (s, id) = setup();
    trade(&s, id, "2026-12-28", "buy", "USD", 100., 1., 0.);
    trade(&s, id, "2026-12-29", "sell", "USD", 120., 3., 0.);
    rate(&s, "2026-12-29", "USD", "CNY", 8., false);
    let v = snap(&s, id, "2026-12-29", "fifo");
    assert_eq!(v["realized_pnl"], 128.); // (117 - 101) * 8
    assert!(v["fee_total"].is_null());
    assert_eq!(v["tax_total"], 0.);
    assert_eq!(v["total_equity"], 128.);
}

#[test]
fn gains_and_losses_on_different_days_do_not_cancel_before_conversion() {
    let (s, id) = setup();
    trade(&s, id, "2026-12-28", "buy", "USD", 100., 0., 0.);
    trade(&s, id, "2026-12-29", "sell", "USD", 110., 0., 0.);
    trade(&s, id, "2026-12-29", "buy", "USD", 100., 0., 0.);
    trade(&s, id, "2026-12-30", "sell", "USD", 90., 0., 0.);
    rate(&s, "2026-12-29", "USD", "CNY", 7., false);
    rate(&s, "2026-12-30", "USD", "CNY", 8., false);
    for method in ["fifo", "avg"] {
        let v = snap(&s, id, "2026-12-30", method);
        assert_eq!(v["realized_pnl"], -10.); // 10*7 - 10*8, not zero
        assert_eq!(v["total_equity"], 0.);
        assert_eq!(v["data_quality"], "ok");
    }
}

#[test]
fn dividend_split_and_history_keep_balance_valuation_and_do_not_write_current_snapshot() {
    let (s, id) = setup();
    trade(&s, id, "2026-12-28", "buy", "USD", 100., 1., 0.);
    for (kind, dividend, split) in [
        ("cash_dividend", Some(5.), None),
        ("split_adjustment", None, Some(2.)),
    ] {
        s.record_corporate_action(&CorporateActionInput {
            account_id: id,
            symbol: "AAPL".into(),
            effective_date: day("2026-12-29"),
            action_type: kind.into(),
            market: Some("us".into()),
            currency: Some("USD".into()),
            cash_dividend_per_share: dividend,
            split_ratio: split,
            note: None,
        })
        .unwrap();
    }
    trade(&s, id, "2026-12-30", "sell", "USD", 60., 1., 0.);
    for (date, value) in [("2026-12-28", 7.), ("2026-12-29", 8.), ("2026-12-30", 9.)] {
        rate(&s, date, "USD", "CNY", value, false);
    }
    s.db.connection().unwrap().execute("INSERT INTO stock_daily(code,date,close,data_source) VALUES ('AAPL','2026-12-30',60,'fixture')", []).unwrap();
    for method in ["fifo", "avg"] {
        let before = snap(&s, id, "2026-12-30", method);
        // cash -101 +5 +59 = -37; remaining stock 60. Equity 23*9=207.
        assert_eq!(before["total_equity"], 207.);
        assert_eq!(before["realized_pnl"], 76.5); // (59 - 50.5) *9
        assert_eq!(before["fee_total"], 16.); // 1*7 +1*9
        assert_eq!(before["accounts"][0]["positions"][0]["quantity"], 1.);
        let quotes = std::collections::BTreeMap::from([(
            "AAPL".to_owned(),
            QuotePrice {
                price: 70.,
                source: "live fixture".into(),
                as_of: "2026-12-30T12:00:00Z".into(),
            },
        )]);
        let live_before = serde_json::to_value(
            s.snapshot_with_quotes(Some(id), day("2026-12-30"), method, &quotes)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(live_before["total_equity"], 297.);
        let conn = s.db.connection().unwrap();
        let changes: i64 = conn
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        drop(conn);
        let history = s
            .equity_history(Some(id), day("2026-12-30"), method)
            .unwrap();
        assert_eq!(history.points[179].total_equity, Some(207.));
        assert_eq!(history.points[178].total_equity, None); // No historical close; not today's price.
        assert_eq!(snap(&s, id, "2026-12-30", method), before);
        assert_eq!(
            serde_json::to_value(
                s.snapshot_with_quotes(Some(id), day("2026-12-30"), method, &quotes)
                    .unwrap()
            )
            .unwrap(),
            live_before
        );
        let conn = s.db.connection().unwrap();
        assert_eq!(
            conn.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            changes
        );
    }
}

#[test]
fn partial_sale_keeps_cost_method_while_recognizing_foreign_flows() {
    let (s, id) = setup();
    trade(&s, id, "2026-12-28", "buy", "USD", 100., 1., 0.);
    trade(&s, id, "2026-12-29", "buy", "USD", 200., 1., 0.);
    trade(&s, id, "2026-12-30", "sell", "USD", 300., 1., 0.);
    for (date, value) in [("2026-12-28", 7.), ("2026-12-29", 8.), ("2026-12-30", 9.)] {
        rate(&s, date, "USD", "CNY", value, false);
    }
    s.db.connection().unwrap().execute("INSERT INTO stock_daily(code,date,close,data_source) VALUES ('AAPL','2026-12-30',300,'fixture')", []).unwrap();
    for (method, realized) in [("fifo", 1782.), ("avg", 1332.)] {
        let v = snap(&s, id, "2026-12-30", method);
        // FIFO basis 101; AVG basis 151. Both net proceeds 299, FX 9.
        assert_eq!(v["realized_pnl"], realized);
        assert_eq!(v["fee_total"], 24.);
        assert_eq!(v["total_equity"], 2673.);
    }
}

#[test]
fn base_currency_flows_and_zero_foreign_flows_do_not_require_fx() {
    for currency in ["CNY", "USD"] {
        let (s, id) = setup();
        let (sell, fee, tax, expected) = if currency == "CNY" {
            (120., 1., 2., 14.)
        } else {
            (100., 0., 0., 0.)
        };
        trade(&s, id, "2026-12-28", "buy", currency, 100., fee, tax);
        trade(&s, id, "2026-12-29", "sell", currency, sell, fee, tax);
        for method in ["fifo", "avg"] {
            let v = snap(&s, id, "2026-12-30", method);
            assert_eq!(v["realized_pnl"], expected);
            assert_eq!(v["fee_total"], fee * 2.);
            assert_eq!(v["tax_total"], tax * 2.);
            assert_eq!(v["total_equity"], expected);
            assert_eq!(v["fx_stale"], false);
            assert_eq!(v["data_quality"], "ok");
            assert_eq!(v["accounts"][0]["event_fx_rates"], json!([]));
        }
    }
}

#[test]
fn closed_zero_cash_account_still_exposes_recognition_pairs_to_fx_refresh() {
    let (s, id) = setup();
    trade(&s, id, "2026-12-28", "buy", "USD", 100., 0., 0.);
    trade(&s, id, "2026-12-29", "sell", "USD", 110., 10., 0.);
    let v = snap(&s, id, "2026-12-29", "fifo");
    assert!(v["fee_total"].is_null());
    assert_eq!(v["total_equity"], 0.);
    let pairs = v["accounts"][0]["fx_rates"].as_array().unwrap();
    assert!(
        pairs
            .iter()
            .any(|q| q["from_currency"] == "USD" && q["to_currency"] == "CNY"),
        "{v}"
    );
    rate(&s, "2026-12-29", "USD", "CNY", 7., false);
    let known = snap(&s, id, "2026-12-30", "fifo");
    assert_eq!(known["fee_total"], 70.);
    assert_eq!(known["data_quality"], "ok");
    assert_eq!(known["fx_stale"], false);
}

#[test]
fn unavailable_recognition_fx_does_not_suppress_known_balance_risk() {
    let (s, id) = setup();
    s.record_cash(&CashInput {
        account_id: id,
        event_date: day("2026-01-01"),
        direction: "in".into(),
        amount: 10000.,
        currency: Some("CNY".into()),
        note: None,
        source_uid: None,
    })
    .unwrap();
    trade(&s, id, "2026-01-01", "buy", "USD", 100., 1., 0.);
    let conn = s.db.connection().unwrap();
    conn.execute_batch("WITH RECURSIVE days(d) AS (VALUES('2026-07-04') UNION ALL SELECT date(d,'+1 day') FROM days WHERE d<'2026-12-30') INSERT INTO stock_daily(code,date,close,data_source) SELECT 'AAPL',d,100,'fixture' FROM days;
        WITH RECURSIVE days(d) AS (VALUES('2026-07-04') UNION ALL SELECT date(d,'+1 day') FROM days WHERE d<'2026-12-30') INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale) SELECT 'USD','CNY',d,7,'fixture',0 FROM days;").unwrap();
    drop(conn);
    let v = snap(&s, id, "2026-12-30", "fifo");
    assert!(v["fee_total"].is_null());
    assert_eq!(v["total_equity"], 9993.);
    let risk = s
        .risk_report(Some(id), day("2026-12-30"), "fifo", 35., 15., 10., 0.8)
        .unwrap();
    assert_eq!(risk.concentration["items"][0]["pct"], 100.);
    assert_eq!(risk.drawdown["max_drawdown_pct"], 0.);
}

#[test]
fn same_day_two_foreign_currencies_keep_independent_event_inputs() {
    let (s, id) = setup();
    for currency in ["USD", "EUR"] {
        trade(&s, id, "2026-12-28", "buy", currency, 100., 1., 0.);
        trade(&s, id, "2026-12-29", "sell", currency, 120., 3., 0.);
    }
    rate(&s, "2026-12-28", "USD", "CNY", 7., false);
    rate(&s, "2026-12-29", "USD", "CNY", 8., false);
    rate(&s, "2026-12-29", "EUR", "CNY", 10., false);
    rate(&s, "2026-12-30", "USD", "CNY", 9., false);
    rate(&s, "2026-12-30", "EUR", "CNY", 11., false);
    for method in ["fifo", "avg"] {
        let v = snap(&s, id, "2026-12-30", method);
        assert_eq!(v["realized_pnl"], 288.); // 16*8 + 16*10
        assert!(v["fee_total"].is_null()); // Only the EUR purchase fee lacks FX.
        assert_eq!(v["total_equity"], 320.); // 16*9 + 16*11
        let inputs = v["accounts"][0]["event_fx_rates"].as_array().unwrap();
        assert!(inputs.iter().any(|q| q["event_date"] == "2026-12-28"
            && q["from_currency"] == "USD"
            && q["rate"] == 7.));
        assert!(inputs.iter().any(|q| q["event_date"] == "2026-12-28"
            && q["from_currency"] == "EUR"
            && q["rate"].is_null()));
        assert!(inputs.iter().any(|q| q["event_date"] == "2026-12-29"
            && q["from_currency"] == "USD"
            && q["rate"] == 8.));
    }
}

#[test]
fn shared_history_fx_index_never_leaks_later_rates_into_earlier_points() {
    let (s, id) = setup();
    s.record_cash(&CashInput {
        account_id: id,
        event_date: day("2026-12-28"),
        direction: "in".into(),
        amount: 10.,
        currency: Some("USD".into()),
        note: None,
        source_uid: None,
    })
    .unwrap();
    rate(&s, "2026-12-30", "USD", "CNY", 7., false);
    rate(&s, "2026-12-31", "USD", "CNY", 999., false);
    let history = s
        .equity_history(Some(id), day("2026-12-30"), "fifo")
        .unwrap();
    assert_eq!(history.points[177].total_equity, None);
    assert_eq!(history.points[178].total_equity, None);
    assert_eq!(history.points[179].total_equity, Some(70.));
}
