//! Alert domain kernel: rule CRUD, indicator evaluation and trigger history.

pub mod indicators;
pub mod service;
pub mod worker;

use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_storage::Database;

#[derive(Clone)]
pub struct AlertCore {
    manifest: PluginManifest,
    pub database: Arc<Database>,
}

impl AlertCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("alert-core")
                .name("Alert Core")
                .description("Price, volume and technical-indicator alert rules and triggers")
                .provides("alert.service")
                .capability("storage.sqlite:alerts")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> service::AlertService {
        service::AlertService::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for AlertCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}
