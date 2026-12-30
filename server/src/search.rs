//! Composition of the search domain: `search-core` plus one compiled-in plugin
//! per provider. Providers read the same environment keys as the original
//! Python application.

use std::sync::Arc;

use dsa_plugin_host::PluginHost;
use dsa_service_http::HttpClient;
use search_core::{SearchCore, SearchRegistry};

/// Registers `search-core` and every compiled-in provider plugin, returning the
/// registry that intelligence sources and other provider-neutral callers route
/// through.
pub fn register_search_plugins(
    host: &PluginHost,
    transport: Arc<dyn HttpClient>,
) -> SearchRegistry {
    let core = SearchCore::new();
    let registry = core.registry.clone();
    if let Err(error) = host.register(Box::new(core)) {
        tracing::warn!(%error, "failed to register search-core");
    }

    macro_rules! provider {
        ($feature:literal, $crate_name:ident) => {
            #[cfg(feature = $feature)]
            {
                let provider = $crate_name::build(transport.clone());
                let shared = Arc::new(provider.clone()) as Arc<dyn search_core::SearchProvider>;
                let descriptor = shared.descriptor();
                let manifest_id = descriptor.plugin_id;
                let provider_id = descriptor.id;
                registry.register(shared);
                let registry_for_host = registry.clone();
                host.on_enabled_change(move |changed, enabled| {
                    if changed == manifest_id {
                        registry_for_host.set_enabled(&provider_id, enabled);
                    }
                });
                if let Err(error) = host.register(Box::new(provider)) {
                    tracing::warn!(
                        %error,
                        "failed to register {} provider plugin",
                        stringify!($crate_name)
                    );
                }
            }
        };
    }

    provider!("search-bocha", search_bocha);
    provider!("search-tavily", search_tavily);
    provider!("search-brave", search_brave);
    provider!("search-serpapi", search_serpapi);
    provider!("search-minimax", search_minimax);
    provider!("search-searxng", search_searxng);
    provider!("search-sentiment", search_sentiment);

    registry.set_priority([
        "bocha",
        "tavily",
        "brave",
        "serpapi",
        "minimax",
        "searxng",
        "sentiment",
    ]);
    registry
}
