//! Rust port of the former `scripts/gen_llm_providers.mjs`.
//!
//! Writes one crate per LLM provider under `plugins/llm-<id>/`. The provider
//! table is the single source of truth: env var names, default base URLs and
//! default model ids all mirror the original Python application.

use std::fs;
use std::path::Path;

struct SimpleProvider {
    id: &'static str,
    display: &'static str,
    protocol: &'static str,
    base_env: &'static [&'static str],
    base_default: &'static str,
    keys: &'static [&'static str],
    model_env: &'static [&'static str],
    model_default: &'static str,
}

const PROVIDERS: &[SimpleProvider] = &[
    SimpleProvider {
        id: "modelflare",
        display: "Modelflare",
        protocol: "OpenAi",
        base_env: &["LLM_MODELFLARE_BASE_URL"],
        base_default: "https://modelflare.dev/v1",
        keys: &[
            "LLM_MODELFLARE_API_KEY",
            "LLM_MODELFLARE_API_KEYS",
            "MODELFLARE_KEY",
        ],
        model_env: &["LLM_MODELFLARE_MODELS"],
        model_default: "openai/gpt-6.1-sol",
    },
    SimpleProvider {
        id: "openai",
        display: "OpenAI",
        protocol: "OpenAi",
        base_env: &["LLM_OPENAI_BASE_URL", "OPENAI_BASE_URL", "OPENAI_API_BASE"],
        base_default: "https://api.openai.com/v1",
        keys: &[
            "LLM_OPENAI_API_KEY",
            "LLM_OPENAI_API_KEYS",
            "OPENAI_API_KEY",
            "OPENAI_API_KEYS",
        ],
        model_env: &["LLM_OPENAI_MODELS", "OPENAI_MODEL"],
        model_default: "gpt-6.2-sol",
    },
    SimpleProvider {
        id: "deepseek",
        display: "DeepSeek",
        protocol: "OpenAi",
        base_env: &["LLM_DEEPSEEK_BASE_URL", "DEEPSEEK_API_BASE"],
        base_default: "https://api.deepseek.com/v1",
        keys: &[
            "LLM_DEEPSEEK_API_KEY",
            "LLM_DEEPSEEK_API_KEYS",
            "DEEPSEEK_API_KEY",
            "DEEPSEEK_API_KEYS",
        ],
        model_env: &["LLM_DEEPSEEK_MODELS", "DEEPSEEK_MODEL"],
        model_default: "deepseek-flash",
    },
    SimpleProvider {
        id: "anthropic",
        display: "Anthropic Claude",
        protocol: "Anthropic",
        base_env: &[
            "LLM_ANTHROPIC_BASE_URL",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_API_BASE",
        ],
        base_default: "https://api.anthropic.com",
        keys: &[
            "LLM_ANTHROPIC_API_KEY",
            "LLM_ANTHROPIC_API_KEYS",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_API_KEYS",
        ],
        model_env: &["LLM_ANTHROPIC_MODELS", "ANTHROPIC_MODEL"],
        model_default: "claude-sonnet-5-5",
    },
    SimpleProvider {
        id: "gemini",
        display: "Google Gemini",
        protocol: "Gemini",
        base_env: &["LLM_GEMINI_BASE_URL", "GEMINI_API_BASE", "GOOGLE_API_BASE"],
        base_default: "https://generativelanguage.googleapis.com/v1beta",
        keys: &[
            "LLM_GEMINI_API_KEY",
            "LLM_GEMINI_API_KEYS",
            "GEMINI_API_KEY",
            "GEMINI_API_KEYS",
        ],
        model_env: &["LLM_GEMINI_MODELS", "GEMINI_MODEL"],
        model_default: "gemini-4-hydrogen",
    },
    SimpleProvider {
        id: "dashscope",
        display: "DashScope (Qwen)",
        protocol: "OpenAi",
        base_env: &["LLM_DASHSCOPE_BASE_URL", "DASHSCOPE_API_BASE"],
        base_default: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        keys: &[
            "LLM_DASHSCOPE_API_KEY",
            "LLM_DASHSCOPE_API_KEYS",
            "DASHSCOPE_API_KEY",
        ],
        model_env: &["LLM_DASHSCOPE_MODELS"],
        model_default: "qwen3.7-plus",
    },
    SimpleProvider {
        id: "x6ai",
        display: "x6.ai",
        protocol: "OpenAi",
        base_env: &["LLM_X6AI_BASE_URL"],
        base_default: "https://api.x6.ai/v1",
        keys: &["LLM_X6AI_API_KEY", "LLM_X6AI_API_KEYS"],
        model_env: &["LLM_X6AI_MODELS"],
        model_default: "",
    },
    SimpleProvider {
        id: "zhipu",
        display: "Zhipu GLM",
        protocol: "OpenAi",
        base_env: &["LLM_ZHIPU_BASE_URL", "ZHIPU_API_BASE"],
        base_default: "https://open.bigmodel.cn/api/paas/v4",
        keys: &["LLM_ZHIPU_API_KEY", "LLM_ZHIPU_API_KEYS", "ZHIPU_API_KEY"],
        model_env: &["LLM_ZHIPU_MODELS"],
        model_default: "glm-5.4",
    },
    SimpleProvider {
        id: "moonshot",
        display: "Moonshot Kimi",
        protocol: "OpenAi",
        base_env: &["LLM_MOONSHOT_BASE_URL", "MOONSHOT_API_BASE"],
        base_default: "https://api.moonshot.cn/v1",
        keys: &[
            "LLM_MOONSHOT_API_KEY",
            "LLM_MOONSHOT_API_KEYS",
            "MOONSHOT_API_KEY",
        ],
        model_env: &["LLM_MOONSHOT_MODELS"],
        model_default: "kimi-k3.1-pro",
    },
    SimpleProvider {
        id: "minimax",
        display: "MiniMax",
        protocol: "OpenAi",
        base_env: &["LLM_MINIMAX_BASE_URL", "MINIMAX_API_BASE"],
        base_default: "https://api.minimax.io/v1",
        keys: &[
            "LLM_MINIMAX_API_KEY",
            "LLM_MINIMAX_API_KEYS",
            "MINIMAX_API_KEY",
        ],
        model_env: &["LLM_MINIMAX_MODELS"],
        model_default: "MiniMax-M3",
    },
    SimpleProvider {
        id: "volcengine",
        display: "Volcengine Ark",
        protocol: "OpenAi",
        base_env: &["LLM_VOLCENGINE_BASE_URL", "VOLCENGINE_API_BASE"],
        base_default: "https://ark.cn-beijing.volces.com/api/v3",
        keys: &[
            "LLM_VOLCENGINE_API_KEY",
            "LLM_VOLCENGINE_API_KEYS",
            "VOLCENGINE_API_KEY",
            "ARK_API_KEY",
        ],
        model_env: &["LLM_VOLCENGINE_MODELS"],
        model_default: "doubao-seed-2-1-lite-260915",
    },
    SimpleProvider {
        id: "siliconflow",
        display: "SiliconFlow",
        protocol: "OpenAi",
        base_env: &["LLM_SILICONFLOW_BASE_URL"],
        base_default: "https://api.siliconflow.cn/v1",
        keys: &[
            "LLM_SILICONFLOW_API_KEY",
            "LLM_SILICONFLOW_API_KEYS",
            "SILICONFLOW_API_KEY",
        ],
        model_env: &["LLM_SILICONFLOW_MODELS"],
        model_default: "deepseek-ai/DeepSeek-V3.2",
    },
    SimpleProvider {
        id: "openrouter",
        display: "OpenRouter",
        protocol: "OpenAi",
        base_env: &["LLM_OPENROUTER_BASE_URL", "OPENROUTER_API_BASE"],
        base_default: "https://openrouter.ai/api/v1",
        keys: &[
            "LLM_OPENROUTER_API_KEY",
            "LLM_OPENROUTER_API_KEYS",
            "OPENROUTER_API_KEY",
        ],
        model_env: &["LLM_OPENROUTER_MODELS"],
        model_default: "anthropic/claude-sonnet-latest",
    },
    SimpleProvider {
        id: "requesty",
        display: "Requesty",
        protocol: "OpenAi",
        base_env: &["LLM_REQUESTY_BASE_URL"],
        base_default: "https://router.requesty.ai/v1",
        keys: &[
            "LLM_REQUESTY_API_KEY",
            "LLM_REQUESTY_API_KEYS",
            "REQUESTY_API_KEY",
        ],
        model_env: &["LLM_REQUESTY_MODELS"],
        model_default: "claude-sonnet-4-6",
    },
    SimpleProvider {
        id: "aihubmix",
        display: "AIHubmix",
        protocol: "OpenAi",
        base_env: &["LLM_AIHUBMIX_BASE_URL"],
        base_default: "https://aihubmix.com/v1",
        keys: &[
            "LLM_AIHUBMIX_API_KEY",
            "LLM_AIHUBMIX_API_KEYS",
            "AIHUBMIX_KEY",
        ],
        model_env: &["LLM_AIHUBMIX_MODELS"],
        model_default: "gpt-6.1-sol",
    },
    SimpleProvider {
        id: "anspire",
        display: "Anspire",
        protocol: "OpenAi",
        base_env: &["ANSPIRE_LLM_BASE_URL", "ANSPIRE_API_BASE"],
        base_default: "https://open-gateway.anspire.cn/v6",
        keys: &["ANSPIRE_API_KEYS", "ANSPIRE_API_KEY"],
        model_env: &["ANSPIRE_LLM_MODEL"],
        model_default: "Doubao-Seed-2.0-lite",
    },
    SimpleProvider {
        id: "custom",
        display: "Custom OpenAI-compatible",
        protocol: "OpenAi",
        base_env: &["LLM_CUSTOM_BASE_URL", "OPENAI_BASE_URL", "OPENAI_API_BASE"],
        base_default: "",
        keys: &["LLM_CUSTOM_API_KEY", "LLM_CUSTOM_API_KEYS"],
        model_env: &["LLM_CUSTOM_MODELS"],
        model_default: "",
    },
    SimpleProvider {
        id: "ollama",
        display: "Ollama (local)",
        protocol: "Ollama",
        base_env: &["LLM_OLLAMA_BASE_URL", "OLLAMA_API_BASE"],
        base_default: "http://localhost:11434",
        keys: &[],
        model_env: &["LLM_OLLAMA_MODELS", "OLLAMA_MODEL"],
        model_default: "qwen3:8b",
    },
];

fn string_list(items: &[&str]) -> String {
    let joined: Vec<String> = items
        .iter()
        .map(|item| serde_json::to_string(item).expect("string serializes"))
        .collect();
    format!("[{}]", joined.join(", "))
}

fn dollar_string(value: &str) -> String {
    serde_json::to_string(value).expect("string serializes")
}

fn simple_provider(p: &SimpleProvider) -> String {
    let base_expr = if p.base_env.is_empty() {
        dollar_string(p.base_default)
    } else {
        format!(
            "first_env(&{}).unwrap_or_else(|| {}.to_owned())",
            string_list(p.base_env),
            dollar_string(p.base_default)
        )
    };
    let key_expr = if p.keys.is_empty() {
        String::new()
    } else {
        format!("\n        .with_keys(keys(&{}))", string_list(p.keys))
    };
    let models_expr = format!(
        "models(&{}, {})",
        string_list(p.model_env),
        dollar_string(p.model_default)
    );
    let uses_env = !p.base_env.is_empty() || !p.keys.is_empty();
    let mut imports = Vec::new();
    if uses_env {
        imports.push("first_env");
    }
    if !p.keys.is_empty() {
        imports.push("keys");
    }
    imports.push("models");
    let imports = imports.join(", ");
    format!(
        r#"//! {display} LLM provider plugin for `llm-core`.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{{{imports}}};
use llm_core::{{GenericProvider, LlmProtocol, ProviderConfig, UsageSink}};

/// Provider id without the `llm.` prefix; the plugin id is `llm.{id}`.
pub const ID: &str = "{id}";

/// Builds the provider configuration from the process environment.
pub fn config() -> ProviderConfig {{
    let (model_list, default_model) = {models_expr};
    ProviderConfig::new(ID, {display_lit}, LlmProtocol::{protocol})
        .with_base_url({base_expr})
        .with_models(model_list, default_model){key_expr}
}}

/// Builds the compiled-in provider plugin bound to the shared HTTP transport.
pub fn build(
    transport: Arc<dyn HttpClient>,
    usage: Option<Arc<dyn UsageSink>>,
) -> GenericProvider {{
    GenericProvider::new(config(), transport, usage)
}}

#[cfg(test)]
mod tests {{
    use super::*;
    use dsa_service_http::FixtureTransport;

    #[test]
    fn manifest_is_scoped_to_llm_core() {{
        let provider = build(Arc::new(FixtureTransport::default()), None);
        let manifest = dsa_plugin_api::Plugin::manifest(&provider);
        assert_eq!(manifest.id, "llm.{id}");
        assert!(manifest.requires.iter().any(|r| r == "llm-core@^0.1"));
        assert!(manifest.provides.iter().any(|p| p == "llm.provider"));
        let descriptor = llm_core::LlmProvider::descriptor(&provider);
        assert_eq!(descriptor.id, "{id}");
        assert_eq!(descriptor.protocol, "{protocol_lower}");
    }}
}}
"#,
        display = p.display,
        imports = imports,
        id = p.id,
        models_expr = models_expr,
        display_lit = dollar_string(p.display),
        protocol = p.protocol,
        protocol_lower = p.protocol.to_lowercase(),
        base_expr = base_expr,
        key_expr = key_expr,
    )
}

fn special_provider(id: &str) -> Option<String> {
    let body = match id {
        "azure" => {
            r#"//! Azure OpenAI LLM provider plugin for `llm-core`.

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
"#
        }
        "vertex" => {
            r#"//! Google Vertex AI LLM provider plugin for `llm-core`.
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
"#
        }
        "bedrock" => {
            r#"//! Amazon Bedrock OpenAI-compatible Chat Completions provider plugin.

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
"#
        }
        "local-cli" => {
            r#"//! Local CLI generation backend plugin for `llm-core`.
//!
//! `GENERATION_BACKEND` selects the preset: `codex_cli`, `claude_code_cli` or
//! `opencode_cli`. `LLM_LOCAL_CLI_COMMAND` overrides the shell command; the
//! prompt is written to the child process's standard input.

use std::sync::Arc;

use dsa_service_http::HttpClient;
use llm_core::envcfg::{env, first_env};
use llm_core::{GenericProvider, LlmProtocol, ProviderConfig, UsageSink};

/// Provider id without the `llm.` prefix; the plugin id is `llm.local-cli`.
pub const ID: &str = "local-cli";

const CODEX_COMMAND: &str = "codex --ask-for-approval never exec --skip-git-repo-check --sandbox read-only --color never --ephemeral -";
const CLAUDE_COMMAND: &str = "claude --safe-mode --tools '' --disallowedTools 'mcp__*' --strict-mcp-config --no-session-persistence --output-format json -p \"$(cat)\"";
const OPENCODE_COMMAND: &str = "opencode --pure run --format json \"$(cat)\"";

/// Builds the provider configuration from the process environment.
pub fn config() -> ProviderConfig {
    let backend = first_env(&["GENERATION_BACKEND", "AGENT_GENERATION_BACKEND"]).unwrap_or_default();
    let preset = match backend.as_str() {
        "codex_cli" => "codex-cli",
        "claude_code_cli" => "claude-code-cli",
        "opencode_cli" => "opencode-cli",
        _ => "",
    };
    let command = env("LLM_LOCAL_CLI_COMMAND").or_else(|| match backend.as_str() {
        "codex_cli" => Some(CODEX_COMMAND.to_owned()),
        "claude_code_cli" => Some(CLAUDE_COMMAND.to_owned()),
        "opencode_cli" => Some(OPENCODE_COMMAND.to_owned()),
        _ => None,
    });
    let model = first_env(&["LLM_LOCAL_CLI_MODEL"])
        .unwrap_or_else(|| if preset.is_empty() { backend.clone() } else { preset.to_owned() });
    let mut config = ProviderConfig::new(ID, "Local CLI", LlmProtocol::LocalCli)
        .with_models(vec![model.clone()], model)
        .with_default_enabled(false);
    if let Some(command) = command {
        config = config.with_local_command(command);
    }
    config
}

/// Builds the compiled-in provider plugin.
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
    fn manifest_requests_process_capability() {
        let provider = build(Arc::new(FixtureTransport::default()), None);
        let manifest = provider.manifest();
        assert_eq!(manifest.id, "llm.local-cli");
        assert!(manifest.capabilities.contains("process.local_cli"));
        assert_eq!(llm_core::LlmProvider::descriptor(&provider).protocol, "local_cli");
    }
}
"#
        }
        _ => return None,
    };
    Some(body.to_owned())
}

fn cargo_toml(crate_name: &str) -> String {
    format!(
        r#"[package]
name = "{crate_name}"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[dependencies]
dsa-plugin-api = {{ path = "../../crates/dsa-plugin-api" }}
dsa-service-http = {{ path = "../../crates/dsa-service-http" }}
llm-core = {{ path = "../llm-core" }}

[dev-dependencies]
tokio.workspace = true
"#
    )
}

/// Every provider id this generator owns, in the order crates are written.
pub fn ids() -> Vec<String> {
    let mut ids: Vec<String> = PROVIDERS.iter().map(|p| p.id.to_owned()).collect();
    for extra in ["azure", "vertex", "bedrock", "local-cli"] {
        ids.push(extra.to_owned());
    }
    ids
}

/// Renders the expected `lib.rs` for a provider id; `None` when unknown.
pub fn render(id: &str) -> Option<String> {
    if let Some(body) = special_provider(id) {
        return Some(body);
    }
    PROVIDERS.iter().find(|p| p.id == id).map(simple_provider)
}

pub fn generate(repo: &Path) -> Result<(), String> {
    for id in ids() {
        let crate_name = format!("llm-{id}");
        let dir = repo.join("plugins").join(&crate_name);
        let src = dir.join("src");
        fs::create_dir_all(&src)
            .map_err(|error| format!("cannot create {}: {error}", src.display()))?;
        let body = render(&id).ok_or_else(|| format!("no template for provider {id}"))?;
        fs::write(dir.join("Cargo.toml"), cargo_toml(&crate_name))
            .map_err(|error| format!("cannot write Cargo.toml for {crate_name}: {error}"))?;
        fs::write(src.join("lib.rs"), body)
            .map_err(|error| format!("cannot write lib.rs for {crate_name}: {error}"))?;
        println!("generated {crate_name} ok");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_renders_with_required_imports() {
        for id in ids() {
            let body = render(&id).expect("template exists");
            assert!(
                body.contains(&format!("pub const ID: &str = \"{id}\";")),
                "{id} id"
            );
            assert!(body.contains("fn manifest_"), "{id} test");
            if body.contains("models(&[") {
                assert!(
                    body.contains("models}") || body.contains(", models}"),
                    "{id} uses models() but does not import it"
                );
            }
            if body.contains("first_env(&[") {
                assert!(
                    body.contains("first_env, ")
                        || body.contains("{first_env, ")
                        || body.contains("first_env}"),
                    "{id} uses first_env() but does not import it"
                );
            }
            if body.contains("keys(&[") {
                assert!(
                    body.contains(", keys}") || body.contains(", keys,") || body.contains("{keys}"),
                    "{id} uses keys() but does not import it"
                );
            }
        }
    }

    #[test]
    fn generated_sources_match_the_checked_in_crates() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        for id in ids() {
            let crate_name = format!("llm-{id}");
            let expected = render(&id).unwrap();
            let path = repo.join("plugins").join(&crate_name).join("src/lib.rs");
            let actual = fs::read_to_string(&path).unwrap_or_default();
            assert_eq!(actual, expected, "{crate_name}/src/lib.rs is stale");
        }
    }
}
