use analysis_core::sentiment::{Breadth, PoolSnapshot};
use analysis_core::service::AnalysisService;
use dsa_service_storage::Database;
use rusqlite::params;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

fn db() -> Arc<Database> {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    db
}

fn insert_history(
    db: &Database,
    query_id: &str,
    code: &str,
    advice: &str,
    raw: serde_json::Value,
    created_at: &str,
) {
    let conn = db.connection().unwrap();
    conn.execute(
        "INSERT INTO analysis_history \
         (query_id,code,name,report_type,sentiment_score,operation_advice,trend_prediction,\
          analysis_summary,raw_result,context_snapshot,created_at) \
         VALUES (?1,?2,?3,'detailed',50,?4,'看多','summary',?5,?6,?7)",
        params![
            query_id,
            code,
            "贵州茅台",
            advice,
            serde_json::to_string(&raw).unwrap(),
            json!({
                "enhanced_context": {
                    "realtime": {
                        "price": 1728.0,
                        "change_pct": 1.7,
                        "volume_ratio": 1.2,
                        "turnover_rate": 0.8
                    }
                },
                "market_phase_summary": {"phase": "postmarket"}
            })
            .to_string(),
            created_at
        ],
    )
    .unwrap();
}

#[test]
fn history_list_detail_markdown_and_comparison_are_golden() {
    let db = db();
    insert_history(
        &db,
        "old",
        "600519",
        "买入",
        json!({"operation_advice":"买入","action":"buy"}),
        "2026-11-11T10:00:00",
    );
    insert_history(
        &db,
        "current",
        "600519",
        "持有",
        json!({"operation_advice":"持有","report_language":"en"}),
        "2026-11-13T10:00:00",
    );
    // Upstream normalization treats sh-prefixed aliases as one logical code.
    insert_history(
        &db,
        "alias",
        "sh600519",
        "买入",
        json!({"operation_advice":"买入","action":"buy","report_language":"en"}),
        "2026-11-12T10:00:00",
    );
    let service = AnalysisService::new(db.clone());
    let listed = service
        .list_history(Some("600519.SH"), None, None, None, 1, 20)
        .unwrap();
    assert_eq!(listed.total, 3);
    assert_eq!(listed.items[0].query_id, "current");
    assert_eq!(listed.items[0].action.as_deref(), Some("hold"));
    assert_eq!(listed.items[0].action_label.as_deref(), Some("Hold"));
    assert_eq!(listed.items[0].current_price, Some(1728.0));
    assert_eq!(listed.items[0].change_pct, Some(1.7));
    assert_eq!(listed.items[0].volume_ratio, Some(1.2));
    assert_eq!(listed.items[0].turnover_rate, Some(0.8));

    let detail = service.detail("current").unwrap().unwrap();
    assert_eq!(detail.meta.stock_code, "600519");
    assert_eq!(detail.meta.report_language.as_deref(), Some("en"));
    assert_eq!(detail.summary.action.as_deref(), Some("hold"));
    assert_eq!(detail.summary.action_label.as_deref(), Some("Hold"));
    let markdown = service.markdown("1").unwrap().unwrap();
    assert!(markdown.starts_with("# 📊 贵州茅台 (600519)"), "{markdown}");

    let changes = service
        .signal_changes("sh600519", 5, Some("current"), Some("en"))
        .unwrap();
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .all(|item| item.query_id.as_deref() != Some("current"))
    );
    assert_eq!(changes[0].action.as_deref(), Some("buy"));
    assert_eq!(changes[0].action_label.as_deref(), Some("Buy"));
}

#[test]
fn history_uses_latest_legacy_row_when_query_id_is_numeric_and_stays_paged() {
    let db = db();
    insert_history(
        &db,
        "123",
        "600519",
        "观望",
        json!({"operation_advice":"观望"}),
        "2026-11-13T11:00:00",
    );
    insert_history(
        &db,
        "another",
        "000001",
        "卖出",
        json!({"operation_advice":"卖出"}),
        "2026-11-12T11:00:00",
    );
    let service = AnalysisService::new(db);
    let row = service.find_history("123").unwrap().unwrap();
    assert_eq!(row.code, "600519");
    let second = service.list_history(None, None, None, None, 2, 1).unwrap();
    assert_eq!(second.total, 2);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].query_id, "another");
}

#[test]
fn market_sentiment_snapshot_and_narrative_use_migration_eight_tables() {
    let db = db();
    let service = AnalysisService::new(db.clone());
    let mut response_dates = BTreeMap::new();
    response_dates.insert("previous_closed".into(), "2026-11-12".into());
    let pools = PoolSnapshot {
        closed: Some(
            [("000001".into(), 2), ("000003".into(), 1)]
                .into_iter()
                .collect(),
        ),
        broken: Some(BTreeMap::new()),
        previous: Some(
            [("000001".into(), 1), ("000002".into(), 1)]
                .into_iter()
                .collect(),
        ),
        previous_closed: Some(
            [("000001".into(), 1), ("000002".into(), 1)]
                .into_iter()
                .collect(),
        ),
        down: Some(BTreeMap::new()),
        breadth: Some(Breadth {
            advancing_count: Some(7),
            declining_count: Some(2),
            unchanged_count: Some(1),
            advancing_ratio: Some(0.7),
            turnover_yuan: Some(250_000_000.0),
            provider: Some("fallback".into()),
            status: "available".into(),
            requested_at: Some("2026-11-13T15:00:00+08:00".into()),
            collected_at: Some("2026-11-13T15:00:01+08:00".into()),
            coverage: None,
        }),
        response_dates,
    };
    let inserted = service
        .store_snapshot("2026-11-13", "2026-11-12", pools.clone())
        .unwrap();
    assert_eq!(inserted["action"], "inserted");
    assert_eq!(inserted["quality_status"], "complete");
    let unchanged = service
        .store_snapshot("2026-11-13", "2026-11-12", pools)
        .unwrap();
    assert_eq!(unchanged["action"], "unchanged");
    let stored = service.get_snapshot("2026-11-13").unwrap().unwrap();
    assert_eq!(stored.metrics["promotions"]["1_to_2"]["rate"], 0.5);
    assert_eq!(stored.completeness["previous_closed_date_verified"], true);
    assert!(stored.narrative.is_none());

    let raw_before: String = db
        .connection()
        .unwrap()
        .query_row(
            "SELECT payload FROM market_sentiment_snapshots WHERE market='cn' AND trade_date='2026-11-13'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let fields = analysis_core::sentiment::extract_narrative_fields(Some(
        r#"{"analysis":"偏暖","next_day_watch":"看晋级率","risk_notes":"防炸板"}"#,
    ));
    let saved = service
        .store_narrative("2026-11-13", &fields, Some("fake-model"))
        .unwrap();
    assert_eq!(saved["action"], "inserted");
    let saved_again = service
        .store_narrative("2026-11-13", &fields, Some("fake-model"))
        .unwrap();
    assert_eq!(saved_again["action"], "overwritten");
    let stored = service.get_snapshot("2026-11-13").unwrap().unwrap();
    assert_eq!(stored.narrative.unwrap().analysis.as_deref(), Some("偏暖"));
    let raw_after: String = db
        .connection()
        .unwrap()
        .query_row(
            "SELECT payload FROM market_sentiment_snapshots WHERE market='cn' AND trade_date='2026-11-13'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(raw_before, raw_after);
    assert!(
        service
            .store_narrative("2026-11-14", &fields, None)
            .is_err()
    );
}

#[test]
fn trend_uses_verified_window_and_flags_missing_and_incompatible_days() {
    let db = db();
    let service = AnalysisService::new(db.clone());
    let payload = json!({
        "definition_version": "a-share-limit-pool-v1",
        "quality_status": "complete",
        "metrics": {},
        "provider_trace": {},
        "completeness": {}
    })
    .to_string();
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO market_sentiment_snapshots(market,trade_date,payload,created_at) VALUES ('cn','2026-11-13',?1,'t')",
            params![payload],
        )
        .unwrap();
    }
    let sessions: Vec<String> = (1..=11).map(|day| format!("2026-11-{day:02}")).collect();
    let trend = service.trend("2026-11-11", 10, &sessions).unwrap();
    assert_eq!(trend.window_sessions, 10);
    assert_eq!(trend.session_dates.len(), 10);
    assert_eq!(
        trend.session_dates.last().map(String::as_str),
        Some("2026-11-10")
    );
    assert!(trend.items.is_empty());
    let err = service.trend("2026-11-11", 30, &sessions).unwrap_err();
    assert!(err.to_string().contains("full trading-session window"));
}
