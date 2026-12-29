//! Configuration loading, schema validation, environment overlay and secret redaction.

use std::collections::BTreeMap;
use std::path::Path;

use dsa_plugin_api::{validate_config, ConfigField, ConfigSchema, PluginError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

