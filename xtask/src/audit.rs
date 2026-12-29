//! Fast, source-level gap report against the frozen baseline.
//!
//! This is the *hint* layer: it scans Rust sources and the repo layout for
//! `METHOD + PATH`, table names and catalog ids without compiling anything.
//! The authoritative gates are the runtime contract tests under
//! `server/tests/`, `crates/dsa-service-storage/tests/` and
//! `plugins/*/tests/`; this command exists so a developer can see every
//! missing item at once and so CI can publish `docs/acceptance/report.json`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use regex::Regex;
use serde_json::{Map, Value, json};

#[derive(Debug, Default)]
struct Options {
    repo: PathBuf,
    baseline: Option<PathBuf>,
    report: Option<PathBuf>,
    strict: bool,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        repo: PathBuf::from("."),
        ..Options::default()
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                index += 1;
                options.repo = PathBuf::from(args.get(index).ok_or("--repo needs a value")?);
            }
            "--baseline" => {
                index += 1;
                options.baseline = Some(PathBuf::from(
                    args.get(index).ok_or("--baseline needs a value")?,
                ));
            }
            "--report" => {
                index += 1;
                options.report = Some(PathBuf::from(
                    args.get(index).ok_or("--report needs a value")?,
                ));
            }
            "--strict" => options.strict = true,
            other => return Err(format!("unknown audit option: {other}")),
        }
        index += 1;
    }
    Ok(options)
}

fn walk_dir(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            walk_dir(root, &path, out);
        } else {
            out.push(path);
        }
    }
}

fn rust_sources(repo: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in ["crates", "plugins", "server", "ext"] {
        let root = repo.join(dir);
        if !root.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        walk_dir(&root, &root, &mut files);
        out.extend(
            files
                .into_iter()
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("rs")),
        );
    }
    out.sort();
    out
}

fn norm_route(path: &str) -> String {
    let re = Regex::new(r"\{[^}]+\}").expect("valid parameter regex");
    let normalized = re.replace_all(path, "{}").trim_end_matches('/').to_owned();
    if normalized.is_empty() {
        "/".to_owned()
    } else {
        normalized
    }
}

/// Static `.route("...", get(h)...)` extraction with paren balancing.
fn scan_route_calls(sources: &[PathBuf]) -> BTreeSet<(String, String)> {
    let call = Regex::new(r"\.route\s*\(").expect("valid route regex");
    let verb = Regex::new(r"\b(get|post|put|patch|delete|head|options|any)\s*\(")
        .expect("valid verb regex");
    let literal = Regex::new(r#""([^"]+)""#).expect("valid literal regex");
    let mut found = BTreeSet::new();
    for path in sources {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for caps in call.find_iter(&text) {
            let bytes = text.as_bytes();
            let start = caps.end();
            let mut depth = 1usize;
            let mut cursor = start;
            while cursor < bytes.len() && depth > 0 {
                match bytes[cursor] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                cursor += 1;
            }
            let body = &text[start..cursor.saturating_sub(1)];
            let Some(lit) = literal.captures(body) else {
                continue;
            };
            let Some(route) = lit.get(1) else { continue };
            let rest = &body[route.end()..];
            for verb_caps in verb.captures_iter(rest) {
                if let Some(method) = verb_caps.get(1) {
                    found.insert((method.as_str().to_uppercase(), norm_route(route.as_str())));
                }
            }
        }
    }
    found
}

fn scan_tables(sources: &[PathBuf]) -> BTreeSet<String> {
    let pattern = Regex::new(r"(?i)CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+([a-z_][a-z0-9_]*)")
        .expect("valid create table regex");
    let mut tables = BTreeSet::new();
    for path in sources {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for caps in pattern.captures_iter(&text) {
            if let Some(name) = caps.get(1) {
                tables.insert(name.as_str().to_owned());
            }
        }
    }
    tables
}

fn scan_market_ids(repo: &Path) -> BTreeSet<String> {
    let pattern = Regex::new(r#""market\.([a-z0-9_]+)""#).expect("valid market regex");
    let mut ids = BTreeSet::new();
    for path in list_plugins(repo, "market-") {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for caps in pattern.captures_iter(&text) {
            if let Some(id) = caps.get(1) {
                ids.insert(id.as_str().to_owned());
            }
        }
    }
    ids
}

fn list_plugins(repo: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(repo.join("plugins")) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix))
        })
        .map(|p| p.join("src/lib.rs"))
        .filter(|p| p.is_file())
        .collect();
    out.sort();
    out
}

fn scan_notify_ids(repo: &Path) -> BTreeSet<String> {
    let pattern = Regex::new(r#"HttpChannel::new\(\s*"([a-z0-9_]+)""#).expect("valid notify regex");
    let mut ids = BTreeSet::new();
    for path in list_plugins(repo, "notify-") {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for caps in pattern.captures_iter(&text) {
            if let Some(id) = caps.get(1) {
                ids.insert(id.as_str().to_owned());
            }
        }
    }
    ids
}

fn scan_strategy_stems(repo: &Path) -> BTreeSet<String> {
    let mut stems = BTreeSet::new();
    let mut files = Vec::new();
    walk_dir(repo, &repo.join("plugins"), &mut files);
    for path in files {
        if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                stems.insert(stem.to_owned());
            }
        }
    }
    stems
}

fn scan_bot_platforms(repo: &Path) -> BTreeSet<String> {
    let Ok(entries) = fs::read_dir(repo.join("plugins")) else {
        return BTreeSet::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|name| name.strip_prefix("bot-").map(|rest| rest.replace('-', "_")))
        .collect()
}

fn scan_source_text(repo: &Path) -> String {
    let mut chunks = Vec::new();
    let mut files = Vec::new();
    for dir in ["crates", "plugins", "server", "src"] {
        let root = repo.join(dir);
        if root.is_dir() {
            walk_dir(repo, &root, &mut files);
        }
    }
    files.sort();
    for path in files {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if matches!(ext, "rs" | "ts" | "tsx") {
            if let Ok(text) = fs::read_to_string(&path) {
                chunks.push(text);
            }
        }
    }
    chunks.join("\n")
}

fn load(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))
}

fn strings(doc: &Value, key: &str) -> Result<Vec<String>, String> {
    doc.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("baseline document missing array `{key}`"))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("`{key}` must hold strings"))
        })
        .collect()
}

fn item(total: usize, covered: &[String], missing: &[String], note: &str) -> Value {
    let mut map = Map::new();
    map.insert("total".into(), json!(total));
    map.insert("covered".into(), json!(covered.len()));
    map.insert("missing".into(), json!(missing));
    if !note.is_empty() {
        map.insert("note".into(), json!(note));
    }
    Value::Object(map)
}

fn split(baseline: &[String], present: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let mut covered = Vec::new();
    let mut missing = Vec::new();
    for entry in baseline {
        if present(entry) {
            covered.push(entry.clone());
        } else {
            missing.push(entry.clone());
        }
    }
    (covered, missing)
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let options = parse_options(args)?;
    let repo = options
        .repo
        .canonicalize()
        .map_err(|error| format!("cannot resolve repo {}: {error}", options.repo.display()))?;
    let baseline_dir = options
        .baseline
        .clone()
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                repo.join(path)
            }
        })
        .unwrap_or_else(|| repo.join("docs/baseline"));

    let routes_doc = load(&baseline_dir.join("api-routes.json"))?;
    let tables_doc = load(&baseline_dir.join("tables.json"))?;
    let catalog_doc = load(&baseline_dir.join("catalog.json"))?;
    let sources = rust_sources(&repo);

    let mut baseline_routes: Vec<(String, String)> = Vec::new();
    if let Some(rows) = routes_doc.get("api_routes").and_then(Value::as_array) {
        for row in rows {
            let method = row
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_uppercase();
            let path = row.get("path").and_then(Value::as_str).unwrap_or_default();
            baseline_routes.push((method, norm_route(path)));
        }
    }
    let implemented_routes = scan_route_calls(&sources);
    let mut covered_routes = Vec::new();
    let mut missing_routes = Vec::new();
    for (method, path) in &baseline_routes {
        let label = format!("{method} {path}");
        if implemented_routes.contains(&(method.clone(), path.clone())) {
            covered_routes.push(label);
        } else {
            missing_routes.push(label);
        }
    }

    let baseline_tables = strings(&tables_doc, "tables")?;
    let rust_tables = scan_tables(&sources);
    let (covered_tables, missing_tables) =
        split(&baseline_tables, |name| rust_tables.contains(name));

    let baseline_markets = strings(&catalog_doc, "market_sources")?;
    let market_ids = scan_market_ids(&repo);
    let (covered_markets, missing_markets) = split(&baseline_markets, |id| market_ids.contains(id));

    let baseline_notify = strings(&catalog_doc, "notify_channels")?;
    let notify_ids = scan_notify_ids(&repo);
    let notify_alias = |name: &str| match name {
        "custom" => "custom_webhook".to_owned(),
        other => other.to_owned(),
    };
    let (covered_notify, missing_notify) = split(&baseline_notify, |name| {
        notify_ids.contains(&notify_alias(name))
    });

    let stems = scan_strategy_stems(&repo);
    let baseline_screening = strings(&catalog_doc, "screening_strategies")?;
    let (covered_screen, missing_screen) = split(&baseline_screening, |s| stems.contains(s));
    let baseline_agent = strings(&catalog_doc, "agent_strategies")?;
    let (covered_agent, missing_agent) = split(&baseline_agent, |s| stems.contains(s));

    let baseline_bots = strings(&catalog_doc, "bot_platforms")?;
    let bots = scan_bot_platforms(&repo);
    let (covered_bots, missing_bots) = split(&baseline_bots, |b| bots.contains(b));

    let haystack = scan_source_text(&repo).to_lowercase();
    let baseline_config = strings(&catalog_doc, "config_fields")?;
    let (covered_cfg, missing_cfg) = split(&baseline_config, |key| {
        haystack.contains(&key.to_lowercase())
    });

    let upstream_commit = routes_doc
        .get("upstream_commit")
        .cloned()
        .unwrap_or(Value::Null);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let report = json!({
        "generated_at": now,
        "upstream_commit": upstream_commit,
        "routes": item(
            baseline_routes.len(),
            &covered_routes,
            &missing_routes,
            "static hint only; authoritative gate is server/tests/route_inventory.rs"
        ),
        "tables": item(
            baseline_tables.len(),
            &covered_tables,
            &missing_tables,
            "authoritative gate is crates/dsa-service-storage/tests/table_inventory.rs"
        ),
        "market_sources": item(baseline_markets.len(), &covered_markets, &missing_markets, ""),
        "notify_channels": item(
            baseline_notify.len(),
            &covered_notify,
            &missing_notify,
            "alias custom -> custom_webhook"
        ),
        "screening_strategies": item(baseline_screening.len(), &covered_screen, &missing_screen, ""),
        "agent_strategies": item(baseline_agent.len(), &covered_agent, &missing_agent, ""),
        "bot_platforms": item(baseline_bots.len(), &covered_bots, &missing_bots, ""),
        "config_fields": item(
            baseline_config.len(),
            &covered_cfg,
            &missing_cfg,
            "case-insensitive substring scan of repo sources; informational"
        ),
    });

    let report_path = options
        .report
        .clone()
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                repo.join(path)
            }
        })
        .unwrap_or_else(|| repo.join("docs/acceptance/report.json"));
    if let Some(parent) = report_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let mut text = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    text.push('\n');
    fs::write(&report_path, text)
        .map_err(|error| format!("cannot write {}: {error}", report_path.display()))?;

    let sections: [(&str, &str, &str, usize, usize, &Vec<String>); 8] = [
        (
            "routes",
            "routes",
            "method+path",
            baseline_routes.len(),
            covered_routes.len(),
            &missing_routes,
        ),
        (
            "tables",
            "tables",
            "table",
            baseline_tables.len(),
            covered_tables.len(),
            &missing_tables,
        ),
        (
            "market_sources",
            "market",
            "provider",
            baseline_markets.len(),
            covered_markets.len(),
            &missing_markets,
        ),
        (
            "notify_channels",
            "notify",
            "channel",
            baseline_notify.len(),
            covered_notify.len(),
            &missing_notify,
        ),
        (
            "screening_strategies",
            "screening",
            "strategy",
            baseline_screening.len(),
            covered_screen.len(),
            &missing_screen,
        ),
        (
            "agent_strategies",
            "agent",
            "strategy",
            baseline_agent.len(),
            covered_agent.len(),
            &missing_agent,
        ),
        (
            "bot_platforms",
            "bot",
            "platform",
            baseline_bots.len(),
            covered_bots.len(),
            &missing_bots,
        ),
        (
            "config_fields",
            "config",
            "key",
            baseline_config.len(),
            covered_cfg.len(),
            &missing_cfg,
        ),
    ];

    println!("== Daily Stock Analysis acceptance audit ==");
    println!(
        "baseline: {} (commit {})",
        baseline_dir.display(),
        report["upstream_commit"]
    );
    for (_, label, unit, total, covered, missing) in sections {
        println!(
            "{label:<10} {covered:>3}/{total:<3} {unit:<10} missing {}",
            missing.len()
        );
    }
    println!();
    let mut gaps = 0usize;
    for (_, label, _, _, _, missing) in sections {
        gaps += missing.len();
        if missing.is_empty() {
            continue;
        }
        println!("-- {label} missing ({})", missing.len());
        for entry in missing {
            println!("   {entry}");
        }
        println!();
    }
    println!("wrote {}", report_path.display());
    if options.strict && gaps > 0 {
        eprintln!("STRICT: {gaps} gaps remain");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}
