//! Decision-signals domain kernel: signal CRUD, score/action policy,
//! guardrails, lifecycle, outcomes, statistics and reassessment.

pub mod models;
pub mod outcomes;
pub mod policy;
pub mod reassess;
pub mod service;

use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_storage::Database;

use crate::models::{OutcomeRunInput, ReassessInput, ReassessResponse, Result, SignalInput, SignalWriteResult};
use crate::outcomes::OutcomeService;
use crate::service::SignalService;

/// Attached service handle exposed to the API layer (and other plugins).
#[derive(Clone)]
pub struct DecisionSignals {
    pub database: Arc<Database>,
}

impl DecisionSignals {
    pub fn new(database: Arc<Database>) -> Self {
        Self { database }
    }

    pub fn signals(&self) -> SignalService {
        SignalService::new(self.database.clone())
    }

    pub fn outcomes(&self) -> OutcomeService {
        OutcomeService::new(self.database.clone())
    }

    pub fn create_signal(&self, input: &SignalInput) -> Result<SignalWriteResult> {
        self.signals().create_signal(input)
    }

    pub fn run_outcomes(&self, input: &OutcomeRunInput) -> Result<crate::models::OutcomeRunResult> {
        self.outcomes().run_outcomes(input)
    }

    pub fn reassess(&self, input: &ReassessInput) -> Result<ReassessResponse> {
        reassess::reassess(&self.database, input)
    }
}

#[derive(Clone)]
pub struct DecisionSignalsCore {
    manifest: PluginManifest,
    pub database: Arc<Database>,
}

impl DecisionSignalsCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("decision-signals-core")
                .name("Decision Signals Core")
                .description(
                    "Decision signals: canonical score/action scale, guardrails, lifecycle, \
                     outcomes, statistics, review memory and reassessment",
                )
                .provides("decision.signals.service")
                .capability("storage.sqlite:decision_signals")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> DecisionSignals {
        DecisionSignals::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for DecisionSignalsCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_plugin_host::PluginHost;

    #[test]
    fn manifest_declares_service_and_capability() {
        let db = Arc::new(Database::in_memory().unwrap());
        let plugin = DecisionSignalsCore::new(db);
        let manifest = plugin.manifest();
        assert_eq!(manifest.id, "decision-signals-core");
        assert!(manifest.provides.contains(&"decision.signals.service".to_owned()));
        assert!(manifest.capabilities.contains("storage.sqlite:decision_signals"));
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn host_registers_plugin_default_enabled() {
        let db = Arc::new(Database::in_memory().unwrap());
        let host = PluginHost::new();
        host.register(Box::new(DecisionSignalsCore::new(db))).unwrap();
        assert!(host.is_enabled("decision-signals-core"));
    }
}

