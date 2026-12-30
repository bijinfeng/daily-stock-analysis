//! Deterministic run diagnostics summary for persisted analysis records.
//!
//! Port of upstream `src/services/run_diagnostics.py` summary/formatting path.
//! Live diagnostic recording, run-flow SSE and task execution remain phase-4
//! plugin responsibilities; this module reads persisted snapshots only.

use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid diagnostic regex"))
}

fn secret_redactions() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            Regex::new(r"(?i)\b(authorization)\s*[:=]\s*(?:(?:Bearer|Basic|Token)\s+)?[^\s,&;]+")
                .expect("valid"),
            Regex::new(r"(https?://)([^/\s:@]+):([^@\s/]+)@").expect("valid"),
            Regex::new(r"(?i)https?://[^\s]+?(?:token|key|secret|webhook)[^\s]*").expect("valid"),
            Regex::new(
                r#"(?i)(["']?)([A-Z0-9_]*?(?:api[_-]?key|access[_-]?token|token|secret|password|passwd|cookie))(["']?\s*:\s*)(["'])([^"']*)(["'])"#,
            )
            .expect("valid"),
            Regex::new(
                r"(?i)\b([A-Z0-9_]*?(?:api[_-]?key|access[_-]?token|token|secret|password|passwd|cookie))\s*=\s*([^\s,&;]+)",
            )
            .expect("valid"),
            Regex::new(
                r"(?i)\b(api[_-]?key|access[_-]?token|token|secret|password|passwd|cookie)\s*:\s*([^\s,&;]+)",
            )
            .expect("valid"),
            Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+").expect("valid"),
        ]
    })
}

fn webhook_url_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    re(
        &CELL,
        r"(?i)https?://[^\s]+?(?:webhook|token|key|secret|sendkey)[^\s]*",
    )
}

fn local_path_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    re(
        &CELL,
        r"(^|[^\w:/.-])((?:/(?:home|Users|root|var|tmp|opt|etc)/[^\s,;]+)|(?:[A-Za-z]:\\[^\s,;]+))",
    )
}

fn sensitive_assignment_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    re(
        &CELL,
        r"(?i)\b(api[_-]?key|access[_-]?token|token|secret|password|passwd|cookie|webhook|sendkey|prompt|raw[_-]?prompt|raw[_-]?response)\s*[:=]\s*([^\s,&;]+)",
    )
}

fn sensitive_key_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    re(
        &CELL,
        r"(?i)(authorization|api[_-]?key|access[_-]?token|(?:^|[_-])(?:auth|refresh|session|bearer)?[_-]?token$|secret|password|passwd|cookie|webhook|sendkey|prompt|raw[_-]?prompt|raw[_-]?response|headers?|proxy)",
    )
}

fn non_key_chars_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    re(&CELL, r"[^A-Za-z0-9_]+")
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Port of upstream `sanitize_diagnostic_text`.
pub fn sanitize_diagnostic_text(value: Option<&str>, max_length: usize) -> Option<String> {
    let value = value?;
    let mut text = collapse_whitespace(value);
    if text.is_empty() {
        return None;
    }
    let patterns = secret_redactions();
    text = patterns[0]
        .replace_all(&text, "${1}=<redacted>")
        .into_owned();
    text = patterns[1]
        .replace_all(&text, "${1}<redacted>:<redacted>@")
        .into_owned();
    text = patterns[2].replace_all(&text, "<redacted-url>").into_owned();
    text = patterns[3]
        .replace_all(&text, |caps: &regex::Captures<'_>| {
            format!(
                "{}{}{}{}<redacted>{}",
                &caps[1], &caps[2], &caps[3], &caps[4], &caps[6]
            )
        })
        .into_owned();
    for pattern in &patterns[4..] {
        let replacement = if pattern.as_str().contains("Bearer") {
            "Bearer <redacted>"
        } else {
            "${1}=<redacted>"
        };
        text = pattern.replace_all(&text, replacement).into_owned();
    }
    text = webhook_url_re().replace_all(&text, "<redacted-url>").into_owned();
    text = local_path_re()
        .replace_all(&text, "${1}<redacted-path>")
        .into_owned();
    text = sensitive_assignment_re()
        .replace_all(&text, "${1}=<redacted>")
        .into_owned();
    if text.chars().count() > max_length {
        let truncated: String = text.chars().take(max_length).collect();
        return Some(format!("{}...", truncated.trim_end()));
    }
    Some(text)
}

pub fn sanitize_diagnostic_value(value: Option<&Value>, max_length: usize) -> Option<String> {
    let value = value?;
    match value {
        Value::Null => None,
        Value::String(text) => sanitize_diagnostic_text(Some(text), max_length),
        other => sanitize_diagnostic_text(Some(&other.to_string()), max_length),
    }
}

pub fn safe_diagnostic_key(value: &str) -> String {
    let sanitized = sanitize_diagnostic_text(Some(value), 80).unwrap_or_default();
    let replaced = non_key_chars_re().replace_all(&sanitized, "_").to_lowercase();
    replaced.trim_matches('_').chars().take(80).collect()
}

/// Port of upstream `sanitize_diagnostic_metadata`.
pub fn sanitize_diagnostic_metadata(value: &Value, depth: usize) -> Value {
    if depth > 3 {
        return Value::String("<truncated>".into());
    }
    match value {
        Value::Object(map) => {
            let mut sanitized = Map::new();
            for (index, (key, item)) in map.iter().enumerate() {
                if index >= 20 {
                    sanitized.insert("truncated".into(), Value::Bool(true));
                    break;
                }
                let safe_key = safe_diagnostic_key(key);
                if safe_key.is_empty() {
                    continue;
                }
                if sensitive_key_re().is_match(key) {
                    sanitized.insert(safe_key, Value::String("<redacted>".into()));
                    continue;
                }
                let safe_value = sanitize_diagnostic_metadata(item, depth + 1);
                if !is_empty_metadata(&safe_value) {
                    sanitized.insert(safe_key, safe_value);
                }
            }
            Value::Object(sanitized)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .take(8)
                .map(|item| sanitize_diagnostic_metadata(item, depth + 1))
                .filter(|item| !is_empty_metadata(item))
                .collect(),
        ),
        Value::Number(_) | Value::Bool(_) => value.clone(),
        Value::String(text) => sanitize_diagnostic_text(Some(text), 160)
            .map(Value::String)
            .unwrap_or(Value::Null),
        Value::Null => Value::Null,
    }
}

fn is_empty_metadata(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn raw_text<'a>(map: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    map.and_then(|value| value.get(key)).and_then(Value::as_str)
}

fn component(key: &str, label: &str, status: &str, message: &str, details: Option<Value>) -> Value {
    let mut out = Map::new();
    out.insert("key".into(), Value::String(key.into()));
    out.insert("label".into(), Value::String(label.into()));
    out.insert("status".into(), Value::String(status.into()));
    out.insert("message".into(), Value::String(message.into()));
    if let Some(Value::Object(map)) = details {
        let kept: Map<String, Value> = map
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .collect();
        if !kept.is_empty() {
            out.insert("details".into(), Value::Object(kept));
        }
    }
    Value::Object(out)
}

fn component_field<'a>(component: &'a Value, key: &str) -> Option<&'a Value> {
    component.get(key)
}

fn component_status(component: &Value) -> &str {
    component.get("status").and_then(Value::as_str).unwrap_or("unknown")
}

fn component_message(component: &Value) -> &str {
    component.get("message").and_then(Value::as_str).unwrap_or("")
}

fn component_label(component: &Value) -> &str {
    component.get("label").and_then(Value::as_str).unwrap_or("")
}

fn component_details(component: &Value) -> Map<String, Value> {
    component
        .get("details")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

const SUMMARY_STATUS_LABELS: [(&str, &str); 4] = [
    ("normal", "正常"),
    ("degraded", "部分降级"),
    ("failed", "失败"),
    ("unknown", "未知"),
];

fn status_label(status: &str) -> &'static str {
    SUMMARY_STATUS_LABELS
        .iter()
        .find(|(key, _)| *key == status)
        .map(|(_, label)| *label)
        .unwrap_or("未知")
}

const ANALYSIS_INPUT_STATUS_MESSAGES: [(&str, &str); 7] = [
    ("missing", "未进入本次分析输入"),
    ("partial", "本次分析输入仅部分可用"),
    ("fallback", "本次分析输入使用降级数据"),
    ("stale", "本次分析输入使用过期数据"),
    ("estimated", "本次分析输入使用估算数据"),
    ("fetch_failed", "输入块显示抓取失败"),
    ("not_supported", "输入块标记为不支持"),
];

fn analysis_input_block(snapshot: Option<&Map<String, Value>>, block_key: &str) -> Map<String, Value> {
    let Some(snapshot) = snapshot else {
        return Map::new();
    };
    let overview = snapshot
        .get("analysis_context_pack_overview")
        .or_else(|| snapshot.get("analysisContextPackOverview"));
    let blocks = overview.and_then(|value| value.get("blocks"));
    match blocks {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_object)
            .find(|block| block.get("key").and_then(Value::as_str) == Some(block_key))
            .cloned()
            .unwrap_or_default(),
        Some(Value::Object(map)) => map
            .get(block_key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        _ => Map::new(),
    }
}

fn analysis_input_status_message(block: &Map<String, Value>) -> Option<String> {
    let status = block.get("status").and_then(Value::as_str).unwrap_or("").trim();
    if status.is_empty() || status == "available" {
        return None;
    }
    if let Some((_, message)) = ANALYSIS_INPUT_STATUS_MESSAGES
        .iter()
        .find(|(key, _)| *key == status)
    {
        return Some((*message).to_owned());
    }
    Some(format!("输入块状态为 {status}"))
}

fn list_text(value: Option<&Value>, limit: usize) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let text = match item {
            Value::Null => String::new(),
            Value::String(text) => text.trim().to_owned(),
            other => other.to_string(),
        };
        if !text.is_empty() && !out.contains(&text) {
            out.push(text);
        }
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn reconcile_daily_provider_with_analysis_input(
    mut component_value: Value,
    snapshot: Option<&Map<String, Value>>,
) -> Value {
    let block = analysis_input_block(snapshot, "daily_bars");
    let Some(input_message) = analysis_input_status_message(&block) else {
        return component_value;
    };
    let status = component_status(&component_value).to_owned();
    if !matches!(status.as_str(), "ok" | "degraded") {
        return component_value;
    }
    let mut details = component_details(&component_value);
    details.insert("provider_run_status".into(), Value::String(status));
    details.insert("analysis_input_block".into(), Value::String("daily_bars".into()));
    details.insert(
        "analysis_input_status".into(),
        block.get("status").cloned().unwrap_or(Value::Null),
    );
    details.insert(
        "analysis_input_source".into(),
        block.get("source").cloned().unwrap_or(Value::Null),
    );
    details.insert(
        "analysis_input_missing_reasons".into(),
        Value::Array(
            list_text(block.get("missing_reasons"), 5)
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    details.insert(
        "evidence_scope".into(),
        Value::String("provider_run_vs_analysis_input".into()),
    );
    let provider = details
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let label = component_label(&component_value).to_owned();
    let key = component_field(&component_value, "key")
        .and_then(Value::as_str)
        .unwrap_or("daily_data")
        .to_owned();
    component_value = component(
        &key,
        &label,
        "degraded",
        &format!("{label}{provider} 成功，但{input_message}"),
        Some(Value::Object(details)),
    );
    component_value
}

fn provider_failure_reason(error: Option<&str>) -> Option<&'static str> {
    let value = error?.to_lowercase().replace('_', " ");
    let patterns: [(&str, &str); 7] = [
        (r"余额不足|insufficient (?:balance|credits)|out of credits", "余额不足"),
        (
            r"(?:配额|额度)已用(?:尽|完)|quota (?:exceeded|exhausted)|exceeded (?:your )?(?:current )?quota|usage limit (?:exceeded|reached)",
            "额度已用尽",
        ),
        (
            r"\b429\b|rate.?limit|too many requests|限流|频率达到限制",
            "请求过于频繁，已限流",
        ),
        (
            r"\b401\b|invalid api.?key|api.?key ?无效|unauthorized|身份验证失败",
            "身份验证失败，请检查密钥",
        ),
        (
            r"\b403\b|forbidden|permission denied|权限不足|无权限|访问被拒绝",
            "访问被拒绝，请检查权限",
        ),
        (r"timeout|timed out|超时", "请求超时"),
        (r"connectionerror|connection (?:reset|refused)|连接失败", "连接失败"),
    ];
    for (pattern, label) in patterns {
        if Regex::new(pattern)
            .map(|regex| regex.is_match(&value))
            .unwrap_or(false)
        {
            return Some(label);
        }
    }
    None
}

fn source_failures(runs: &[&Map<String, Value>]) -> String {
    let mut messages: Vec<String> = Vec::new();
    for run in runs {
        if run.get("success").and_then(Value::as_bool) != Some(false) {
            continue;
        }
        let reason = provider_failure_reason(raw_text(Some(run), "error_message_sanitized"))
            .or_else(|| provider_failure_reason(raw_text(Some(run), "error_type")));
        let Some(reason) = reason else {
            continue;
        };
        let provider = sanitize_diagnostic_text(raw_text(Some(run), "provider"), 40)
            .unwrap_or_else(|| "数据源".into());
        let message = format!("{provider} {reason}");
        if !messages.contains(&message) {
            messages.push(message);
        }
    }
    messages.truncate(4);
    messages.join("；")
}

fn runs_of<'a>(
    list: &'a [Value],
    data_type: Option<&str>,
    call_type: Option<&str>,
) -> Vec<&'a Map<String, Value>> {
    list.iter()
        .filter_map(Value::as_object)
        .filter(|run| {
            if let Some(data_type) = data_type {
                if run.get("data_type").and_then(Value::as_str) != Some(data_type) {
                    return false;
                }
            }
            if let Some(call_type) = call_type {
                if run.get("call_type").and_then(Value::as_str) != Some(call_type) {
                    return false;
                }
            }
            true
        })
        .collect()
}

fn provider_component(key: &str, label: &str, provider_runs: &[&Map<String, Value>]) -> Value {
    if provider_runs.is_empty() {
        return component(key, label, "unknown", &format!("{label}未记录诊断信息"), None);
    }
    let successes: Vec<&Map<String, Value>> = provider_runs
        .iter()
        .copied()
        .filter(|run| run.get("success").and_then(Value::as_bool) == Some(true))
        .collect();
    let failures: Vec<&Map<String, Value>> = provider_runs
        .iter()
        .copied()
        .filter(|run| run.get("success").and_then(Value::as_bool) == Some(false))
        .collect();
    let reasons = source_failures(&failures);
    let last_run = provider_runs[provider_runs.len() - 1];
    if let Some(success_run) = successes.last() {
        let provider = raw_text(Some(success_run), "provider").unwrap_or("unknown");
        let record_count = success_run.get("record_count").cloned();
        let mut details = Map::new();
        details.insert("provider".into(), Value::String(provider.into()));
        details.insert("attempts".into(), json!(provider_runs.len()));
        if let Some(record_count) = record_count {
            details.insert("record_count".into(), record_count);
        }
        if let Some(fallback_to) = failures
            .iter()
            .find_map(|run| run.get("fallback_to").filter(|value| !value.is_null()))
        {
            details.insert("fallback_to".into(), fallback_to.clone());
        }
        if !failures.is_empty() {
            let message = if !reasons.is_empty() {
                format!("{reasons}；{provider} 已获取{label}")
            } else {
                format!("{label}{provider} 成功，前置数据源失败后已继续")
            };
            return component(
                key,
                label,
                "degraded",
                &message,
                Some(Value::Object(details)),
            );
        }
        return component(
            key,
            label,
            "ok",
            &format!("来源为 {provider}"),
            Some(Value::Object(details)),
        );
    }
    let message = raw_text(Some(last_run), "error_message_sanitized")
        .or_else(|| raw_text(Some(last_run), "error_type"))
        .unwrap_or("所有数据源尝试失败");
    let mut details = Map::new();
    details.insert("attempts".into(), json!(provider_runs.len()));
    details.insert(
        "provider".into(),
        last_run.get("provider").cloned().unwrap_or(Value::Null),
    );
    details.insert(
        "error_type".into(),
        last_run.get("error_type").cloned().unwrap_or(Value::Null),
    );
    component(
        key,
        label,
        "failed",
        &format!("{label}失败：{}", if reasons.is_empty() { message.into() } else { reasons }),
        Some(Value::Object(details)),
    )
}

fn news_component(snapshot: Option<&Map<String, Value>>, raw_result: Option<&Map<String, Value>>) -> Value {
    let label = "新闻搜索";
    let input_block = analysis_input_block(snapshot, "news");
    let input_message = analysis_input_status_message(&input_block);
    let has_retrieval_news = snapshot.is_some_and(|value| value.contains_key("news_retrieval_content"));
    let has_snapshot_news = has_retrieval_news
        || snapshot.is_some_and(|value| value.contains_key("news_content"));
    let news_result_count = snapshot.and_then(|value| value.get("news_result_count"));
    if let Some(count) = news_result_count.and_then(Value::as_i64) {
        if count > 0 {
            if let Some(input_message) = input_message {
                let mut details = Map::new();
                details.insert("record_count".into(), json!(count));
                details.insert("analysis_input_block".into(), Value::String("news".into()));
                details.insert(
                    "analysis_input_status".into(),
                    input_block.get("status").cloned().unwrap_or(Value::Null),
                );
                details.insert(
                    "analysis_input_missing_reasons".into(),
                    Value::Array(
                        list_text(input_block.get("missing_reasons"), 5)
                            .into_iter()
                            .map(Value::String)
                            .collect(),
                    ),
                );
                details.insert(
                    "evidence_scope".into(),
                    Value::String("retrieval_vs_analysis_input".into()),
                );
                return component(
                    "news",
                    label,
                    "degraded",
                    &format!(
                        "新闻检索返回 {count} 条结果，但新闻{input_message}；报告页相关资讯可能来自后续检索或历史持久化"
                    ),
                    Some(Value::Object(details)),
                );
            }
            return component(
                "news",
                label,
                "ok",
                &format!("新闻检索返回 {count} 条结果"),
                Some(json!({"record_count": count})),
            );
        }
        return component(
            "news",
            label,
            "degraded",
            "新闻搜索无结果",
            Some(json!({"record_count": 0})),
        );
    }
    if let Some(input_message) = input_message {
        let mut details = Map::new();
        details.insert("analysis_input_block".into(), Value::String("news".into()));
        details.insert(
            "analysis_input_status".into(),
            input_block.get("status").cloned().unwrap_or(Value::Null),
        );
        details.insert(
            "analysis_input_missing_reasons".into(),
            Value::Array(
                list_text(input_block.get("missing_reasons"), 5)
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            ),
        );
        details.insert(
            "evidence_scope".into(),
            Value::String("analysis_input_only".into()),
        );
        return component(
            "news",
            label,
            "unknown",
            &format!("新闻{input_message}；报告页相关资讯可能来自后续检索或历史持久化"),
            Some(Value::Object(details)),
        );
    }
    if has_snapshot_news && !has_retrieval_news {
        return component(
            "news",
            label,
            "unknown",
            "新闻检索未记录原始证据，可能未尝试或未启用",
            None,
        );
    }
    let _ = raw_result;
    component("news", label, "unknown", "新闻搜索未记录诊断信息", None)
}

fn llm_component(diagnostics: Option<&Map<String, Value>>, raw_result: Option<&Map<String, Value>>) -> Value {
    let label = "LLM";
    let empty: Vec<Value> = Vec::new();
    let runs = match diagnostics.and_then(|value| value.get("llm_runs")) {
        Some(Value::Array(items)) => items,
        _ => &empty,
    };
    let runs = runs_of(runs, None, None);
    if !runs.is_empty() {
        let successes: Vec<&Map<String, Value>> = runs
            .iter()
            .copied()
            .filter(|run| run.get("success").and_then(Value::as_bool) == Some(true))
            .collect();
        let failures: Vec<&Map<String, Value>> = runs
            .iter()
            .copied()
            .filter(|run| run.get("success").and_then(Value::as_bool) == Some(false))
            .collect();
        let last_run = runs[runs.len() - 1];
        if let Some(success_run) = successes.last() {
            let model = raw_text(Some(success_run), "model")
                .or_else(|| raw_text(raw_result, "model_used"))
                .unwrap_or("unknown")
                .to_owned();
            let fallback = success_run.get("fallback_model").filter(|value| {
                !value.is_null() && value.as_str().is_none_or(|text| !text.is_empty())
            });
            let status = if !failures.is_empty() || fallback.is_some() {
                "degraded"
            } else {
                "ok"
            };
            let message = if status == "degraded" {
                format!("LLM {model} 成功，期间发生过失败或模型切换")
            } else {
                format!("LLM {model} 成功")
            };
            let mut details = Map::new();
            details.insert("model".into(), Value::String(model));
            if let Some(tokens) = success_run.get("tokens") {
                details.insert("tokens".into(), tokens.clone());
            }
            if let Some(duration) = success_run.get("duration_ms") {
                details.insert("duration_ms".into(), duration.clone());
            }
            if let Some(fallback) = fallback {
                details.insert("fallback_model".into(), fallback.clone());
            }
            return component("llm", label, status, &message, Some(Value::Object(details)));
        }
        let reason = raw_text(Some(last_run), "error_message_sanitized")
            .or_else(|| raw_text(Some(last_run), "error_type"))
            .unwrap_or("未知错误");
        let mut details = Map::new();
        if let Some(model) = last_run.get("model") {
            details.insert("model".into(), model.clone());
        }
        if let Some(error_type) = last_run.get("error_type") {
            details.insert("error_type".into(), error_type.clone());
        }
        return component(
            "llm",
            label,
            "failed",
            &format!("LLM 失败：{reason}"),
            Some(Value::Object(details)),
        );
    }
    if let Some(raw_result) = raw_result.filter(|value| !value.is_empty()) {
        if raw_result.get("success").and_then(Value::as_bool) == Some(false) {
            let reason = sanitize_diagnostic_text(raw_text(Some(raw_result), "error_message"), 300)
                .unwrap_or_else(|| "未知错误".into());
            return component("llm", label, "failed", &format!("LLM 失败：{reason}"), None);
        }
        if let Some(model) = raw_text(Some(raw_result), "model_used") {
            return component(
                "llm",
                label,
                "ok",
                &format!("LLM {model} 成功"),
                Some(json!({"model": model})),
            );
        }
        if raw_result
            .get("analysis_summary")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
        {
            return component("llm", label, "ok", "LLM 成功，模型未记录", None);
        }
    }
    component("llm", label, "unknown", "LLM 未记录诊断信息", None)
}

fn notification_component(diagnostics: Option<&Map<String, Value>>) -> Value {
    let label = "通知";
    let empty: Vec<Value> = Vec::new();
    let runs = match diagnostics.and_then(|value| value.get("notification_runs")) {
        Some(Value::Array(items)) => items,
        _ => &empty,
    };
    let runs = runs_of(runs, None, None);
    if runs.is_empty() {
        return component("notification", label, "unknown", "通知结果未记录", None);
    }
    let is_skipped = |run: &&Map<String, Value>| {
        matches!(
            raw_text(Some(*run), "status"),
            Some("skipped") | Some("not_configured")
        )
    };
    let skipped: Vec<&Map<String, Value>> = runs.iter().copied().filter(is_skipped).collect();
    let successes: Vec<&Map<String, Value>> = runs
        .iter()
        .copied()
        .filter(|run| run.get("success").and_then(Value::as_bool) == Some(true))
        .collect();
    let failures: Vec<&Map<String, Value>> = runs
        .iter()
        .copied()
        .filter(|run| {
            run.get("success").and_then(Value::as_bool) == Some(false) && !is_skipped(&run)
        })
        .collect();
    let channels: Vec<Value> = runs
        .iter()
        .filter_map(|run| run.get("channel").cloned())
        .collect();
    if !successes.is_empty() && !failures.is_empty() {
        let failed: Vec<Value> = failures
            .iter()
            .filter_map(|run| run.get("channel").cloned())
            .collect();
        return component(
            "notification",
            label,
            "degraded",
            "部分通知渠道失败，其余渠道已发送",
            Some(json!({"channels": channels, "failed": failed})),
        );
    }
    if !successes.is_empty() {
        return component(
            "notification",
            label,
            "ok",
            "通知发送成功",
            Some(json!({"channels": channels})),
        );
    }
    if !skipped.is_empty() && failures.is_empty() {
        let status = if skipped
            .iter()
            .any(|run| raw_text(Some(run), "status") == Some("not_configured"))
        {
            "not_configured"
        } else {
            "skipped"
        };
        return component(
            "notification",
            label,
            status,
            "通知未配置或本次跳过",
            Some(json!({"channels": channels})),
        );
    }
    let last_failure = failures.last().copied().unwrap_or(runs[runs.len() - 1]);
    let reason = raw_text(Some(last_failure), "error_message_sanitized")
        .or_else(|| raw_text(Some(last_failure), "status"))
        .unwrap_or("未知错误");
    component(
        "notification",
        label,
        "failed",
        &format!("通知失败：{reason}"),
        Some(json!({"channels": channels})),
    )
}

fn history_component(diagnostics: Option<&Map<String, Value>>, report_saved: Option<bool>) -> Value {
    let label = "历史保存";
    let empty: Vec<Value> = Vec::new();
    let runs = match diagnostics.and_then(|value| value.get("history_runs")) {
        Some(Value::Array(items)) => items,
        _ => &empty,
    };
    let runs = runs_of(runs, None, None);
    if let Some(last_run) = runs.last() {
        if last_run.get("report_saved").and_then(Value::as_bool) == Some(true) {
            let mut details = Map::new();
            if let Some(id) = last_run.get("analysis_history_id") {
                details.insert("analysis_history_id".into(), id.clone());
            }
            return component(
                "history",
                label,
                "ok",
                "报告历史已保存",
                Some(Value::Object(details)),
            );
        }
        let reason = raw_text(Some(last_run), "error_message_sanitized").unwrap_or("未知错误");
        return component(
            "history",
            label,
            "failed",
            &format!("报告历史保存失败：{reason}"),
            None,
        );
    }
    match report_saved {
        Some(true) => component("history", label, "ok", "报告历史已保存", None),
        Some(false) => component("history", label, "failed", "报告历史保存失败", None),
        None => component("history", label, "unknown", "历史保存未记录诊断信息", None),
    }
}

fn chip_component(runs: &[&Map<String, Value>], skipped: Option<&Map<String, Value>>) -> Option<Value> {
    let reasons = |code: &str| -> &'static str {
        match code {
            "PermissionDenied" => "接口权限不足",
            "PermissionCooldown" => "权限不足，接口冷却中",
            "IncompleteSessions" => "交易日缺失或无法核对日历",
            "InvalidBars" => "日线或复权数据异常",
            "InvalidTurnover" => "换手率缺失或异常",
            "InsufficientHistory" => "交易样本或累计换手不足",
            "Suspended" => "目标交易日停牌",
            "ChipDateMismatch" => "交易日不匹配或日期缺失",
            "ConnectionFailure" => "连接中断或超时",
            "CircuitOpen" => "暂时熔断，跳过请求",
            "NotConfigured" => "未配置",
            "Unsupported" => "标的不支持",
            "empty" => "无数据或字段不完整",
            "CancelledError" => "已取消",
            "ok" => "获取成功",
            _ => "获取失败",
        }
    };
    let names = |provider: &str| -> Option<&'static str> {
        match provider {
            "AkshareFetcher" => Some("AkShare"),
            "TushareFetcher" => Some("Tushare"),
            "MiaoxiangFetcher" => Some("东方财富妙想"),
            "BaostockFetcher" => Some("本地估算（BaoStock 日线）"),
            _ => None,
        }
    };
    let mut outcomes: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for run in runs {
        if raw_text(Some(run), "data_type") != Some("chip") {
            continue;
        }
        let Some(provider) = raw_text(Some(run), "provider") else {
            continue;
        };
        if names(provider).is_none() {
            continue;
        }
        let current = outcomes.get(provider).cloned();
        if current.as_deref() != Some("ok") {
            let outcome = if run.get("success").and_then(Value::as_bool) == Some(true) {
                "ok".to_owned()
            } else {
                raw_text(Some(run), "error_type").unwrap_or("").to_owned()
            };
            outcomes.insert(provider.to_owned(), outcome);
        }
    }
    if let Some(skipped) = skipped {
        for (provider, reason) in skipped {
            if names(provider).is_some() && !outcomes.contains_key(provider) {
                outcomes.insert(provider.clone(), reason.as_str().unwrap_or("").to_owned());
            }
        }
    }
    if outcomes.is_empty() {
        if skipped.and_then(|value| raw_text(Some(value), "pipeline")) == Some("Disabled") {
            return Some(component(
                "chip",
                "筹码分布",
                "skipped",
                "已关闭筹码分布，本次未请求数据源",
                None,
            ));
        }
        if skipped.and_then(|value| raw_text(Some(value), "pipeline")) == Some("Unsupported") {
            return Some(component(
                "chip",
                "筹码分布",
                "skipped",
                "指数不适用筹码分布，本次未请求数据源",
                None,
            ));
        }
        return None;
    }
    let supported: Vec<&String> = outcomes
        .values()
        .filter(|reason| reason.as_str() != "NotConfigured")
        .collect();
    if !supported.is_empty() && supported.iter().all(|reason| reason.as_str() == "Unsupported") {
        return Some(component(
            "chip",
            "筹码分布",
            "skipped",
            "当前标的不支持筹码分布",
            None,
        ));
    }
    let mut providers: Vec<&String> = outcomes.keys().collect();
    providers.sort_by_key(|name| name.as_str() == "BaostockFetcher");
    let mut messages: Vec<String> = Vec::new();
    for provider in &providers {
        let reason = &outcomes[*provider];
        let mut label = reasons(reason.as_str()).to_owned();
        if provider.as_str() == "TushareFetcher"
            && matches!(reason.as_str(), "PermissionDenied" | "PermissionCooldown")
        {
            label = format!("cyq_chips {label}");
        }
        if provider.as_str() == "MiaoxiangFetcher" && reason.as_str() == "NotConfigured" {
            label = "未配置 MX_APIKEY".into();
        }
        if provider.as_str() == "BaostockFetcher" && reason.as_str() == "ok" {
            messages.push(names(provider).unwrap_or(provider).to_owned());
            continue;
        }
        messages.push(format!("{} {label}", names(provider).unwrap_or(provider)));
    }
    let successful: Vec<Value> = outcomes
        .iter()
        .filter(|(_, reason)| reason.as_str() == "ok")
        .filter_map(|(provider, _)| names(provider).map(Value::from))
        .collect();
    let status = if !successful.is_empty()
        && outcomes.len() == 1
        && !outcomes.contains_key("BaostockFetcher")
    {
        "ok"
    } else {
        "degraded"
    };
    if successful.is_empty() {
        messages.insert(0, "未获取到可用筹码".into());
    }
    Some(component(
        "chip",
        "筹码分布",
        status,
        &messages.join("；"),
        Some(json!({"successful_sources": successful})),
    ))
}

fn persisted_news_result_state(
    raw_result: Option<&Map<String, Value>>,
    context_snapshot: Option<&Map<String, Value>>,
) -> (Option<i64>, bool) {
    if let Some(raw) = raw_result {
        if raw.get("news_result_count_known") == Some(&Value::Bool(false)) {
            return (None, false);
        }
        if let Some(value) = raw.get("news_result_count") {
            let count = match value {
                Value::Number(number) => number
                    .as_i64()
                    .or_else(|| number.as_f64().map(|v| v as i64)),
                _ => None,
            };
            return (count, true);
        }
    }
    if let Some(value) = context_snapshot.and_then(|ctx| ctx.get("news_result_count")) {
        let count = match value {
            Value::Number(number) => number
                .as_i64()
                .or_else(|| number.as_f64().map(|v| v as i64)),
            _ => None,
        };
        return (count, true);
    }
    (None, false)
}

fn reconcile_news_history(
    component_value: Value,
    snapshot: Option<&Map<String, Value>>,
    raw: Option<&Map<String, Value>>,
    llm_runs: &[&Map<String, Value>],
) -> Value {
    let (count, known) = persisted_news_result_state(raw, snapshot);
    let agent = raw
        .and_then(|value| value.get("data_sources"))
        .and_then(Value::as_str)
        .is_some_and(|value| value.starts_with("agent:"))
        || llm_runs
            .iter()
            .any(|run| raw_text(Some(run), "call_type") == Some("agent_analysis"));
    let label = component_label(&component_value).to_owned();
    if !known {
        if agent {
            return component(
                "news",
                &label,
                "unknown",
                "这份报告未记录分析期间是否检索了新闻",
                None,
            );
        }
        return component_value;
    }
    let evidence = raw.and_then(|value| value.get("news_evidence_present"));
    let evidence_true = evidence.and_then(Value::as_bool) == Some(true);
    let included = if agent {
        None
    } else {
        raw.and_then(|value| value.get("news_context_in_prompt"))
            .and_then(Value::as_bool)
    };
    if count.is_none() {
        if included == Some(true) && evidence_true {
            return component(
                "news",
                &label,
                "ok",
                "未配置实时检索，其他资讯已写入分析提示词",
                None,
            );
        }
        if evidence_true {
            return component("news", &label, "ok", "未配置实时检索，分析已有其他新闻资料", None);
        }
        return component("news", &label, "not_configured", "未配置新闻检索渠道", None);
    }
    let count = count.unwrap_or(0);
    let details = Some(json!({"record_count": count}));
    let stage = raw_text(raw, "agent_news_status");
    if count > 0 {
        match stage {
            Some("opinion_in_prompt") => {
                return component(
                    "news",
                    &label,
                    "ok",
                    &format!("找到 {count} 条新闻，相关分析结果已提供给生成结论的 AI"),
                    details,
                );
            }
            Some("summaries_in_prompt") => {
                return component(
                    "news",
                    &label,
                    "ok",
                    &format!("找到 {count} 条新闻，已将筛选后的摘要直接交给生成结论的 AI 分析"),
                    details,
                );
            }
            Some("tool_results") => {
                return component(
                    "news",
                    &label,
                    "ok",
                    &format!("找到 {count} 条新闻，搜索结果已返回给发起搜索的 AI"),
                    details,
                );
            }
            Some("no_opinion_in_prompt") => {
                let suffix = if evidence_true { "，另有其他资讯" } else { "" };
                return component(
                    "news",
                    &label,
                    "degraded",
                    &format!(
                        "找到 {count} 条新闻，但生成最终结论的 AI 没有收到相关分析结果{suffix}"
                    ),
                    details,
                );
            }
            _ => {}
        }
    } else if let Some(stage) = stage {
        let reason = match stage {
            "skipped" => Some("本次 Agent 未执行新闻检索"),
            "timeout" => Some("新闻检索超时"),
            "fetch_failed" => Some("新闻检索失败"),
            "empty" => Some("新闻检索完成，没有符合条件的新闻"),
            _ => None,
        };
        if let Some(reason) = reason {
            let suffix = if evidence_true {
                "，已有其他资讯"
            } else {
                "，本次分析缺少新闻"
            };
            let status = if stage == "skipped" && evidence_true {
                "skipped"
            } else {
                "degraded"
            };
            return component(
                "news",
                &label,
                status,
                &format!("{reason}{suffix}"),
                details,
            );
        }
    }
    if included == Some(true) && evidence_true {
        let text = if count > 0 {
            format!("检索到 {count} 条新闻，已将筛选后的摘要写入分析提示词")
        } else {
            "实时检索无结果，其他资讯已写入分析提示词".into()
        };
        return component("news", &label, "ok", &text, details);
    }
    if count > 0 && included == Some(false) {
        return component(
            "news",
            &label,
            "degraded",
            &format!("检索到 {count} 条新闻，但新闻内容未写入分析提示词"),
            details,
        );
    }
    if count == 0
        && evidence_true
        && matches!(component_status(&component_value), "unknown" | "degraded")
    {
        return component(
            "news",
            &label,
            "ok",
            "实时检索计数为 0，分析已有其他新闻资料",
            details,
        );
    }
    let current_details = component_details(&component_value);
    let current_count = current_details.get("record_count").and_then(Value::as_i64);
    let has_analysis_input_status = current_details
        .get("analysis_input_status")
        .is_some_and(|value| !value.is_null());
    if current_count == Some(count)
        && !(agent && count > 0 && has_analysis_input_status && evidence != Some(&Value::Bool(false)))
    {
        return component_value;
    }
    if count == 0 {
        return component(
            "news",
            &label,
            "degraded",
            "分析期间未获取到可用新闻，未记录具体检索状态",
            details,
        );
    }
    if evidence == Some(&Value::Bool(false)) {
        return component(
            "news",
            &label,
            "degraded",
            &format!("检索到 {count} 条新闻，但未传入本次分析"),
            details,
        );
    }
    component(
        "news",
        &label,
        "ok",
        &format!("分析期间检索到 {count} 条新闻"),
        details,
    )
}

fn value_is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn as_object_ref(value: &Value) -> &Map<String, Value> {
    static EMPTY: OnceLock<Map<String, Value>> = OnceLock::new();
    value.as_object().unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

/// Port of upstream `build_run_diagnostic_summary`.
pub fn build_run_diagnostic_summary(
    context_snapshot: Option<&Value>,
    raw_result: Option<&Value>,
    report_saved: Option<bool>,
    query_id: Option<&str>,
    stock_code: Option<&str>,
) -> Value {
    let empty_snapshot;
    let snapshot = match context_snapshot {
        Some(value) if value.is_object() => as_object_ref(value),
        _ => {
            empty_snapshot = Map::new();
            &empty_snapshot
        }
    };
    let empty_raw;
    let raw = match raw_result {
        Some(value) if value.is_object() => as_object_ref(value),
        _ => {
            empty_raw = Map::new();
            &empty_raw
        }
    };
    let empty_diagnostics;
    let diagnostics = match snapshot.get("diagnostics").and_then(Value::as_object) {
        Some(value) => value,
        None => {
            empty_diagnostics = Map::new();
            &empty_diagnostics
        }
    };
    let empty_runs: Vec<Value> = Vec::new();
    let provider_runs = match diagnostics.get("provider_runs") {
        Some(Value::Array(items)) => items,
        _ => &empty_runs,
    };
    let llm_runs = match diagnostics.get("llm_runs") {
        Some(Value::Array(items)) => items,
        _ => &empty_runs,
    };
    let provider_maps: Vec<&Map<String, Value>> = provider_runs
        .iter()
        .filter_map(Value::as_object)
        .collect();
    let llm_maps: Vec<&Map<String, Value>> = llm_runs
        .iter()
        .filter_map(Value::as_object)
        .collect();

    let realtime = provider_component(
        "realtime_quote",
        "实时行情",
        &runs_of(provider_runs, Some("realtime_quote"), None),
    );
    let daily = provider_component(
        "daily_data",
        "日线数据",
        &runs_of(provider_runs, Some("daily_data"), None),
    );
    let daily = reconcile_daily_provider_with_analysis_input(daily, Some(snapshot));
    let news = reconcile_news_history(
        news_component(Some(snapshot), Some(raw)),
        Some(snapshot),
        Some(raw),
        &llm_maps,
    );
    let llm = llm_component(Some(diagnostics), Some(raw));
    let notification = notification_component(Some(diagnostics));
    let history = history_component(Some(diagnostics), report_saved);

    let mut components: Vec<(&str, Value)> = vec![
        ("realtime_quote", realtime),
        ("daily_data", daily),
        ("news", news),
        ("llm", llm),
        ("notification", notification),
        ("history", history),
    ];

    let news_runs: Vec<&Map<String, Value>> = provider_maps
        .iter()
        .copied()
        .filter(|run| {
            raw_text(Some(run), "data_type") == Some("news_search")
                && matches!(
                    raw_text(Some(run), "operation"),
                    Some("search_comprehensive_intel") | Some("agent_search_stock_news")
                )
        })
        .collect();
    if !news_runs.is_empty() {
        if let Some((_, news_value)) = components.iter_mut().find(|(key, _)| *key == "news") {
            let reasons = source_failures(&news_runs);
            let record_count = news_value
                .get("details")
                .and_then(|value| value.get("record_count"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let mut message = component_message(news_value).to_owned();
            if record_count == 0
                && raw.get("agent_news_status").is_none()
                && raw.get("news_evidence_present") != Some(&Value::Bool(true))
            {
                let outcome = if news_runs
                    .iter()
                    .all(|run| run.get("success").and_then(Value::as_bool) == Some(false))
                {
                    Some("分析期间未获取到可用新闻")
                } else if !news_runs.iter().any(|run| {
                    run.get("record_count")
                        .and_then(Value::as_i64)
                        .is_some_and(|count| count > 0)
                }) {
                    Some("检索后没有符合条件的新闻")
                } else {
                    None
                };
                if let Some(outcome) = outcome {
                    message = outcome.to_owned();
                }
            }
            if !reasons.is_empty() {
                message = format!("{reasons}。{message}");
            }
            if let Some((key, label, status, details)) = component_parts(news_value) {
                *news_value = component(&key, &label, &status, &message, details);
            }
        }
    }

    let chip_skips = diagnostics.get("chip_skips").and_then(Value::as_object);
    if let Some(chip) = chip_component(&provider_maps, chip_skips) {
        components.push(("chip", chip));
    }

    let has_evidence = context_snapshot.is_some_and(|value| !value_is_empty(value))
        || raw_result.is_some_and(|value| !value_is_empty(value))
        || !diagnostics.is_empty()
        || report_saved.is_some();
    let has_core_runs = !provider_maps.is_empty() || !llm_maps.is_empty();
    let component_status_for = |key: &str| -> &str {
        components
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| component_status(value))
            .unwrap_or("unknown")
    };
    let status = if !has_evidence || diagnostics.is_empty() {
        "unknown"
    } else if component_status_for("llm") == "failed" || component_status_for("history") == "failed" {
        "failed"
    } else if components
        .iter()
        .any(|(_, component_value)| matches!(component_status(component_value), "failed" | "degraded"))
    {
        "degraded"
    } else if components
        .iter()
        .all(|(_, component_value)| component_status(component_value) == "unknown")
    {
        "unknown"
    } else if !has_core_runs {
        "unknown"
    } else {
        "normal"
    };

    let reason = if status == "unknown" {
        "旧报告或诊断证据不足，无法判断本次运行状态".to_owned()
    } else {
        components
            .iter()
            .find(|(_, value)| component_status(value) == "failed")
            .map(|(_, value)| component_message(value).to_owned())
            .or_else(|| {
                components
                    .iter()
                    .find(|(_, value)| component_status(value) == "degraded")
                    .map(|(_, value)| component_message(value).to_owned())
            })
            .unwrap_or_else(|| status_label(status).to_owned())
    };

    let first_str = |keys: &[&str], maps: &[Option<&Map<String, Value>>]| -> Option<String> {
        for map in maps.iter().flatten() {
            for key in keys {
                if let Some(value) = map.get(*key).and_then(Value::as_str) {
                    if !value.is_empty() {
                        return Some(value.to_owned());
                    }
                }
            }
        }
        None
    };
    let trace_id = first_str(
        &["trace_id"],
        &[Some(diagnostics), Some(snapshot), Some(raw)],
    );
    let resolved_query_id = query_id
        .map(str::to_owned)
        .or_else(|| first_str(&["query_id"], &[Some(diagnostics), Some(snapshot), Some(raw)]));
    let resolved_stock_code = stock_code.map(str::to_owned).or_else(|| {
        first_str(
            &["stock_code"],
            &[Some(diagnostics), Some(snapshot), Some(raw)],
        )
        .or_else(|| first_str(&["code"], &[Some(raw)]))
    });
    let task_id = first_str(&["task_id"], &[Some(diagnostics)]);
    let trigger_source = first_str(
        &["trigger_source"],
        &[Some(diagnostics), Some(snapshot)],
    );

    let mut component_map = Map::new();
    for (key, value) in components {
        component_map.insert(key.into(), value);
    }

    let summary = json!({
        "trace_id": trace_id,
        "task_id": task_id,
        "query_id": resolved_query_id,
        "stock_code": resolved_stock_code,
        "trigger_source": trigger_source,
        "status": status,
        "status_label": status_label(status),
        "reason": reason,
        "components": component_map,
    });
    let copy_text = format_copyable_diagnostics(&summary);
    let mut summary = summary;
    if let Some(object) = summary.as_object_mut() {
        object.insert("copy_text".into(), Value::String(copy_text));
    }
    summary
}

fn component_parts(component_value: &Value) -> Option<(String, String, String, Option<Value>)> {
    let key = component_value.get("key")?.as_str()?.to_owned();
    let label = component_value.get("label")?.as_str()?.to_owned();
    let status = component_value.get("status")?.as_str()?.to_owned();
    let details = component_value.get("details").cloned();
    Some((key, label, status, details))
}

/// Port of upstream `format_copyable_diagnostics`.
pub fn format_copyable_diagnostics(summary: &Value) -> String {
    let components = summary
        .get("components")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let component_line = |key: &str| -> String {
        let component = components.get(key);
        let status = component
            .and_then(|value| value.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let message = sanitize_diagnostic_text(
            component
                .and_then(|value| value.get("message"))
                .and_then(Value::as_str),
            160,
        )
        .unwrap_or_else(|| "unknown".into());
        format!("{key}: {status} - {message}")
    };
    let text_field = |key: &str| -> String {
        summary
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "unknown".into())
    };
    let mut lines = vec![
        format!("trace_id: {}", text_field("trace_id")),
        format!("query_id: {}", text_field("query_id")),
        format!("stock_code: {}", text_field("stock_code")),
        format!("trigger_source: {}", text_field("trigger_source")),
        format!("data_status: {}", text_field("status")),
        component_line("realtime_quote"),
        component_line("daily_data"),
    ];
    if components.contains_key("chip") {
        lines.push(component_line("chip"));
    }
    lines.extend([
        component_line("news"),
        component_line("llm"),
        component_line("notification"),
        component_line("history"),
        format!(
            "reason: {}",
            sanitize_diagnostic_text(
                summary.get("reason").and_then(Value::as_str),
                160
            )
            .unwrap_or_else(|| "unknown".into())
        ),
    ]);
    lines.join("\n")
}
