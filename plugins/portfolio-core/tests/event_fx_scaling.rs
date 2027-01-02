//! Local, deterministic-size fixtures; timings are generous regression guards,
//! not a release-mode SLA. Native ledger arithmetic is intentionally unchanged.
use chrono::NaiveDate;
use dsa_service_storage::Database;
use portfolio_core::service::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn fixture(count: i64, currency: &str) -> (PortfolioService, i64) {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    let service = PortfolioService::new(db);
    let id = service
        .create_account(&AccountInput {
            name: Some("scale fixture".into()),
            ..Default::default()
        })
        .unwrap()
        .id;
    let conn = service.db.connection().unwrap();
    conn.execute("WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i+1<?1) INSERT INTO portfolio_trades(account_id,symbol,market,currency,trade_date,side,quantity,price,fee,tax) SELECT ?2,'AAPL','us',?3,date('2000-01-01','+'||i||' days'),CASE WHEN i%2=0 THEN 'buy' ELSE 'sell' END,1,100+i%2,0,0 FROM n",rusqlite::params![count,id,currency]).unwrap();
    conn.execute("WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i+1<?1) INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale) SELECT 'USD','CNY',date('2000-01-01','+'||i||' days'),7+i*0.00001,'fixture',0 FROM n",[count]).unwrap();
    drop(conn);
    (service, id)
}

#[test]
fn frequent_foreign_sales_do_not_add_explosive_snapshot_scaling() {
    for method in ["fifo", "avg"] {
        let mut timings = Vec::new();
        for (count, expected_foreign) in [(1000, 3502.5), (2000, 7010.), (4000, 14040.)] {
            let mut pair = Vec::new();
            for currency in ["CNY", "USD"] {
                let (service, id) = fixture(count, currency);
                let start = Instant::now();
                let snapshot = service
                    .snapshot(Some(id), "2026-12-30".parse::<NaiveDate>().unwrap(), method)
                    .unwrap();
                let elapsed = start.elapsed();
                println!(
                    "SCALE method={method} currency={currency} trades={count} single_snapshot_us={}",
                    elapsed.as_micros()
                );
                assert_eq!(
                    snapshot.realized_pnl,
                    Some(if currency == "USD" {
                        expected_foreign
                    } else {
                        count as f64 / 2.
                    })
                );
                pair.push(elapsed);
            }
            timings.push((count, pair[0], pair[1]));
        }
        for (count, native, foreign) in &timings {
            // Compare against the unchanged native ledger on the same machine.
            // Two seconds of jitter avoids treating a busy CI runner as a failure.
            assert!(
                *foreign <= *native * 8 + Duration::from_secs(2),
                "{method} {count}: foreign {foreign:?} versus native {native:?}; repeated prefix replay/cache scanning regressed"
            );
        }
        for pair in timings.windows(2) {
            assert!(
                pair[1].2 <= pair[0].2.mul_f64(3.5) + Duration::from_secs(2),
                "{method}: foreign doubling grew explosively: {timings:?}"
            );
        }
    }
}
