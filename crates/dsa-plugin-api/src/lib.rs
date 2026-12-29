//! Stable plugin contract shared by the host and every compiled-in plugin.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type PluginId = String;
pub type Result<T> = std::result::Result<T, PluginError>;

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("invalid manifest for {plugin}: {message}")]
    InvalidManifest { plugin: String, message: String },
    #[error("duplicate plugin id: {0}")]
    DuplicatePlugin(String),
    #[error("missing dependency {dependency} required by {plugin}")]
    MissingDependency { plugin: String, dependency: String },
    #[error("dependency cycle detected: {0}")]
    DependencyCycle(String),
    #[error("incompatible dependency {dependency} required by {plugin}: {requirement}")]
    IncompatibleDependency {
        plugin: String,
        dependency: String,
        requirement: String,
    },
    #[error("missing required provision {provision} for {plugin}")]
    MissingProvision { plugin: String, provision: String },
    #[error("undeclared capability {capability} requested by {plugin}")]
    UndeclaredCapability { plugin: String, capability: String },
    #[error("invalid configuration for {plugin}: {message}")]
    InvalidConfig { plugin: String, message: String },
    #[error("plugin {plugin} failed during {phase}: {message}")]
    Lifecycle {
        plugin: String,
        phase: LifecyclePhase,
        message: String,
    },
    #[error("plugin {0} is not registered")]
    NotFound(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LifecyclePhase {
    Init,
    Start,
    Stop,
}

impl std::fmt::Display for LifecyclePhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Init => "init",
            Self::Start => "start",
            Self::Stop => "stop",
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: PluginId,
    pub version: String,
    pub api: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    #[serde(default)]
    pub config_schema: Option<Value>,
    #[serde(default = "default_enabled")]
    pub default_enabled: bool,
}

fn default_enabled() -> bool {
    true
}

impl PluginManifest {
    pub fn builder(id: impl Into<String>) -> PluginManifestBuilder {
        PluginManifestBuilder::new(id)
    }

    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(PluginError::InvalidManifest {
                plugin: self.id.clone(),
                message: "id must not be empty".into(),
            });
        }
        Version::parse(&self.version).map_err(|e| PluginError::InvalidManifest {
            plugin: self.id.clone(),
            message: format!("invalid version: {e}"),
        })?;
        let (major, minor) = self.api.split_once('.').ok_or_else(|| {
            PluginError::InvalidManifest {
                plugin: self.id.clone(),
                message: "api must be MAJOR.MINOR".into(),
            }
        })?;
        major.parse::<u64>().map_err(|_| PluginError::InvalidManifest {
            plugin: self.id.clone(),
            message: "api major must be numeric".into(),
        })?;
        minor.parse::<u64>().map_err(|_| PluginError::InvalidManifest {
            plugin: self.id.clone(),
            message: "api minor must be numeric".into(),
        })?;
        Ok(())
    }
}

#[derive(Debug)]
pub struct PluginManifestBuilder {
    manifest: PluginManifest,
}

impl PluginManifestBuilder {
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            manifest: PluginManifest {
                name: id.clone(),
                id,
                version: env!("CARGO_PKG_VERSION").to_owned(),
                api: "1.0".into(),
                description: String::new(),
                requires: Vec::new(),
                provides: Vec::new(),
                capabilities: BTreeSet::new(),
                config_schema: None,
                default_enabled: true,
            },
        }
    }

    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.manifest.version = version.into();
        self
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.manifest.name = name.into();
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.manifest.description = description.into();
        self
    }

    pub fn requires(mut self, requirement: impl Into<String>) -> Self {
        self.manifest.requires.push(requirement.into());
        self
    }

    pub fn provides(mut self, provision: impl Into<String>) -> Self {
        self.manifest.provides.push(provision.into());
        self
    }

    pub fn capability(mut self, capability: impl Into<String>) -> Self {
        self.manifest.capabilities.insert(capability.into());
        self
    }

    pub fn config_schema(mut self, schema: Value) -> Self {
        self.manifest.config_schema = Some(schema);
        self
    }

    pub fn default_enabled(mut self, enabled: bool) -> Self {
        self.manifest.default_enabled = enabled;
        self
    }

    pub fn build(self) -> PluginManifest {
        self.manifest
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DependencySpec {
    pub id: PluginId,
    pub requirement: String,
}

pub fn parse_dependency(raw: &str) -> Result<DependencySpec> {
    let (id, requirement) = raw.split_once('@').unwrap_or((raw, "*"));
    if id.trim().is_empty() {
        return Err(PluginError::InvalidManifest {
            plugin: raw.to_owned(),
            message: "dependency id must not be empty".into(),
        });
    }
    let requirement = if requirement.is_empty() { "*" } else { requirement };
    VersionReq::parse(requirement).map_err(|e| PluginError::InvalidManifest {
        plugin: id.trim().to_owned(),
        message: format!("invalid dependency requirement: {e}"),
    })?;
    Ok(DependencySpec {
        id: id.trim().to_owned(),
        requirement: requirement.to_owned(),
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginContext {
    #[serde(default)]
    pub config: Value,
    #[serde(default)]
    pub granted_capabilities: BTreeSet<String>,
}

impl PluginContext {
    pub fn require_capability(&self, capability: &str) -> Result<()> {
        if self.granted_capabilities.contains(capability) {
            Ok(())
        } else {
            Err(PluginError::UndeclaredCapability {
                plugin: "runtime".into(),
                capability: capability.into(),
            })
        }
    }
}

#[async_trait]
pub trait Plugin: Send + Sync + 'static {
    fn manifest(&self) -> &PluginManifest;
    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
    async fn start(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
    async fn stop(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

/// Host-owned service container. Core never depends on a finance crate.
pub trait ServiceContainer: Send + Sync {
    fn insert(&self, name: &str, value: Box<dyn std::any::Any + Send + Sync>) -> Result<()>;
    fn contains(&self, name: &str) -> bool;
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfigSchema {
    pub fields: Vec<ConfigField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigField {
    pub key: String,
    pub type_name: String,
    pub required: bool,
    pub secret: bool,
    pub default: Option<Value>,
    pub description: String,
}

/// Validates a JSON object against the deliberately small config-schema subset used by plugins:
/// required keys, JSON types, and unknown fields. Ranges are checked by each field's domain.
pub fn validate_config(schema: &ConfigSchema, config: &Value) -> Result<()> {
    let object = config.as_object().ok_or_else(|| PluginError::InvalidConfig {
        plugin: "config".into(),
        message: "configuration must be a JSON object".into(),
    })?;
    let known: BTreeMap<_, _> = schema.fields.iter().map(|f| (f.key.as_str(), f)).collect();
    for (key, value) in object {
        let Some(field) = known.get(key.as_str()) else {
            return Err(PluginError::InvalidConfig {
                plugin: "config".into(),
                message: format!("unknown field {key}"),
            });
        };
        let matches = match field.type_name.as_str() {
            "string" | "secret" => value.is_string(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "array" => value.is_array(),
            "object" => value.is_object(),
            _ => true,
        };
        if !matches {
            return Err(PluginError::InvalidConfig {
                plugin: "config".into(),
                message: format!("field {key} must be {}", field.type_name),
            });
        }
    }
    for field in &schema.fields {
        if field.required && !object.contains_key(&field.key) {
            return Err(PluginError::InvalidConfig {
                plugin: "config".into(),
                message: format!("missing required field {}", field.key),
            });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PluginState {
    Registered,
    Disabled,
    Initialized,
    Running,
    Stopped,
    Failed(String),
}

impl PluginState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Disabled => "disabled",
            Self::Initialized => "initialized",
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Failed(_) => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_validation_rejects_bad_versions() {
        let manifest = PluginManifest::builder("x").version("nope").build();
        assert!(matches!(manifest.validate(), Err(PluginError::InvalidManifest { .. })));
    }

    #[test]
    fn dependency_spec_supports_semver_requirement() {
        let spec = parse_dependency("market-core@^0.1").unwrap();
        assert_eq!(spec.id, "market-core");
        assert!(VersionReq::parse(&spec.requirement)
            .unwrap()
            .matches(&Version::parse("0.1.0").unwrap()));
    }

    #[test]
    fn config_validation_checks_required_and_type() {
        let schema = ConfigSchema {
            fields: vec![ConfigField {
                key: "token".into(),
                type_name: "secret".into(),
                required: true,
                secret: true,
                default: None,
                description: "API token".into(),
            }],
        };
        assert!(validate_config(&schema, &serde_json::json!({"token": "ok"})).is_ok());
        assert!(validate_config(&schema, &serde_json::json!({"token": 1})).is_err());
    }
}

