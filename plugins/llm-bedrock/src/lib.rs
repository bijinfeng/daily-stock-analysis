//! Amazon Bedrock OpenAI-compatible Chat Completions provider plugin.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{env, first_env, keys, models};
use llm_core::{GenericProvider, LlmProtocol, ProviderConfig, UsageSink};

/// Provider id without the `llm.` prefix; the plugin id is `llm.bedrock`.
pub const ID: &str = "bedrock";

/// Builds the provider configuration from the process environment.
pub fn config() -> ProviderConfig {
    let region = first_env(&["AWS_REGION", "AWS_DEFAULT_REGION"]).unwrap_or_else(|| "us-west-2".to_owned());
    let base = first_env(&["BEDROCK_BASE_URL"])
        .unwrap_or_else(|| format!("https://bedrock-runtime.{region}.amazonaws.com/openai/v1"));
    let mut default = first_env(&["BEDROCK_MODEL", "LITELLM_MODEL"]).unwrap_or_default();
    if let Some(rest) = default.strip_prefix("bedrock/") {
        default = rest.to_owned();
    }
    if default.trim().is_empty() {
        default = "openai.gpt-oss-20b-1:0".to_owned();
    }
    let (model_list, default_model) = {
        let (list, model) = models(&["BEDROCK_MODEL"], &default);
        if list.is_empty() {
            (vec![default.clone()], default.clone())
        } else {
            (list, model)
        }
    };
    let _ = env("AWS_PROFILE");
    ProviderConfig::new(ID, "Amazon Bedrock", LlmProtocol::Bedrock)
        .with_base_url(base)
        .with_models(model_list, default_model)
        .with_keys(keys(&["AWS_BEARER_TOKEN_BEDROCK"]))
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
        assert_eq!(provider.manifest().id, "llm.bedrock");
        assert_eq!(llm_core::LlmProvider::descriptor(&provider).protocol, "bedrock");
    }
}
