//! F08: candidate sales must preserve every later holding, atomically.
use chrono::NaiveDate;
use dsa_service_storage::Database;
use portfolio_core::{
    import::{self, ImportRecord},
    service::*,
};
use serde_json::Value;
use std::sync::{Arc, Barrier};

fn day(raw: &str) -> NaiveDate {
    raw.parse().unwrap()
}
fn setup() -> (Arc<PortfolioService>, i64) {
    let db = Database::in_memory().unwrap();
    db.migrate().unwrap();
    with_db(db)
}
fn with_db(db: Database) -> (Arc<PortfolioService>, i64) {
    let s = Arc::new(PortfolioService::new(Arc::new(db)));
    let id = s
        .create_account(&AccountInput {
            name: Some("timeline fixture".into()),
            market: Some("us".into()),
            base_currency: Some("USD".into()),
            ..Default::default()
        })
        .unwrap()
        .id;
    (s, id)
}
fn input(id: i64, date: &str, side: &str, quantity: f64) -> TradeInput {
    TradeInput {
        account_id: id,
        symbol: "AAPL".into(),
        trade_date: day(date),
        side: side.into(),
        quantity,
        price: 10.,
        fee: 0.,
        tax: 0.,
        market: Some("us".into()),
        currency: Some("USD".into()),
        trade_uid: None,
        note: None,
        dedup_hash: None,
    }
}
fn trade(s: &PortfolioService, id: i64, date: &str, side: &str, quantity: f64) {
    s.record_trade(&input(id, date, side, quantity)).unwrap();
}
fn count(s: &PortfolioService, id: i64) -> i64 {
    s.db.connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM portfolio_trades WHERE account_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}
fn snapshots(s: &PortfolioService, id: i64) -> Vec<Value> {
    ["fifo", "avg"]
        .into_iter()
        .map(|method| {
            serde_json::to_value(s.snapshot(Some(id), day("2026-01-10"), method).unwrap()).unwrap()
        })
        .collect()
}

#[test]
fn backfilled_sale_cannot_consume_shares_already_sold_in_the_future() {
    let (s, id) = setup();
    trade(&s, id, "2026-01-01", "buy", 100.);
    trade(&s, id, "2026-01-03", "sell", 100.);
    let before = snapshots(&s, id);
    let mut candidate = input(id, "2026-01-02", "sell", 100.);
    candidate.trade_uid = Some("rollback-uid".into());
    candidate.dedup_hash = Some("rollback-hash".into());
    assert!(matches!(
        s.record_trade(&candidate),
        Err(PortfolioError::Oversell(_))
    ));
    assert_eq!(count(&s, id), 2);
    assert_eq!(snapshots(&s, id), before);
    // Rollback includes uniqueness identities, not just visible quantities.
    candidate.side = "buy".into();
    assert!(s.record_trade(&candidate).is_ok());
    assert_eq!(count(&s, id), 3);
}

#[test]
fn legal_backfill_is_accepted_and_later_replenishment_cannot_hide_intermediate_oversell() {
    let (s, id) = setup();
    trade(&s, id, "2026-01-01", "buy", 200.);
    trade(&s, id, "2026-01-03", "sell", 100.);
    trade(&s, id, "2026-01-02", "sell", 100.);
    assert_eq!(count(&s, id), 3);
    for value in snapshots(&s, id) {
        assert_eq!(value["accounts"][0]["positions"], serde_json::json!([]));
    }
    trade(&s, id, "2026-01-04", "buy", 100.);
    let before = snapshots(&s, id);
    assert!(matches!(
        s.record_trade(&input(id, "2026-01-02", "sell", 1.)),
        Err(PortfolioError::Oversell(_))
    ));
    assert_eq!(count(&s, id), 4);
    assert_eq!(snapshots(&s, id), before);
}

fn action(s: &PortfolioService, id: i64, kind: &str, ratio: Option<f64>, dividend: Option<f64>) {
    s.record_corporate_action(&CorporateActionInput {
        account_id: id,
        symbol: "AAPL".into(),
        effective_date: day("2026-01-03"),
        action_type: kind.into(),
        market: Some("us".into()),
        currency: Some("USD".into()),
        cash_dividend_per_share: dividend,
        split_ratio: ratio,
        note: None,
    })
    .unwrap();
}

#[test]
fn future_split_and_dividend_are_replayed_and_same_day_action_order_is_unchanged() {
    for (ratio, sale_quantity, equity) in [(2., 200., 2000.), (0.5, 50., -250.)] {
        let (s, id) = setup();
        trade(&s, id, "2026-01-01", "buy", 100.);
        action(&s, id, "split_adjustment", Some(ratio), None);
        action(&s, id, "cash_dividend", None, Some(5.));
        trade(&s, id, "2026-01-03", "sell", sale_quantity);
        for value in snapshots(&s, id) {
            assert_eq!(value["total_equity"], equity);
        }
        let before = snapshots(&s, id);
        assert!(matches!(
            s.record_trade(&input(id, "2026-01-02", "sell", 1.)),
            Err(PortfolioError::Oversell(_))
        ));
        assert_eq!(count(&s, id), 2);
        assert_eq!(snapshots(&s, id), before);
    }
}

fn concurrent_sales(
    first: Arc<PortfolioService>,
    second: Arc<PortfolioService>,
    id: i64,
    future_sale: bool,
) {
    trade(&first, id, "2026-01-01", "buy", 100.);
    let quantity = if future_sale {
        trade(&first, id, "2026-01-03", "sell", 50.);
        50.
    } else {
        100.
    };
    let barrier = Arc::new(Barrier::new(3));
    let threads: Vec<_> = [first.clone(), second]
        .into_iter()
        .map(|service| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                service.record_trade(&input(id, "2026-01-02", "sell", quantity))
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(PortfolioError::Oversell(_))))
            .count(),
        1,
        "{results:?}"
    );
    assert_eq!(count(&first, id), if future_sale { 3 } else { 2 });
    for value in snapshots(&first, id) {
        assert_eq!(value["total_equity"], 0.);
        assert_eq!(value["accounts"][0]["positions"], serde_json::json!([]));
    }
}

#[test]
fn concurrent_sells_share_one_atomic_validation_and_insert() {
    for _ in 0..8 {
        for future_sale in [false, true] {
            let (s, id) = setup();
            concurrent_sales(s.clone(), s, id, future_sale);
        }
    }
}

#[test]
fn separately_opened_file_connections_cannot_both_sell_the_same_holdings() {
    for future_sale in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.sqlite");
        let db = Database::open(&path).unwrap();
        db.migrate().unwrap();
        let (first, id) = with_db(db);
        let second = Arc::new(PortfolioService::new(Arc::new(
            Database::open(&path).unwrap(),
        )));
        concurrent_sales(first, second, id, future_sale);
    }
}

fn imported(date: &str, side: &str, quantity: f64, uid: &str) -> ImportRecord {
    ImportRecord {
        trade_date: date.into(),
        symbol: "AAPL".into(),
        side: side.into(),
        quantity,
        price: 10.,
        fee: 0.,
        tax: 0.,
        trade_uid: Some(uid.into()),
        dedup_hash: format!("hash-{date}-{side}-{uid}"),
        currency: Some("USD".into()),
    }
}

#[test]
fn imported_backfill_uses_full_timeline_validation_without_batch_atomicity() {
    let (s, id) = setup();
    trade(&s, id, "2026-01-01", "buy", 100.);
    trade(&s, id, "2026-01-03", "sell", 100.);
    let before = snapshots(&s, id);
    let invalid = imported("2026-01-02", "sell", 100., "reusable");
    // Existing dry-run is a dedupe preview, not a financial validation promise.
    let preview = import::commit(&s, id, "text", &[invalid.clone()], true).unwrap();
    assert!(preview.dry_run);
    assert_eq!(count(&s, id), 2);
    assert_eq!(snapshots(&s, id), before);
    let result = import::commit(&s, id, "text", &[invalid.clone()], false).unwrap();
    assert_eq!(result.inserted_count, 0);
    assert_eq!(result.failed_count, 1);
    assert!(result.errors[0].contains("oversell"));
    assert_eq!(count(&s, id), 2);
    assert_eq!(snapshots(&s, id), before);
    // A rejected row does not consume its UID; valid later rows still commit.
    let result = import::commit(
        &s,
        id,
        "text",
        &[
            invalid,
            imported("2026-01-02", "buy", 100., "reusable"),
            imported("2026-01-02", "sell", 100., "legal"),
        ],
        false,
    )
    .unwrap();
    assert_eq!(
        (
            result.inserted_count,
            result.failed_count,
            result.duplicate_count
        ),
        (2, 1, 0)
    );
    assert_eq!(count(&s, id), 4);
    let replayed = import::commit(
        &s,
        id,
        "text",
        &[imported("2026-01-02", "sell", 100., "legal")],
        false,
    )
    .unwrap();
    assert_eq!(replayed.duplicate_count, 1);
    assert_eq!(count(&s, id), 4);
    for value in snapshots(&s, id) {
        assert_eq!(value["accounts"][0]["positions"], serde_json::json!([]));
    }
}

#[test]
fn legacy_future_identity_aliases_cannot_hide_a_later_sale() {
    for (raw_market, market, raw_currency) in [("US", "us", "uſd"), ("hK", "hk", "USD")] {
        let (s, id) = setup();
        let mut buy = input(id, "2026-01-01", "buy", 100.);
        buy.market = Some(market.into());
        s.record_trade(&buy).unwrap();
        s.db.connection().unwrap().execute(
            "INSERT INTO portfolio_trades(account_id,symbol,market,currency,trade_date,side,quantity,price,fee,tax) VALUES (?1,'AAPL',?2,?3,'2026-01-03','sell',100,10,0,0)",
            rusqlite::params![id, raw_market, raw_currency],
        ).unwrap();
        let before = snapshots(&s, id);
        for value in &before {
            assert_eq!(value["accounts"][0]["positions"], serde_json::json!([]));
        }
        let mut sale = input(id, "2026-01-02", "sell", 100.);
        sale.market = Some(market.into());
        assert!(
            matches!(s.record_trade(&sale), Err(PortfolioError::Oversell(_))),
            "market={raw_market}, currency={raw_currency}"
        );
        assert_eq!(count(&s, id), 2);
        assert_eq!(snapshots(&s, id), before);
    }
}

#[test]
fn legacy_position_identity_uses_the_same_normalization_as_ledger_replay() {
    let (s, id) = setup();
    s.db.connection().unwrap().execute("INSERT INTO portfolio_trades(account_id,symbol,market,currency,trade_date,side,quantity,price,fee,tax) VALUES (?1,'ß','US','usd','2026-01-01','buy',100,10,0,0)",[id]).unwrap();
    let mut sale = input(id, "2026-01-02", "sell", 100.);
    sale.symbol = "SS".into();
    s.record_trade(&sale).unwrap();
    assert_eq!(count(&s, id), 2);
    for value in snapshots(&s, id) {
        assert_eq!(value["accounts"][0]["positions"], serde_json::json!([]));
    }
}
