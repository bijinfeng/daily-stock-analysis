//! Ollama (local) LLM provider plugin for `llm-core`.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{first_env, models};
use llm_core::{GenericProvider, LlmProtocol, ProviderConfig, UsageSink};

/// Provider id without the `llm.` prefix; the plugin id is `llm.ollama`.
pub const ID: &str = "ollama";

/// Builds the provider configuration from the process environment.
pub fn config() -> ProviderConfig {
    let (model_list, default_model) = models(&["LLM_OLLAMA_MODELS", "OLLAMA_MODEL"], "qwen3:8b");
    ProviderConfig::new(ID, "Ollama (local)", LlmProtocol::Ollama)
        .with_base_url(first_env(&["LLM_OLLAMA_BASE_URL", "OLLAMA_API_BASE"]).unwrap_or_else(|| "http://localhost:11434".to_owned()))
        .with_models(model_list, default_model)
}

/// Builds the compiled-in provider plugin bound to the shared HTTP transport.
pub fn build(
    transport: Arc<dyn HttpClient>,
    usage: Option<Arc<dyn UsageSink>>,
) -> GenericProvider {
    GenericProvider::new(config(), transport, usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsa_service_http::FixtureTransport;

    #[test]
    fn manifest_is_scoped_to_llm_core() {
        let provider = build(Arc::new(FixtureTransport::default()), None);
        let manifest = dsa_plugin_api::Plugin::manifest(&provider);
        assert_eq!(manifest.id, "llm.ollama");
        assert!(manifest.requires.iter().any(|r| r == "llm-core@^0.1"));
        assert!(manifest.provides.iter().any(|p| p == "llm.provider"));
        let descriptor = llm_core::LlmProvider::descriptor(&provider);
        assert_eq!(descriptor.id, "ollama");
        assert_eq!(descriptor.protocol, "ollama");
    }
}
