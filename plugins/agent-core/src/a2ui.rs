//! A2UI 1.0 surface builder.
//!
//! Produces one `createSurface` message in the strict A2UI 1.0 envelope. Only
//! Basic Catalog v1 components are emitted (`Column`, `Card`, `Text` with
//! `body`/`caption` variants).

use serde_json::{json, Value};

use crate::agui::BASIC_CATALOG_V1_ID;

#[derive(Debug, Clone, Default)]
pub struct SurfaceInfo {
    pub strategy_name: Option<String>,
    pub stock_code: Option<String>,
    pub provider: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
}

impl SurfaceInfo {
    fn tokens_line(&self) -> String {
        if self.total_tokens > 0 || self.input_tokens > 0 || self.output_tokens > 0 {
            format!(
                "Tokens: {} in / {} out / {} total",
                self.input_tokens, self.output_tokens, self.total_tokens
            )
        } else {
            "Tokens: not reported".to_owned()
        }
    }
}

/// Build an A2UI 1.0 `createSurface` message for one completed agent run.
pub fn build_surface_message(run_id: &str, info: &SurfaceInfo) -> Value {
    let surface_id = format!("s_agent_{run_id}");
    let strategy = info
        .strategy_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "默认策略".to_owned());
    let stock = info
        .stock_code
        .clone()
        .filter(|code| !code.trim().is_empty())
        .unwrap_or_else(|| "未指定".to_owned());
    let backend = format!("{}/{}", info.provider, info.model);
    let tokens = info.tokens_line();

    json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": surface_id,
            "catalogId": BASIC_CATALOG_V1_ID,
            "dataModel": {
                "title": "策略分析结果",
                "strategy": strategy,
                "stock": stock,
                "backend": backend,
                "tokens": tokens,
            },
            "components": [
                {
                    "id": "root",
                    "component": "Card",
                    "child": "card_body"
                },
                {
                    "id": "card_body",
                    "component": "Column",
                    "children": ["title", "strategy", "stock", "backend", "tokens"]
                },
                {
                    "id": "title",
                    "component": "Text",
                    "text": { "@path": "/title" },
                    "variant": "body"
                },
                {
                    "id": "strategy",
                    "component": "Text",
                    "text": { "@path": "/strategy" },
                    "variant": "caption"
                },
                {
                    "id": "stock",
                    "component": "Text",
                    "text": { "@path": "/stock" },
                    "variant": "caption"
                },
                {
                    "id": "backend",
                    "component": "Text",
                    "text": { "@path": "/backend" },
                    "variant": "caption"
                },
                {
                    "id": "tokens",
                    "component": "Text",
                    "text": { "@path": "/tokens" },
                    "variant": "caption"
                }
            ]
        }
    })
}

/// Validate the A2UI payload shape strictly enough for the vendored renderer:
/// version 1.0, one `createSurface` with unique component ids, a `root`
/// component, Text variants limited to `caption`/`body`, and every child id
/// defined.
pub fn validate_surface_message(message: &Value) -> Result<(), String> {
    if message.get("version").and_then(Value::as_str) != Some("1.0") {
        return Err("version must be \"1.0\"".into());
    }
    let create = message
        .get("createSurface")
        .and_then(Value::as_object)
        .ok_or_else(|| "missing createSurface".to_owned())?;
    let surface_id = create
        .get("surfaceId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "surfaceId must be a non-empty string".to_owned())?;
    if !surface_id.starts_with("s_agent_") {
        return Err("surfaceId must start with s_agent_".into());
    }
    if create.get("catalogId").and_then(Value::as_str) != Some(BASIC_CATALOG_V1_ID) {
        return Err("catalogId must be the Basic Catalog v1 id".into());
    }
    if create.get("dataModel").and_then(Value::as_object).is_none() {
        return Err("dataModel must be an object".into());
    }
    let components = create
        .get("components")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| "components must be a non-empty array".to_owned())?;
    let mut ids = std::collections::BTreeSet::new();
    for component in components {
        let id = component
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "component id missing".to_owned())?;
        if !ids.insert(id.to_owned()) {
            return Err(format!("duplicate component id {id}"));
        }
    }
    if !ids.contains("root") {
        return Err("components must include root".into());
    }
    for component in components {
        let kind = component
            .get("component")
            .and_then(Value::as_str)
            .ok_or_else(|| "component kind missing".to_owned())?;
        match kind {
            "Text" => {
                let variant = component
                    .get("variant")
                    .and_then(Value::as_str)
                    .unwrap_or("body");
                if !matches!(variant, "caption" | "body") {
                    return Err(format!("Text variant {variant} is not allowed"));
                }
                if component.get("text").is_none() {
                    return Err("Text component requires text".into());
                }
            }
            "Column" | "Row" => {
                let children = component
                    .get("children")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("{kind} requires children array"))?;
                for child in children {
                    let child = child
                        .as_str()
                        .ok_or_else(|| "child id must be a string".to_owned())?;
                    if !ids.contains(child) {
                        return Err(format!("unknown child id {child}"));
                    }
                }
            }
            "Card" => {
                let child = component
                    .get("child")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Card requires child".to_owned())?;
                if !ids.contains(child) {
                    return Err(format!("unknown card child id {child}"));
                }
            }
            other => return Err(format!("unsupported component {other}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_payload_matches_a2ui_v1_schema() {
        let message = build_surface_message(
            "run123",
            &SurfaceInfo {
                strategy_name: Some("均线金叉".into()),
                stock_code: Some("600519".into()),
                provider: "openai".into(),
                model: "gpt-4o-mini".into(),
                input_tokens: 120,
                output_tokens: 80,
                total_tokens: 200,
            },
        );
        validate_surface_message(&message).expect("valid A2UI payload");
        assert_eq!(message["version"], "1.0");
        assert_eq!(
            message["createSurface"]["surfaceId"],
            "s_agent_run123"
        );
        assert_eq!(
            message["createSurface"]["catalogId"],
            BASIC_CATALOG_V1_ID
        );
        assert_eq!(message["createSurface"]["dataModel"]["strategy"], "均线金叉");
        assert_eq!(message["createSurface"]["dataModel"]["stock"], "600519");
        assert_eq!(
            message["createSurface"]["dataModel"]["backend"],
            "openai/gpt-4o-mini"
        );
        assert_eq!(
            message["createSurface"]["dataModel"]["tokens"],
            "Tokens: 120 in / 80 out / 200 total"
        );
    }

    #[test]
    fn rejects_heading_text_variant() {
        let mut message = build_surface_message("r", &SurfaceInfo::default());
        message["createSurface"]["components"][2]["variant"] = json!("heading");
        assert!(validate_surface_message(&message).is_err());
    }
}
