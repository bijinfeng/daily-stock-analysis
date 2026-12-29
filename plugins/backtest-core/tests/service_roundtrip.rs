use std::sync::Arc;

use backtest_core::service::{BacktestService, ResultFilter, RunRequest};
use dsa_service_storage::Database;
use rusqlite::params;

fn database() -> Arc<Database> {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO analysis_history (id, query_id, code, name, operation_advice, stop_loss, take_profit, context_snapshot, created_at) \
             VALUES (1, 'q-1', '600519', '贵州茅台', '买入', 95, 110, '{\"analysis_date\":\"2024-01-01\"}', '2024-01-01T15:00:00')",
            [],
        )
        .unwrap();
        for (date, open, high, low, close) in [
            ("2024-01-01", 100.0, 101.0, 99.0, 100.0),
            ("2024-01-02", 101.0, 104.0, 100.0, 103.0),
            ("2024-01-03", 103.0, 106.0, 102.0, 105.0),
            ("2024-01-04", 105.0, 107.0, 104.0, 106.0),
        ] {
            conn.execute(
                "INSERT INTO stock_daily (code, date, open, high, low, close, volume, amount, data_source) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1000, 100000, 'fixture')",
                params!["600519", date, open, high, low, close],
            )
            .unwrap();
        }
    }
    db
}

#[test]
fn run_persists_results_and_recomputes_summaries() {
    let service = BacktestService::new(database());
    let request = RunRequest {
        eval_window_days: Some(3),
        min_age_days: Some(0),
        ..Default::default()
    };
    let stats = service.run(&request).unwrap();
    assert_eq!(stats.processed, 1);
    assert_eq!(stats.saved, 1);
    assert_eq!(stats.completed, 1);
    assert_eq!(stats.errors, 0);

    let page = service
        .results(&ResultFilter {
            code: Some("600519".into()),
            page: 1,
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].eval_status, "completed");
    assert_eq!(page.items[0].outcome.as_deref(), Some("win"));
    assert_eq!(page.items[0].direction_expected.as_deref(), Some("up"));
    assert_eq!(page.items[0].position_recommendation.as_deref(), Some("long"));
    assert!((page.items[0].simulated_return_pct.unwrap() - 6.0).abs() < 1e-9);

    let overall = service
        .performance("overall", None, Some(3), Some("v1.2"))
        .unwrap()
        .unwrap();
    assert_eq!(overall.summary.total_evaluations, 1);
    assert_eq!(overall.summary.win_count, 1);
    assert_eq!(overall.summary.quant_metrics.active_trade_count, 1);
    assert!(service.has_summary("overall", Some("__overall__"), 3, "v1.2").unwrap());
    assert!(service.has_summary("stock", Some("600519"), 3, "v1.2").unwrap());
}

#[test]
fn rerun_is_idempotent_and_force_reevaluates_same_row() {
    let service = BacktestService::new(database());
    let request = RunRequest {
        eval_window_days: Some(3),
        min_age_days: Some(0),
        ..Default::default()
    };
    assert_eq!(service.run(&request).unwrap().saved, 1);
    let second = service.run(&request).unwrap();
    assert_eq!(second.processed, 0);
    assert_eq!(second.saved, 0);
    let forced = service
        .run(&RunRequest {
            force: true,
            ..request
        })
        .unwrap();
    assert_eq!(forced.processed, 1);
    assert_eq!(forced.saved, 1);
    assert_eq!(service.results(&ResultFilter::default()).unwrap().total, 1);
}

#[test]
fn missing_daily_data_is_recorded_as_insufficient() {
    let db = database();
    db.connection()
        .unwrap()
        .execute("DELETE FROM stock_daily", [])
        .unwrap();
    let service = BacktestService::new(db);
    let stats = service
        .run(&RunRequest {
            eval_window_days: Some(3),
            min_age_days: Some(0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(stats.insufficient, 1);
    assert_eq!(stats.completed, 0);
    let page = service.results(&ResultFilter::default()).unwrap();
    assert_eq!(page.items[0].eval_status, "insufficient_data");
}

#[test]
fn invalid_requests_are_rejected_before_touching_storage() {
    let service = BacktestService::new(database());
    assert!(service
        .run(&RunRequest {
            eval_window_days: Some(0),
            ..Default::default()
        })
        .is_err());
    assert!(service
        .run(&RunRequest {
            min_age_days: Some(-1),
            ..Default::default()
        })
        .is_err());
    assert!(service
        .results(&ResultFilter {
            analysis_date_from: chrono::NaiveDate::from_ymd_opt(2024, 2, 1),
            analysis_date_to: chrono::NaiveDate::from_ymd_opt(2024, 1, 1),
            ..Default::default()
        })
        .is_err());
}
