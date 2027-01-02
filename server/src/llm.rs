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
    let transport = transport.without_redirects().unwrap_or(transport);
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

/// Saved settings override one compiled provider. Defaults are non-secret
/// descriptors; draft builds never read environment variables or share key routers.
pub fn settings_builder(
    registry: &LlmRegistry,
    transport: Arc<dyn HttpClient>,
    usage: Option<Arc<dyn UsageSink>>,
) -> dsa_service_system_api::LlmSettingsBuilder {
    let transport = transport.without_redirects().unwrap_or(transport);
    let descriptors = registry.descriptors();
    dsa_service_system_api::LlmSettingsBuilder(Arc::new(move |values, live_usage| {
        use llm_core::{GenericProvider, LlmProtocol, ProviderConfig};
        use serde_json::Value;
        let text = |key: &str| values.get(key).and_then(Value::as_str).unwrap_or("");
        let id = text("llm_provider");
        let descriptor = descriptors
            .iter()
            .find(|d| d.id == id)
            .ok_or("registered provider required")?;
        let protocol = if text("llm_protocol").is_empty() {
            descriptor.protocol.as_str()
        } else {
            text("llm_protocol")
        };
        let protocol = match protocol {
            "openai" => LlmProtocol::OpenAi,
            "anthropic" => LlmProtocol::Anthropic,
            "gemini" => LlmProtocol::Gemini,
            "azure" => LlmProtocol::Azure,
            "ollama" => LlmProtocol::Ollama,
            _ => return Err(dsa_service_system_api::LlmSettingsBuildError::Unsupported),
        };
        let base = values
            .get("llm_base_url")
            .and_then(Value::as_str)
            .unwrap_or(&descriptor.base_url)
            .trim();
        if !(base.starts_with("http://") || base.starts_with("https://"))
            || base.chars().any(|ch| {
                ch.is_control() || ch.is_whitespace() || matches!(ch, '@' | '?' | '#' | '\\')
            })
        {
            return Err("invalid HTTP base URL".into());
        }
        let model = values
            .get("llm_model")
            .and_then(Value::as_str)
            .unwrap_or(&descriptor.default_model)
            .trim();
        let mut keys = Vec::new();
        if !text("llm_api_key").trim().is_empty() {
            keys.push(text("llm_api_key").trim().to_owned());
        }
        for key in values
            .get("llm_api_keys")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !key.trim().is_empty() && !keys.iter().any(|k| k == key.trim()) {
                keys.push(key.trim().to_owned());
            }
        }
        if keys
            .iter()
            .any(|key| key == "***" || key.chars().any(char::is_control))
        {
            return Err("invalid key".into());
        }
        let headers = values
            .get("llm_extra_headers")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|map| map.iter())
            .map(|(name, value)| {
                let value = value.as_str().ok_or("header value must be a string")?;
                let lower = name.to_ascii_lowercase();
                if name.is_empty()
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || value.chars().any(char::is_control)
                    || [
                        "host",
                        "connection",
                        "content-length",
                        "authorization",
                        "api-key",
                        "x-api-key",
                        "x-goog-api-key",
                    ]
                    .contains(&lower.as_str())
                {
                    return Err("invalid or reserved header");
                }
                Ok((name.clone(), value.to_owned()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if values.contains_key("llm_timeout_seconds") || values.contains_key("llm_surface") {
            return Err(dsa_service_system_api::LlmSettingsBuildError::Unsupported);
        }
        let enabled = values
            .get("llm_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let config = ProviderConfig::new(id, &descriptor.display_name, protocol)
            .with_base_url(base)
            .with_models([model], model)
            .with_keys(keys)
            .with_extra_headers(headers);
        // An incomplete saved configuration must replace old credentials too.
        // Readiness is reported by the registry, not by retaining the old provider.
        let draft = LlmRegistry::default();
        let checked_transport: Arc<dyn HttpClient> = Arc::new(
            dsa_service_llm_api::ShapeCheckedTransport::new(transport.clone(), protocol, false),
        );
        draft.register(Arc::new(GenericProvider::new(
            config,
            checked_transport,
            if live_usage { usage.clone() } else { None },
        )));
        let plugin_enabled = values
            .get("plugin_enabled")
            .and_then(Value::as_object)
            .and_then(|toggles| toggles.get(format!("llm.{id}").as_str()))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        draft.set_enabled(id, enabled && plugin_enabled);
        Ok(draft)
    }))
}

pub fn apply_saved_settings(
    host: &PluginHost,
    registry: &LlmRegistry,
    values: &std::collections::BTreeMap<String, serde_json::Value>,
    builder: &dsa_service_system_api::LlmSettingsBuilder,
) {
    if values.keys().any(|key| key.starts_with("llm_")) {
        match builder.build_saved(values, true) {
            Ok(draft) => {
                for descriptor in draft.descriptors() {
                    if let Some(provider) = draft.get(&descriptor.id) {
                        registry.register(provider);
                        registry.set_enabled(
                            &descriptor.id,
                            descriptor.enabled && host.is_enabled(&descriptor.plugin_id),
                        );
                    }
                }
                let mut ids = values
                    .get("llm_provider")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .into_iter()
                    .collect::<Vec<_>>();
                ids.extend(
                    values
                        .get("llm_fallback_providers")
                        .and_then(serde_json::Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned),
                );
                registry.set_priority(ids);
            }
            Err(_) => tracing::warn!(
                "saved LLM settings could not be built; environment provider configuration remains active"
            ),
        }
    }
    if let Some(toggles) = values
        .get("plugin_enabled")
        .and_then(serde_json::Value::as_object)
    {
        for (id, enabled) in toggles {
            if id.starts_with("llm.") {
                if let Some(enabled) = enabled.as_bool() {
                    let _ = host.set_enabled(id, enabled);
                }
            }
        }
    }
    if values
        .get("llm_enabled")
        .and_then(serde_json::Value::as_bool)
        == Some(false)
    {
        if let Some(id) = values
            .get("llm_provider")
            .and_then(serde_json::Value::as_str)
        {
            registry.set_enabled(id, false);
        }
    }
}
