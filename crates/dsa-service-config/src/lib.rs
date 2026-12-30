//! Configuration loading, schema validation, environment overlay and secret redaction.

use std::collections::BTreeMap;
use std::path::Path;

use dsa_plugin_api::{validate_config, ConfigField, ConfigSchema, PluginError};
use dsa_service_storage::{Database, StorageError};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const WATCHLIST_META_KEY: &str = "stock_list";
pub const SYSTEM_CONFIG_META_KEY: &str = "system_config";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(flatten)]
    pub values: BTreeMap<String, Value>,
}

impl AppConfig {
    pub fn from_file(path: &Path) -> Result<Self, PluginError> {
        let raw = std::fs::read_to_string(path).map_err(|e| PluginError::InvalidConfig {
            plugin: "app".into(),
            message: e.to_string(),
        })?;
        if path.extension().and_then(|v| v.to_str()) == Some("toml") {
            toml::from_str(&raw).map_err(|e| PluginError::InvalidConfig {
                plugin: "app".into(),
                message: e.to_string(),
            })
        } else {
            serde_json::from_str(&raw).map_err(|e| PluginError::InvalidConfig {
                plugin: "app".into(),
                message: e.to_string(),
            })
        }
    }

    pub fn overlay_env(&mut self, vars: impl IntoIterator<Item = (String, String)>) {
        for (key, value) in vars {
            if let Some(stripped) = key.strip_prefix("DSA_") {
                self.values.insert(stripped.to_ascii_lowercase(), Value::String(value));
            }
        }
    }

    pub fn validate_plugin(&self, plugin: &str, schema: &ConfigSchema) -> Result<(), PluginError> {
        let object = serde_json::to_value(&self.values).map_err(|e| PluginError::InvalidConfig {
            plugin: plugin.into(),
            message: e.to_string(),
        })?;
        validate_config(schema, &object)
    }

    pub fn redacted(&self, secret_keys: impl IntoIterator<Item = impl AsRef<str>>) -> Value {
        let secrets: std::collections::BTreeSet<String> = secret_keys
            .into_iter()
            .map(|k| k.as_ref().to_ascii_lowercase())
            .collect();
        let mut value = serde_json::to_value(&self.values).unwrap_or(Value::Null);
        redact_value(&mut value, &secrets);
        value
    }
}

fn redact_value(value: &mut Value, secrets: &std::collections::BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if secrets.contains(&key.to_ascii_lowercase())
                    || key.to_ascii_lowercase().contains("token")
                    || key.to_ascii_lowercase().contains("password")
                {
                    *child = Value::String("***".into());
                } else {
                    redact_value(child, secrets);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| redact_value(v, secrets)),
        _ => {}
    }
}

pub fn common_schema() -> ConfigSchema {
    ConfigSchema {
        fields: vec![
            ConfigField {
                key: "admin_auth_enabled".into(),
                type_name: "boolean".into(),
                required: false,
                secret: false,
                default: Some(Value::Bool(true)),
                description: "Require an admin session for protected APIs".into(),
            },
            ConfigField {
                key: "listen_addr".into(),
                type_name: "string".into(),
                required: false,
                secret: false,
                default: Some(Value::String("127.0.0.1:8000".into())),
                description: "HTTP listen address".into(),
            },
            ConfigField {
                key: "log_level".into(),
                type_name: "string".into(),
                required: false,
                secret: false,
                default: Some(Value::String("info".into())),
                description: "Tracing filter".into(),
            },
        ],
    }
}

/// Reads the persisted watchlist, falling back to the `STOCK_LIST`
/// environment variable for first-run compatibility with upstream.
pub fn load_watchlist(db: &Database) -> Vec<String> {
    if let Ok(connection) = db.connection() {
        if let Ok(Some(raw)) = connection
            .query_row(
                "SELECT value FROM dsa_runtime_meta WHERE key = ?1",
                [WATCHLIST_META_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()
        {
            if let Ok(codes) = serde_json::from_str::<Vec<String>>(&raw) {
                return normalize_watchlist(codes);
            }
        }
    }
    let from_env = std::env::var("STOCK_LIST").unwrap_or_default();
    normalize_watchlist(from_env.split(',').map(str::to_owned).collect())
}

pub fn save_watchlist(db: &Database, codes: &[String]) -> Result<(), StorageError> {
    let normalized = normalize_watchlist(codes.to_vec());
    let raw = serde_json::to_string(&normalized)
        .map_err(|error| StorageError::Io(std::io::Error::other(error)))?;
    let connection = db.connection()?;
    connection.execute(
        "INSERT INTO dsa_runtime_meta(key, value) VALUES (?1, ?2)\n\
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![WATCHLIST_META_KEY, raw],
    )?;
    Ok(())
}

pub fn validate_watchlist_code(raw: &str) -> Result<String, String> {
    let code = raw.trim().to_ascii_uppercase();
    if code.is_empty() {
        return Err("stock_code is required".into());
    }
    if code.len() > 32 {
        return Err("stock_code is too long".into());
    }
    if !code
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
    {
        return Err("stock_code contains unsupported characters".into());
    }
    Ok(code)
}

/// Canonical key used to dedupe aliases such as `600519`, `SH600519` and
/// `600519.SH`.
pub fn watchlist_match_key(raw: &str) -> String {
    let mut value = raw.trim().to_ascii_uppercase();
    for suffix in [".SH", ".SZ", ".BJ", ".HK"] {
        if let Some(stripped) = value.strip_suffix(suffix) {
            value = stripped.to_owned();
            break;
        }
    }
    for prefix in ["SH", "SZ", "BJ", "HK"] {
        if let Some(stripped) = value.strip_prefix(prefix) {
            if !stripped.is_empty() {
                value = stripped.to_owned();
                break;
            }
        }
    }
    value
}

fn normalize_watchlist(codes: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for raw in codes {
        let Ok(code) = validate_watchlist_code(&raw) else {
            continue;
        };
        if seen.insert(watchlist_match_key(&code)) {
            out.push(code);
        }
    }
    out
}

pub fn load_system_config(db: &Database) -> BTreeMap<String, Value> {
    let Ok(connection) = db.connection() else {
        return BTreeMap::new();
    };
    let Ok(Some(raw)) = connection
        .query_row(
            "SELECT value FROM dsa_runtime_meta WHERE key = ?1",
            [SYSTEM_CONFIG_META_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
    else {
        return BTreeMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_system_config(
    db: &Database,
    values: &BTreeMap<String, Value>,
) -> Result<(), StorageError> {
    let raw = serde_json::to_string(values)
        .map_err(|error| StorageError::Io(std::io::Error::other(error)))?;
    let connection = db.connection()?;
    connection.execute(
        "INSERT INTO dsa_runtime_meta(key, value) VALUES (?1, ?2)\n\
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SYSTEM_CONFIG_META_KEY, raw],
    )?;
    Ok(())
}

pub fn config_version(values: &BTreeMap<String, Value>) -> String {
    let serialized = serde_json::to_string(values).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in serialized.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("v1-{hash:016x}")
}

pub fn now_utc() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_overlay_and_redaction() {
        let mut cfg = AppConfig::default();
        cfg.overlay_env([("DSA_API_TOKEN".into(), "secret".into())]);
        assert_eq!(cfg.values.get("api_token").unwrap(), "secret");
        let redacted = cfg.redacted(["api_token"]);
        assert_eq!(redacted["api_token"], "***");
    }
}

