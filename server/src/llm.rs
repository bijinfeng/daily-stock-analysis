//! Composition of the LLM domain: `llm-core` plus one compiled-in plugin per
//! provider. Each provider reads the same environment variables the original
//! Python application used, so existing `.env` files keep working.

use std::sync::Arc;

use dsa_plugin_host::PluginHost;
use dsa_service_http::HttpClient;
use llm_core::{LlmCore, LlmRegistry, UsageSink};

/// Registers `llm-core` and every compiled-in provider plugin, returning the
/// registry that provider-neutral code (`agent-core`, API layer) routes through.
pub fn register_llm_plugins(
    host: &PluginHost,
    transport: Arc<dyn HttpClient>,
    usage: Option<Arc<dyn UsageSink>>,
) -> LlmRegistry {
    let core = LlmCore::new();
    let registry = core.registry.clone();
    if let Err(error) = host.register(Box::new(core)) {
        tracing::warn!(%error, "failed to register llm-core");
    }

    macro_rules! provider {
        ($feature:literal, $crate_name:ident) => {
            #[cfg(feature = $feature)]
            {
                let provider = $crate_name::build(transport.clone(), usage.clone());
                let shared = Arc::new(provider.clone()) as Arc<dyn llm_core::LlmProvider>;
                let manifest_id = format!("llm.{}", shared.descriptor().id);
                let provider_id = shared.descriptor().id;
                registry.register(shared);
                let registry_for_host = registry.clone();
                host.on_enabled_change(move |changed, enabled| {
                    if changed == manifest_id {
                        registry_for_host.set_enabled(&provider_id, enabled);
                    }
                });
                if let Err(error) = host.register(Box::new(provider)) {
                    tracing::warn!(%error, "failed to register {} provider plugin", stringify!($crate_name));
                }
            }
        };
    }

    provider!("llm-ollama", llm_ollama);
    provider!("llm-local-cli", llm_local_cli);
    provider!("llm-modelflare", llm_modelflare);
    provider!("llm-openai", llm_openai);
    provider!("llm-deepseek", llm_deepseek);
    provider!("llm-anthropic", llm_anthropic);
    provider!("llm-gemini", llm_gemini);
    provider!("llm-dashscope", llm_dashscope);
    provider!("llm-x6ai", llm_x6ai);
    provider!("llm-zhipu", llm_zhipu);
    provider!("llm-moonshot", llm_moonshot);
    provider!("llm-minimax", llm_minimax);
    provider!("llm-volcengine", llm_volcengine);
    provider!("llm-siliconflow", llm_siliconflow);
    provider!("llm-openrouter", llm_openrouter);
    provider!("llm-requesty", llm_requesty);
    provider!("llm-aihubmix", llm_aihubmix);
    provider!("llm-anspire", llm_anspire);
    provider!("llm-custom", llm_custom);
    provider!("llm-azure", llm_azure);
    provider!("llm-vertex", llm_vertex);
    provider!("llm-bedrock", llm_bedrock);

    registry
}
