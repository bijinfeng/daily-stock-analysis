//! Alert rule CRUD, dry-run evaluation and trigger history backed by SQLite.
//!
//! Scope: the symbol-oriented runtime types from upstream Alert Center P1-P5:
//! `price_cross`, `price_change_percent`, `volume_spike` and the five
//! technical indicator types. Portfolio and market-light types are accepted
//! by rule validation only when their scope matches; evaluation for those
//! domains lives in their own plugins and is reported as `skipped` here.

use std::sync::Arc;

use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::indicators::{
    self, compute_required_bars, compute_requested_days, evaluate, is_technical_alert_type,
    normalize_parameters, threshold_for_indicator, Bar, IndicatorEvaluation, MAX_REQUESTED_DAYS,
};

pub const LEGACY_RUNTIME_ALERT_TYPES: &[&str] = &["price_cross", "price_change_percent", "volume_spike"];
pub const PORTFOLIO_ALERT_TYPES: &[&str] = &[
    "portfolio_stop_loss",
    "portfolio_concentration",
    "portfolio_drawdown",
    "portfolio_price_stale",
];
pub const MARKET_ALERT_TYPES: &[&str] = &["market_light_status", "market_light_score_drop"];
pub const SUPPORTED_TARGET_SCOPES: &[&str] = &[
    "single_symbol",
    "watchlist",
    "portfolio_holdings",
    "portfolio_account",
    "market",
];
pub const SUPPORTED_SEVERITIES: &[&str] = &["info", "warning", "critical"];

pub type Result<T> = std::result::Result<T, AlertError>;

#[derive(Debug, thiserror::Error)]
pub enum AlertError {
    #[error("validation_error: {0}")]
    Validation(String),
    #[error("unsupported_alert_type: {0}")]
    Unsupported(String),
    #[error("not_found: {0}")]
    NotFound(String),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("storage error: {0}")]
    Storage(String),
}

impl From<dsa_service_storage::StorageError> for AlertError {
    fn from(value: dsa_service_storage::StorageError) -> Self {
        Self::Storage(value.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRule {
    pub id: i64,
    pub name: String,
    pub target_scope: String,
    pub target: String,
    pub alert_type: String,
    pub parameters: Map<String, Value>,
    pub severity: String,
    pub enabled: bool,
    pub source: String,
    pub cooldown_policy: Option<Value>,
    pub notification_policy: Option<Value>,
    pub last_triggered_at: Option<String>,
    pub cooldown_until: Option<String>,
    pub cooldown_active: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleInput {
    pub name: Option<String>,
    pub target_scope: Option<String>,
    pub target: Option<String>,
    pub alert_type: Option<String>,
    pub parameters: Option<Value>,
    pub severity: Option<String>,
    pub enabled: Option<bool>,
    pub cooldown_policy: Option<Value>,
    pub notification_policy: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RulePatch {
    #[serde(deserialize_with = "deserialize_double_option")]
    pub name: Option<Option<String>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub target_scope: Option<Option<String>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub target: Option<Option<String>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub alert_type: Option<Option<String>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub parameters: Option<Option<Value>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub severity: Option<Option<String>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub enabled: Option<Option<bool>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub cooldown_policy: Option<Option<Value>>,
    #[serde(deserialize_with = "deserialize_double_option")]
    pub notification_policy: Option<Option<Value>>,
}

fn deserialize_double_option<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleFilter {
    pub enabled: Option<bool>,
    pub alert_type: Option<String>,
    pub target_scope: Option<String>,
    pub target: Option<String>,
    pub source: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulePage {
    pub items: Vec<AlertRule>,
    pub total: u64,
    pub page: i64,
    pub page_size: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_sources: Option<RuleSources>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleSources {
    pub legacy_configured: u64,
    pub legacy_effective: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TriggerFilter {
    pub rule_id: Option<i64>,
    pub target: Option<String>,
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertTrigger {
    pub id: i64,
    pub rule_id: Option<i64>,
    pub target: String,
    pub observed_value: Option<f64>,
    pub threshold: Option<f64>,
    pub reason: Option<String>,
    pub data_source: Option<String>,
    pub data_timestamp: Option<String>,
    pub triggered_at: Option<String>,
    pub status: String,
    pub diagnostics: Option<String>,
    pub market_phase_summary: Option<Value>,
    pub analysis_context_pack_overview: Option<Value>,
    pub analysis_visibility_source: Option<String>,
    pub decision_signal_summary: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerPage {
    pub items: Vec<AlertTrigger>,
    pub total: u64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationFilter {
    pub trigger_id: Option<i64>,
    pub channel: Option<String>,
    pub success: Option<bool>,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertNotification {
    pub id: i64,
    pub trigger_id: Option<i64>,
    pub channel: String,
    pub attempt: i64,
    pub success: bool,
    pub error_code: Option<String>,
    pub retryable: bool,
    pub latency_ms: Option<i64>,
    pub diagnostics: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationPage {
    pub items: Vec<AlertNotification>,
    pub total: u64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetResult {
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_target: Option<String>,
    pub status: String,
    pub record_status: Option<String>,
    pub triggered: bool,
    pub observed_value: Option<f64>,
    pub threshold: Option<f64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleTestResponse {
    pub rule_id: i64,
    pub target_scope: Option<String>,
    pub status: String,
    pub triggered: bool,
    pub observed_value: Option<f64>,
    pub message: String,
    pub evaluated_count: u32,
    pub triggered_count: u32,
    pub degraded_count: u32,
    pub skipped_count: u32,
    pub failed_count: u32,
    pub target_results: Vec<TargetResult>,
}

/// Market data passed by the API layer for a dry-run test.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TestContext {
    pub bars: Vec<Bar>,
    /// Quote fields, mirroring upstream's quote aliases.
    pub price: Option<f64>,
    pub change_percent: Option<f64>,
    pub data_timestamp: Option<String>,
    pub data_source: Option<String>,
    /// Set by an API adapter when fetching quote/history failed. The message
    /// is returned as an evaluation error without leaking provider details.
    pub evaluation_error: Option<String>,
}

#[derive(Clone)]
pub struct AlertService {
    pub db: Arc<dsa_service_storage::Database>,
    /// Optional legacy rules JSON for source counts (upstream env config).
    pub legacy_rules_json: Option<String>,
}

impl AlertService {
    pub fn new(db: Arc<dsa_service_storage::Database>) -> Self {
        Self { db, legacy_rules_json: None }
    }

    pub fn create_rule(&self, input: &RuleInput) -> Result<AlertRule> {
        let fields = normalize_rule_payload(input, "api", None)?;
        let conn = self.db.connection()?;
        let now = Utc::now().naive_utc().to_string();
        conn.execute(
            "INSERT INTO alert_rules (name, target_scope, target, alert_type, parameters, severity, enabled, source, cooldown_policy, notification_policy, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                fields.name, fields.target_scope, fields.target, fields.alert_type,
                serde_json::to_string(&fields.parameters).unwrap_or_else(|_| "{}".into()),
                fields.severity, if fields.enabled { 1 } else { 0 }, fields.source,
                fields.cooldown_policy.as_ref().map(|v| v.to_string()),
                fields.notification_policy.as_ref().map(|v| v.to_string()),
                now, now,
            ],
        )?;
        let id = conn.last_insert_rowid();
        drop(conn);
        self.get_rule(id)
    }

    pub fn get_rule(&self, id: i64) -> Result<AlertRule> {
        let conn = self.db.connection()?;
        let row = conn
            .query_row(
                "SELECT id, name, target_scope, target, alert_type, parameters, severity, enabled, source, cooldown_policy, notification_policy, created_at, updated_at FROM alert_rules WHERE id=?1",
                params![id],
                |row| {
                    let parameters: String = row.get(5)?;
                    let cooldown: Option<String> = row.get(9)?;
                    let notification: Option<String> = row.get(10)?;
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        parameters,
                        row.get::<_, String>(6)?,
                        row.get::<_, i64>(7)? != 0,
                        row.get::<_, String>(8)?,
                        cooldown,
                        notification,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, Option<String>>(12)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            id,
            name,
            target_scope,
            target,
            alert_type,
            parameters,
            severity,
            enabled,
            source,
            cooldown_policy,
            notification_policy,
            created_at,
            updated_at,
        )) = row
        else {
            return Err(AlertError::NotFound(format!("Alert rule not found: {id}")));
        };
        let (last_triggered_at, cooldown_until, cooldown_active) =
            cooldown_summary(&conn, id, &target, &severity)?;
        Ok(AlertRule {
            id,
            name,
            target_scope,
            target,
            alert_type,
            parameters: parse_object(&parameters),
            severity,
            enabled,
            source,
            cooldown_policy: cooldown_policy.and_then(|raw| serde_json::from_str(&raw).ok()),
            notification_policy: notification_policy.and_then(|raw| serde_json::from_str(&raw).ok()),
            last_triggered_at,
            cooldown_until,
            cooldown_active,
            created_at,
            updated_at,
        })
    }

    pub fn update_rule(&self, id: i64, patch: &RulePatch) -> Result<AlertRule> {
        if patch.name.is_none()
            && patch.target_scope.is_none()
            && patch.target.is_none()
            && patch.alert_type.is_none()
            && patch.parameters.is_none()
            && patch.severity.is_none()
            && patch.enabled.is_none()
            && patch.cooldown_policy.is_none()
            && patch.notification_policy.is_none()
        {
            return Err(AlertError::Validation("update payload must not be empty".into()));
        }
        let existing = self.get_rule(id)?;
        let payload = patch_to_input(patch, &existing)?;
        let fields = normalize_rule_payload(&payload, &existing.source, Some(&existing))?;
        let conn = self.db.connection()?;
        let now = Utc::now().naive_utc().to_string();
        conn.execute(
            "UPDATE alert_rules SET name=?1, target_scope=?2, target=?3, alert_type=?4, parameters=?5, severity=?6, enabled=?7, cooldown_policy=?8, notification_policy=?9, updated_at=?10 WHERE id=?11",
            params![
                fields.name, fields.target_scope, fields.target, fields.alert_type,
                serde_json::to_string(&fields.parameters).unwrap_or_else(|_| "{}".into()),
                fields.severity, if fields.enabled { 1 } else { 0 },
                fields.cooldown_policy.as_ref().map(|v| v.to_string()),
                fields.notification_policy.as_ref().map(|v| v.to_string()),
                now, id,
            ],
        )?;
        drop(conn);
        self.get_rule(id)
    }

    pub fn delete_rule(&self, id: i64) -> Result<u64> {
        let conn = self.db.connection()?;
        let changed = conn.execute("DELETE FROM alert_rules WHERE id=?1", params![id])?;
        if changed == 0 {
            return Err(AlertError::NotFound(format!("Alert rule not found: {id}")));
        }
        Ok(changed as u64)
    }

    pub fn set_enabled(&self, id: i64, enabled: bool) -> Result<AlertRule> {
        let conn = self.db.connection()?;
        let changed = conn.execute(
            "UPDATE alert_rules SET enabled=?1, updated_at=?2 WHERE id=?3",
            params![if enabled { 1 } else { 0 }, Utc::now().naive_utc().to_string(), id],
        )?;
        drop(conn);
        if changed == 0 {
            return Err(AlertError::NotFound(format!("Alert rule not found: {id}")));
        }
        self.get_rule(id)
    }

    pub fn list_rules(&self, filter: &RuleFilter) -> Result<RulePage> {
        let page = filter.page.max(1);
        let page_size = if filter.page_size == 0 { 20 } else { filter.page_size.clamp(1, 100) };
        let conn = self.db.connection()?;
        let mut where_sql = String::from(" WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(enabled) = filter.enabled {
            values.push((if enabled { 1 } else { 0 }).into());
            where_sql.push_str(&format!(" AND enabled = ?{}", values.len()));
        }
        for (column, value) in [
            ("alert_type", filter.alert_type.as_deref()),
            ("target_scope", filter.target_scope.as_deref()),
            ("target", filter.target.as_deref()),
            ("source", filter.source.as_deref()),
        ] {
            if let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) {
                values.push(format!("%{}%", value.to_lowercase()).into());
                where_sql.push_str(&format!(" AND lower({column}) LIKE ?{}", values.len()));
            }
        }
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM alert_rules{where_sql}"),
            rusqlite::params_from_iter(values.iter()),
            |row| row.get(0),
        )?;
        values.push(page_size.into());
        let limit_idx = values.len();
        values.push(((page - 1) * page_size).into());
        let sql = format!(
            "SELECT id FROM alert_rules{where_sql} ORDER BY id DESC LIMIT ?{limit_idx} OFFSET ?{}",
            values.len()
        );
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| row.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        drop(conn);
        let items = ids
            .into_iter()
            .map(|id| self.get_rule(id))
            .collect::<Result<Vec<_>>>()?;
        Ok(RulePage {
            items,
            total: total as u64,
            page,
            page_size,
            rule_sources: Some(self.rule_sources()),
        })
    }

    pub fn rule_sources(&self) -> RuleSources {
        let raw = self.legacy_rules_json.as_deref().unwrap_or("");
        let configured = serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|value| value.as_array().map(|a| a.len()))
            .unwrap_or(0) as u64;
        RuleSources {
            legacy_configured: configured,
            legacy_effective: configured,
        }
    }

    pub fn test_rule(&self, id: i64, context: &TestContext) -> Result<RuleTestResponse> {
        let rule = self.get_rule(id)?;
        let result = self.evaluate_rule(&rule, context);
        let record_status = result.record_status.clone();
        let is_failed = record_status.as_deref() == Some("failed")
            || result.status == "evaluation_error";
        Ok(RuleTestResponse {
            rule_id: id,
            target_scope: Some(rule.target_scope),
            status: result.status.clone(),
            triggered: result.triggered,
            observed_value: result.observed_value,
            message: result.message.clone(),
            evaluated_count: 1,
            triggered_count: u32::from(result.triggered),
            degraded_count: u32::from(record_status.as_deref() == Some("degraded")),
            skipped_count: u32::from(record_status.as_deref() == Some("skipped")),
            failed_count: u32::from(is_failed),
            target_results: vec![TargetResult {
                target: rule.target.clone(),
                display_target: None,
                status: result.status,
                record_status,
                triggered: result.triggered,
                observed_value: result.observed_value,
                threshold: result.threshold,
                message: result.message,
            }],
        })
    }

    pub fn evaluate_rule_for_target(
        &self,
        rule: &AlertRule,
        target: &str,
        context: &TestContext,
    ) -> TargetResult {
        let mut scoped = rule.clone();
        scoped.target = target.to_owned();
        if matches!(rule.target_scope.as_str(), "watchlist" | "portfolio_holdings")
            && (LEGACY_RUNTIME_ALERT_TYPES.contains(&rule.alert_type.as_str())
                || is_technical_alert_type(&rule.alert_type))
        {
            scoped.target_scope = "single_symbol".into();
        }
        self.evaluate_rule(&scoped, context)
    }

    pub fn evaluate_rule(&self, rule: &AlertRule, context: &TestContext) -> TargetResult {
        let base = |status: &str,
                    record_status: Option<&str>,
                    triggered: bool,
                    observed: Option<f64>,
                    threshold: Option<f64>,
                    message: String| TargetResult {
            target: rule.target.clone(),
            display_target: None,
            status: status.into(),
            record_status: record_status.map(str::to_owned),
            triggered,
            observed_value: observed,
            threshold,
            message,
        };
        if let Some(error) = context.evaluation_error.as_deref() {
            return base(
                "evaluation_error",
                Some("failed"),
                false,
                None,
                rule_threshold(rule),
                sanitize_message(error),
            );
        }
        if rule.target_scope != "single_symbol" {
            return base(
                "not_triggered",
                Some("skipped"),
                false,
                None,
                None,
                format!("target scope '{}' is evaluated by its owning plugin", rule.target_scope),
            );
        }
        match rule.alert_type.as_str() {
            "price_cross" => {
                let threshold = rule.parameters.get("price").and_then(Value::as_f64);
                let direction = rule.parameters.get("direction").and_then(Value::as_str).unwrap_or("above");
                let Some(price) = context.price.filter(|v| *v > 0.0) else {
                    return base(
                        "not_triggered",
                        Some("skipped"),
                        false,
                        None,
                        threshold,
                        "No valid realtime price available".into(),
                    );
                };
                let triggered = match (direction, threshold) {
                    ("above", Some(t)) => price >= t,
                    ("below", Some(t)) => price <= t,
                    _ => false,
                };
                base(
                    if triggered { "triggered" } else { "not_triggered" },
                    Some(if triggered { "triggered" } else { "not_triggered" }),
                    triggered,
                    Some(price),
                    threshold,
                    format!("{} price {direction} {}: current = {price}", rule.target, threshold.unwrap_or_default()),
                )
            }
            "price_change_percent" => {
                let threshold = rule.parameters.get("change_pct").and_then(Value::as_f64);
                let direction = rule.parameters.get("direction").and_then(Value::as_str).unwrap_or("up");
                let Some(change) = context.change_percent.filter(|v| v.is_finite()) else {
                    return base(
                        "not_triggered",
                        Some("skipped"),
                        false,
                        None,
                        threshold,
                        "No valid realtime change percent available".into(),
                    );
                };
                let triggered = match (direction, threshold) {
                    ("up", Some(t)) => change >= t.abs(),
                    ("down", Some(t)) => change <= -t.abs(),
                    _ => false,
                };
                base(
                    if triggered { "triggered" } else { "not_triggered" },
                    Some(if triggered { "triggered" } else { "not_triggered" }),
                    triggered,
                    Some(change),
                    threshold,
                    format!("{} change {direction} {}%: current = {change}%", rule.target, threshold.unwrap_or_default()),
                )
            }
            "volume_spike" => {
                let multiplier = rule.parameters.get("multiplier").and_then(Value::as_f64).unwrap_or(2.0);
                let volumes: Vec<f64> = context
                    .bars
                    .iter()
                    .rev()
                    .take(21)
                    .rev()
                    .filter_map(|b| b.volume.filter(|v| v.is_finite()))
                    .collect();
                let Some(&latest) = volumes.last() else {
                    return base("not_triggered", Some("degraded"), false, None, None, "volume data unavailable".into());
                };
                if volumes.len() < 2 {
                    return base("not_triggered", Some("degraded"), false, Some(latest), None, "insufficient volume history".into());
                }
                let prior = &volumes[..volumes.len() - 1];
                let average = prior.iter().sum::<f64>() / prior.len() as f64;
                if !average.is_finite() || average <= 0.0 {
                    return base("not_triggered", Some("degraded"), false, Some(latest), None, "volume baseline unavailable".into());
                }
                let threshold = average * multiplier;
                let triggered = latest > threshold;
                base(
                    if triggered { "triggered" } else { "not_triggered" },
                    Some(if triggered { "triggered" } else { "not_triggered" }),
                    triggered,
                    Some(latest),
                    Some(average),
                    format!("{} volume {latest:.2} vs {multiplier}x average {average:.2}", rule.target),
                )
            }
            alert_type if is_technical_alert_type(alert_type) => {
                let params = Value::Object(rule.parameters.clone());
                let evaluation: IndicatorEvaluation = evaluate(
                    alert_type,
                    &rule.target,
                    &params,
                    &context.bars,
                    None,
                );
                let record_status = match evaluation.status.as_str() {
                    "triggered" | "not_triggered" => evaluation.status.clone(),
                    _ => "degraded".into(),
                };
                base(
                    &evaluation.status,
                    Some(&record_status),
                    evaluation.status == "triggered",
                    evaluation.observed_value,
                    evaluation.threshold,
                    evaluation.message,
                )
            }
            other => base(
                "evaluation_error",
                Some("failed"),
                false,
                None,
                None,
                format!("unsupported runtime alert type: {other}"),
            ),
        }
    }

    /// Writes a trigger row using the given evaluation, optionally appending
    /// an alert notification attempt. Returns the new trigger id.
    pub fn record_trigger(
        &self,
        rule: &AlertRule,
        result: &TargetResult,
        data_source: &str,
        data_timestamp: Option<&str>,
    ) -> Result<i64> {
        let conn = self.db.connection()?;
        let now = Utc::now().naive_utc().to_string();
        conn.execute(
            "INSERT INTO alert_triggers (rule_id, target, observed_value, threshold, reason, data_source, data_timestamp, triggered_at, status, diagnostics) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                rule.id, rule.target, result.observed_value, result.threshold, result.message,
                data_source, data_timestamp, now,
                result.record_status.as_deref().unwrap_or(&result.status),
                serde_json::to_string(&json!({"rule_id": rule.id, "alert_type": rule.alert_type})).ok(),
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Records a trigger once per rule/target/data timestamp. Non-trigger
    /// statuses are always appended so skipped/degraded diagnostics remain
    /// observable in history.
    pub fn record_trigger_if_absent(
        &self,
        rule: &AlertRule,
        result: &TargetResult,
        data_source: &str,
        data_timestamp: Option<&str>,
    ) -> Result<(i64, bool)> {
        let status = result.record_status.as_deref().unwrap_or(&result.status);
        if status == "triggered" {
            if let Some(timestamp) = data_timestamp.filter(|value| !value.trim().is_empty()) {
                let conn = self.db.connection()?;
                let existing: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM alert_triggers WHERE rule_id=?1 AND target=?2 AND status='triggered' AND data_timestamp=?3 ORDER BY id LIMIT 1",
                        params![rule.id, rule.target, timestamp],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(id) = existing {
                    return Ok((id, false));
                }
            }
        }
        Ok((
            self.record_trigger(rule, result, data_source, data_timestamp)?,
            true,
        ))
    }

    pub fn record_notification(
        &self,
        trigger_id: i64,
        channel: &str,
        attempt: i64,
        success: bool,
        error_code: Option<&str>,
        retryable: bool,
        latency_ms: Option<i64>,
    ) -> Result<i64> {
        let conn = self.db.connection()?;
        conn.execute(
            "INSERT INTO alert_notifications (trigger_id, channel, attempt, success, error_code, retryable, latency_ms, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                trigger_id, channel, attempt, if success { 1 } else { 0 }, error_code,
                if retryable { 1 } else { 0 }, latency_ms, Utc::now().naive_utc().to_string()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_triggers(&self, filter: &TriggerFilter) -> Result<TriggerPage> {
        let page = filter.page.max(1);
        let page_size = if filter.page_size == 0 { 20 } else { filter.page_size.clamp(1, 100) };
        let conn = self.db.connection()?;
        let mut where_sql = String::from(" WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(rule_id) = filter.rule_id {
            values.push(rule_id.into());
            where_sql.push_str(&format!(" AND rule_id = ?{}", values.len()));
        }
        if let Some(target) = filter.target.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            values.push(target.to_lowercase().into());
            where_sql.push_str(&format!(" AND lower(target) = ?{}", values.len()));
        }
        if let Some(status) = filter.status.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            values.push(status.to_lowercase().into());
            where_sql.push_str(&format!(" AND lower(status) = ?{}", values.len()));
        }
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM alert_triggers{where_sql}"),
            rusqlite::params_from_iter(values.iter()),
            |row| row.get(0),
        )?;
        values.push(page_size.into());
        let limit_idx = values.len();
        values.push(((page - 1) * page_size).into());
        let sql = format!(
            "SELECT id, rule_id, target, observed_value, threshold, reason, data_source, data_timestamp, triggered_at, status, diagnostics \
             FROM alert_triggers{where_sql} ORDER BY id DESC LIMIT ?{limit_idx} OFFSET ?{}",
            values.len()
        );
        let mut stmt = conn.prepare(&sql)?;
        let items = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                let diagnostics: Option<String> = row.get(10)?;
                let parsed = diagnostics.as_deref().and_then(|v| serde_json::from_str::<Value>(v).ok());
                Ok(AlertTrigger {
                    id: row.get(0)?,
                    rule_id: row.get(1)?,
                    target: row.get(2)?,
                    observed_value: row.get(3)?,
                    threshold: row.get(4)?,
                    reason: row.get(5)?,
                    data_source: row.get(6)?,
                    data_timestamp: row.get(7)?,
                    triggered_at: row.get(8)?,
                    status: row.get(9)?,
                    market_phase_summary: parsed.as_ref().and_then(|v| v.get("market_phase_summary").cloned()),
                    analysis_context_pack_overview: parsed.as_ref().and_then(|v| v.get("analysis_context_pack_overview").cloned()),
                    analysis_visibility_source: parsed.as_ref().and_then(|v| v.get("analysis_visibility_source").and_then(Value::as_str).map(str::to_owned)),
                    decision_signal_summary: parsed.as_ref().and_then(|v| v.get("decision_signal_summary").cloned()),
                    diagnostics,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(TriggerPage { items, total: total as u64, page, page_size })
    }

    pub fn list_notifications(&self, filter: &NotificationFilter) -> Result<NotificationPage> {
        let page = filter.page.max(1);
        let page_size = if filter.page_size == 0 { 20 } else { filter.page_size.clamp(1, 100) };
        let conn = self.db.connection()?;
        let mut where_sql = String::from(" WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(trigger_id) = filter.trigger_id {
            values.push(trigger_id.into());
            where_sql.push_str(&format!(" AND trigger_id = ?{}", values.len()));
        }
        if let Some(channel) = filter.channel.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            values.push(channel.to_lowercase().into());
            where_sql.push_str(&format!(" AND lower(channel) = ?{}", values.len()));
        }
        if let Some(success) = filter.success {
            values.push((if success { 1 } else { 0 }).into());
            where_sql.push_str(&format!(" AND success = ?{}", values.len()));
        }
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM alert_notifications{where_sql}"),
            rusqlite::params_from_iter(values.iter()),
            |row| row.get(0),
        )?;
        values.push(page_size.into());
        let limit_idx = values.len();
        values.push(((page - 1) * page_size).into());
        let sql = format!(
            "SELECT id, trigger_id, channel, attempt, success, error_code, retryable, latency_ms, diagnostics, created_at \
             FROM alert_notifications{where_sql} ORDER BY id DESC LIMIT ?{limit_idx} OFFSET ?{}",
            values.len()
        );
        let mut stmt = conn.prepare(&sql)?;
        let items = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok(AlertNotification {
                    id: row.get(0)?,
                    trigger_id: row.get(1)?,
                    channel: row.get(2)?,
                    attempt: row.get(3)?,
                    success: row.get::<_, i64>(4)? != 0,
                    error_code: row.get(5)?,
                    retryable: row.get::<_, i64>(6)? != 0,
                    latency_ms: row.get(7)?,
                    diagnostics: row.get(8)?,
                    created_at: row.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(NotificationPage { items, total: total as u64, page, page_size })
    }

    /// Marks a cooldown row for the rule/target/severity triple. Mirrors the
    /// upstream unique key semantics while keeping timestamps ISO strings.
    pub fn upsert_cooldown(
        &self,
        rule_id: i64,
        target: &str,
        severity: &str,
        seconds: i64,
        reason: Option<&str>,
    ) -> Result<()> {
        let conn = self.db.connection()?;
        let now = Utc::now().naive_utc();
        let until = now + chrono::Duration::seconds(seconds.max(0));
        conn.execute(
            "INSERT INTO alert_cooldowns (rule_id, rule_key, target, severity, last_triggered_at, cooldown_until, reason, state, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,'active',?8) \
             ON CONFLICT(rule_id, target, severity) DO UPDATE SET \
               last_triggered_at=excluded.last_triggered_at, cooldown_until=excluded.cooldown_until, \
               reason=excluded.reason, state=excluded.state, updated_at=excluded.updated_at",
            params![
                rule_id, format!("rule:{rule_id}:{target}:{severity}"), target, severity,
                now.to_string(), until.to_string(), reason, now.to_string()
            ],
        )?;
        Ok(())
    }

    pub fn cooldown_active(&self, rule_id: i64, target: &str, severity: &str) -> Result<bool> {
        let conn = self.db.connection()?;
        let until: Option<String> = conn
            .query_row(
                "SELECT cooldown_until FROM alert_cooldowns WHERE rule_id=?1 AND target=?2 AND severity=?3 AND state='active'",
                params![rule_id, target, severity],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(until.is_some_and(|value| {
            chrono::NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S%.f")
                .or_else(|_| chrono::NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S"))
                .is_ok_and(|until| until > Utc::now().naive_utc())
        }))
    }
}

/// Masks credentials, URLs and long opaque tokens from user-visible errors.
pub fn sanitize_message(raw: &str) -> String {
    let text = raw.trim();
    let lower = text.to_ascii_lowercase();
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    while cursor < text.len() {
        let rest = &lower[cursor..];
        let url = ["https://", "http://"]
            .iter()
            .filter_map(|needle| rest.find(needle))
            .min();
        let secret = ["token=", "api_key=", "apikey=", "key=", "secret="]
            .iter()
            .filter_map(|needle| rest.find(needle))
            .min();
        let next = match (url, secret) {
            (Some(u), Some(s)) => Some((u, s)),
            (Some(u), None) => Some((u, usize::MAX)),
            (None, Some(s)) => Some((usize::MAX, s)),
            (None, None) => None,
        };
        let Some((url_pos, secret_pos)) = next else {
            output.push_str(&text[cursor..]);
            break;
        };
        if url_pos < secret_pos {
            let start = cursor + url_pos;
            output.push_str(&text[cursor..start]);
            output.push_str("[redacted-url]");
            cursor = start
                + text[start..]
                    .find(|c: char| c.is_whitespace() || c == ')')
                    .unwrap_or(text[start..].len());
        } else {
            let start = cursor + secret_pos;
            let marker_end = text[start..]
                .find('=')
                .map(|offset| start + offset + 1)
                .unwrap_or(start);
            output.push_str(&text[cursor..marker_end]);
            output.push_str("[redacted]");
            cursor = marker_end
                + text[marker_end..]
                    .find(|c: char| c.is_whitespace() || c == '&' || c == ',')
                    .unwrap_or(text[marker_end..].len());
        }
    }
    output.chars().take(300).collect()
}

fn cooldown_summary(
    conn: &rusqlite::Connection,
    rule_id: i64,
    target: &str,
    severity: &str,
) -> Result<(Option<String>, Option<String>, bool)> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT last_triggered_at, cooldown_until FROM alert_cooldowns WHERE rule_id=?1 AND target=?2 AND severity=?3 AND state='active'",
            params![rule_id, target, severity],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((last, until)) = row else {
        return Ok((None, None, false));
    };
    let active = until.as_deref().is_some_and(|value| {
        chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
            .or_else(|_| chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S"))
            .is_ok_and(|until| until > Utc::now().naive_utc())
    });
    Ok((last, until, active))
}

fn parse_object(raw: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn patch_to_input(patch: &RulePatch, existing: &AlertRule) -> Result<RuleInput> {
    let name = match &patch.name {
        Some(value) => Some(value.clone().ok_or_else(|| AlertError::Validation("name must not be null".into()))?),
        None => Some(existing.name.clone()),
    };
    let target_scope = match &patch.target_scope {
        Some(value) => Some(value.clone().ok_or_else(|| AlertError::Validation("target_scope must not be null".into()))?),
        None => Some(existing.target_scope.clone()),
    };
    let target = match &patch.target {
        Some(value) => Some(value.clone().ok_or_else(|| AlertError::Validation("target must not be null".into()))?),
        None => Some(existing.target.clone()),
    };
    let alert_type = match &patch.alert_type {
        Some(value) => Some(value.clone().ok_or_else(|| AlertError::Validation("alert_type must not be null".into()))?),
        None => Some(existing.alert_type.clone()),
    };
    let parameters = match &patch.parameters {
        Some(value) => Some(value.clone().ok_or_else(|| AlertError::Validation("parameters must not be null".into()))?),
        None => Some(Value::Object(existing.parameters.clone())),
    };
    let severity = match &patch.severity {
        Some(value) => Some(value.clone().ok_or_else(|| AlertError::Validation("severity must not be null".into()))?),
        None => Some(existing.severity.clone()),
    };
    let enabled = match patch.enabled {
        Some(value) => Some(value.ok_or_else(|| AlertError::Validation("enabled must not be null".into()))?),
        None => Some(existing.enabled),
    };
    let cooldown_policy = match &patch.cooldown_policy {
        Some(value) => value.clone(),
        None => existing.cooldown_policy.clone(),
    };
    let notification_policy = match &patch.notification_policy {
        Some(value) => value.clone(),
        None => existing.notification_policy.clone(),
    };
    Ok(RuleInput {
        name,
        target_scope,
        target,
        alert_type,
        parameters,
        severity,
        enabled,
        cooldown_policy,
        notification_policy,
    })
}

#[derive(Debug)]
struct NormalizedRule {
    name: String,
    target_scope: String,
    target: String,
    alert_type: String,
    parameters: Map<String, Value>,
    severity: String,
    enabled: bool,
    source: String,
    cooldown_policy: Option<Value>,
    notification_policy: Option<Value>,
}

fn normalize_rule_payload(
    payload: &RuleInput,
    source: &str,
    existing: Option<&AlertRule>,
) -> Result<NormalizedRule> {
    let target_scope = payload
        .target_scope
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("single_symbol")
        .to_owned();
    if !SUPPORTED_TARGET_SCOPES.contains(&target_scope.as_str()) {
        return Err(AlertError::Validation(format!("unsupported target_scope: {target_scope}")));
    }
    let target = payload
        .target
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AlertError::Validation("target is required".into()))?
        .to_owned();
    if target.chars().count() > 64 {
        return Err(AlertError::Validation("target must be at most 64 characters".into()));
    }
    let alert_type = payload
        .alert_type
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_lowercase();
    let symbol_types: Vec<&str> = LEGACY_RUNTIME_ALERT_TYPES
        .iter()
        .chain(indicators::TECHNICAL_ALERT_TYPES.iter())
        .copied()
        .collect();
    let supported = symbol_types.contains(&alert_type.as_str())
        || PORTFOLIO_ALERT_TYPES.contains(&alert_type.as_str())
        || MARKET_ALERT_TYPES.contains(&alert_type.as_str());
    if !supported {
        return Err(AlertError::Unsupported(format!(
            "unsupported alert_type for Alert API: {}",
            if alert_type.is_empty() { "<empty>" } else { &alert_type }
        )));
    }
    if target_scope == "market" && !MARKET_ALERT_TYPES.contains(&alert_type.as_str()) {
        return Err(AlertError::Validation("market target_scope only supports market alert types".into()));
    }
    if MARKET_ALERT_TYPES.contains(&alert_type.as_str()) && target_scope != "market" {
        return Err(AlertError::Validation("market alert types require target_scope=market".into()));
    }
    if target_scope == "portfolio_account" && !PORTFOLIO_ALERT_TYPES.contains(&alert_type.as_str()) {
        return Err(AlertError::Validation("portfolio_account only supports portfolio alert types".into()));
    }
    if PORTFOLIO_ALERT_TYPES.contains(&alert_type.as_str()) && target_scope != "portfolio_account" {
        return Err(AlertError::Validation("portfolio alert types require target_scope=portfolio_account".into()));
    }
    if matches!(target_scope.as_str(), "single_symbol" | "watchlist" | "portfolio_holdings")
        && !symbol_types.contains(&alert_type.as_str())
    {
        return Err(AlertError::Unsupported(format!("unsupported alert_type for {target_scope}: {alert_type}")));
    }
    let target = normalize_target(&target_scope, &target)?;
    let severity = payload
        .severity
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("warning")
        .to_lowercase();
    if !SUPPORTED_SEVERITIES.contains(&severity.as_str()) {
        return Err(AlertError::Validation(format!("unsupported severity: {severity}")));
    }
    let parameters = normalize_alert_parameters(&alert_type, payload.parameters.as_ref())?;
    let name = payload
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            existing.map(|e| e.name.clone()).unwrap_or_else(|| {
                format!("{target} {alert_type}")
            })
        });
    let name: String = name.chars().take(64).collect();
    Ok(NormalizedRule {
        name,
        target_scope,
        target,
        alert_type,
        parameters,
        severity,
        enabled: payload.enabled.unwrap_or(true),
        source: source.chars().take(16).collect(),
        cooldown_policy: payload.cooldown_policy.clone(),
        notification_policy: payload.notification_policy.clone(),
    })
}

fn normalize_target(target_scope: &str, target: &str) -> Result<String> {
    let target = target.trim();
    if target_scope == "market" {
        let normalized = target.to_lowercase();
        if !matches!(normalized.as_str(), "cn" | "hk" | "us") {
            return Err(AlertError::Validation(format!(
                "market alert target must be one of cn, hk, us: {target}"
            )));
        }
        return Ok(normalized);
    }
    if target_scope == "watchlist" {
        if target.is_empty() || target == "default" {
            return Ok("default".into());
        }
        return Err(AlertError::Validation("watchlist target must be default".into()));
    }
    if matches!(target_scope, "portfolio_holdings" | "portfolio_account") {
        if target == "all" {
            return Ok("all".into());
        }
        let account_id = target
            .parse::<i64>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                AlertError::Validation(
                    "portfolio target must be all or a positive account id".into(),
                )
            })?;
        return Ok(account_id.to_string());
    }
    Ok(target.to_owned())
}

fn normalize_alert_parameters(alert_type: &str, parameters: Option<&Value>) -> Result<Map<String, Value>> {
    let Some(value) = parameters else {
        return Err(AlertError::Validation("parameters must be an object".into()));
    };
    let Some(object) = value.as_object() else {
        return Err(AlertError::Validation("parameters must be an object".into()));
    };
    if is_technical_alert_type(alert_type) {
        return normalize_parameters(alert_type, value).map_err(AlertError::Validation);
    }
    match alert_type {
        "price_cross" => {
            let direction = match object.get("direction").and_then(Value::as_str).map(str::trim).map(str::to_lowercase) {
                Some(value) if value == "above" || value == "below" => value,
                Some(value) => return Err(AlertError::Validation(format!("invalid direction: {value}"))),
                None => "above".into(),
            };
            let price = positive_float(object.get("price"), "price")?;
            Ok(Map::from_iter([("direction".into(), Value::String(direction)), ("price".into(), Value::from(price))]))
        }
        "price_change_percent" => {
            let direction = match object.get("direction").and_then(Value::as_str).map(str::trim).map(str::to_lowercase) {
                Some(value) if value == "up" || value == "down" => value,
                Some(value) => return Err(AlertError::Validation(format!("invalid direction: {value}"))),
                None => "up".into(),
            };
            let change = positive_float(object.get("change_pct"), "change_pct")?;
            Ok(Map::from_iter([("direction".into(), Value::String(direction)), ("change_pct".into(), Value::from(change))]))
        }
        "volume_spike" => {
            let multiplier = positive_float(object.get("multiplier"), "multiplier")?;
            Ok(Map::from_iter([("multiplier".into(), Value::from(multiplier))]))
        }
        // Portfolio/market parameters are kept as JSON for the owning plugin;
        // the parameter shapes mirror upstream's normalizers.
        _ => {
            normalize_owned_alert_parameters(alert_type, object)
        }
    }
}

fn normalize_owned_alert_parameters(
    alert_type: &str,
    parameters: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    match alert_type {
        "portfolio_stop_loss" => {
            let mode = parameters
                .get("mode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("near")
                .to_lowercase();
            if !matches!(mode.as_str(), "near" | "breach") {
                return Err(AlertError::Validation(
                    "portfolio_stop_loss mode must be near or breach".into(),
                ));
            }
            Ok(Map::from_iter([("mode".into(), Value::String(mode))]))
        }
        "portfolio_concentration" | "portfolio_drawdown" | "portfolio_price_stale" => {
            Ok(Map::new())
        }
        "market_light_status" => {
            let raw = parameters.get("statuses");
            let statuses: Vec<Value> = match raw {
                None | Some(Value::Null) => vec![Value::String("red".into()), Value::String("yellow".into())],
                Some(Value::String(value)) => vec![Value::String(value.clone())],
                Some(Value::Array(values)) if !values.is_empty() => values.clone(),
                _ => {
                    return Err(AlertError::Validation(
                        "market_light_status statuses must be a non-empty list".into(),
                    ))
                }
            };
            let mut normalized = Vec::new();
            for raw in statuses {
                let status = raw
                    .as_str()
                    .map(str::trim)
                    .map(str::to_lowercase)
                    .unwrap_or_default();
                if !matches!(status.as_str(), "red" | "yellow") {
                    return Err(AlertError::Validation(
                        "market_light_status statuses only supports red or yellow".into(),
                    ));
                }
                if !normalized.contains(&Value::String(status.clone())) {
                    normalized.push(Value::String(status));
                }
            }
            Ok(Map::from_iter([("statuses".into(), Value::Array(normalized))]))
        }
        "market_light_score_drop" => {
            let min_drop = positive_float(parameters.get("min_drop"), "min_drop")?;
            Ok(Map::from_iter([("min_drop".into(), Value::from(min_drop))]))
        }
        _ => Ok(parameters.clone()),
    }
}

fn positive_float(value: Option<&Value>, field: &str) -> Result<f64> {
    if value.is_some_and(Value::is_boolean) {
        return Err(AlertError::Validation(format!("invalid {field}: {value:?}")));
    }
    let number = match value {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|v| v.is_finite())
    .ok_or_else(|| AlertError::Validation(format!("invalid {field}: {value:?}")))?;
    if number <= 0.0 {
        return Err(AlertError::Validation(format!("{field} must be > 0")));
    }
    Ok(number)
}

/// Exposed for API adapters that need to compute how many bars a rule should
/// request from the market provider before a dry-run test.
pub fn requested_bars_for_rule(rule: &AlertRule) -> Option<usize> {
    let params = Value::Object(rule.parameters.clone());
    match rule.alert_type.as_str() {
        alert_type if is_technical_alert_type(alert_type) => {
            compute_requested_days(alert_type, &params).ok()
        }
        "volume_spike" => Some(21),
        _ => None,
    }
}

pub fn technical_required_bars(rule: &AlertRule) -> Option<usize> {
    let params = Value::Object(rule.parameters.clone());
    compute_required_bars(&rule.alert_type, &params).ok().or(Some(MAX_REQUESTED_DAYS).filter(|_| false))
}

pub fn rule_threshold(rule: &AlertRule) -> Option<f64> {
    let params = Value::Object(rule.parameters.clone());
    threshold_for_indicator(&rule.alert_type, &params)
        .or_else(|| rule.parameters.get("price").and_then(Value::as_f64))
        .or_else(|| rule.parameters.get("change_pct").and_then(Value::as_f64))
}
