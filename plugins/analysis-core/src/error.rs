use dsa_plugin_api::{LifecyclePhase, PluginError};

#[derive(Debug, thiserror::Error)]
pub enum AnalysisError {
    #[error("invalid request: {0}")]
    Validation(String),
    #[error("analysis record not found: {0}")]
    NotFound(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("market sentiment unavailable: {0}")]
    Unavailable(String),
    #[error("capability belongs to a phase-4 plugin and is not attached: {0}")]
    NotAttached(&'static str),
}

pub type Result<T> = std::result::Result<T, AnalysisError>;

pub fn plugin_error(error: AnalysisError) -> PluginError {
    PluginError::Lifecycle {
        plugin: "analysis-core".into(),
        phase: LifecyclePhase::Start,
        message: error.to_string(),
    }
}
