//! Stock-list input DTOs and an explicitly local name-resolution extension.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StockInputItem {
    pub code: Option<String>,
    pub name: Option<String>,
    pub confidence: String,
    /// One-based source row (or model array position for OCR).
    pub source_row: usize,
    /// Decoded source row/model item, including repeated and rejected occurrences.
    pub raw_input: String,
    pub rejected_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StockInputResponse {
    /// Canonical identities in first-occurrence order; only this list is deduplicated.
    pub codes: Vec<String>,
    pub items: Vec<StockInputItem>,
    pub raw_text: Option<String>,
}

impl StockInputResponse {
    pub fn from_items(items: Vec<StockInputItem>, raw_text: Option<String>) -> Self {
        let mut codes = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for code in items.iter().filter_map(|item| item.code.as_ref()) {
            if seen.insert(code.clone()) {
                codes.push(code.clone());
            }
        }
        Self {
            codes,
            items,
            raw_text,
        }
    }
}

/// Implementations consult only local indexes/caches, never the network.
/// Return all exact candidates so the importer can reject ambiguous names.
pub trait LocalStockNameResolver: Send + Sync {
    fn candidates(&self, name: &str) -> Vec<String>;
}

/// Host extension wrapper; the API also includes a frozen offline seed index.
pub struct StockNameResolver(pub Arc<dyn LocalStockNameResolver>);
