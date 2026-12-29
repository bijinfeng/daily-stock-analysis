//! Frozen upstream baseline: routes, tables and feature catalogs.
//!
//! The upstream checkout is Python, but parsing it needs no Python runtime:
//! route decorators, `__tablename__` literals, the `NotificationChannel`
//! enum and the `_FIELD_DEFINITIONS` keys are all regular enough to extract
//! with a small scanner. `check-baseline` re-runs the scan and diffs against
//! the committed JSON so drift is caught by `cargo test`-style automation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

pub const COMMIT: &str = "8f94b807d926e3dad33c87e2d8608a53c8243ac1";

const PREFIXES: &[(&str, &str)] = &[
    ("agent", "/api/v1/agent"),
    ("alerts", "/api/v1/alerts"),
    ("analysis", "/api/v1/analysis"),
    ("auth", "/api/v1/auth"),
    ("backtest", "/api/v1/backtest"),
    ("data", "/api/v1/data"),
    ("decision_signals", "/api/v1/decision-signals"),
    ("health", "/api/v1"),
    ("history", "/api/v1/history"),
    ("intelligence", "/api/v1/intelligence"),
    ("market_sentiment", "/api/v1/market-sentiment"),
    ("portfolio", "/api/v1/portfolio"),
    ("screening", "/api/v1/screening"),
    ("stocks", "/api/v1/stocks"),
    ("system_config", "/api/v1/system"),
    ("usage", "/api/v1/usage"),
];

const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "websocket"];
const APP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RouteRow {
    pub method: String,
    pub path: String,
    pub module: String,
    pub handler: String,
}

#[derive(Debug, Serialize)]
pub struct RoutesDoc {
    upstream_commit: &'static str,
    route_count: usize,
    api_routes: Vec<RouteRow>,
}

#[derive(Debug, Serialize)]
pub struct TablesDoc {
    upstream_commit: &'static str,
    tables: Vec<String>,
    table_count: usize,
}

#[derive(Debug, Serialize)]
pub struct CatalogDoc {
    upstream_commit: &'static str,
    market_sources: Vec<String>,
    notify_channels: Vec<String>,
    agent_strategies: Vec<String>,
    screening_strategies: Vec<String>,
    bot_platforms: Vec<String>,
    config_fields: Vec<String>,
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

fn list_dir(dir: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let entries =
        fs::read_dir(dir).map_err(|error| format!("cannot list {}: {error}", dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        paths.push(
            entry
                .map_err(|error| format!("cannot read entry in {}: {error}", dir.display()))?
                .path(),
        );
    }
    paths.sort();
    Ok(paths)
}

fn stem_without(path: &Path, suffix: &str) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    Some(stem.strip_suffix(suffix).unwrap_or(stem).to_owned())
}

/// Reads a Python string literal starting at `start` (which must point at the
/// opening quote). Returns the raw content and the index just past the close.
fn read_py_string(text: &str, start: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut out = String::new();
    let mut index = start + 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' {
            let next = *bytes.get(index + 1)?;
            out.push(match next {
                b'n' => '\n',
                b't' => '\t',
                b'r' => '\r',
                other => other as char,
            });
            index += 2;
            continue;
        }
        if byte == quote {
            return Some((out, index + 1));
        }
        // Path literals are ASCII in the upstream checkout; keep UTF-8 intact
        // by stepping over whole characters on the slow path.
        let rest = &text[index..];
        let ch = rest.chars().next()?;
        out.push(ch);
        index += ch.len_utf8();
    }
    None
}

fn skip_ws(text: &str, mut index: usize) -> usize {
    let bytes = text.as_bytes();
    while index < bytes.len() {
        match bytes[index] {
            b' ' | b'\t' | b'\r' | b'\n' => index += 1,
            _ => break,
        }
    }
    index
}

/// Finds the first `(async) def NAME(` after `from`.
fn next_def_name(text: &str, from: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let mut index = from;
    while index < bytes.len() {
        let at_line_start = index == 0 || bytes[index - 1] == b'\n';
        if at_line_start {
            let mut cursor = index;
            while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
                cursor += 1;
            }
            let rest = &text[cursor..];
            let after_async = if let Some(rest) = rest.strip_prefix("async ") {
                rest
            } else {
                rest
            };
            if let Some(rest) = after_async.strip_prefix("def ") {
                let rest = rest.trim_start();
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    let name_end = cursor + (text[cursor..].len() - rest.len()) + name.len();
                    return Some((name, name_end));
                }
            }
        }
        index += 1;
    }
    None
}

/// Resolves a decorator path expression. FastAPI accepts plain literals,
/// implicit string concatenation and f-strings whose holes are module-level
/// names (for example `f"/{_STOCK_INDEX_FILENAME}"`).
fn resolve_path_expr(
    text: &str,
    start: usize,
    constants: &BTreeMap<String, String>,
) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let mut index = skip_ws(text, start);
    let mut out = String::new();
    let mut pieces = 0usize;
    loop {
        index = skip_ws(text, index);
        let prefix_f = bytes.get(index) == Some(&b'f');
        let quote_pos = if prefix_f { index + 1 } else { index };
        let quote = *bytes.get(quote_pos)?;
        if quote != b'"' && quote != b'\'' {
            break;
        }
        let (literal, after) = read_py_string(text, quote_pos)?;
        if prefix_f {
            // Substitute `{NAME}` holes with module constants; leave anything
            // else untouched so the caller can see it was not resolvable.
            let mut rest = literal.as_str();
            while let Some(open) = rest.find('{') {
                out.push_str(&rest[..open]);
                let Some(close_rel) = rest[open..].find('}') else {
                    out.push_str(&rest[open..]);
                    rest = "";
                    break;
                };
                let name = &rest[open + 1..open + close_rel];
                out.push_str(constants.get(name).map(String::as_str).unwrap_or("?"));
                rest = &rest[open + close_rel + 1..];
            }
            out.push_str(rest);
        } else {
            out.push_str(&literal);
        }
        pieces += 1;
        index = skip_ws(text, after);
        // A string literal directly followed by another literal is an
        // implicit concatenation; otherwise the expression is finished.
        let next = bytes.get(index).copied();
        let next_is_fstring =
            next == Some(b'f') && matches!(bytes.get(index + 1), Some(b'"') | Some(b'\''));
        if next == Some(b'"') || next == Some(b'\'') || next_is_fstring {
            continue;
        }
        break;
    }
    (pieces > 0).then_some((out, index))
}

/// Module-level string/collection constants referenced by decorators.
fn module_constants(text: &str) -> BTreeMap<String, String> {
    let pattern =
        Regex::new(r#"(?m)^([A-Z_][A-Z0-9_]*)\s*(?::\s*[^=]+)?=\s*"#).expect("valid const regex");
    let bytes = text.as_bytes();
    let mut constants = BTreeMap::new();
    for caps in pattern.captures_iter(text) {
        let Some(name) = caps.get(1) else { continue };
        let value_start = caps.get(0).map(|m| m.end()).unwrap_or(0);
        let quote = bytes.get(value_start).copied();
        if quote != Some(b'"') && quote != Some(b'\'') {
            continue;
        }
        if let Some((value, _)) = read_py_string(text, value_start) {
            constants.insert(name.as_str().to_owned(), value);
        }
    }
    constants
}

/// Extracts `@<owner>.<method>("literal")` decorators in source order,
/// including `@app.api_route(... methods=[...])` decorators.
fn scan_decorators(text: &str, owner: &str, methods: &[&str]) -> Vec<(String, String, String)> {
    let constants = module_constants(text);
    let pattern = Regex::new(&format!(
        r"@\s*{}\s*\.\s*([a-z_]+)\s*\(",
        regex::escape(owner)
    ))
    .expect("valid decorator regex");
    let mut found = Vec::new();
    for caps in pattern.captures_iter(text) {
        let Some(method_match) = caps.get(1) else {
            continue;
        };
        let method = method_match.as_str();
        let is_api_route = method == "api_route";
        if !methods.contains(&method) && !is_api_route {
            continue;
        }
        let whole = caps.get(0).expect("whole match");
        let Some((path, after)) = resolve_path_expr(text, whole.end(), &constants) else {
            continue;
        };
        let Some((handler, _)) = next_def_name(text, after) else {
            continue;
        };
        if !is_api_route {
            found.push((method.to_uppercase(), path, handler));
            continue;
        }
        // `api_route` carries `methods=["GET", "HEAD"]`; only HTTP verbs that
        // the baseline tracks are emitted.
        let close = text[after..]
            .find(')')
            .map(|offset| after + offset)
            .unwrap_or(text.len());
        let call_args = &text[after..close];
        let methods_re = Regex::new(r#"methods\s*=\s*\[([^\]]*)\]"#).expect("valid methods regex");
        let quoted = Regex::new(r#""([A-Za-z]+)""#).expect("valid quoted regex");
        if let Some(caps) = methods_re.captures(call_args) {
            if let Some(list) = caps.get(1) {
                for verb in quoted.captures_iter(list.as_str()) {
                    if let Some(verb) = verb.get(1) {
                        found.push((verb.as_str().to_uppercase(), path.clone(), handler.clone()));
                    }
                }
            }
        }
    }
    found
}

pub fn routes(upstream: &Path) -> Result<RoutesDoc, String> {
    let mut found: BTreeMap<(String, String), RouteRow> = BTreeMap::new();
    let endpoints = upstream.join("api/v1/endpoints");
    for path in list_dir(&endpoints)? {
        if path.extension().and_then(|ext| ext.to_str()) != Some("py") {
            continue;
        }
        let Some(module) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Some((_, prefix)) = PREFIXES.iter().find(|(name, _)| *name == module) else {
            continue;
        };
        let text = read(&path)?;
        for (method, suffix, handler) in scan_decorators(&text, "router", ROUTE_METHODS) {
            let mut full = format!("{prefix}{suffix}");
            if full.ends_with('/') {
                full = full.trim_end_matches('/').to_owned();
            }
            found.insert(
                (method.clone(), full.clone()),
                RouteRow {
                    method,
                    path: full,
                    module: module.to_owned(),
                    handler,
                },
            );
        }
    }
    let app_text = read(&upstream.join("api/app.py"))?;
    for (method, path, handler) in scan_decorators(&app_text, "app", APP_METHODS) {
        found.insert(
            (method.clone(), path.clone()),
            RouteRow {
                method,
                path,
                module: "app".to_owned(),
                handler,
            },
        );
    }
    let mut api_routes: Vec<RouteRow> = found.into_values().collect();
    api_routes.sort_by(|a, b| (&a.path, &a.method).cmp(&(&b.path, &b.method)));
    Ok(RoutesDoc {
        upstream_commit: COMMIT,
        route_count: api_routes.len(),
        api_routes,
    })
}

pub fn tables(upstream: &Path) -> Result<TablesDoc, String> {
    let text = read(&upstream.join("src/storage.py"))?;
    let pattern = Regex::new(r#"^\s*__tablename__\s*=\s*(?:"([A-Za-z0-9_]+)"|'([A-Za-z0-9_]+)')"#)
        .expect("valid table regex");
    let mut names = BTreeSet::new();
    for line in text.lines() {
        if let Some(caps) = pattern.captures(line) {
            if let Some(name) = caps.get(1).or_else(|| caps.get(2)) {
                names.insert(name.as_str().to_owned());
            }
        }
    }
    let tables: Vec<String> = names.into_iter().collect();
    Ok(TablesDoc {
        upstream_commit: COMMIT,
        table_count: tables.len(),
        tables,
    })
}

/// Reads the string values of a `class <name>(Enum)` body.
fn enum_values(text: &str, class_name: &str) -> Vec<String> {
    let mut values = BTreeSet::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("class ") {
            inside = line.contains(&format!("class {class_name}"));
            continue;
        }
        if !inside {
            continue;
        }
        // The enum body ends at the next top-level statement.
        if !line.is_empty() && !line.starts_with(' ') && !line.starts_with('\t') {
            inside = false;
            continue;
        }
        let trimmed = line.trim();
        let Some((_, value)) = trimmed.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let Some(rest) = value.strip_prefix('"') else {
            continue;
        };
        let Some((literal, _)) = rest.split_once('"') else {
            continue;
        };
        values.insert(literal.to_owned());
    }
    values.into_iter().collect()
}

/// Reads the top-level keys of `_FIELD_DEFINITIONS: Dict[...] = { ... }`.
fn field_definition_keys(text: &str) -> Vec<String> {
    let mut keys = BTreeSet::new();
    let mut inside = false;
    for line in text.lines() {
        if !inside {
            if line.starts_with("_FIELD_DEFINITIONS") && line.contains('=') && line.contains('{') {
                inside = true;
            }
            continue;
        }
        if line.starts_with('}') {
            break;
        }
        // Direct children are indented exactly four spaces; nested dict keys
        // are deeper and must not be counted.
        let Some(rest) = line.strip_prefix("    ") else {
            continue;
        };
        if rest.starts_with(' ') || rest.starts_with('\t') {
            continue;
        }
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('"') else {
            continue;
        };
        let Some((key, after)) = rest.split_once('"') else {
            continue;
        };
        if after.trim_start().starts_with(':') && !key.is_empty() {
            keys.insert(key.to_owned());
        }
    }
    keys.into_iter().collect()
}

pub fn catalog(upstream: &Path) -> Result<CatalogDoc, String> {
    let mut market_sources = Vec::new();
    for path in list_dir(&upstream.join("data_provider"))? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with("_fetcher.py") || name == "cross_asset_fetcher.py" {
            continue;
        }
        if let Some(stem) = stem_without(&path, "_fetcher") {
            market_sources.push(stem);
        }
    }
    market_sources.sort();

    let notify_values = enum_values(
        &read(&upstream.join("src/notification.py"))?,
        "NotificationChannel",
    );
    let notify_channels: Vec<String> = notify_values
        .into_iter()
        .filter(|value| value != "unknown")
        .collect();

    let yaml_stems = |dir: &Path| -> Result<Vec<String>, String> {
        let mut stems: Vec<String> = list_dir(dir)?
            .into_iter()
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("yaml"))
            .filter_map(|path| path.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
            .collect();
        stems.sort();
        Ok(stems)
    };
    let agent_strategies = yaml_stems(&upstream.join("strategies"))?;
    let screening_strategies = yaml_stems(&upstream.join("src/services/screening/strategies"))?;

    let mut bot_platforms = Vec::new();
    for path in list_dir(&upstream.join("bot/platforms"))? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".py") else {
            continue;
        };
        if matches!(stem, "__init__" | "base" | "dingtalk_stream") {
            continue;
        }
        bot_platforms.push(stem.to_owned());
    }
    bot_platforms.sort();

    let config_fields =
        field_definition_keys(&read(&upstream.join("src/core/config_registry.py"))?);

    Ok(CatalogDoc {
        upstream_commit: COMMIT,
        market_sources,
        notify_channels,
        agent_strategies,
        screening_strategies,
        bot_platforms,
        config_fields,
    })
}

fn write_json<T: Serialize>(path: &Path, payload: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let mut text = serde_json::to_string_pretty(payload).map_err(|error| error.to_string())?;
    text.push('\n');
    fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    println!("wrote {}", path.display());
    Ok(())
}

pub fn export(upstream: &Path, out: &Path) -> Result<(), String> {
    if !upstream.join("api").is_dir() {
        return Err(format!(
            "{} does not look like a daily_stock_analysis checkout",
            upstream.display()
        ));
    }
    write_json(&out.join("api-routes.json"), &routes(upstream)?)?;
    write_json(&out.join("tables.json"), &tables(upstream)?)?;
    write_json(&out.join("catalog.json"), &catalog(upstream)?)?;
    Ok(())
}

pub fn diff(upstream: &Path, committed: &Path) -> Result<Vec<String>, String> {
    let mut drift = Vec::new();
    let fresh_routes = serde_json::to_value(routes(upstream)?).map_err(|e| e.to_string())?;
    let fresh_tables = serde_json::to_value(tables(upstream)?).map_err(|e| e.to_string())?;
    let fresh_catalog = serde_json::to_value(catalog(upstream)?).map_err(|e| e.to_string())?;
    for (name, fresh) in [
        ("api-routes.json", fresh_routes),
        ("tables.json", fresh_tables),
        ("catalog.json", fresh_catalog),
    ] {
        let path = committed.join(name);
        let stored: Value = serde_json::from_str(&read(&path)?)
            .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))?;
        if stored != fresh {
            drift.push(name.to_owned());
        }
    }
    Ok(drift)
}
