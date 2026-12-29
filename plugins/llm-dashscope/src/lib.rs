//! DashScope (Qwen) LLM provider plugin for `llm-core`.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{first_env, keys, models};
use llm_core::{GenericProvider, LlmProtocol, ProviderConfig, UsageSink};

/// Provider id without the `llm.` prefix; the plugin id is `llm.dashscope`.
pub const ID: &str = "dashscope";

/// Builds the provider configuration from the process environment.
pub fn config() -> ProviderConfig {
    let (model_list, default_model) = models(&["LLM_DASHSCOPE_MODELS"], "qwen3.7-plus");
    ProviderConfig::new(ID, "DashScope (Qwen)", LlmProtocol::OpenAi)
        .with_base_url(first_env(&["LLM_DASHSCOPE_BASE_URL", "DASHSCOPE_API_BASE"]).unwrap_or_else(|| "https://dashscope.aliyuncs.com/compatible-mode/v1".to_owned()))
        .with_models(model_list, default_model)
        .with_keys(keys(&["LLM_DASHSCOPE_API_KEY", "LLM_DASHSCOPE_API_KEYS", "DASHSCOPE_API_KEY"]))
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
        assert_eq!(manifest.id, "llm.dashscope");
        assert!(manifest.requires.iter().any(|r| r == "llm-core@^0.1"));
        assert!(manifest.provides.iter().any(|p| p == "llm.provider"));
        let descriptor = llm_core::LlmProvider::descriptor(&provider);
        assert_eq!(descriptor.id, "dashscope");
        assert_eq!(descriptor.protocol, "openai");
    }
}
