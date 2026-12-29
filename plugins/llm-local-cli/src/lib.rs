//! Local CLI generation backend plugin for `llm-core`.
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
