//! Google Vertex AI LLM provider plugin for `llm-core`.
//!
//! Supports Vertex Express mode (`VERTEXAI_API_KEY`, sent as `x-goog-api-key`)
//! and regional endpoints built from `VERTEXAI_PROJECT` / `VERTEXAI_LOCATION`.
//! Application-default-credentials token refresh is not implemented; set
//! `VERTEXAI_API_KEY` in that case.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{env, first_env, keys, models};
use llm_core::{GenericProvider, LlmProtocol, ProviderConfig, UsageSink};

/// Provider id without the `llm.` prefix; the plugin id is `llm.vertex`.
pub const ID: &str = "vertex";

/// Builds the provider configuration from the process environment.
pub fn config() -> ProviderConfig {
    let project = first_env(&["VERTEXAI_PROJECT", "GOOGLE_CLOUD_PROJECT", "GCLOUD_PROJECT"]);
    let location = env("VERTEXAI_LOCATION").unwrap_or_else(|| "us-central1".to_owned());
    let base = match (&project, env("VERTEXAI_API_KEY").is_some()) {
        (Some(project), _) => format!(
            "https://{location}-aiplatform.googleapis.com/v1/projects/{project}/locations/{location}/publishers/google"
        ),
        (None, true) => "https://aiplatform.googleapis.com/v1/publishers/google".to_owned(),
        (None, false) => String::new(),
    };
    let (model_list, default_model) = models(&["VERTEXAI_MODEL"], "gemini-2.5-pro");
    ProviderConfig::new(ID, "Google Vertex AI", LlmProtocol::Vertex)
        .with_base_url(base)
        .with_models(model_list, default_model)
        .with_keys(keys(&["VERTEXAI_API_KEY"]))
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
        assert_eq!(manifest.id, "llm.vertex");
        assert_eq!(llm_core::LlmProvider::descriptor(&provider).protocol, "vertex");
    }
}
