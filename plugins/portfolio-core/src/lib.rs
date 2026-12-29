//! Portfolio kernel: accounts, event ledger, FIFO/AVG replay and risk.

pub mod ledger;
pub mod import;
pub mod service;

use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_storage::Database;

#[derive(Clone)]
pub struct PortfolioCore {
    manifest: PluginManifest,
    pub database: Arc<Database>,
}

impl PortfolioCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("portfolio-core")
                .name("Portfolio Core")
                .description("Accounts, trade ledger, FIFO/AVG replay, snapshots and risk")
                .provides("portfolio.service")
                .capability("storage.sqlite:portfolio")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> service::PortfolioService {
        service::PortfolioService::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for PortfolioCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}
