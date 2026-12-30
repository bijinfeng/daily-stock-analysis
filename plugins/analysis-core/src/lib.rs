//! Analysis domain kernel and compiled-in plugin.
//!
//! This crate owns deterministic analysis artifacts: action normalization,
//! report/history projection, Markdown rendering, and rule-based market
//! sentiment snapshots. LLM generation, market-data fetching, notifications,
//! and background task execution remain ports owned by phase-4 plugins.

pub mod action;
pub mod cross_asset;
pub mod diagnostics;
pub mod error;
pub mod etf_rotation;
pub mod export;
pub mod fundamentals;
pub mod history;
pub mod pipeline;
pub mod report;
pub mod sentiment;
pub mod service;
pub mod share;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_storage::Database;
use std::sync::Arc;

#[derive(Clone)]
pub struct AnalysisCore {
    manifest: PluginManifest,
    database: Arc<Database>,
}

impl AnalysisCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("analysis-core")
                .name("Analysis Core")
                .description(
                    "Deterministic report, history, decision-action and market-sentiment rules",
                )
                .provides("analysis.core")
                .capability("storage.sqlite:analysis")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> service::AnalysisService {
        service::AnalysisService::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for AnalysisCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}
