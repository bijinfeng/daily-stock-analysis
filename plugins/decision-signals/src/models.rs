//! Domain models and error type for the decision-signals plugin.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum DecisionSignalError {
    #[error("validation: {0}")]
    Validation(String),
    #[error("not_found: {0}")]
    NotFound(String),
    #[error("guardrail_blocked: {blocked_reason}")]
    GuardrailBlocked {
        blocked_reason: String,
        warnings: Vec<Value>,
    },
    #[error("source_report_not_found: {0}")]
    SourceReportNotFound(String),
    #[error("unsupported_report_type: {0}")]
    UnsupportedReportType(String),
    #[error("unsupported_report_snapshot: {0}")]
    UnsupportedReportSnapshot(String),
    #[error("unsupported_report: {0}")]
    UnsupportedReport(String),
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("storage: {0}")]
    Storage(String),
}

pub type Result<T> = std::result::Result<T, DecisionSignalError>;

/// Input for creating (or deduping) a decision signal. All fields are optional
/// at the serde layer; validation happens in `SignalService::create`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SignalInput {
    pub stock_code: Option<String>,
    pub stock_name: Option<String>,
    pub market: Option<String>,
    pub source_type: Option<String>,
    pub source_agent: Option<String>,
    pub source_report_id: Option<i64>,
    pub trace_id: Option<String>,
    #[serde(default)]
    pub decision_profile: Option<String>,
    pub market_phase: Option<String>,
    pub trigger_source: Option<String>,
    pub action: Option<String>,
    pub action_label: Option<String>,
    pub confidence: Option<f64>,
    pub score: Option<i64>,
    pub horizon: Option<String>,
    pub entry_low: Option<f64>,
    pub entry_high: Option<f64>,
    pub stop_loss: Option<f64>,
    pub target_price: Option<f64>,
    pub invalidation: Option<Value>,
    pub watch_conditions: Option<Value>,
    pub reason: Option<Value>,
    pub risk_summary: Option<Value>,
    pub catalyst_summary: Option<Value>,
    pub evidence: Option<Value>,
    pub data_quality_summary: Option<Value>,
    pub plan_quality: Option<String>,
    pub status: Option<String>,
    pub expires_at: Option<String>,
    pub metadata: Option<Value>,
    pub report_language: Option<String>,
}

/// Query-only decision profile filter that keeps "omitted" distinct from
/// an explicit JSON null. The create endpoint rejects an explicit null
/// `decision_profile`; omitting it falls back to metadata/default.
#[derive(Debug, Clone, Default)]
pub struct CreateSignalRequest {
    pub payload: SignalInput,
    pub decision_profile_explicit_null: bool,
}

impl<'de> Deserialize<'de> for CreateSignalRequest {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let decision_profile_explicit_null = value
            .as_object()
            .is_some_and(|object| object.contains_key("decision_profile") && object.get("decision_profile").is_some_and(serde_json::Value::is_null));
        let payload: SignalInput = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self {
            payload,
            decision_profile_explicit_null,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalItem {
    pub id: i64,
    pub stock_code: String,
    pub stock_name: Option<String>,
    pub market: String,
    pub source_type: String,
    pub source_agent: Option<String>,
    pub source_report_id: Option<i64>,
    pub trace_id: Option<String>,
    pub decision_profile: Option<String>,
    pub market_phase: Option<String>,
    pub trigger_source: String,
    pub action: String,
    pub action_label: Option<String>,
    pub confidence: Option<f64>,
    pub score: Option<i64>,
    pub horizon: Option<String>,
    pub entry_low: Option<f64>,
    pub entry_high: Option<f64>,
    pub stop_loss: Option<f64>,
    pub target_price: Option<f64>,
    pub invalidation: Option<String>,
    pub watch_conditions: Option<String>,
    pub reason: Option<String>,
    pub risk_summary: Option<String>,
    pub catalyst_summary: Option<String>,
    pub evidence: Option<Value>,
    pub data_quality_summary: Option<Value>,
    pub plan_quality: String,
    pub status: String,
    pub expires_at: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalWriteResult {
    pub item: SignalItem,
    pub created: bool,
    #[serde(skip)]
    pub refreshed: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SignalFilter {
    pub stock_code: Option<String>,
    pub market: Option<String>,
    pub action: Option<String>,
    pub market_phase: Option<String>,
    pub decision_profile: Option<String>,
    pub source_type: Option<String>,
    pub source_report_id: Option<i64>,
    pub trace_id: Option<String>,
    pub trigger_source: Option<String>,
    pub status: Option<String>,
    pub created_from: Option<String>,
    pub created_to: Option<String>,
    pub expires_from: Option<String>,
    pub expires_to: Option<String>,
    #[serde(default)]
    pub holding_only: bool,
    pub account_id: Option<i64>,
    #[serde(default = "default_page")]
    pub page: i64,
    #[serde(default = "default_page_size")]
    pub page_size: i64,
}

fn default_page() -> i64 {
    1
}

fn default_page_size() -> i64 {
    20
}

#[derive(Debug, Clone, Serialize)]
pub struct SignalPage {
    pub items: Vec<SignalItem>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusPatch {
    pub status: String,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub metadata: Option<Option<Value>>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> std::result::Result<Option<Option<Value>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // Omitted -> None, explicit null -> Some(None), object -> Some(Some(v)).
    Ok(Some(Option::<Value>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Deserialize)]
pub struct FeedbackInput {
    pub feedback_value: String,
    pub reason_code: Option<String>,
    pub note: Option<String>,
    #[serde(default = "default_feedback_source")]
    pub source: String,
}

fn default_feedback_source() -> String {
    "api".to_owned()
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackItem {
    pub signal_id: i64,
    pub feedback_value: Option<String>,
    pub reason_code: Option<String>,
    pub note: Option<String>,
    pub source: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OutcomeRunInput {
    pub signal_id: Option<i64>,
    pub horizons: Option<Vec<String>>,
    #[serde(default)]
    pub force: bool,
    pub market: Option<String>,
    pub stock_code: Option<String>,
    pub action: Option<String>,
    pub source_type: Option<String>,
    pub status: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    100
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct OutcomeFilter {
    pub signal_id: Option<i64>,
    pub horizon: Option<String>,
    pub engine_version: Option<String>,
    pub eval_status: Option<String>,
    pub outcome: Option<String>,
    #[serde(default = "default_page")]
    pub page: i64,
    #[serde(default = "default_page_size")]
    pub page_size: i64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct StatsFilter {
    pub horizons: Option<Vec<String>>,
    pub engine_version: Option<String>,
    pub statuses: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutcomeItem {
    pub id: i64,
    pub signal_id: i64,
    pub horizon: String,
    pub engine_version: String,
    pub eval_status: String,
    pub outcome: Option<String>,
    pub direction_expected: Option<String>,
    pub direction_correct: Option<bool>,
    pub unable_reason: Option<String>,
    pub anchor_date: Option<String>,
    pub eval_window_days: Option<i64>,
    pub start_price: Option<f64>,
    pub end_close: Option<f64>,
    pub max_high: Option<f64>,
    pub min_low: Option<f64>,
    pub stock_return_pct: Option<f64>,
    pub action: Option<String>,
    pub market: Option<String>,
    pub market_phase: Option<String>,
    pub source_type: Option<String>,
    pub source_agent: Option<String>,
    pub plan_quality: Option<String>,
    pub data_quality_level: Option<String>,
    pub holding_state: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutcomePage {
    pub items: Vec<OutcomeItem>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutcomeRunResult {
    pub items: Vec<OutcomeItem>,
    pub evaluated: i64,
    pub created: i64,
    pub updated: i64,
    pub skipped: i64,
    pub engine_version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewMemory {
    pub stock_code: String,
    pub scope: String,
    pub sample_size: i64,
    pub completed: i64,
    pub hit_rate_pct: Option<f64>,
    pub avg_return_pct: Option<f64>,
    pub common_miss_reasons: Vec<String>,
    pub confidence_adjustment: String,
    pub notes: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReassessInput {
    pub source_report_id: i64,
    pub decision_profile: String,
    #[serde(default)]
    pub persist: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReassessResponse {
    pub preview: Option<Value>,
    pub item: Option<SignalItem>,
    pub created: bool,
    pub persist_status: Option<String>,
    pub warnings: Vec<Value>,
    pub blocked_reason: Option<String>,
}

