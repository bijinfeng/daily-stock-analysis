//! Generic plugin lifecycle host: registration, dependency ordering, enablement and isolation.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use dsa_plugin_api::{
    parse_dependency, Plugin, PluginContext, PluginError, PluginId, PluginManifest, PluginState,
    Result,
};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginStatus {
    pub id: PluginId,
    pub name: String,
    pub version: String,
    pub state: PluginState,
    pub enabled: bool,
    pub capabilities: Vec<String>,
    pub requires: Vec<String>,
    pub provides: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HostReport {
    pub statuses: Vec<PluginStatus>,
    pub startup_order: Vec<PluginId>,
}

struct Entry {
    plugin: Box<dyn Plugin>,
    state: PluginState,
    enabled: bool,
}

pub struct PluginHost {
    entries: Mutex<BTreeMap<PluginId, Entry>>,
    enabled_overrides: Mutex<HashMap<PluginId, bool>>,
    started: Mutex<Vec<PluginId>>,
    enable_listeners: Mutex<Vec<std::sync::Arc<dyn Fn(&str, bool) + Send + Sync>>>,
}

impl Default for PluginHost {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginHost {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
            enabled_overrides: Mutex::new(HashMap::new()),
            started: Mutex::new(Vec::new()),
            enable_listeners: Mutex::new(Vec::new()),
        }
    }

    /// Registers a callback invoked after `set_enabled` changes a plugin's
    /// enablement. Used by the server to keep domain registries in sync with
    /// host-level plugin toggles.
    pub fn on_enabled_change(&self, listener: impl Fn(&str, bool) + Send + Sync + 'static) {
        self.enable_listeners
            .lock()
            .expect("plugin listeners poisoned")
            .push(std::sync::Arc::new(listener));
    }

    pub fn register(&self, plugin: Box<dyn Plugin>) -> Result<()> {
        let manifest = plugin.manifest().clone();
        manifest.validate()?;
        let mut entries = self.entries.lock().expect("plugin registry poisoned");
        if entries.contains_key(&manifest.id) {
            return Err(PluginError::DuplicatePlugin(manifest.id));
        }
        let enabled = plugin.manifest().default_enabled;
        entries.insert(
            manifest.id,
            Entry {
                plugin,
                state: if enabled {
                    PluginState::Registered
                } else {
                    PluginState::Disabled
                },
                enabled,
            },
        );
        Ok(())
    }

    /// Checks all dependency requirements and returns a deterministic topological startup order.
    pub fn resolve_order(&self, requested: Option<&[PluginId]>) -> Result<Vec<PluginId>> {
        let entries = self.entries.lock().expect("plugin registry poisoned");
        let manifests: BTreeMap<PluginId, PluginManifest> = entries
            .iter()
            .map(|(id, entry)| (id.clone(), entry.plugin.manifest().clone()))
            .collect();
        self.validate_dependencies(&manifests)?;

        let candidates: BTreeSet<PluginId> = requested
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_else(|| entries.keys().cloned().collect());
        let mut order = Vec::new();
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for id in &candidates {
            self.visit(id, &manifests, &mut visiting, &mut visited, &mut order)?;
        }
        Ok(order)
    }

    fn validate_dependencies(&self, manifests: &BTreeMap<PluginId, PluginManifest>) -> Result<()> {
        let provisions: BTreeSet<String> = manifests
            .values()
            .flat_map(|m| m.provides.iter().cloned())
            .collect();
        for (id, manifest) in manifests {
            for raw in &manifest.requires {
                let dep = parse_dependency(raw)?;
                let Some(target) = manifests.get(&dep.id) else {
                    if provisions.contains(&dep.id) || dep.id.starts_with("service:") {
                        continue;
                    }
                    return Err(if dep.id.contains('.') {
                        PluginError::MissingProvision {
                            plugin: id.clone(),
                            provision: dep.id.clone(),
                        }
                    } else {
                        PluginError::MissingDependency {
                            plugin: id.clone(),
                            dependency: dep.id.clone(),
                        }
                    });
                };
                let requirement = if dep.requirement == "*" {
                    VersionReq::STAR
                } else {
                    VersionReq::parse(&dep.requirement).map_err(|e| {
                        PluginError::InvalidManifest {
                            plugin: id.clone(),
                            message: format!("invalid requirement: {e}"),
                        }
                    })?
                };
                let version = Version::parse(&target.version).map_err(|e| {
                    PluginError::InvalidManifest {
                        plugin: target.id.clone(),
                        message: format!("invalid version: {e}"),
                    }
                })?;
                if !requirement.matches(&version) {
                    return Err(PluginError::IncompatibleDependency {
                        plugin: id.clone(),
                        dependency: dep.id,
                        requirement: dep.requirement,
                    });
                }
            }
        }
        Ok(())
    }

    fn visit(
        &self,
        id: &str,
        manifests: &BTreeMap<PluginId, PluginManifest>,
        visiting: &mut BTreeSet<PluginId>,
        visited: &mut BTreeSet<PluginId>,
        order: &mut Vec<PluginId>,
    ) -> Result<()> {
        if visited.contains(id) {
            return Ok(());
        }
        if !visiting.insert(id.to_owned()) {
            return Err(PluginError::DependencyCycle(id.to_owned()));
        }
        if let Some(manifest) = manifests.get(id) {
            for raw in &manifest.requires {
                let dep = parse_dependency(raw)?;
                if manifests.contains_key(&dep.id) {
                    self.visit(&dep.id, manifests, visiting, visited, order)?;
                }
            }
        }
        visiting.remove(id);
        visited.insert(id.to_owned());
        order.push(id.to_owned());
        Ok(())
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        {
            let mut entries = self.entries.lock().expect("plugin registry poisoned");
            let entry = entries
                .get_mut(id)
                .ok_or_else(|| PluginError::NotFound(id.to_owned()))?;
            entry.enabled = enabled;
            if !enabled {
                entry.state = PluginState::Disabled;
            } else if entry.state == PluginState::Disabled {
                entry.state = PluginState::Registered;
            }
            self.enabled_overrides
                .lock()
                .expect("overrides poisoned")
                .insert(id.to_owned(), enabled);
        }
        let listeners: Vec<_> = self
            .enable_listeners
            .lock()
            .expect("plugin listeners poisoned")
            .clone();
        for listener in listeners {
            listener(id, enabled);
        }
        Ok(())
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.entries
            .lock()
            .expect("plugin registry poisoned")
            .get(id)
            .is_some_and(|entry| entry.enabled)
    }

    pub async fn init(&self) -> Result<Vec<PluginId>> {
        let order = self.resolve_order(None)?;
        for id in &order {
            let enabled = self.is_enabled(id);
            if !enabled {
                continue;
            }
            let manifest = {
                let entries = self.entries.lock().expect("plugin registry poisoned");
                entries
                    .get(id)
                    .expect("resolved plugin exists")
                    .plugin
                    .manifest()
                    .clone()
            };
            let ctx = PluginContext {
                config: serde_json::Value::Object(Default::default()),
                granted_capabilities: manifest.capabilities.clone(),
            };
            let dependency_failed = {
                let entries = self.entries.lock().expect("plugin registry poisoned");
                manifest.requires.iter().any(|raw| {
                    parse_dependency(raw).ok().is_some_and(|dep| {
                        entries.get(&dep.id).is_some_and(|target| {
                            matches!(target.state, PluginState::Failed(_) | PluginState::Disabled)
                        })
                    })
                })
            };
            if dependency_failed {
                if let Some(entry) = self
                    .entries
                    .lock()
                    .expect("plugin registry poisoned")
                    .get_mut(id)
                {
                    entry.state = PluginState::Failed(
                        "dependency is disabled or failed to initialize".into(),
                    );
                }
                continue;
            }
            let mut entry = self
                .entries
                .lock()
                .expect("plugin registry poisoned")
                .remove(id)
                .expect("resolved plugin exists");
            match entry.plugin.init(&ctx).await {
                Ok(()) => entry.state = PluginState::Initialized,
                Err(error) => {
                    // Initialization failure is isolated: the plugin is marked failed, its dependants fail fast,
                    // and unrelated plugins continue to initialize.
                    entry.state = PluginState::Failed(error.to_string());
                }
            }
            self.entries
                .lock()
                .expect("plugin registry poisoned")
                .insert(id.clone(), entry);
        }
        Ok(order)
    }

    pub async fn start(&self) -> Result<Vec<PluginId>> {
        let order = self.resolve_order(None)?;
        let mut started = Vec::new();
        for id in &order {
            if !self.is_enabled(id) {
                continue;
            }
            let manifest = {
                let entries = self.entries.lock().expect("plugin registry poisoned");
                let entry = entries.get(id).expect("resolved plugin exists");
                if matches!(entry.state, PluginState::Failed(_)) {
                    continue;
                }
                entry.plugin.manifest().clone()
            };
            let ctx = PluginContext {
                config: serde_json::Value::Object(Default::default()),
                granted_capabilities: manifest.capabilities.clone(),
            };
            let dependency_failed = {
                let entries = self.entries.lock().expect("plugin registry poisoned");
                manifest.requires.iter().any(|raw| {
                    parse_dependency(raw).ok().is_some_and(|dep| {
                        entries.get(&dep.id).is_some_and(|target| {
                            matches!(target.state, PluginState::Failed(_) | PluginState::Disabled)
                        })
                    })
                })
            };
            if dependency_failed {
                if let Some(entry) = self
                    .entries
                    .lock()
                    .expect("plugin registry poisoned")
                    .get_mut(id)
                {
                    entry.state = PluginState::Failed(
                        "dependency is disabled or failed to start".into(),
                    );
                }
                continue;
            }
            let mut entry = self
                .entries
                .lock()
                .expect("plugin registry poisoned")
                .remove(id)
                .expect("resolved plugin exists");
            match entry.plugin.start(&ctx).await {
                Ok(()) => {
                    entry.state = PluginState::Running;
                    started.push(id.clone());
                }
                Err(error) => entry.state = PluginState::Failed(error.to_string()),
            }
            self.entries
                .lock()
                .expect("plugin registry poisoned")
                .insert(id.clone(), entry);
        }
        *self.started.lock().expect("started poisoned") = started.clone();
        Ok(started)
    }

    /// Stops running plugins in reverse startup order. A stop failure does not prevent the rest.
    pub async fn stop_all(&self) -> Result<Vec<PluginId>> {
        let started = self.started.lock().expect("started poisoned").clone();
        let mut stopped = Vec::new();
        for id in started.into_iter().rev() {
            let manifest = {
                let entries = self.entries.lock().expect("plugin registry poisoned");
                let Some(entry) = entries.get(&id) else { continue };
                entry.plugin.manifest().clone()
            };
            let ctx = PluginContext {
                config: serde_json::Value::Object(Default::default()),
                granted_capabilities: manifest.capabilities.clone(),
            };
            let mut entry = self
                .entries
                .lock()
                .expect("plugin registry poisoned")
                .remove(&id);
            if let Some(entry_ref) = entry.as_mut() {
                match entry_ref.plugin.stop(&ctx).await {
                    Ok(()) => entry_ref.state = PluginState::Stopped,
                    Err(error) => entry_ref.state = PluginState::Failed(error.to_string()),
                }
                stopped.push(id.clone());
            }
            if let Some(entry) = entry {
                self.entries
                    .lock()
                    .expect("plugin registry poisoned")
                    .insert(id, entry);
            }
        }
        self.started.lock().expect("started poisoned").clear();
        Ok(stopped)
    }

    pub fn report(&self) -> HostReport {
        let entries = self.entries.lock().expect("plugin registry poisoned");
        let statuses = entries
            .iter()
            .map(|(id, entry)| {
                let manifest = entry.plugin.manifest();
                PluginStatus {
                    id: id.clone(),
                    name: manifest.name.clone(),
                    version: manifest.version.clone(),
                    state: entry.state.clone(),
                    enabled: entry.enabled,
                    capabilities: manifest.capabilities.iter().cloned().collect(),
                    requires: manifest.requires.clone(),
                    provides: manifest.provides.clone(),
                }
            })
            .collect();
        HostReport {
            statuses,
            startup_order: self.started.lock().expect("started poisoned").clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_plugin_api::LifecyclePhase;
    use std::sync::Arc;
    use async_trait::async_trait;
    use dsa_plugin_api::{Plugin, PluginManifest};

    struct FakePlugin {
        manifest: PluginManifest,
        fail_init: bool,
        log: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl Plugin for FakePlugin {
        fn manifest(&self) -> &PluginManifest {
            &self.manifest
        }

        async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
            if self.fail_init {
                return Err(PluginError::Lifecycle {
                    plugin: self.manifest.id.clone(),
                    phase: LifecyclePhase::Init,
                    message: "boom".into(),
                });
            }
            self.log.lock().unwrap().push(format!("init:{}", self.manifest.id));
            Ok(())
        }

        async fn start(&mut self, _ctx: &PluginContext) -> Result<()> {
            self.log.lock().unwrap().push(format!("start:{}", self.manifest.id));
            Ok(())
        }

        async fn stop(&mut self, _ctx: &PluginContext) -> Result<()> {
            self.log.lock().unwrap().push(format!("stop:{}", self.manifest.id));
            Ok(())
        }
    }

    fn fake(
        id: &str,
        requires: &[&str],
        fail_init: bool,
        log: &Arc<Mutex<Vec<String>>>,
    ) -> Box<dyn Plugin> {
        Box::new(FakePlugin {
            manifest: requires.iter().fold(PluginManifest::builder(id), |builder, requirement| {
                builder.requires(*requirement)
            }).build(),
            fail_init,
            log: log.clone(),
        })
    }

    #[test]
    fn resolves_dependencies_before_dependants() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        host.register(fake("market.tushare", &["market-core@^0.1"], false, &log)).unwrap();
        host.register(fake("market-core", &[], false, &log)).unwrap();
        let order = host.resolve_order(None).unwrap();
        assert_eq!(order, vec!["market-core", "market.tushare"]);
    }

    #[test]
    fn detects_dependency_cycles() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        host.register(fake("a", &["b"], false, &log)).unwrap();
        host.register(fake("b", &["a"], false, &log)).unwrap();
        assert!(matches!(host.resolve_order(None), Err(PluginError::DependencyCycle(_))));
    }

    #[tokio::test]
    async fn disabled_plugins_are_not_started() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        host.register(fake("market-core", &[], false, &log)).unwrap();
        host.register(fake("market.tushare", &["market-core"], false, &log)).unwrap();
        host.set_enabled("market.tushare", false).unwrap();
        assert!(host.start().await.unwrap().contains(&"market-core".to_owned()));
        assert!(!host.start().await.unwrap().contains(&"market.tushare".to_owned()));
    }

    #[tokio::test]
    async fn failed_plugin_is_isolated_and_reported() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        host.register(fake("broken", &[], true, &log)).unwrap();
        host.register(fake("healthy", &[], false, &log)).unwrap();
        host.init().await.unwrap();
        let report = host.report();
        let broken = report.statuses.iter().find(|s| s.id == "broken").unwrap();
        let healthy = report.statuses.iter().find(|s| s.id == "healthy").unwrap();
        assert!(matches!(broken.state, PluginState::Failed(_)));
        assert_eq!(healthy.state, PluginState::Initialized);
    }

    #[tokio::test]
    async fn stops_in_reverse_order() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        host.register(fake("base", &[], false, &log)).unwrap();
        host.register(fake("child", &["base"], false, &log)).unwrap();
        host.start().await.unwrap();
        let stopped = host.stop_all().await.unwrap();
        assert_eq!(stopped, vec!["child", "base"]);
    }

    #[tokio::test]
    async fn dependants_are_isolated_when_dependency_fails() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        host.register(fake("base", &[], true, &log)).unwrap();
        host.register(fake("child", &["base"], false, &log)).unwrap();
        host.init().await.unwrap();
        let report = host.report();
        let child = report.statuses.iter().find(|s| s.id == "child").unwrap();
        assert!(matches!(child.state, PluginState::Failed(_)));
    }

    #[test]
    fn provision_only_dependency_is_accepted() {
        let host = PluginHost::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let provider = PluginManifest::builder("market-core")
            .provides("market.registry")
            .build();
        host.register(Box::new(FakePlugin {
            manifest: provider,
            fail_init: false,
            log: log.clone(),
        }))
        .unwrap();
        host.register(fake("consumer", &["market.registry"], false, &log))
            .unwrap();
        assert!(host.resolve_order(None).is_ok());
    }
}

