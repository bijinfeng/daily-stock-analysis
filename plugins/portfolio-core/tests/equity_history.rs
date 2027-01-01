use chrono::NaiveDate;
use dsa_service_storage::Database;
use portfolio_core::service::*;
use serde_json::{Value, json};
use std::sync::Arc;
fn date(s: &str) -> NaiveDate {
    s.parse().unwrap()
}
fn setup(base: &str) -> (PortfolioService, i64) {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let s = PortfolioService::new(db);
    let a = s
        .create_account(&AccountInput {
            name: Some("Test".into()),
            base_currency: Some(base.into()),
            ..Default::default()
        })
        .unwrap();
    (s, a.id)
}
fn cash(
    s: &PortfolioService,
    id: i64,
    day: &str,
    amount: f64,
    currency: &str,
    direction: &str,
) -> i64 {
    s.record_cash(&CashInput {
        account_id: id,
        event_date: date(day),
        direction: direction.into(),
        amount,
        currency: Some(currency.into()),
        note: None,
        source_uid: None,
    })
    .unwrap()
}
fn snapshot(s: &PortfolioService, id: Option<i64>) -> Value {
    serde_json::to_value(s.snapshot(id, date("2026-12-31"), "fifo").unwrap()).unwrap()
}
fn risk(s: &PortfolioService, id: Option<i64>) -> Value {
    serde_json::to_value(
        s.risk_report(id, date("2026-12-31"), "fifo", 35., 15., 10., 0.8)
            .unwrap(),
    )
    .unwrap()
}
#[test]
fn freshest_inverse_rate_wins_over_old_direct_cache_and_future_fx_is_excluded() {
    let (s, id) = setup("CNY");
    cash(&s, id, "2026-01-01", 100., "USD", "in");
    s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale) VALUES ('USD','CNY','2026-12-29',7,'old',1),('CNY','USD','2026-12-31',0.125,'fresh',0),('USD','CNY','2027-01-01',999,'future',0)",[]).unwrap();
    let v = snapshot(&s, Some(id));
    assert_eq!(v["total_equity"], 800.);
    assert_eq!(v["data_quality"], "ok");
    assert_eq!(v["accounts"][0]["fx_rates"][0]["source"], "fresh");
}
#[test]
fn negative_equity_before_two_positive_dates_is_not_comparable() {
    let (s, id) = setup("CNY");
    cash(&s, id, "2026-12-29", 100., "CNY", "out");
    cash(&s, id, "2026-12-30", 200., "CNY", "in");
    assert!(risk(&s, Some(id))["drawdown"]["max_drawdown_pct"].is_null());
}
#[test]
fn foreign_cash_missing_fx_is_not_one_to_one() {
    let (s, id) = setup("CNY");
    cash(&s, id, "2026-01-01", 100., "USD", "in");
    let v = snapshot(&s, Some(id));
    assert!(v["total_equity"].is_null(), "{v}");
    assert_eq!(v["data_quality"], "incomplete");
    assert_eq!(v["fx_stale"], true);
}
#[test]
fn single_usd_base_and_mixed_bases_are_not_cny_totals() {
    let (s, id) = setup("USD");
    cash(&s, id, "2026-01-01", 100., "USD", "in");
    assert_eq!(snapshot(&s, None)["currency"], "USD");
    let a = s
        .create_account(&AccountInput {
            name: Some("Other".into()),
            ..Default::default()
        })
        .unwrap();
    cash(&s, a.id, "2026-01-01", 200., "CNY", "in");
    let v = snapshot(&s, None);
    assert_eq!(v["currency"], "MIXED");
    assert!(v["total_equity"].is_null());
    let r = risk(&s, None);
    assert!(r["drawdown"]["max_drawdown_pct"].is_null());
    assert!(r["concentration"]["total_market_value"].is_null());
}
#[test]
fn stale_inverse_fx_keeps_real_metadata() {
    let (s, id) = setup("CNY");
    cash(&s, id, "2026-01-01", 100., "USD", "in");
    s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES ('CNY','USD','2026-12-29',0.125,'fixture',1,'original')",[]).unwrap();
    let v = snapshot(&s, Some(id));
    assert_eq!(v["total_equity"], 800.);
    assert_eq!(v["fx_stale"], true);
    let fx = &v["accounts"][0]["fx_rates"][0];
    assert_eq!(fx["date"], "2026-12-29");
    assert_eq!(fx["source"], "fixture");
    assert_eq!(fx["updated_at"], "original");
    assert_eq!(fx["inverse"], true);
    assert_eq!(fx["quoted_from_currency"], "CNY");
    assert_eq!(fx["quoted_to_currency"], "USD");
    assert_eq!(fx["quoted_rate"], 0.125);
    assert!(risk(&s, Some(id))["drawdown"]["max_drawdown_pct"].is_null());
}
#[test]
fn drawdown_is_25_percent_of_positive_running_peak_equity() {
    let (s, id) = setup("CNY");
    cash(&s, id, "2026-12-29", 1000., "CNY", "in");
    cash(&s, id, "2026-12-30", 200., "CNY", "in");
    cash(&s, id, "2026-12-31", 300., "CNY", "out");
    let r = risk(&s, Some(id));
    assert_eq!(r["drawdown"]["max_drawdown_pct"], 25.);
    assert_eq!(r["drawdown"]["denominator"], "positive_running_peak_equity");
    assert!(
        r["drawdown"]["limitations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x.as_str().unwrap().contains("cash flows"))
    );
}
#[test]
fn empty_zero_negative_and_one_positive_observation_have_no_drawdown() {
    let (s, id) = setup("CNY");
    assert!(risk(&s, Some(id))["drawdown"]["max_drawdown_pct"].is_null());
    cash(&s, id, "2026-12-30", 100., "CNY", "out");
    assert!(risk(&s, Some(id))["drawdown"]["max_drawdown_pct"].is_null());
    cash(&s, id, "2026-12-31", 200., "CNY", "in");
    assert!(risk(&s, Some(id))["drawdown"]["max_drawdown_pct"].is_null());
}
#[test]
fn price_driven_equity_1000_1200_900_draws_down_25_percent_for_both_cost_methods() {
    let (s, id) = setup("USD");
    cash(&s, id, "2026-12-29", 1000., "USD", "in");
    s.record_trade(&serde_json::from_value(json!({"account_id":id,"symbol":"AAPL","trade_date":"2026-12-29","side":"buy","quantity":10,"price":100,"currency":"USD","market":"us"})).unwrap()).unwrap();
    s.db.connection().unwrap().execute("INSERT INTO stock_daily(code,date,close,data_source) VALUES ('AAPL','2026-12-29',100,'fixture'),('AAPL','2026-12-30',120,'fixture'),('AAPL','2026-12-31',90,'fixture')",[]).unwrap();
    for method in ["fifo", "avg"] {
        let h = s
            .equity_history(Some(id), date("2026-12-31"), method)
            .unwrap();
        assert_eq!(h.points.len(), 180);
        assert_eq!(h.points[177].total_equity, Some(1000.));
        assert_eq!(h.points[178].total_equity, Some(1200.));
        assert_eq!(h.points[179].total_equity, Some(900.));
        let r = s
            .risk_report(Some(id), date("2026-12-31"), method, 35., 15., 10., 0.8)
            .unwrap();
        assert_eq!(r.drawdown["max_drawdown_pct"], 25.);
    }
}
#[test]
fn zero_foreign_cash_requires_no_rate_and_backdated_cash_deletion_replays() {
    let (s, id) = setup("USD");
    let event = cash(&s, id, "2026-01-01", 100., "EUR", "in");
    cash(&s, id, "2026-01-01", 100., "EUR", "out");
    let v = snapshot(&s, Some(id));
    assert_eq!(v["total_equity"], 0.);
    assert_eq!(v["data_quality"], "ok");
    assert_eq!(v["fx_stale"], false);
    assert_eq!(v["accounts"][0]["fx_rates"], json!([]));
    s.delete_cash(event).unwrap();
    let h = s
        .equity_history(Some(id), date("2026-12-31"), "fifo")
        .unwrap();
    assert_eq!(h.points[0].total_equity, None);
}
#[test]
fn dated_old_unflagged_fx_is_stale_and_invalid_cached_rate_is_not_used() {
    let (s, id) = setup("CNY");
    cash(&s, id, "2026-01-01", 100., "USD", "in");
    s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source) VALUES ('USD','CNY','2026-12-30',7,'old'),('USD','CNY','2026-12-31',-1,'invalid')",[]).unwrap();
    let v = snapshot(&s, Some(id));
    assert_eq!(v["total_equity"], 700.);
    assert_eq!(v["fx_stale"], true);
    assert_eq!(v["data_quality"], "stale");
    assert_eq!(v["accounts"][0]["fx_rates"][0]["date"], "2026-12-30");
}
#[test]
fn same_usd_base_aggregates_and_deactivation_changes_current_history_scope() {
    let (s, id) = setup("USD");
    cash(&s, id, "2026-01-01", 100., "USD", "in");
    let second = s
        .create_account(&AccountInput {
            name: Some("Second".into()),
            base_currency: Some("USD".into()),
            ..Default::default()
        })
        .unwrap();
    cash(&s, second.id, "2026-01-01", 200., "USD", "in");
    let h = s.equity_history(None, date("2026-12-31"), "fifo").unwrap();
    assert_eq!(h.points[0].total_equity, Some(300.));
    assert_eq!(h.points[0].currency, "USD");
    assert_eq!(h.points[0].accounts.len(), 2);
    s.deactivate_account(second.id).unwrap();
    let h = s.equity_history(None, date("2026-12-31"), "fifo").unwrap();
    assert_eq!(h.points[0].total_equity, Some(100.));
    assert_eq!(h.points[0].accounts.len(), 1);
    assert!(
        s.equity_history(Some(second.id), date("2026-12-31"), "fifo")
            .is_err()
    );
}
#[test]
fn exchange_qualified_history_matches_bare_trades_without_future_prices() {
    for (symbol, market, currency, cached) in [
        ("600519", "cn", "CNY", "600519.SH"),
        ("000001", "cn", "CNY", "000001.SZ"),
        ("920748", "cn", "CNY", "920748.BJ"),
        ("00700", "hk", "HKD", "HK00700"),
        ("BRK.B", "us", "USD", "BRK.B"),
    ] {
        let (s, id) = setup(currency);
        s.record_trade(&serde_json::from_value(json!({"account_id":id,"symbol":symbol,"trade_date":"2026-12-29","side":"buy","quantity":1,"price":10,"currency":currency,"market":market})).unwrap()).unwrap();
        s.db.connection().unwrap().execute("INSERT INTO stock_daily(code,date,close,data_source) VALUES (?1,'2026-12-29',12,'dated'),(?1,'2027-01-01',999,'future')", [cached]).unwrap();
        let h = s
            .equity_history(Some(id), date("2026-12-31"), "fifo")
            .unwrap();
        let p = &h.points[177].accounts[0].positions[0];
        assert!(p.price_available, "{symbol} must match {cached}");
        assert_eq!(p.last_price, 12.);
        assert_eq!(p.price_date.as_deref(), Some("2026-12-29"));
        assert_eq!(p.price_source, "dated");
        assert!(!p.price_stale);
        assert_eq!(h.points[179].accounts[0].positions[0].last_price, 12.);
        assert_eq!(
            h.points[179].accounts[0].positions[0].price_date.as_deref(),
            Some("2026-12-29")
        );
    }
}

#[test]
fn dated_price_metadata_is_preserved_and_future_price_excluded() {
    let (s, id) = setup("USD");
    cash(&s, id, "2026-01-01", 1000., "USD", "in");
    s.record_trade(&serde_json::from_value(json!({"account_id":id,"symbol":"AAPL","trade_date":"2026-01-02","side":"buy","quantity":10,"price":10,"currency":"USD","market":"us"})).unwrap()).unwrap();
    let conn = s.db.connection().unwrap();
    conn.execute("INSERT INTO stock_daily(code,date,close,data_source) VALUES ('AAPL','2026-12-29',12,'dated'),('AAPL','2027-01-01',999,'future')",[]).unwrap();
    drop(conn);
    let v = snapshot(&s, Some(id));
    let p = &v["accounts"][0]["positions"][0];
    assert_eq!(p["price_date"], "2026-12-29");
    assert_eq!(p["price_source"], "dated");
    assert_eq!(p["price_stale"], true);
    assert_eq!(p["last_price"], 12.);
}
