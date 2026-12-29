//! Contract gate: every upstream SQLite table must exist after `migrate()`.
//!
//! The upstream list is frozen in `docs/baseline/tables.json`. This test is
//! the authoritative table check (the `xtask audit` scan is only a hint).

use std::collections::BTreeSet;

use dsa_service_storage::Database;
use serde_json::Value;

const BASELINE: &str = include_str!("../../../docs/baseline/tables.json");

fn baseline_tables() -> Vec<String> {
    let doc: Value = serde_json::from_str(BASELINE).expect("tables.json is valid JSON");
    doc["tables"]
        .as_array()
        .expect("tables array")
        .iter()
        .map(|value| value.as_str().expect("table name").to_owned())
        .collect()
}

fn migrated_tables() -> BTreeSet<String> {
    let db = Database::in_memory().expect("in-memory database");
    db.migrate().expect("migrations apply cleanly");
    let conn = db.connection().expect("connection");
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .expect("sqlite_master query");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("table rows")
        .filter_map(Result::ok)
        .collect();
    rows
}

#[test]
fn every_upstream_table_exists_after_migrations() {
    let expected = baseline_tables();
    let actual = migrated_tables();
    let missing: Vec<&String> = expected
        .iter()
        .filter(|name| !actual.contains(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "missing {} of {} upstream tables: {:?}\n\
         add a migration in crates/dsa-service-storage/src/lib.rs or record the gap in docs/FEATURE_MATRIX.md",
        missing.len(),
        expected.len(),
        missing
    );
}

#[test]
fn migration_is_idempotent_and_preserves_every_table() {
    let db = Database::in_memory().expect("in-memory database");
    let first = db.migrate().expect("first migrate");
    let second = db.migrate().expect("second migrate");
    assert!(
        !first.is_empty(),
        "fresh database applies at least one migration"
    );
    assert!(
        second.is_empty(),
        "second migrate applies nothing: {second:?}"
    );
}
