//! Read-only MCP (Model Context Protocol) client over stdio.
//!
//! Configured through `MCP_SERVERS`: a JSON list of stdio server specs, e.g.
//! `[{"name":"fs","command":"npx","args":["-y","@modelcontextprotocol/server-filesystem","/data"]}]`.
//! Only the read-only MCP surface is exposed to the agent: `tools/list` and
//! `tools/call`. No resources, prompts, sampling or roots methods are used.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;

use rmcp::model::CallToolRequestParams;
use rmcp::transport::TokioChildProcess;
use rmcp::ServiceExt;
use rig_core::tool::{Tool, ToolContext};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MCP_SERVERS_ENV: &str = "MCP_SERVERS";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

fn default_name(command: &str) -> String {
    Path::new(command)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("mcp")
        .to_owned()
}

/// Parses `MCP_SERVERS`. Accepts objects `{name?, command|cmd, args?, env?}`,
/// arrays `["command", "arg1", ...]` and plain command strings.
pub fn parse_mcp_servers(raw: &str) -> Result<Vec<McpServerConfig>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|error| format!("invalid MCP_SERVERS JSON: {error}"))?;
    let items = value
        .as_array()
        .ok_or_else(|| "MCP_SERVERS must be a JSON array".to_owned())?;
    let mut servers = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let config = match item {
            Value::Object(map) => {
                let command = map
                    .get("command")
                    .or_else(|| map.get("cmd"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("MCP_SERVERS[{index}]: command is required"))?
                    .to_owned();
                let name = map
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| default_name(&command));
                let args = map
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|args| {
                        args.iter()
                            .filter_map(|arg| arg.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let env = map
                    .get("env")
                    .and_then(Value::as_object)
                    .map(|env| {
                        env.iter()
                            .filter_map(|(key, value)| {
                                value.as_str().map(|value| (key.clone(), value.to_owned()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                McpServerConfig { name, command, args, env }
            }
            Value::Array(parts) => {
                let command = parts
                    .first()
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("MCP_SERVERS[{index}]: command is required"))?
                    .to_owned();
                let args = parts
                    .iter()
                    .skip(1)
                    .filter_map(|arg| arg.as_str().map(str::to_owned))
                    .collect();
                McpServerConfig {
                    name: default_name(&command),
                    command,
                    args,
                    env: BTreeMap::new(),
                }
            }
            Value::String(command_line) => {
                let mut parts = command_line.split_whitespace();
                let command = parts
                    .next()
                    .ok_or_else(|| format!("MCP_SERVERS[{index}]: empty command"))?
                    .to_owned();
                McpServerConfig {
                    name: default_name(&command),
                    command,
                    args: parts.map(str::to_owned).collect(),
                    env: BTreeMap::new(),
                }
            }
            _ => return Err(format!("MCP_SERVERS[{index}]: unsupported entry")),
        };
        if servers.iter().any(|existing: &McpServerConfig| existing.name == config.name) {
            return Err(format!("duplicate MCP server name: {}", config.name));
        }
        servers.push(config);
    }
    Ok(servers)
}

/// Registry of configured read-only MCP stdio servers.
#[derive(Debug, Clone, Default)]
pub struct McpRegistry {
    servers: Vec<McpServerConfig>,
    config_error: Option<String>,
}

impl McpRegistry {
    pub fn new(servers: Vec<McpServerConfig>) -> Self {
        Self { servers, config_error: None }
    }

    pub fn from_env() -> Self {
        match std::env::var(MCP_SERVERS_ENV) {
            Ok(raw) if !raw.trim().is_empty() => match parse_mcp_servers(&raw) {
                Ok(servers) => Self::new(servers),
                Err(error) => Self {
                    servers: Vec::new(),
                    config_error: Some(error),
                },
            },
            _ => Self::default(),
        }
    }

    pub fn servers(&self) -> &[McpServerConfig] {
        &self.servers
    }

    pub fn config_error(&self) -> Option<&str> {
        self.config_error.as_deref()
    }

    async fn list_server_tools(config: &McpServerConfig) -> Result<Vec<Value>, String> {
        let client = connect(config).await?;
        let tools = client.list_all_tools().await.map_err(|error| error.to_string());
        let _ = client.cancel().await;
        let tools = tools?;
        Ok(tools
            .into_iter()
            .map(|tool| {
                json!({
                    "server": config.name,
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input_schema,
                })
            })
            .collect())
    }

    /// MCP `tools/list` across the selected server (or all configured servers).
    pub async fn list_tools(&self, server: Option<&str>) -> Result<Vec<Value>, String> {
        if let Some(error) = &self.config_error {
            return Err(error.clone());
        }
        if self.servers.is_empty() {
            return Err(format!("no MCP servers configured (set {MCP_SERVERS_ENV})"));
        }
        let selected: Vec<&McpServerConfig> = match server {
            Some(name) => self
                .servers
                .iter()
                .filter(|config| config.name == name)
                .collect(),
            None => self.servers.iter().collect(),
        };
        if selected.is_empty() {
            return Err(format!("unknown MCP server: {}", server.unwrap_or_default()));
        }
        let mut out = Vec::new();
        for config in selected {
            match Self::list_server_tools(config).await {
                Ok(tools) => out.extend(tools),
                Err(error) => out.push(json!({"server": config.name, "error": error})),
            }
        }
        Ok(out)
    }

    /// MCP `tools/call` on one configured server.
    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, String> {
        if let Some(error) = &self.config_error {
            return Err(error.clone());
        }
        if self.servers.is_empty() {
            return Err(format!("no MCP servers configured (set {MCP_SERVERS_ENV})"));
        }
        let config = self
            .servers
            .iter()
            .find(|config| config.name == server)
            .ok_or_else(|| format!("unknown MCP server: {server}"))?;
        let arguments = match arguments {
            Value::Null => serde_json::Map::new(),
            Value::Object(map) => map,
            _ => return Err("arguments must be a JSON object".into()),
        };
        let client = connect(config).await?;
        let result = client
            .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments))
            .await
            .map_err(|error| format!("mcp call_tool {server}/{tool}: {error}"));
        let _ = client.cancel().await;
        let result = result?;
        let content = result
            .content
            .iter()
            .map(|block| match block {
                rmcp::model::ContentBlock::Text(text) => text.text.clone(),
                other => serde_json::to_string(other).unwrap_or_default(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(json!({
            "server": server,
            "tool": tool,
            "is_error": result.is_error.unwrap_or(false),
            "content": content,
            "structured_content": result.structured_content,
        }))
    }
}

async fn connect(
    config: &McpServerConfig,
) -> Result<rmcp::service::RunningService<rmcp::RoleClient, ()>, String> {
    let mut command = tokio::process::Command::new(&config.command);
    command
        .args(&config.args)
        .envs(&config.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let transport = TokioChildProcess::new(command)
        .map_err(|error| format!("mcp spawn {}: {error}", config.name))?;
    ().serve(transport)
        .await
        .map_err(|error| format!("mcp initialize {}: {error}", config.name))
}

/// Read-only tool: MCP `tools/list`.
#[derive(Clone)]
pub struct McpListToolsTool {
    pub registry: std::sync::Arc<McpRegistry>,
}

impl Tool for McpListToolsTool {
    const NAME: &'static str = "mcp_list_tools";
    type Args = Value;
    type Output = String;
    type Error = std::convert::Infallible;

    fn description(&self) -> String {
        "Read-only MCP tools/list: list tools exposed by configured stdio MCP servers.".to_owned()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "server": {"type": "string", "description": "Optional MCP server name"}
            }
        })
    }

    async fn call(&self, _ctx: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let server = args.get("server").and_then(Value::as_str);
        match self.registry.list_tools(server).await {
            Ok(tools) => Ok(json!({"tools": tools}).to_string()),
            Err(error) => Ok(json!({"error": error}).to_string()),
        }
    }
}

/// Read-only tool: MCP `tools/call`.
#[derive(Clone)]
pub struct McpCallToolTool {
    pub registry: std::sync::Arc<McpRegistry>,
}

impl Tool for McpCallToolTool {
    const NAME: &'static str = "mcp_call_tool";
    type Args = Value;
    type Output = String;
    type Error = std::convert::Infallible;

    fn description(&self) -> String {
        "Read-only MCP tools/call: invoke a tool on a configured stdio MCP server with JSON arguments."
            .to_owned()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "server": {"type": "string", "description": "Configured MCP server name"},
                "tool": {"type": "string", "description": "Tool name from mcp_list_tools"},
                "arguments": {"type": "object", "description": "Tool arguments object"}
            },
            "required": ["server", "tool"]
        })
    }

    async fn call(&self, _ctx: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let server = args.get("server").and_then(Value::as_str).unwrap_or_default();
        let tool = args.get("tool").and_then(Value::as_str).unwrap_or_default();
        if server.is_empty() || tool.is_empty() {
            return Ok(json!({"error": "server and tool are required"}).to_string());
        }
        let arguments = args.get("arguments").cloned().unwrap_or(Value::Null);
        match self.registry.call_tool(server, tool, arguments).await {
            Ok(result) => Ok(result.to_string()),
            Err(error) => Ok(json!({"error": error}).to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mcp_servers_accepts_objects_arrays_and_strings() {
        let servers = parse_mcp_servers(
            r#"[
                {"name": "fs", "command": "npx", "args": ["-y", "server-fs"], "env": {"ROOT": "/data"}},
                ["python3", "mcp_server.py"],
                "uvx some-mcp"
            ]"#,
        )
        .unwrap();
        assert_eq!(servers.len(), 3);
        assert_eq!(servers[0].name, "fs");
        assert_eq!(servers[0].args, vec!["-y", "server-fs"]);
        assert_eq!(servers[0].env.get("ROOT").map(String::as_str), Some("/data"));
        assert_eq!(servers[1].name, "python3");
        assert_eq!(servers[1].args, vec!["mcp_server.py"]);
        assert_eq!(servers[2].command, "uvx");
        assert_eq!(servers[2].args, vec!["some-mcp"]);
        assert_eq!(servers[2].name, "uvx");
    }

    #[test]
    fn parse_mcp_servers_rejects_bad_config() {
        assert!(parse_mcp_servers("not json").is_err());
        assert!(parse_mcp_servers(r#"{"command":"x"}"#).is_err());
        assert!(parse_mcp_servers(r#"[{"args":["x"]}]"#).is_err());
        assert!(parse_mcp_servers(r#"[{"name":"a","command":"x"},{"name":"a","command":"y"}]"#).is_err());
        assert!(parse_mcp_servers("").unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_registry_reports_clear_error() {
        let registry = McpRegistry::default();
        let error = registry.list_tools(None).await.unwrap_err();
        assert!(error.contains("no MCP servers configured"), "{error}");
        let error = registry.call_tool("x", "y", json!({})).await.unwrap_err();
        assert!(error.contains("no MCP servers configured"), "{error}");
    }

    #[tokio::test]
    async fn read_only_stdio_mcp_server_lists_and_calls_tools() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_mcp.py");
        std::fs::write(
            &script,
            r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        version = msg.get("params", {}).get("protocolVersion", "2025-06-18")
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "mock-mcp", "version": "1.0.0"}
        }})
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [{
            "name": "read_quote",
            "description": "Return a mock quote",
            "inputSchema": {"type": "object", "properties": {"code": {"type": "string"}}, "required": ["code"]}
        }]}})
    elif method == "tools/call":
        params = msg.get("params", {})
        name = params.get("name")
        code = (params.get("arguments") or {}).get("code", "")
        if name == "read_quote":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "content": [{"type": "text", "text": "quote " + str(code)}],
                "isError": False
            }})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "content": [{"type": "text", "text": "unknown tool"}],
                "isError": True
            }})
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#,
        )
        .unwrap();
        let config = McpServerConfig {
            name: "mock".into(),
            command: "python3".into(),
            args: vec!["-u".into(), script.to_string_lossy().into_owned()],
            env: BTreeMap::new(),
        };
        let registry = McpRegistry::new(vec![config]);
        let tools = registry.list_tools(Some("mock")).await.unwrap();
        assert_eq!(tools.len(), 1, "{tools:?}");
        assert_eq!(tools[0]["server"], "mock");
        assert_eq!(tools[0]["name"], "read_quote");

        let result = registry
            .call_tool("mock", "read_quote", json!({"code": "600519"}))
            .await
            .unwrap();
        assert_eq!(result["is_error"], false);
        assert_eq!(result["content"], "quote 600519");

        let error = registry
            .call_tool("missing", "read_quote", json!({}))
            .await
            .unwrap_err();
        assert!(error.contains("unknown MCP server"), "{error}");
    }
}
