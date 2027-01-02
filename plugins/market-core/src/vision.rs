//! Opt-in vision boundary. No default provider or network adapter is installed.

use async_trait::async_trait;
use std::sync::{Arc, RwLock};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct VisionImage {
    /// Actual image bytes, validated against mime_type by the HTTP boundary.
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VisionError {
    Unavailable,
    /// Diagnostic text is private to the caller; never return it in an HTTP response.
    ProviderFailed(String),
    TimedOut,
    InvalidOutput,
}

#[async_trait]
pub trait VisionProvider: Send + Sync {
    async fn extract(&self, image: VisionImage) -> Result<String, VisionError>;
}

#[derive(Default)]
pub struct VisionRegistry {
    provider: RwLock<Option<Arc<dyn VisionProvider>>>,
}

impl VisionRegistry {
    pub fn register(&self, provider: Arc<dyn VisionProvider>) {
        *self.provider.write().expect("vision registry poisoned") = Some(provider);
    }

    pub async fn extract(&self, image: VisionImage) -> Result<String, VisionError> {
        let provider = self
            .provider
            .read()
            .expect("vision registry poisoned")
            .clone()
            .ok_or(VisionError::Unavailable)?;
        let raw = tokio::time::timeout(Duration::from_secs(60), provider.extract(image))
            .await
            .map_err(|_| VisionError::TimedOut)??;
        if raw.len() > 100 * 1024 {
            return Err(VisionError::InvalidOutput);
        }
        Ok(raw)
    }
}
