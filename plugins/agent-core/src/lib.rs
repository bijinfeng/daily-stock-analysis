//! Agent kernel: Rig agent runtime, AG-UI 1.0 encoder, A2UI 1.0 surface
//! builder, read-only tools and strategy packs.
//!
//! LLM access goes through Rig's own provider clients (no adapter over
//! `llm-core`). The `AgentService` resolves one provider from the process
//! environment, builds a Rig `Agent` whose preamble comes from the selected
//! strategy pack YAML, wires read-only tools and enforces a turn/token budget.

pub mod a2ui;
pub mod agui;
pub mod mcp;

#[cfg(feature = "test-utils")]
pub use rig_core::test_utils;

use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_storage::Database;
use rig_agent::agent::{
    AgentHook, CompletionCallAction, CompletionCallEvent, DispatchAction, DispatchEvent,
    HookContext, MultiTurnStreamItem, OutcomeAction, OutcomeEvent,
};
use rig_agent::{Agent, AgentBuilder};
use rig_core::completion::Usage;
use rig_core::effect::EffectKind;
use rig_core::operation::Completion;
use rig_core::streaming::{Item, StreamEvent};
use rig_core::tool::{Tool, ToolContext};
use rig_core::DynModel;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::a2ui::{build_surface_message, SurfaceInfo};
use crate::agui::AgUiEncoder;

const STRATEGY_YAMLS: &[&str] = &[
    include_str!("../../../plugins/agent-strategies/strategies/bollinger_squeeze.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/bottom_volume.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/box_oscillation.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/bull_trend.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/chan_theory.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/dragon_head.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/emotion_cycle.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/event_driven.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/expectation_repricing.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/growth_quality.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/hot_theme.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/ma_golden_cross.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/momentum_quality.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/one_yang_three_yin.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/rsi_mean_reversion.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/shrink_pullback.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/turtle_donchian.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/vcp_breakout.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/volume_breakout.yaml"),
    include_str!("../../../plugins/agent-strategies/strategies/wave_theory.yaml"),
];

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StrategyPack {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub analysis_prompt: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

pub fn strategy_packs() -> Vec<StrategyPack> {
    let mut packs: Vec<StrategyPack> = STRATEGY_YAMLS
        .iter()
        .filter_map(|source| serde_yaml::from_str::<StrategyPack>(source).ok())
        .filter(|pack| !pack.name.trim().is_empty())
        .collect();
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    packs
}

/// Parses and validates a custom strategy YAML. The `name` field must match
/// the requested strategy id and at least one of `description` or
/// `analysis_prompt` must be present.
pub fn validate_custom_strategy(expected_name: &str, yaml: &str) -> Result<StrategyPack, String> {
    let name = expected_name.trim();
    if name.is_empty() {
        return Err("策略名称不能为空".into());
    }
    if name.chars().any(char::is_whitespace) {
        return Err("策略名称不能包含空白字符".into());
    }
    let mut pack: StrategyPack = serde_yaml::from_str(yaml).map_err(|error| format!("YAML 无效：{error}"))?;
    if pack.name.trim() != name {
        return Err(format!(
            "策略名称 '{}' 与请求名称 '{name}' 不一致",
            pack.name.trim()
        ));
    }
    if pack.description.trim().is_empty() && pack.analysis_prompt.trim().is_empty() {
        return Err("策略必须定义 description 或 analysis_prompt".into());
    }
    if pack.display_name.trim().is_empty() {
        pack.display_name = name.to_owned();
    }
    pack.name = name.to_owned();
    Ok(pack)
}

/// Loads persisted custom strategies from `agent_custom_strategies`.
pub fn custom_strategies(db: &Database) -> Vec<StrategyPack> {
    let Ok(conn) = db.connection() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT name, yaml FROM agent_custom_strategies ORDER BY name")
    else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)));
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    for row in rows.flatten() {
        if let Ok(pack) = validate_custom_strategy(&row.0, &row.1) {
            packs.push(pack);
        }
    }
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    packs
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct OrchestrateRole {
    pub name: String,
    pub instruction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleRound {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestrationOutcome {
    pub synthesis: String,
    pub rounds: Vec<RoleRound>,
}

pub fn default_role_instruction(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "bull" => "Argue the bullish case: growth drivers, catalysts, entry timing and upside targets.".to_owned(),
        "bear" => "Argue the bearish case: risks, invalidation levels, downside scenarios and red flags.".to_owned(),
        "judge" => "Weigh the bull and bear arguments, state a verdict and list conditions that would change it.".to_owned(),
        _ => format!("Contribute a concise, evidence-based {name} perspective."),
    }
}

/// Default orchestration roles: bull / bear / judge, or a comma-separated
/// role list from `AGENT_ORCHESTRATOR_MODE`.
pub fn default_orchestrate_roles() -> Vec<OrchestrateRole> {
    let mode = env_nonempty("AGENT_ORCHESTRATOR_MODE");
    let names: Vec<String> = match mode {
        Some(value) if !value.eq_ignore_ascii_case("default") => value
            .split(',')
            .map(|part| part.trim().to_owned())
            .filter(|part| !part.is_empty())
            .collect(),
        _ => vec!["bull".into(), "bear".into(), "judge".into()],
    };
    names
        .into_iter()
        .map(|name| OrchestrateRole {
            instruction: default_role_instruction(&name),
            name,
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentStatus {
    pub backend: &'static str,
    pub available: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub error_code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub max_turns: usize,
    pub token_budget: u64,
}

impl AgentConfig {
    pub fn from_env() -> Self {
        let max_turns = env_nonempty("AGENT_MAX_STEPS")
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(6);
        let token_budget = env_nonempty("AGENT_TOKEN_BUDGET")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(60_000);
        Self {
            provider: env_nonempty("AGENT_PROVIDER").map(|value| value.to_ascii_lowercase()),
            model: env_nonempty("AGENT_MODEL"),
            max_turns,
            token_budget,
        }
    }
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[derive(Debug)]
pub enum AgentError {
    Unavailable(String),
    BudgetExceeded(String),
    Run(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "{message}"),
            Self::BudgetExceeded(message) => write!(f, "{message}"),
            Self::Run(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for AgentError {}

#[derive(Debug, Clone, Default)]
pub struct RunOutcome {
    pub content: String,
    pub total_steps: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
}

pub struct ResolvedModel {
    pub provider: &'static str,
    pub model: String,
    pub inner: DynModel<Completion>,
}

pub struct StreamRequest {
    pub thread_id: String,
    pub run_id: String,
    pub message: String,
    pub history: Vec<rig_core::message::Message>,
    pub skills: Vec<String>,
    pub max_turns: Option<usize>,
    pub token_budget: Option<u64>,
    pub preamble_override: Option<String>,
}

impl StreamRequest {
    pub fn new(thread_id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            thread_id: thread_id.into(),
            run_id: Uuid::new_v4().to_string(),
            message: message.into(),
            history: Vec::new(),
            skills: Vec::new(),
            max_turns: None,
            token_budget: None,
            preamble_override: None,
        }
    }
}

/// Per-provider environment variable names and default models.
const PROVIDERS: &[(&str, &[&str], &str)] = &[
    ("openai", &["OPENAI_API_KEY"], "gpt-4o-mini"),
    ("anthropic", &["ANTHROPIC_API_KEY"], "claude-sonnet-4-6"),
    ("gemini", &["GEMINI_API_KEY"], "gemini-2.5-flash"),
    ("deepseek", &["DEEPSEEK_API_KEY"], "deepseek-chat"),
    ("moonshot", &["MOONSHOT_API_KEY"], "moonshot-v1-8k"),
    ("minimax", &["MINIMAX_API_KEY"], "MiniMax-M2"),
    ("zai", &["ZAI_API_KEY"], "glm-4.5"),
    ("openrouter", &["OPENROUTER_API_KEY"], "openai/gpt-4o-mini"),
    ("ollama", &["OLLAMA_API_BASE_URL", "OLLAMA_HOST"], "qwen3"),
];

fn provider_configured(provider: &str) -> bool {
    PROVIDERS
        .iter()
        .find(|(name, _, _)| *name == provider)
        .is_some_and(|(_, envs, _)| envs.iter().any(|name| env_nonempty(name).is_some()))
}

fn build_model(provider: &str, model: &str) -> Result<DynModel<Completion>, AgentError> {
    use rig_core::providers;
    let fail = |error: String| AgentError::Unavailable(format!("{provider}: {error}"));
    match provider {
        "openai" => {
            let client = providers::openai::OpenAI::from_env()
                .map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.chat(model.to_owned())))
        }
        "anthropic" => {
            let client = providers::anthropic::Anthropic::from_env()
                .map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.completion(model.to_owned())))
        }
        "gemini" => {
            let client = providers::gemini::Gemini::from_env()
                .map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.completion(model.to_owned())))
        }
        "deepseek" => {
            let client =
                providers::deepseek::from_env().map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.chat(model.to_owned())))
        }
        "moonshot" => {
            let client =
                providers::moonshot::from_env().map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.chat(model.to_owned())))
        }
        "minimax" => {
            let client = providers::minimax::from_env().map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.chat(model.to_owned())))
        }
        "zai" => {
            let client = providers::zai::from_env().map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.chat(model.to_owned())))
        }
        "openrouter" => {
            let client =
                providers::openrouter::from_env().map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.chat(model.to_owned())))
        }
        "ollama" => {
            let client = providers::ollama::Ollama::from_env()
                .map_err(|error| fail(error.to_string()))?;
            Ok(DynModel::from(client.completion(model.to_owned())))
        }
        other => Err(AgentError::Unavailable(format!(
            "unsupported agent provider: {other}"
        ))),
    }
}

/// Shared run budget state.
#[derive(Clone, Default)]
struct Used {
    tokens: u64,
    tool_calls: u64,
}

#[derive(Clone)]
struct RunBudget {
    max_tokens: u64,
    max_tool_calls: u64,
    exceeded: Arc<AtomicBool>,
    reason: Arc<std::sync::Mutex<Option<String>>>,
}

impl RunBudget {
    fn new(max_tokens: u64, max_tool_calls: u64) -> Self {
        Self {
            max_tokens,
            max_tool_calls,
            exceeded: Arc::new(AtomicBool::new(false)),
            reason: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    fn stop(&self, reason: String) {
        self.exceeded.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.reason.lock() {
            *slot = Some(reason);
        }
    }

    fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::SeqCst)
    }

    fn reason(&self) -> String {
        self.reason
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_else(|| "budget exceeded".to_owned())
    }
}

impl AgentHook for RunBudget {
    async fn on_outcome(&self, ctx: &HookContext, event: OutcomeEvent<'_>) -> OutcomeAction {
        if let Some(response) = event.completion() {
            let usage = response.usage;
            let tokens = usage.total_tokens.unwrap_or(
                usage.input_tokens.unwrap_or(0) + usage.output_tokens.unwrap_or(0),
            );
            ctx.scratchpad().update(|used: &mut Used| used.tokens += tokens);
        }
        OutcomeAction::proceed()
    }

    async fn on_completion_call(
        &self,
        ctx: &HookContext,
        _: CompletionCallEvent<'_>,
    ) -> CompletionCallAction {
        let used = ctx.scratchpad().get::<Used>().unwrap_or_default().tokens;
        if used >= self.max_tokens {
            let reason = format!("token budget exceeded: {used} of {} used", self.max_tokens);
            self.stop(reason.clone());
            return CompletionCallAction::stop(reason);
        }
        CompletionCallAction::continue_run()
    }

    async fn on_dispatch(&self, ctx: &HookContext, event: DispatchEvent<'_>) -> DispatchAction {
        if !matches!(event.kind, EffectKind::ToolCall { .. }) {
            return DispatchAction::proceed();
        }
        let calls = ctx.scratchpad().update(|used: &mut Used| {
            used.tool_calls += 1;
            used.tool_calls
        });
        if calls > self.max_tool_calls {
            return DispatchAction::skip(format!(
                "tool-call budget of {} reached",
                self.max_tool_calls
            ));
        }
        DispatchAction::proceed()
    }
}

// ---------------------------------------------------------------------------
// Read-only tools
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ListStrategiesTool {
    packs: Arc<Vec<StrategyPack>>,
}

impl Tool for ListStrategiesTool {
    const NAME: &'static str = "list_strategies";
    type Args = Value;
    type Output = String;
    type Error = Infallible;

    fn description(&self) -> String {
        "List the built-in analysis strategy packs (id, display name, description, category)."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    async fn call(&self, _ctx: &mut ToolContext, _args: Self::Args) -> Result<Self::Output, Self::Error> {
        let items: Vec<Value> = self
            .packs
            .iter()
            .map(|pack| {
                json!({
                    "id": pack.name,
                    "name": pack.display_name,
                    "description": pack.description,
                    "category": pack.category,
                })
            })
            .collect();
        Ok(json!({"strategies": items}).to_string())
    }
}

#[derive(Clone)]
struct LookupStrategyTool {
    packs: Arc<Vec<StrategyPack>>,
}

impl Tool for LookupStrategyTool {
    const NAME: &'static str = "lookup_strategy";
    type Args = Value;
    type Output = String;
    type Error = Infallible;

    fn description(&self) -> String {
        "Look up one built-in strategy pack by id and return its entry/exit rules and risk settings."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Strategy pack id, e.g. bull_trend"}
            },
            "required": ["id"]
        })
    }

    async fn call(&self, _ctx: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let wanted = args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        match self.packs.iter().find(|pack| pack.name == wanted) {
            Some(pack) => Ok(json!({
                "id": pack.name,
                "name": pack.display_name,
                "description": pack.description,
                "analysis_prompt": pack.analysis_prompt,
            })
            .to_string()),
            None => Ok(json!({"error": format!("strategy pack not found: {wanted}")}).to_string()),
        }
    }
}

#[derive(Clone)]
struct CachedQuoteTool {
    db: Arc<Database>,
}

impl Tool for CachedQuoteTool {
    const NAME: &'static str = "lookup_cached_quote";
    type Args = Value;
    type Output = String;
    type Error = Infallible;

    fn description(&self) -> String {
        "Look up the latest cached daily quote for a stock code from the local SQLite database."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "code": {"type": "string", "description": "Stock code, e.g. 600519"}
            },
            "required": ["code"]
        })
    }

    async fn call(&self, _ctx: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let code = args
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if code.is_empty() {
            return Ok(json!({"error": "code is required"}).to_string());
        }
        let lookup = || -> std::result::Result<Option<Value>, rusqlite::Error> {
            let conn = self.db.connection().map_err(|_| rusqlite::Error::InvalidQuery)?;
            conn.query_row(
                "SELECT code, date, open, high, low, close, volume, pct_chg \
                 FROM stock_daily WHERE code = ?1 ORDER BY date DESC LIMIT 1",
                [&code],
                |row| {
                    Ok(json!({
                        "code": row.get::<_, String>(0)?,
                        "date": row.get::<_, String>(1)?,
                        "open": row.get::<_, Option<f64>>(2)?,
                        "high": row.get::<_, Option<f64>>(3)?,
                        "low": row.get::<_, Option<f64>>(4)?,
                        "close": row.get::<_, Option<f64>>(5)?,
                        "volume": row.get::<_, Option<f64>>(6)?,
                        "pct_chg": row.get::<_, Option<f64>>(7)?,
                    }))
                },
            )
            .optional()
        };
        match lookup() {
            Ok(Some(quote)) => Ok(json!({"quote": quote}).to_string()),
            Ok(None) => Ok(json!({"quote": null, "note": format!("no cached quote for {code}")}).to_string()),
            Err(error) => Ok(json!({"error": format!("quote lookup failed: {error}")}).to_string()),
        }
    }
}

fn extract_stock_code(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut run = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        if byte.is_ascii_digit() {
            run += 1;
            if run == 6 {
                let end = index + 1;
                let start = end - 6;
                let before_ok = start == 0 || !bytes[start - 1].is_ascii_digit();
                let after_ok = end == bytes.len() || !bytes[end].is_ascii_digit();
                if before_ok && after_ok {
                    return Some(text[start..end].to_owned());
                }
            }
        } else {
            run = 0;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// AgentService
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct AgentService {
    manifest: PluginManifest,
    db: Arc<Database>,
    config: AgentConfig,
    packs: Arc<Vec<StrategyPack>>,
    mcp: Arc<mcp::McpRegistry>,
    usage_sink: Option<Arc<dyn llm_core::UsageSink>>,
    #[cfg(feature = "test-utils")]
    test_model: Option<(DynModel<Completion>, &'static str, String)>,
}

impl AgentService {
    pub fn new(db: Arc<Database>) -> Self {
        Self::with_config(db, AgentConfig::from_env())
    }

    pub fn with_config(db: Arc<Database>, config: AgentConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("agent-core")
                .name("Agent Kernel")
                .description("Rig agent runtime with AG-UI 1.0 streaming, A2UI surfaces and read-only tools")
                .provides("agent.runtime")
                .capability("network.http")
                .build(),
            db,
            config,
            packs: Arc::new(strategy_packs()),
            mcp: Arc::new(mcp::McpRegistry::from_env()),
            usage_sink: None,
            #[cfg(feature = "test-utils")]
            test_model: None,
        }
    }

    /// Attach the shared usage sink (server composition wires `usage-core` here).
    pub fn with_usage_sink(mut self, sink: Arc<dyn llm_core::UsageSink>) -> Self {
        self.usage_sink = Some(sink);
        self
    }

    fn usage_identity(&self) -> (String, String) {
        if let Ok(resolved) = self.resolve_model() {
            return (resolved.provider.to_owned(), resolved.model);
        }
        (
            self.config.provider.clone().unwrap_or_else(|| "agent".into()),
            self.config.model.clone().unwrap_or_else(|| "unknown".into()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn record_usage(
        &self,
        provider: &str,
        model: &str,
        session_id: Option<&str>,
        prompt_tokens: u64,
        completion_tokens: u64,
        total_tokens: u64,
        latency_ms: u64,
        status: &str,
        error_code: Option<&str>,
    ) {
        let Some(sink) = &self.usage_sink else {
            return;
        };
        sink.record(&llm_core::UsageEvent {
            provider: provider.to_owned(),
            model: model.to_owned(),
            call_type: "agent".into(),
            stock_code: None,
            session_id: session_id.map(str::to_owned),
            prompt_tokens,
            completion_tokens,
            total_tokens,
            latency_ms,
            status: status.to_owned(),
            error_code: error_code.map(str::to_owned),
        });
    }

    /// Install a scripted model for tests (requires the `test-utils` feature).
    #[cfg(feature = "test-utils")]
    pub fn with_test_model(
        mut self,
        model: impl Into<DynModel<Completion>>,
        provider: &'static str,
        model_name: impl Into<String>,
    ) -> Self {
        self.test_model = Some((model.into(), provider, model_name.into()));
        self
    }

    pub fn strategies(&self) -> &[StrategyPack] {
        &self.packs
    }

    pub fn custom_packs(&self) -> Vec<StrategyPack> {
        custom_strategies(&self.db)
    }

    /// Built-in packs followed by persisted custom packs.
    pub fn all_packs(&self) -> Vec<StrategyPack> {
        let mut packs = self.packs.as_ref().clone();
        for custom in self.custom_packs() {
            if !packs.iter().any(|pack| pack.name == custom.name) {
                packs.push(custom);
            }
        }
        packs
    }

    /// Catalog with `source` = `builtin` | `custom`.
    pub fn strategy_catalog(&self) -> Vec<(StrategyPack, &'static str)> {
        let mut out: Vec<(StrategyPack, &'static str)> = self
            .packs
            .iter()
            .cloned()
            .map(|pack| (pack, "builtin"))
            .collect();
        for custom in self.custom_packs() {
            if !out.iter().any(|(pack, _)| pack.name == custom.name) {
                out.push((custom, "custom"));
            }
        }
        out
    }

    pub fn database(&self) -> &Arc<Database> {
        &self.db
    }

    fn selected_packs(&self, skills: &[String]) -> Vec<StrategyPack> {
        let packs = self.all_packs();
        let mut selected: Vec<StrategyPack> = skills
            .iter()
            .filter_map(|id| packs.iter().find(|pack| &pack.name == id).cloned())
            .collect();
        if selected.is_empty() {
            if let Some(default) = packs.iter().find(|pack| pack.name == "bull_trend") {
                selected.push(default.clone());
            } else if let Some(first) = packs.first() {
                selected.push(first.clone());
            }
        }
        selected
    }

    pub fn preamble(&self, skills: &[String]) -> String {
        let mut prompt = String::from(
            "You are the DSA strategy research assistant. Answer in the user's language, \
             stay grounded in supplied data, and never invent prices or filings. \
             Use the provided read-only tools when you need strategy details or cached quotes.",
        );
        let selected = self.selected_packs(skills);
        if !selected.is_empty() {
            prompt.push_str("\n\nActive strategy packs:");
            for pack in selected {
                prompt.push_str(&format!(
                    "\n## {} ({})\n{}\n{}",
                    pack.display_name, pack.name, pack.description, pack.analysis_prompt
                ));
            }
        }
        prompt
    }

    /// Resolve the configured Rig provider client and model.
    pub fn resolve_model(&self) -> Result<ResolvedModel, AgentError> {
        #[cfg(feature = "test-utils")]
        if let Some((inner, provider, model)) = &self.test_model {
            return Ok(ResolvedModel {
                provider,
                model: model.clone(),
                inner: inner.clone(),
            });
        }
        let provider = match self.config.provider.as_deref() {
            Some(requested) => {
                if !PROVIDERS.iter().any(|(name, _, _)| *name == requested) {
                    return Err(AgentError::Unavailable(format!(
                        "unsupported agent provider: {requested}"
                    )));
                }
                if !provider_configured(requested) {
                    return Err(AgentError::Unavailable(format!(
                        "agent provider {requested} is not configured"
                    )));
                }
                requested
            }
            None => PROVIDERS
                .iter()
                .find(|(name, _, _)| provider_configured(name))
                .map(|(name, _, _)| *name)
                .ok_or_else(|| {
                    AgentError::Unavailable(
                        "未配置可用的 LLM provider（请设置 OPENAI_API_KEY、ANTHROPIC_API_KEY、GEMINI_API_KEY、DEEPSEEK_API_KEY 等）"
                            .to_owned(),
                    )
                })?,
        };
        let default_model = PROVIDERS
            .iter()
            .find(|(name, _, _)| *name == provider)
            .map(|(_, _, model)| *model)
            .unwrap_or_default();
        let model = self
            .config
            .model
            .clone()
            .unwrap_or_else(|| default_model.to_owned());
        let inner = build_model(provider, &model)?;
        Ok(ResolvedModel {
            provider: provider_static(provider),
            model,
            inner,
        })
    }

    pub fn status(&self) -> AgentStatus {
        match self.resolve_model() {
            Ok(resolved) => AgentStatus {
                backend: "agent-core",
                available: true,
                provider: Some(resolved.provider.to_owned()),
                model: Some(resolved.model.clone()),
                error_code: None,
                message: format!("{} / {}", resolved.provider, resolved.model),
            },
            Err(error) => {
                let message = error.to_string();
                let error_code = if message.contains("未配置可用的 LLM provider")
                    || message.contains("no configured LLM provider")
                {
                    "llm_not_configured"
                } else {
                    "agent_unavailable"
                };
                AgentStatus {
                    backend: "agent-core",
                    available: false,
                    provider: self.config.provider.clone(),
                    model: self.config.model.clone(),
                    error_code: Some(error_code.into()),
                    message,
                }
            }
        }
    }

    fn build_agent<M>(
        &self,
        model: M,
        preamble: String,
        max_turns: usize,
        token_budget: u64,
    ) -> (Agent, RunBudget)
    where
        M: Into<DynModel<Completion>>,
    {
        let budget = RunBudget::new(token_budget, 16);
        let packs = Arc::new(self.all_packs());
        let agent = AgentBuilder::new(model)
            .name("dsa-agent")
            .preamble(preamble)
            .tool(ListStrategiesTool {
                packs: packs.clone(),
            })
            .tool(LookupStrategyTool { packs })
            .tool(CachedQuoteTool {
                db: self.db.clone(),
            })
            .tool(mcp::McpListToolsTool {
                registry: self.mcp.clone(),
            })
            .tool(mcp::McpCallToolTool {
                registry: self.mcp.clone(),
            })
            .temperature(0.3)
            .max_tokens(1200)
            .default_max_turns(max_turns)
            .add_hook(budget.clone())
            .build();
        (agent, budget)
    }

    fn run_params(&self, request: &StreamRequest) -> (usize, u64) {
        (
            request.max_turns.unwrap_or(self.config.max_turns).max(1),
            request.token_budget.unwrap_or(self.config.token_budget),
        )
    }

    pub async fn run(&self, request: StreamRequest) -> Result<RunOutcome, AgentError> {
        let resolved = self.resolve_model()?;
        self.run_with_model(resolved.inner, request).await
    }

    pub async fn run_with_model<M>(
        &self,
        model: M,
        request: StreamRequest,
    ) -> Result<RunOutcome, AgentError>
    where
        M: Into<DynModel<Completion>>,
    {
        let started = std::time::Instant::now();
        let (provider_name, model_name) = self.usage_identity();
        let (max_turns, token_budget) = self.run_params(&request);
        let preamble = request
            .preamble_override
            .clone()
            .unwrap_or_else(|| self.preamble(&request.skills));
        let (agent, budget) = self.build_agent(model, preamble, max_turns, token_budget);
        let runner = agent
            .prompt(request.message)
            .history(request.history)
            .max_turns(max_turns);
        match runner.await {
            Ok(response) => {
                let usage = response.usage;
                let input = usage.input_tokens.unwrap_or(0);
                let output = usage.output_tokens.unwrap_or(0);
                let total = usage.total_tokens.unwrap_or(input + output);
                self.record_usage(
                    &provider_name,
                    &model_name,
                    Some(&request.thread_id),
                    input,
                    output,
                    total,
                    started.elapsed().as_millis() as u64,
                    "success",
                    None,
                );
                Ok(RunOutcome {
                    content: response.output(),
                    total_steps: response.requests().max(1),
                    input_tokens: input,
                    output_tokens: output,
                    total_tokens: total,
                })
            }
            Err(error) => {
                let (agent_error, code) = if budget.exceeded() {
                    (AgentError::BudgetExceeded(budget.reason()), "budget_exceeded")
                } else {
                    (AgentError::Run(error.to_string()), "agent_error")
                };
                self.record_usage(
                    &provider_name,
                    &model_name,
                    Some(&request.thread_id),
                    0,
                    0,
                    0,
                    started.elapsed().as_millis() as u64,
                    "error",
                    Some(code),
                );
                Err(agent_error)
            }
        }
    }

    /// Runs a sequential multi-role analysis (bull/bear/judge by default),
    /// then a synthesis pass. Each round is bounded by a share of the token
    /// budget; failed rounds are recorded and do not abort the run.
    pub async fn orchestrate(
        &self,
        message: &str,
        skills: &[String],
        roles: &[OrchestrateRole],
        history: Vec<rig_core::message::Message>,
    ) -> Result<OrchestrationOutcome, AgentError> {
        let resolved = self.resolve_model()?;
        self.orchestrate_with_model(resolved.inner, message, skills, roles, history)
            .await
    }

    pub async fn orchestrate_with_model<M>(
        &self,
        model: M,
        message: &str,
        skills: &[String],
        roles: &[OrchestrateRole],
        history: Vec<rig_core::message::Message>,
    ) -> Result<OrchestrationOutcome, AgentError>
    where
        M: Into<DynModel<Completion>>,
    {
        let model: DynModel<Completion> = model.into();
        let base_preamble = self.preamble(skills);
        let roles = if roles.is_empty() {
            default_orchestrate_roles()
        } else {
            roles.to_vec()
        };
        let per_round_budget = (self.config.token_budget / (roles.len() as u64 + 1)).max(500);
        let mut rounds = Vec::new();
        let mut transcript = String::new();
        for role in &roles {
            let name = role.name.trim();
            if name.is_empty() {
                continue;
            }
            let instruction = if role.instruction.trim().is_empty() {
                default_role_instruction(name)
            } else {
                role.instruction.trim().to_owned()
            };
            let preamble = format!(
                "{base_preamble}\n\nYou are participating in a multi-role analysis as '{name}'. {instruction}\nRespond concisely from the {name} perspective only."
            );
            let request = StreamRequest {
                preamble_override: Some(preamble),
                max_turns: Some(2),
                token_budget: Some(per_round_budget),
                skills: skills.to_vec(),
                history: history.clone(),
                ..StreamRequest::new(Uuid::new_v4().to_string(), message.to_owned())
            };
            match self.run_with_model(model.clone(), request).await {
                Ok(outcome) => {
                    transcript.push_str(&format!("## {name}\n{}\n\n", outcome.content));
                    rounds.push(RoleRound {
                        role: name.to_owned(),
                        content: outcome.content,
                        error: None,
                    });
                }
                Err(error) => {
                    let message_text = error.to_string();
                    transcript.push_str(&format!("## {name}\n(error: {message_text})\n\n"));
                    rounds.push(RoleRound {
                        role: name.to_owned(),
                        content: String::new(),
                        error: Some(message_text),
                    });
                }
            }
        }
        let synthesis_preamble = format!(
            "{base_preamble}\n\nYou are the final judge synthesizing a multi-role analysis. Produce one clear synthesis with conclusion, key evidence, risks and invalidation."
        );
        let synthesis_request = StreamRequest {
            preamble_override: Some(synthesis_preamble),
            max_turns: Some(2),
            token_budget: Some(per_round_budget),
            skills: skills.to_vec(),
            history: Vec::new(),
            ..StreamRequest::new(
                Uuid::new_v4().to_string(),
                format!(
                    "Original question:\n{message}\n\nRole analyses:\n{transcript}\nSynthesize the final answer."
                ),
            )
        };
        let synthesis = self
            .run_with_model(model, synthesis_request)
            .await?
            .content;
        Ok(OrchestrationOutcome {
            synthesis,
            rounds,
        })
    }

    /// Resolve a provider and start a streaming run. Returns a receiver of
    /// AG-UI 1.0 event values as they are produced.
    pub fn stream(&self, request: StreamRequest) -> Result<mpsc::Receiver<Value>, AgentError> {
        let resolved = self.resolve_model()?;
        Ok(self.stream_with_model(resolved.inner, resolved.provider, resolved.model, request))
    }

    /// Start a streaming run on an explicit Rig model. Used by tests with
    /// `MockCompletionModel`.
    pub fn stream_with_model<M>(
        &self,
        model: M,
        provider: &'static str,
        model_name: String,
        request: StreamRequest,
    ) -> mpsc::Receiver<Value>
    where
        M: Into<DynModel<Completion>>,
    {
        let (max_turns, token_budget) = self.run_params(&request);
        let service = self.clone();
        let preamble = request
            .preamble_override
            .clone()
            .unwrap_or_else(|| service.preamble(&request.skills));
        let (agent, budget) = self.build_agent(model, preamble, max_turns, token_budget);
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let mut usage_recorded = false;
            let mut encoder = AgUiEncoder::new(request.thread_id.clone(), request.run_id.clone());
            if tx.send(encoder.run_started()).await.is_err() {
                return;
            }
            let selected = service.selected_packs(&request.skills);
            let strategy_name = selected.first().map(|pack| {
                if pack.display_name.trim().is_empty() {
                    pack.name.clone()
                } else {
                    pack.display_name.clone()
                }
            });
            let stock_code = extract_stock_code(&request.message);
            let runner = agent
                .prompt(request.message.clone())
                .history(request.history)
                .max_turns(max_turns);
            let mut stream = runner.stream();
            let mut emitted_text = false;
            let mut usage = Usage::default();
            use futures_util::StreamExt;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(MultiTurnStreamItem::StreamAssistantItem(Item::Event(
                        StreamEvent::Text { text, .. },
                    ))) => {
                        if !text.is_empty() {
                            emitted_text = true;
                            for event in encoder.text_delta(&text) {
                                if tx.send(event).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    Ok(MultiTurnStreamItem::ToolExecutionStarted { tool_call }) => {
                        let call_id = tool_call.id.to_string();
                        let name = tool_call.function.name.as_str().to_owned();
                        let args = serde_json::Value::Object(tool_call.function.arguments.clone())
                            .to_string();
                        for event in [
                            encoder.tool_call_start(&call_id, &name),
                            encoder.tool_call_args(&call_id, &args),
                            encoder.tool_call_end(&call_id),
                        ] {
                            if tx.send(event).await.is_err() {
                                return;
                            }
                        }
                    }
                    Ok(MultiTurnStreamItem::ToolResult { tool_result }) => {
                        let call_id = tool_result.call.to_string();
                        let content = tool_result
                            .content
                            .iter()
                            .map(|part| part.to_text(""))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let event = encoder.tool_call_result(&call_id, &content);
                        if tx.send(event).await.is_err() {
                            return;
                        }
                    }
                    Ok(MultiTurnStreamItem::CompletionCall(call)) => {
                        usage = call.usage;
                    }
                    Ok(MultiTurnStreamItem::FinalResponse(response)) => {
                        if !emitted_text {
                            let text = response.output();
                            if !text.is_empty() {
                                for event in encoder.text_delta(&text) {
                                    if tx.send(event).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                        if let Some(end) = encoder.text_end() {
                            if tx.send(end).await.is_err() {
                                return;
                            }
                        }
                        let final_usage = response.usage;
                        let input = final_usage.input_tokens.unwrap_or(usage.input_tokens.unwrap_or(0));
                        let output = final_usage.output_tokens.unwrap_or(usage.output_tokens.unwrap_or(0));
                        let total = final_usage
                            .total_tokens
                            .or(usage.total_tokens)
                            .unwrap_or(input + output);
                        service.record_usage(
                            provider,
                            &model_name,
                            Some(&request.thread_id),
                            input,
                            output,
                            total,
                            started.elapsed().as_millis() as u64,
                            "success",
                            None,
                        );
                        usage_recorded = true;
                        let surface = build_surface_message(
                            &request.run_id,
                            &SurfaceInfo {
                                strategy_name,
                                stock_code,
                                provider: provider.to_owned(),
                                model: model_name.clone(),
                                input_tokens: input,
                                output_tokens: output,
                                total_tokens: total,
                            },
                        );
                        let activity = encoder.activity_snapshot("a2ui", surface);
                        if tx.send(activity).await.is_err() {
                            return;
                        }
                        let _ = tx.send(encoder.run_finished()).await;
                        return;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        let _ = encoder.text_end().map(|end| async {
                            let _ = tx.send(end).await;
                        });
                        let (message, code) = if budget.exceeded() {
                            (budget.reason(), "budget_exceeded")
                        } else {
                            (error.to_string(), "agent_error")
                        };
                        if !usage_recorded {
                            service.record_usage(
                                provider,
                                &model_name,
                                Some(&request.thread_id),
                                0,
                                0,
                                0,
                                started.elapsed().as_millis() as u64,
                                "error",
                                Some(code),
                            );
                            usage_recorded = true;
                        }
                        let _ = tx.send(encoder.run_error(&message, code)).await;
                        return;
                    }
                }
            }
            if let Some(end) = encoder.text_end() {
                let _ = tx.send(end).await;
            }
            if budget.exceeded() {
                if !usage_recorded {
                    service.record_usage(
                        provider,
                        &model_name,
                        Some(&request.thread_id),
                        0,
                        0,
                        0,
                        started.elapsed().as_millis() as u64,
                        "error",
                        Some("budget_exceeded"),
                    );
                }
                let _ = tx
                    .send(encoder.run_error(&budget.reason(), "budget_exceeded"))
                    .await;
            } else {
                if !usage_recorded {
                    service.record_usage(
                        provider,
                        &model_name,
                        Some(&request.thread_id),
                        0,
                        0,
                        0,
                        started.elapsed().as_millis() as u64,
                        "error",
                        Some("agent_error"),
                    );
                }
                let _ = tx.send(encoder.run_error("agent stream ended without a final response", "agent_error")).await;
            }
        });
        rx
    }
}

fn provider_static(name: &str) -> &'static str {
    match name {
        "openai" => "openai",
        "anthropic" => "anthropic",
        "gemini" => "gemini",
        "deepseek" => "deepseek",
        "moonshot" => "moonshot",
        "minimax" => "minimax",
        "zai" => "zai",
        "openrouter" => "openrouter",
        "ollama" => "ollama",
        _ => "unknown",
    }
}

#[async_trait]
impl Plugin for AgentService {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::test_utils::{MockCompletionModel, MockStreamEvent, MockTurn};

    fn service() -> AgentService {
        let db = Arc::new(Database::in_memory().expect("in memory db"));
        db.migrate().expect("migrate");
        AgentService::with_config(
            db,
            AgentConfig {
                provider: None,
                model: None,
                max_turns: 4,
                token_budget: 10_000,
            },
        )
    }

    async fn collect(rx: mpsc::Receiver<Value>) -> Vec<Value> {
        let mut events = Vec::new();
        let mut rx = rx;
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    }

    #[test]
    fn strategy_packs_load_with_preamble() {
        let service = service();
        assert_eq!(service.strategies().len(), 20);
        let preamble = service.preamble(&["bull_trend".into()]);
        assert!(preamble.contains("多头趋势"));
        assert!(preamble.contains("bull_trend"));
    }

    #[test]
    fn degradation_reports_unavailable_without_credentials() {
        let service = service();
        // No provider env vars are configured in the test environment.
        if ["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY", "DEEPSEEK_API_KEY"]
            .iter()
            .all(|name| env_nonempty(name).is_none())
        {
            let status = service.status();
            assert!(!status.available);
            assert_eq!(status.backend, "agent-core");
            assert_eq!(status.error_code.as_deref(), Some("llm_not_configured"));
            assert!(matches!(
                service.resolve_model(),
                Err(AgentError::Unavailable(_))
            ));
        }
    }

    #[test]
    fn status_reports_available_for_injected_model() {
        let model = MockCompletionModel::from_turns([MockTurn::text("ok")]);
        let service = service().with_test_model(model, "mock", "mock-model");
        let status = service.status();
        assert!(status.available);
        assert_eq!(status.provider.as_deref(), Some("mock"));
        assert_eq!(status.model.as_deref(), Some("mock-model"));
        assert_eq!(status.error_code, None);
    }

    #[tokio::test]
    async fn agui_encoder_emits_expected_event_sequence_for_scripted_run() {
        let service = service();
        let model = MockCompletionModel::from_stream_turns([[
            MockStreamEvent::text("均线金叉"),
            MockStreamEvent::text("信号"),
            MockStreamEvent::final_response_with_total_tokens(42),
        ]]);
        let request = StreamRequest {
            skills: vec!["bull_trend".into()],
            ..StreamRequest::new("thread-1", "分析 600519")
        };
        let rx = service.stream_with_model(model, "mock", "mock-model".into(), request);
        let events = collect(rx).await;
        let types: Vec<&str> = events
            .iter()
            .map(|event| event["type"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(types.first().copied(), Some("RUN_STARTED"));
        assert_eq!(types[types.len() - 1], "RUN_FINISHED");
        let start = types.iter().position(|kind| *kind == "TEXT_MESSAGE_START").unwrap();
        let content = types.iter().position(|kind| *kind == "TEXT_MESSAGE_CONTENT").unwrap();
        let end = types.iter().position(|kind| *kind == "TEXT_MESSAGE_END").unwrap();
        let activity = types.iter().position(|kind| *kind == "ACTIVITY_SNAPSHOT").unwrap();
        assert!(start < content && content < end && end < activity);
        let text: String = events
            .iter()
            .filter(|event| event["type"] == "TEXT_MESSAGE_CONTENT")
            .filter_map(|event| event["delta"].as_str())
            .collect();
        assert_eq!(text, "均线金叉信号");
        let snapshot = &events[activity];
        assert_eq!(snapshot["activityType"], "a2ui");
        a2ui::validate_surface_message(&snapshot["content"]).expect("valid A2UI");
        assert_eq!(snapshot["content"]["createSurface"]["dataModel"]["stock"], "600519");
        assert_eq!(snapshot["content"]["createSurface"]["dataModel"]["strategy"], "多头趋势");
    }

    #[tokio::test]
    async fn budget_exceeded_emits_run_error_budget_exceeded() {
        let service = service();
        // Tool-calling turn consumes tokens; budget of 1 token trips before the second call.
        let model = MockCompletionModel::from_turns([
            MockTurn::tool_call("c1", "list_strategies", json!({}))
                .with_usage(Usage::new().total_tokens(5)),
            MockTurn::text("second turn"),
        ]);
        let request = StreamRequest {
            token_budget: Some(1),
            ..StreamRequest::new("thread-budget", "hello")
        };
        let result = service.run_with_model(model, request).await;
        assert!(matches!(result, Err(AgentError::BudgetExceeded(_))));

        // Streaming path surfaces RUN_ERROR with code budget_exceeded.
        let model = MockCompletionModel::from_stream_turns([
            [
                MockStreamEvent::tool_call("c1", "list_strategies", json!({})),
                MockStreamEvent::final_response_with_total_tokens(5),
            ],
            [MockStreamEvent::text("second turn"), MockStreamEvent::final_response_with_total_tokens(5)],
        ]);
        let request = StreamRequest {
            token_budget: Some(1),
            ..StreamRequest::new("thread-budget", "hello")
        };
        let events = collect(service.stream_with_model(model, "mock", "mock".into(), request)).await;
        let error = events
            .iter()
            .find(|event| event["type"] == "RUN_ERROR")
            .expect("RUN_ERROR emitted");
        assert_eq!(error["code"], "budget_exceeded");
    }

    #[tokio::test]
    async fn non_stream_run_returns_final_text_and_steps() {
        let service = service();
        let model = MockCompletionModel::from_turns([MockTurn::text("answer")]);
        let outcome = service
            .run_with_model(model, StreamRequest::new("t", "hi"))
            .await
            .expect("run ok");
        assert_eq!(outcome.content, "answer");
        assert!(outcome.total_steps >= 1);
    }

    #[tokio::test]
    async fn tool_call_emits_agui_tool_events() {
        let service = service();
        let model = MockCompletionModel::from_stream_turns([
            [
                MockStreamEvent::tool_call("call_1", "list_strategies", json!({})),
                MockStreamEvent::final_response_with_total_tokens(10),
            ],
            [
                MockStreamEvent::text("done"),
                MockStreamEvent::final_response_with_total_tokens(10),
            ],
        ]);
        let events = collect(
            service.stream_with_model(model, "mock", "mock".into(), StreamRequest::new("t", "list")),
        )
        .await;
        let types: Vec<&str> = events
            .iter()
            .map(|event| event["type"].as_str().unwrap_or_default())
            .collect();
        for expected in [
            "TOOL_CALL_START",
            "TOOL_CALL_ARGS",
            "TOOL_CALL_END",
            "TOOL_CALL_RESULT",
        ] {
            assert!(types.contains(&expected), "missing {expected} in {types:?}");
        }
    }

    #[test]
    fn custom_strategy_validates_and_enters_preamble() {
        assert!(validate_custom_strategy("x", "name: y\ndescription: d").is_err());
        assert!(validate_custom_strategy("x", "name: x\ncategory: c").is_err());
        assert!(validate_custom_strategy("x", "not: [valid").is_err());
        let pack = validate_custom_strategy(
            "my_strat",
            "name: my_strat\ndescription: Custom desc\nanalysis_prompt: Watch volume spikes",
        )
        .unwrap();
        assert_eq!(pack.display_name, "my_strat");

        let service = service();
        service
            .database()
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO agent_custom_strategies(name, yaml, created_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    "my_strat",
                    "name: my_strat\ndescription: Custom desc\nanalysis_prompt: Watch volume spikes",
                    "2026-01-01T00:00:00Z"
                ],
            )
            .unwrap();
        let preamble = service.preamble(&["my_strat".into()]);
        assert!(preamble.contains("Custom desc"), "{preamble}");
        assert!(preamble.contains("Watch volume spikes"), "{preamble}");
        let catalog = service.strategy_catalog();
        assert_eq!(catalog.iter().filter(|(_, source)| *source == "builtin").count(), 20);
        assert!(catalog
            .iter()
            .any(|(pack, source)| pack.name == "my_strat" && *source == "custom"));
        assert_eq!(service.all_packs().len(), 21);
    }

    #[tokio::test]
    async fn orchestrate_runs_roles_then_synthesis() {
        let service = service();
        let model = MockCompletionModel::from_turns([
            MockTurn::text("bull case"),
            MockTurn::text("bear case"),
            MockTurn::text("judge view"),
            MockTurn::text("final synthesis"),
        ]);
        let roles = vec![
            OrchestrateRole { name: "bull".into(), instruction: String::new() },
            OrchestrateRole { name: "bear".into(), instruction: String::new() },
            OrchestrateRole { name: "judge".into(), instruction: String::new() },
        ];
        let outcome = service
            .orchestrate_with_model(
                model,
                "analyze 600519",
                &["bull_trend".into()],
                &roles,
                Vec::new(),
            )
            .await
            .unwrap();
        assert_eq!(outcome.rounds.len(), 3);
        let names: Vec<&str> = outcome.rounds.iter().map(|round| round.role.as_str()).collect();
        assert_eq!(names, vec!["bull", "bear", "judge"]);
        assert_eq!(outcome.rounds[0].content, "bull case");
        assert_eq!(outcome.rounds[1].content, "bear case");
        assert_eq!(outcome.rounds[2].content, "judge view");
        assert!(outcome.rounds.iter().all(|round| round.error.is_none()));
        assert_eq!(outcome.synthesis, "final synthesis");
    }
}
