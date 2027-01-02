//! Non-secret evidence of configuration consumption, separate from persistence.
use super::*;
use serde::Serialize;

pub type SettingsValues = BTreeMap<String, Value>;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LlmSettingsBuildError {
    Unsupported,
    InvalidConfiguration,
}
impl From<&str> for LlmSettingsBuildError {
    fn from(_: &str) -> Self {
        Self::InvalidConfiguration
    }
}
impl From<String> for LlmSettingsBuildError {
    fn from(_: String) -> Self {
        Self::InvalidConfiguration
    }
}
/// Composition-owned pure builder. It must build a fresh registry, without env,
/// database, host, or live-registry writes. The bool enables the usage sink only
/// for live consumers; draft callers pass false. Errors are deliberately not exposed.
pub struct LlmSettingsBuilder(
    pub  Arc<
        dyn Fn(&SettingsValues, bool) -> Result<LlmRegistry, LlmSettingsBuildError> + Send + Sync,
    >,
);
impl LlmSettingsBuilder {
    /// Unsupported legacy options remain visible as failed evidence, but cannot
    /// poison supported persisted settings. Drafts still use the strict builder.
    pub fn build_saved(
        &self,
        values: &SettingsValues,
        live_usage: bool,
    ) -> Result<LlmRegistry, LlmSettingsBuildError> {
        let mut consumed = values.clone();
        consumed.remove("llm_timeout_seconds");
        consumed.remove("llm_surface");
        (self.0)(&consumed, live_usage)
    }
}

#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApplyStatus {
    Applied,
    RestartRequired,
    Failed,
}
#[derive(Clone, Serialize)]
pub struct FieldEffective {
    pub key: String,
    pub status: ApplyStatus,
    pub supported: bool,
    pub reason: String,
}
#[derive(Clone)]
struct Evidence {
    value: Value,
    result: FieldEffective,
}
/// In-process evidence only: a persisted setting is not evidence of application.
#[derive(Default)]
pub struct EffectiveConfig {
    records: Mutex<BTreeMap<String, Evidence>>,
    installed_llm: Mutex<Vec<String>>,
}

/// Keep a non-secret registration for validation and future settings rebuilds,
/// but drop the credential-bearing provider when settings select another one.
struct RetiredProvider(llm_core::ProviderDescriptor);
impl llm_core::LlmProvider for RetiredProvider {
    fn descriptor(&self) -> llm_core::ProviderDescriptor {
        self.0.clone()
    }
    fn chat(&self, _: &ChatRequest) -> Result<llm_core::ChatResponse, llm_core::LlmError> {
        Err(llm_core::LlmError::NotConfigured(self.0.id.clone()))
    }
}

fn is_llm_setting(key: &str) -> bool {
    matches!(
        key,
        "llm_provider"
            | "llm_protocol"
            | "llm_base_url"
            | "llm_model"
            | "llm_api_key"
            | "llm_api_keys"
            | "llm_extra_headers"
            | "llm_enabled"
            | "llm_fallback_providers"
    )
}
fn supported(state: &ApiState, key: &str) -> bool {
    match key {
        "admin_auth_enabled" => true,
        "portfolio_fx_refresh_enabled" => state.extension::<Database>().is_some(),
        "scheduler_enabled" | "scheduler_interval_minutes" => {
            state.extension::<Scheduler>().is_some()
        }
        "plugin_enabled" => true,
        _ if is_llm_setting(key) => {
            state.extension::<LlmSettingsBuilder>().is_some()
                && state.extension::<LlmRegistry>().is_some()
        }
        _ => false,
    }
}
fn result(key: &str, status: ApplyStatus, supported: bool, reason: &str) -> FieldEffective {
    FieldEffective {
        key: key.into(),
        status,
        supported,
        reason: reason.into(),
    }
}
fn evidence(state: &ApiState) -> Arc<EffectiveConfig> {
    if let Some(current) = state.extension::<EffectiveConfig>() {
        return current;
    }
    let current = Arc::new(EffectiveConfig::default());
    state.extensions.insert_arc(current.clone());
    current
}

pub fn snapshot(state: &ApiState, values: &SettingsValues) -> Value {
    let evidence = evidence(state);
    let records = evidence.records.lock().unwrap_or_else(|e| e.into_inner());
    let fields: Vec<_> = values.iter().map(|(key, value)| {
        if let Some(record) = records.get(key).filter(|record| record.value == *value) {
            return record.result.clone();
        }
        result(key, ApplyStatus::Failed, supported(state, key), if supported(state,key) {
            "No runtime application has been confirmed for this saved value"
        } else {
            "No persisted-settings consumer is available; restarting cannot apply this value"
        })
    }).collect();
    aggregate(fields)
}

/// Called after persistence, or once at startup after consumers are installed.
/// `reload=false` records deferred evidence instead of guessing from saved values.
pub fn apply_effective_config(
    state: &ApiState,
    values: &SettingsValues,
    keys: &[String],
    reload: bool,
) -> Value {
    let evidence = evidence(state);
    let llm_keys: Vec<_> = keys.iter().filter(|key| is_llm_setting(key)).collect();
    let llm_result = if !llm_keys.is_empty() {
        match (
            state.extension::<LlmSettingsBuilder>(),
            state.extension::<LlmRegistry>(),
        ) {
            (Some(builder), Some(live)) => match builder.build_saved(values, reload) {
                Ok(draft) if !reload => {
                    // Clearing credentials is a valid live replacement, but an
                    // incomplete enabled provider cannot be promised a restart.
                    if draft
                        .descriptors()
                        .iter()
                        .any(|d| d.enabled && !d.configured)
                    {
                        Err(LlmSettingsBuildError::InvalidConfiguration)
                    } else {
                        Ok(())
                    }
                }
                Ok(draft) => {
                    let mut installed = evidence
                        .installed_llm
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let next = draft.ids();
                    for old in installed.iter().filter(|id| !next.contains(id)) {
                        if let Some(provider) = live.get(old) {
                            let mut descriptor = provider.descriptor();
                            descriptor.configured = false;
                            descriptor.enabled = false;
                            live.register(Arc::new(RetiredProvider(descriptor)));
                            live.set_enabled(old, false);
                        }
                    }
                    for descriptor in draft.descriptors() {
                        if let Some(provider) = draft.get(&descriptor.id) {
                            live.register(provider);
                            let enabled = descriptor.enabled
                                && state.host.is_enabled(&format!("llm.{}", descriptor.id));
                            live.set_enabled(&descriptor.id, enabled);
                        }
                    }
                    *installed = next;
                    let mut priority = values
                        .get("llm_provider")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .into_iter()
                        .collect::<Vec<_>>();
                    priority.extend(
                        values
                            .get("llm_fallback_providers")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(str::to_owned),
                    );
                    live.set_priority(priority);
                    Ok(())
                }
                Err(error) => Err(error),
            },
            _ => Err(LlmSettingsBuildError::Unsupported),
        }
    } else {
        Ok(())
    };
    let mut plugin_ok = true;
    if reload && keys.iter().any(|key| key == "plugin_enabled") {
        if let Some(toggles) = values.get("plugin_enabled").and_then(Value::as_object) {
            for (id, enabled) in toggles {
                // Only provider routing gates have a complete runtime consumer here.
                if !id.starts_with("llm.")
                    || !state.host.report().statuses.iter().any(|s| s.id == *id)
                {
                    plugin_ok = false;
                    continue;
                }
                if state
                    .host
                    .set_enabled(id, enabled.as_bool().unwrap_or(false))
                    .is_err()
                {
                    plugin_ok = false;
                }
            }
        } else {
            plugin_ok = false;
        }
    }
    if reload && keys.iter().any(|key| key == "plugin_enabled") {
        if let (Some(live), Some(id)) = (
            state.extension::<LlmRegistry>(),
            values.get("llm_provider").and_then(Value::as_str),
        ) {
            if values.get("llm_enabled").and_then(Value::as_bool) == Some(false) {
                live.set_enabled(id, false);
            }
        }
    }
    let mut results = Vec::new();
    let mut consumed_keys = keys.to_vec();
    if reload && !llm_keys.is_empty() && llm_result.is_ok() {
        // A provider rebuild consumes the complete supported saved configuration,
        // not merely the fields present in the latest update request.
        for key in values.keys().filter(|key| is_llm_setting(key)) {
            if !consumed_keys.contains(key) {
                consumed_keys.push(key.clone());
            }
        }
    }
    let mut records = evidence.records.lock().unwrap_or_else(|e| e.into_inner());
    for key in &consumed_keys {
        let Some(value) = values.get(key) else {
            continue;
        };
        let can_apply = supported(state, key);
        let field = if !can_apply {
            result(
                key,
                ApplyStatus::Failed,
                false,
                "No persisted-settings consumer is available; restarting cannot apply this value",
            )
        } else if is_llm_setting(key) && llm_result.is_err() {
            let unsupported = llm_result == Err(LlmSettingsBuildError::Unsupported);
            result(
                key,
                ApplyStatus::Failed,
                !unsupported,
                if unsupported {
                    "Requested provider protocol or surface is unsupported by saved settings; restarting cannot apply it"
                } else {
                    "Provider build failed; the previous runtime configuration remains active"
                },
            )
        } else if key == "portfolio_fx_refresh_enabled" {
            result(
                key,
                ApplyStatus::Applied,
                true,
                "Consumed from saved configuration on each portfolio FX request; no reload is needed",
            )
        } else if !reload {
            result(
                key,
                ApplyStatus::RestartRequired,
                true,
                "Saved only; runtime reload was not requested",
            )
        } else if key == "plugin_enabled" && !plugin_ok {
            result(
                key,
                ApplyStatus::Failed,
                false,
                "Only registered LLM provider routing gates support this control; worker lifecycle changes are unsupported",
            )
        } else {
            if is_runtime_config_key(key) {
                apply_system_config_keys(state, values, std::slice::from_ref(key));
                if key.starts_with("scheduler_") {
                    if let Some(scheduler) = state.extension::<Scheduler>() {
                        scheduler.wake();
                    }
                }
            }
            result(
                key,
                ApplyStatus::Applied,
                true,
                if is_llm_setting(key) || key == "plugin_enabled" {
                    "Consumed by the in-process LLM registry only; agent-core/Rig remains environment-managed"
                } else {
                    "Consumed by the in-process runtime"
                },
            )
        };
        results.push(field.clone());
        records.insert(
            key.clone(),
            Evidence {
                value: value.clone(),
                result: field,
            },
        );
    }
    aggregate(results)
}

fn aggregate(fields: Vec<FieldEffective>) -> Value {
    let applied = fields
        .iter()
        .filter(|f| f.status == ApplyStatus::Applied)
        .count();
    json!({"reloaded":!fields.is_empty() && applied == fields.len(),
        "partially_applied":applied > 0 && applied < fields.len(),
        "restart_required":fields.iter().any(|f|f.status == ApplyStatus::RestartRequired),"fields":fields})
}
