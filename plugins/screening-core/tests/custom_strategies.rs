use std::sync::Arc;

use dsa_service_storage::Database;
use screening_core::{ScreenRequest, ScreeningService, get_run, persist_run};
use serde_json::json;

fn service() -> ScreeningService {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    ScreeningService::new(db)
}

fn source(name: &str, min: i64) -> String {
    format!(
        "name: {name}\nversion: 999\nscreening:\n  enabled: true\n  hard_filters: {{price_min: {min}}}\n"
    )
}

fn request() -> ScreenRequest {
    ScreenRequest {
        strategy: "local".into(),
        market: "cn".into(),
        max_output: None,
        rows: vec![json!({"code": "600001", "name": "Fixture", "price": 10})],
        selection_seed: String::new(),
        post_analyzers: vec![],
        risk_enabled: false,
        portfolio_diversity_enabled: false,
    }
}

// Point amounts must survive every lifecycle boundary, not be treated as probabilities.
fn assert_profile_amount_lifecycle(profile: &str, key: &str, amount: f64) {
    let service = service();
    let config = format!("  {profile}: {{{key}: {amount:?}}}\n");
    let initial = source("local", 5) + &config;
    let preview = service.validate_strategies(&[initial.clone()]).unwrap();
    assert_eq!(preview[0].version, "1");
    assert!(!service.strategies().contains_key("local"));
    let applied = service.apply_strategies(&[initial]).unwrap();
    assert_eq!(applied[0].version, "1");
    let updated = service
        .update_strategy("local", &(source("local", 6) + &config))
        .unwrap();
    assert_eq!(updated.version, "2");
    for strategy in [&preview[0], &applied[0], &updated] {
        assert_eq!(
            serde_json::to_value(strategy).unwrap()["screening"][profile][key],
            json!(amount)
        );
    }
    let run = service.screen(&request()).unwrap();
    assert_eq!(run.strategy_version, "2");
    assert_eq!(run.picks.len(), 1);
    assert_eq!(
        serde_json::to_value(run.strategy_definition.unwrap()).unwrap()["screening"][profile][key],
        json!(amount)
    );
}

#[test]
fn default_risk_confidence_points_pass_lifecycle() {
    assert_profile_amount_lifecycle("risk_profile", "low_llm_confidence_points", 1.5);
}

#[test]
fn scorecard_confidence_bonus_above_one_passes_lifecycle() {
    assert_profile_amount_lifecycle("scorecard_profile", "high_llm_confidence_bonus", 2.5);
}

#[test]
fn scorecard_confidence_penalty_above_one_passes_lifecycle() {
    assert_profile_amount_lifecycle("scorecard_profile", "low_llm_confidence_penalty", 3.5);
}

#[test]
fn probability_profiles_keep_inclusive_unit_interval_across_lifecycle() {
    for (profile, key) in [
        ("risk_profile", "low_llm_confidence"),
        ("scorecard_profile", "high_llm_confidence"),
        ("scorecard_profile", "low_llm_confidence"),
        ("scoring_profile", "factor_rank_blend"),
    ] {
        for boundary in [0.0, 1.0] {
            assert_profile_amount_lifecycle(profile, key, boundary);
        }
        let service = service();
        service.apply_strategies(&[source("local", 5)]).unwrap();
        let before = serde_json::to_value(service.strategies()).unwrap();
        for invalid in [-0.1, 1.1] {
            let yaml = source("local", 5) + &format!("  {profile}: {{{key}: {invalid}}}\n");
            assert!(
                service.validate_strategies(&[yaml.clone()]).is_err(),
                "{yaml}"
            );
            assert!(service.apply_strategies(&[yaml.clone()]).is_err(), "{yaml}");
            assert!(service.update_strategy("local", &yaml).is_err(), "{yaml}");
        }
        assert_eq!(serde_json::to_value(service.strategies()).unwrap(), before);
    }
}

#[test]
fn confidence_amounts_keep_finite_and_non_negative_checks() {
    let service = service();
    service.apply_strategies(&[source("local", 5)]).unwrap();
    let before = serde_json::to_value(service.strategies()).unwrap();
    for config in [
        "risk_profile: {low_llm_confidence_points: -0.1}",
        "scorecard_profile: {low_llm_confidence_penalty: -0.1}",
        "risk_profile: {low_llm_confidence_points: .inf}",
        "scorecard_profile: {high_llm_confidence_bonus: .nan}",
        "scorecard_profile: {low_llm_confidence_penalty: .inf}",
    ] {
        let yaml = source("local", 5) + &format!("  {config}\n");
        assert!(
            service.validate_strategies(&[yaml.clone()]).is_err(),
            "{yaml}"
        );
        assert!(service.apply_strategies(&[yaml.clone()]).is_err(), "{yaml}");
        assert!(service.update_strategy("local", &yaml).is_err(), "{yaml}");
    }
    assert_eq!(serde_json::to_value(service.strategies()).unwrap(), before);
}

// Catches partial batch publication and failed validation consuming a revision.
#[test]
fn invalid_batch_preserves_complete_registry_and_revision() {
    let service = service();
    service.apply_strategies(&[source("local", 5)]).unwrap();
    let before = serde_json::to_value(service.strategies()).unwrap();
    let invalid =
        "name: invalid\nscreening:\n  enabled: true\n  hard_filters: {price_min: 20, price_max: 5}"
            .to_owned();
    assert!(
        service
            .apply_strategies(&[source("other", 5), invalid.clone()])
            .is_err()
    );
    assert!(service.update_strategy("local", &invalid).is_err());
    assert_eq!(serde_json::to_value(service.strategies()).unwrap(), before);
    let next = service
        .update_strategy("local", &source("local", 20))
        .unwrap();
    assert_eq!(next.version, "2");
    assert!(service.screen(&request()).unwrap().picks.is_empty());
}

#[test]
fn revisions_noops_disabled_definitions_and_history_survive_service_reload() {
    let service = service();
    let first = service
        .apply_strategies(&[source("local", 5)])
        .unwrap()
        .remove(0);
    assert_eq!(first.version, "1");
    assert_eq!(first.declared_version.as_deref(), Some("999"));
    let run = service.screen(&request()).unwrap();
    let id = persist_run(&service, &run).unwrap();
    let before = serde_json::to_value(get_run(&service, &id).unwrap()).unwrap();
    let noop = service
        .update_strategy("local", &(source("local", 5) + "# comment\n"))
        .unwrap();
    assert_eq!(noop.version, "1");
    assert_eq!(noop.checksum, first.checksum);
    let second = service
        .update_strategy("local", &source("local", 20))
        .unwrap();
    assert_eq!(second.version, "2");
    assert_ne!(second.checksum, first.checksum);
    let reloaded = ScreeningService::new(service.database.clone());
    assert!(reloaded.screen(&request()).unwrap().picks.is_empty());
    assert_eq!(
        serde_json::to_value(get_run(&reloaded, &id).unwrap()).unwrap(),
        before
    );
    let stored = get_run(&reloaded, &id).unwrap().unwrap().result.unwrap();
    assert_eq!(stored.strategy_version, "1");
    assert_eq!(stored.strategy_checksum, first.checksum);
    assert_eq!(
        stored
            .strategy_definition
            .unwrap()
            .screening
            .hard_filters
            .price_min,
        Some(5.0)
    );
    let disabled = source("local", 20).replace("enabled: true", "enabled: false");
    let disabled = reloaded.update_strategy("local", &disabled).unwrap();
    assert_eq!(disabled.version, "3");
    assert!(service.screen(&request()).is_err());
    assert_eq!(
        service
            .update_strategy("local", &source("local", 5))
            .unwrap()
            .version,
        "4"
    );
}

#[test]
fn builtin_conflicts_duplicates_and_invalid_semantics_do_not_mutate() {
    let service = service();
    service.apply_strategies(&[source("local", 5)]).unwrap();
    let before = serde_json::to_value(service.strategies()).unwrap();
    assert!(service.apply_strategies(&[source("dual_low", 5)]).is_err());
    assert!(
        service
            .apply_strategies(&[source("other", 5), source("other", 20)])
            .is_err()
    );
    assert!(
        service
            .update_strategy("missing", &source("missing", 5))
            .is_err()
    );
    assert!(service.apply_strategies(&[]).is_err());
    for config in [
        "hard_filters: {price_min: 20, price_max: 5}",
        "hard_filters: {price_min: nope}",
        "hard_filters: {price_min: .inf}",
        "hard_filters: {macd_status_whitelist: [1]}",
        "factor_weights: {momentum: -1}",
        "factor_weights: {momentum: 0}",
        "factor_weights: {unknown: 1}",
        "factor_weights: {momentum: 1.0e308, value: 1.0e308}",
        "tech_weight: 2",
        "tech_weight: nope\n  factor_weights: {value: 1}",
        "max_output: 0",
        "max_output: 1.5",
        "enabled: nope",
        "market_scope: []",
        "market_scope: [unknown]",
        "market_scope: [1]",
        "scoring_profile: {momentum_base: nope}",
        "scoring_profile: {factor_rank_blend: 2}",
        "risk_profile: {chase_points: nope}",
        "scorecard_profile: {score_delta_cap: nope}",
        "portfolio_profile: {max_same_bucket: 0}",
        "portfolio_profile: {mode: nope}",
        "portfolio_profile: {buckets: {bucket: [1]}}",
        "event_profile: {source_weights: {news: -1}}",
    ] {
        let yaml = format!("name: local\nscreening:\n  enabled: true\n  {config}\n");
        assert!(
            service.update_strategy("local", &yaml).is_err(),
            "must reject {config}"
        );
    }
    assert_eq!(serde_json::to_value(service.strategies()).unwrap(), before);
    assert_eq!(service.screen(&request()).unwrap().picks.len(), 1);
}

// Catches publication before commit and non-transactional revision inserts.
#[test]
fn persistence_failure_rolls_back_every_batch_entry() {
    let service = service();
    service.apply_strategies(&[source("local", 5)]).unwrap();
    service
        .database
        .connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_revision BEFORE INSERT ON screening_strategy_revisions
         WHEN NEW.name = 'reject' BEGIN SELECT RAISE(ABORT, 'fixture write rejected'); END;",
        )
        .unwrap();
    let before = serde_json::to_value(service.strategies()).unwrap();
    let error = service
        .apply_strategies(&[source("local", 20), source("reject", 5)])
        .unwrap_err();
    assert!(error.to_string().contains("fixture write rejected"));
    assert_eq!(serde_json::to_value(service.strategies()).unwrap(), before);
    assert_eq!(service.screen(&request()).unwrap().picks.len(), 1);
    assert_eq!(
        service
            .update_strategy("local", &source("local", 20))
            .unwrap()
            .version,
        "2"
    );
}

// Catches typed fields silently discarded by the compatibility YAML parser.
#[test]
fn malformed_metadata_and_impossible_physical_filters_fail_without_revision_changes() {
    let service = service();
    service.apply_strategies(&[source("local", 5)]).unwrap();
    let before = serde_json::to_value(service.strategies()).unwrap();
    for yaml in [
        "name: local\nversion: {not: a_version}\nscreening: {enabled: true}",
        "name: local\nstyle: {risk_profile: true}\nscreening: {enabled: true}",
        "name: local\nstyle: {market_regime: [1]}\nscreening: {enabled: true}",
        "name: local\nscreening: {enabled: true, hard_filters: {range_20d_pct_max: -1}}",
    ] {
        assert!(
            service.update_strategy("local", yaml).is_err(),
            "must reject {yaml}"
        );
    }
    assert_eq!(serde_json::to_value(service.strategies()).unwrap(), before);
}

#[test]
fn legacy_stored_results_without_snapshot_still_deserialize() {
    let service = service();
    let mut req = request();
    req.strategy = "dual_low".into();
    req.rows.clear();
    let result = service.screen(&req).unwrap();
    let mut value = serde_json::to_value(result).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("strategy_definition");
    object.remove("strategy_checksum");
    let old: screening_core::models::ScreenResult = serde_json::from_value(value).unwrap();
    assert!(old.strategy_definition.is_none());
    assert!(old.strategy_checksum.is_empty());
}

#[test]
fn dry_run_leaves_no_schema_and_does_not_consume_revisions() {
    let service = service();
    let preview = service.validate_strategies(&[source("local", 5)]).unwrap();
    assert_eq!(preview[0].version, "1");
    let exists: bool = service.database.connection().unwrap().query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'screening_strategy_revisions')",
        [], |row| row.get(0),
    ).unwrap();
    assert!(!exists);
    assert_eq!(service.strategies().len(), 12);
    service.apply_strategies(&[source("local", 5)]).unwrap();
    assert_eq!(
        service.validate_strategies(&[source("local", 20)]).unwrap()[0].version,
        "2"
    );
    assert_eq!(service.screen(&request()).unwrap().strategy_version, "1");
    service
        .update_strategy("local", &source("local", 20))
        .unwrap();
    service
        .update_strategy("local", &source("local", 20))
        .unwrap();
    let revisions: i64 = service
        .database
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM screening_strategy_revisions",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(revisions, 2);
}

// Independent SQLite handles model concurrent services/processes, not just clones
// serialized by the same Rust mutex. Readers must never see half of a batch.
#[test]
fn concurrent_batches_allocate_unique_versions_and_publish_coherent_registries() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("concurrent.sqlite");
    let reader = ScreeningService::new(Arc::new(Database::open(&path).unwrap()));
    reader
        .apply_strategies(&[source("left", 0), source("right", 0)])
        .unwrap();
    let writers: Vec<_> = (0..2)
        .map(|_| ScreeningService::new(Arc::new(Database::open(&path).unwrap())))
        .collect();
    let barrier = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for (writer_index, writer) in writers.iter().enumerate() {
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                for step in 1..=10 {
                    let threshold = writer_index as i64 * 100 + step;
                    writer
                        .apply_strategies(&[source("left", threshold), source("right", threshold)])
                        .unwrap();
                    std::thread::yield_now();
                }
            });
        }
        barrier.wait();
        for _ in 0..40 {
            let registry = reader.try_strategies().unwrap();
            assert_eq!(registry["left"].version, registry["right"].version);
            assert_eq!(
                registry["left"].screening.hard_filters.price_min,
                registry["right"].screening.hard_filters.price_min
            );
            std::thread::yield_now();
        }
    });
    let registry = reader.try_strategies().unwrap();
    assert_eq!(registry["left"].version, "21");
    assert_eq!(registry["right"].version, "21");
}

#[test]
fn file_database_reopen_restores_revision_and_immutable_history() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("screening.sqlite");
    let id;
    let checksum;
    {
        let db = Arc::new(Database::open(&path).unwrap());
        db.migrate().unwrap();
        let service = ScreeningService::new(db);
        checksum = service.apply_strategies(&[source("local", 5)]).unwrap()[0]
            .checksum
            .clone();
        id = persist_run(&service, &service.screen(&request()).unwrap()).unwrap();
        service
            .update_strategy("local", &source("local", 20))
            .unwrap();
    }
    let service = ScreeningService::new(Arc::new(Database::open(&path).unwrap()));
    let next = service.screen(&request()).unwrap();
    assert_eq!(next.strategy_version, "2");
    assert!(next.picks.is_empty());
    let old = get_run(&service, &id).unwrap().unwrap().result.unwrap();
    assert_eq!(old.strategy_version, "1");
    assert_eq!(old.strategy_checksum, checksum);
    assert_eq!(old.picks.len(), 1);
    assert_eq!(
        serde_json::to_value(old.strategy_definition).unwrap()["screening"]["hard_filters"]["price_min"],
        json!(5.0)
    );
}
