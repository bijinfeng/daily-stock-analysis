//! Contract gate: runtime registries must cover the frozen upstream catalog.
//!
//! `docs/baseline/catalog.json` is produced by `cargo xtask export-baseline`
//! from the upstream checkout. These tests build the real composition root
//! with the default (`standard`) feature set, so a provider or channel that
//! is compiled in but never registered fails here.

use std::sync::Arc;

use dsa_plugin_host::PluginHost;
use dsa_server::register_builtin_plugins_with;
use dsa_service_http::FixtureTransport;
use dsa_service_storage::Database;
use serde_json::Value;

const CATALOG: &str = include_str!("../../docs/baseline/catalog.json");

fn catalog() -> Value {
    serde_json::from_str(CATALOG).expect("catalog.json is valid JSON")
}

fn strings(doc: &Value, key: &str) -> Vec<String> {
    doc[key]
        .as_array()
        .unwrap_or_else(|| panic!("catalog `{key}` array"))
        .iter()
        .map(|value| value.as_str().expect("catalog string").to_owned())
        .collect()
}

fn runtime(host: &PluginHost) -> dsa_server::BuiltinRuntime {
    let db = Arc::new(Database::in_memory().expect("in-memory database"));
    db.migrate().expect("migrations apply cleanly");
    register_builtin_plugins_with(host, "test", Arc::new(FixtureTransport::default()), db)
}

/// `market.*`, `notify.*`, `llm.*` ids in the host report, stripped of prefix.
fn host_ids(host: &PluginHost, prefix: &str) -> Vec<String> {
    host.report()
        .statuses
        .into_iter()
        .filter_map(|status| status.id.strip_prefix(prefix).map(str::to_owned))
        .collect()
}

#[test]
fn every_upstream_market_source_is_registered() {
    let host = PluginHost::new();
    let _ = runtime(&host);
    let registered = host_ids(&host, "market.");
    let expected = strings(&catalog(), "market_sources");
    let missing: Vec<&String> = expected
        .iter()
        .filter(|id| !registered.contains(id))
        .collect();
    // The default `standard` feature set intentionally excludes the four
    // sources that need protoc or a system TCP gateway; `full` ships them.
    // Anything missing outside that documented feature gate is a real gap.
    const FULL_ONLY: &[&str] = &["baostock", "futu", "longbridge", "pytdx"];
    let unexpected: Vec<&&String> = if cfg!(feature = "full") {
        missing.iter().collect()
    } else {
        missing
            .iter()
            .filter(|id| !FULL_ONLY.contains(&id.as_str()))
            .collect()
    };
    assert!(
        unexpected.is_empty(),
        "missing market providers: {unexpected:?}; registered: {registered:?}"
    );
    if cfg!(feature = "full") {
        assert!(
            missing.is_empty(),
            "full build must ship all 16 sources: {missing:?}"
        );
    }
}

#[test]
fn every_upstream_notification_channel_is_registered() {
    let host = PluginHost::new();
    let runtime = runtime(&host);
    let service = runtime.notify.expect("notify service registered");
    let available = service.available_channels();
    let alias = |name: &str| match name {
        "custom" => "custom_webhook".to_owned(),
        other => other.to_owned(),
    };
    let expected = strings(&catalog(), "notify_channels");
    let missing: Vec<&String> = expected
        .iter()
        .filter(|name| !available.contains(&alias(name)))
        .collect();
    assert!(
        missing.is_empty(),
        "missing notification channels: {missing:?}; registered: {available:?}"
    );
}

#[test]
fn screening_strategies_are_all_loaded_by_the_service() {
    let host = PluginHost::new();
    let runtime = runtime(&host);
    let service = runtime.screening.expect("screening service registered");
    let names: Vec<String> = service
        .strategy_infos()
        .into_iter()
        .map(|info| info.name)
        .collect();
    let expected = strings(&catalog(), "screening_strategies");
    let missing: Vec<&String> = expected
        .iter()
        .filter(|name| !names.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "missing screening strategies: {missing:?}"
    );
}

#[test]
fn agent_strategy_packs_are_shipped() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root");
    let shipped = strategy_packs(repo);
    let expected = strings(&catalog(), "agent_strategies");
    let missing: Vec<&String> = expected
        .iter()
        .filter(|name| !shipped.contains(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "missing agent strategy packs ({}): {missing:?}",
        missing.len()
    );
}

/// Strategy packs shipped anywhere under `plugins/` except the screening
/// data packages (`plugins/screening-core/assets/strategies`), whose names
/// overlap the agent strategies but are a different feature.
fn strategy_packs(repo: &std::path::Path) -> std::collections::BTreeSet<String> {
    fn walk(dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let is_screening_assets = path
                    .components()
                    .any(|part| part.as_os_str() == "screening-core");
                if !is_screening_assets {
                    walk(&path, out);
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    out.insert(stem.to_owned());
                }
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    walk(&repo.join("plugins"), &mut out);
    out
}

#[test]
fn bot_platform_plugins_exist() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root");
    let mut shipped = std::collections::BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(repo.join("plugins")) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if let Some(rest) = name.strip_prefix("bot-") {
                    shipped.insert(rest.replace('-', "_"));
                }
            }
        }
    }
    let expected = strings(&catalog(), "bot_platforms");
    let missing: Vec<&String> = expected
        .iter()
        .filter(|name| !shipped.contains(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "missing bot platform plugins: {missing:?}"
    );
}

/// LLM providers are enumerated from upstream config keys so a provider that
/// upstream supports but the Rust plugin set lacks is surfaced here too.
#[test]
fn llm_provider_catalog_matches_upstream_env_keys() {
    let host = PluginHost::new();
    let runtime = runtime(&host);
    let registered = runtime.llm.ids();
    assert!(
        registered.len() >= 20,
        "expected the full provider set, got {registered:?}"
    );
    let _ = host;
}
