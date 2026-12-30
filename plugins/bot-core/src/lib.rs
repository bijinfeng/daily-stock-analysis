//! Bot long-connection kernel: platform contract, normalized message model,
//! command dispatcher, SQLite session mapping and a transport-agnostic
//! connection runner.
//!
//! Core knows no vendor protocol. Each `bot-<platform>` plugin implements the
//! platform wire format (event parsing, reply building, auth and connection
//! setup) and exposes a [`BotPlatform`]; the host keeps platforms toggleable
//! and spawns long-connection loops only for configured, enabled platforms.

pub mod connection;
pub mod dispatcher;
pub mod model;
pub mod session;
pub mod ws;

pub use connection::{run_connection, run_platform_loop, BotRuntime};
pub use dispatcher::{help_text, parse_command, BotBackend, BotCommand, BotDispatcher};
pub use model::{
    BotConnection, BotError, BotMessage, BotPlatform, BotPlatformDescriptor, BotReply,
};
pub use session::{bot_session_id, BotHistoryEntry, BotSessionStore, BOT_SESSION_KIND};

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};

/// Registry of compiled-in bot platforms. Disabled or unconfigured platforms
/// stay registered so their status is visible in diagnostics.
#[derive(Clone, Default)]
pub struct BotRegistry {
    platforms: Arc<RwLock<Vec<RegisteredBot>>>,
}

struct RegisteredBot {
    platform: Arc<dyn BotPlatform>,
    enabled: bool,
}

impl BotRegistry {
    pub fn register(&self, platform: Arc<dyn BotPlatform>) {
        let mut guard = self.platforms.write().expect("bot registry poisoned");
        if let Some(existing) = guard
            .iter_mut()
            .find(|entry| entry.platform.id() == platform.id())
        {
            existing.platform = platform;
            return;
        }
        guard.push(RegisteredBot {
            platform,
            enabled: true,
        });
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) {
        let normalized = id.strip_prefix("bot.").unwrap_or(id);
        let mut guard = self.platforms.write().expect("bot registry poisoned");
        for entry in guard.iter_mut() {
            let platform = &entry.platform;
            if platform.id() == normalized
                || platform.id() == id
                || platform.manifest_id() == id
            {
                entry.enabled = enabled;
            }
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        let normalized = id.strip_prefix("bot.").unwrap_or(id);
        let guard = self.platforms.read().expect("bot registry poisoned");
        guard
            .iter()
            .find(|entry| entry.platform.id() == normalized || entry.platform.id() == id)
            .map(|entry| entry.enabled)
            .unwrap_or(false)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn BotPlatform>> {
        let normalized = id.strip_prefix("bot.").unwrap_or(id);
        let guard = self.platforms.read().expect("bot registry poisoned");
        guard
            .iter()
            .find(|entry| entry.platform.id() == normalized || entry.platform.id() == id)
            .map(|entry| entry.platform.clone())
    }

    pub fn descriptors(&self) -> Vec<BotPlatformDescriptor> {
        let guard = self.platforms.read().expect("bot registry poisoned");
        guard
            .iter()
            .map(|entry| {
                let platform = &entry.platform;
                BotPlatformDescriptor {
                    id: platform.id().to_owned(),
                    plugin_id: platform.manifest_id().to_owned(),
                    display_name: platform.display_name().to_owned(),
                    configured: platform.is_configured(),
                    enabled: entry.enabled,
                }
            })
            .collect()
    }

    pub fn ids(&self) -> Vec<String> {
        self.descriptors().into_iter().map(|item| item.id).collect()
    }

    /// Platforms that are both enabled in the host and fully configured.
    pub fn active_platforms(&self) -> Vec<Arc<dyn BotPlatform>> {
        let guard = self.platforms.read().expect("bot registry poisoned");
        guard
            .iter()
            .filter(|entry| entry.enabled && entry.platform.is_configured())
            .map(|entry| entry.platform.clone())
            .collect()
    }
}

/// `bot-core` plugin exposing the shared bot contract.
pub struct BotCore {
    manifest: PluginManifest,
    pub registry: BotRegistry,
}

impl BotCore {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builder("bot-core")
                .name("Bot Kernel")
                .description("Bot long-connection contract, dispatcher and session registry")
                .provides("bot.contract")
                .capability("network.http")
                .build(),
            registry: BotRegistry::default(),
        }
    }

    pub fn registry(&self) -> BotRegistry {
        self.registry.clone()
    }
}

impl Default for BotCore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Plugin for BotCore {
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
    use crate::model::{BotConnection, BotMessage, BotReply};
    use serde_json::Value;

    struct DummyPlatform {
        id: &'static str,
        manifest_id: &'static str,
        configured: bool,
    }

    #[async_trait]
    impl BotPlatform for DummyPlatform {
        fn id(&self) -> &str {
            self.id
        }

        fn manifest_id(&self) -> &str {
            self.manifest_id
        }

        fn display_name(&self) -> &str {
            "Dummy"
        }

        fn is_configured(&self) -> bool {
            self.configured
        }

        async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError> {
            Err(BotError::Unsupported("dummy".into()))
        }

        fn parse_event(&self, _event: &Value) -> Result<Option<BotMessage>, BotError> {
            Ok(None)
        }

        async fn send_reply(&self, _reply: &BotReply) -> Result<(), BotError> {
            Ok(())
        }
    }

    #[test]
    fn core_manifest_and_registry_toggles() {
        let core = BotCore::new();
        assert_eq!(core.manifest().id, "bot-core");
        assert!(core.manifest().provides.contains(&"bot.contract".to_owned()));
        let registry = core.registry();
        registry.register(Arc::new(DummyPlatform {
            id: "dummy",
            manifest_id: "bot.dummy",
            configured: true,
        }));
        assert!(registry.is_enabled("dummy"));
        assert_eq!(registry.active_platforms().len(), 1);
        registry.set_enabled("bot.dummy", false);
        assert!(!registry.is_enabled("dummy"));
        assert!(registry.active_platforms().is_empty());
    }
}
