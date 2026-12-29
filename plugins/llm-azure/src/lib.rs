//! Azure OpenAI LLM provider plugin for `llm-core`.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{env, first_env, keys};
use llm_core::{GenericProvider, LlmProtocol, ProviderConfig, UsageSink};

/// Provider id without the `llm.` prefix; the plugin id is `llm.azure`.
pub const ID: &str = "azure";

/// Builds the provider configuration from the process environment.
///
/// `AZURE_AD_TOKEN` switches to Entra bearer auth; otherwise `AZURE_API_KEY`
/// is sent in the `api-key` header. The model is the deployment name.
pub fn config() -> ProviderConfig {
    let base = first_env(&["AZURE_API_BASE", "AZURE_OPENAI_ENDPOINT"]).unwrap_or_default();
    let version = env("AZURE_API_VERSION").unwrap_or_else(|| "2024-10-21".to_owned());
    let mut deployment = first_env(&["AZURE_MODEL", "LITELLM_MODEL"]).unwrap_or_default();
    if let Some(rest) = deployment.strip_prefix("azure/") {
        deployment = rest.to_owned();
    }
    let model_list = if deployment.is_empty() {
        Vec::new()
    } else {
        vec![deployment.clone()]
    };
    let ad_token = env("AZURE_AD_TOKEN");
    let mut config = ProviderConfig::new(ID, "Azure OpenAI", LlmProtocol::Azure)
        .with_base_url(base)
        .with_models(model_list, deployment)
        .with_api_version(version);
    match ad_token {
        Some(token) => {
            config = config.with_keys(vec![token]).with_azure_ad_token(true);
        }
        None => {
            config = config.with_keys(keys(&["AZURE_API_KEY"]));
        }
    }
    config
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
    use dsa_plugin_api::Plugin;
    use dsa_service_http::FixtureTransport;

    #[test]
    fn manifest_is_scoped_to_llm_core() {
        let provider = build(Arc::new(FixtureTransport::default()), None);
        let manifest = provider.manifest();
        assert_eq!(manifest.id, "llm.azure");
        assert!(manifest.requires.iter().any(|r| r == "llm-core@^0.1"));
        assert_eq!(llm_core::LlmProvider::descriptor(&provider).protocol, "azure");
    }
}
