//! Backtest domain kernel and plugin.
//!
//! Two engines live here:
//! 1. [`engine`] is the 1:1 Rust port of upstream `BacktestEngine`.
//! 2. [`parameterized`] is the strategy-agnostic OHLC backtester used by the
//!    rewritten "historical backtest" workspace page.

pub mod engine;
pub mod parameterized;
pub mod service;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result};
use dsa_service_storage::Database;
use std::sync::Arc;

#[derive(Clone)]
pub struct BacktestCore {
    manifest: PluginManifest,
    pub database: Arc<Database>,
}

impl BacktestCore {
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            manifest: PluginManifest::builder("backtest-core")
                .name("Backtest Core")
                .description("Historical analysis evaluation and parameterized strategy backtests")
                .provides("backtest.engine")
                .capability("storage.sqlite:backtest")
                .build(),
            database,
        }
    }

    pub fn service(&self) -> service::BacktestService {
        service::BacktestService::new(self.database.clone())
    }
}

#[async_trait]
impl Plugin for BacktestCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}
