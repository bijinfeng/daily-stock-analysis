//! Legacy data import kernel: scans an old Electron/Python data directory
//! (`.env`, SQLite database, strategy YAML, OAuth token files), validates it
//! read-only, and imports selected kinds after backing up the current state.
//!
//! The source directory is never written to. Every operation opens legacy
//! files read-only; backups go next to the current database (or into the
//! system temp dir for in-memory databases).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use chrono::Utc;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use dsa_service_config::{common_schema, load_system_config, save_system_config};
use dsa_service_storage::{Database, StorageError};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Environment variable that overrides the default legacy source directory.
pub const LEGACY_IMPORT_DIR_ENV: &str = "DSA_LEGACY_IMPORT_DIR";
/// Default legacy source directory under `$HOME`.
pub const DEFAULT_LEGACY_DIR: &str = ".daily_stock_analysis";
/// System-config key where imported OAuth token files are stored (masked by the
/// config API because the key contains `token`).
pub const OAUTH_CONFIG_KEY: &str = "legacy_oauth_tokens";

pub const KIND_ENV: &str = "env";
pub const KIND_DATABASE: &str = "database";
pub const KIND_STRATEGIES: &str = "strategies";
pub const KIND_OAUTH: &str = "oauth";
pub const ALL_KINDS: [&str; 4] = [KIND_ENV, KIND_DATABASE, KIND_STRATEGIES, KIND_OAUTH];

const KNOWN_TABLES: &[&str] = &[
    "analysis_history",
    "stock_daily",
    "dsa_runtime_meta",
    "market_sentiment_snapshots",
    "market_sentiment_narratives",
    "alert_rules",
    "portfolio_accounts",
    "screening_runs",
    "backtest_results",
    "decision_signals",
    "llm_usage",
    "conversation_sessions",
];

const INTERNAL_TABLES: &[&str] = &[
    "dsa_runtime_meta",
    "dsa_jobs",
    "schema_migrations",
    "database_instance_meta",
];

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("旧数据目录不存在：{}", .0.display())]
    PathNotFound(PathBuf),
    #[error("旧数据路径不是目录：{}", .0.display())]
    InvalidPath(PathBuf),
    #[error("未知的旧数据导入类型：{0}")]
    InvalidKind(String),
    #[error("应用旧数据导入需要 confirm=true")]
    ConfirmRequired,
    #[error("旧数据校验失败：{}", .0.join("; "))]
    Validation(Vec<String>),
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, ImportError>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScanItem {
    pub kind: String,
    pub path: String,
    pub found: bool,
    pub summary: String,
    #[serde(default)]
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScanResult {
    pub source_path: String,
    pub exists: bool,
    pub items: Vec<ScanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WillImportDetails {
    pub env_keys: Vec<String>,
    pub database_tables: Vec<String>,
    pub strategies: Vec<String>,
    pub oauth: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WillImport {
    pub env_keys: usize,
    pub database_tables: usize,
    pub strategies: usize,
    pub oauth: usize,
    pub database_path: Option<String>,
    pub details: WillImportDetails,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValidateResult {
    pub valid: bool,
    pub issues: Vec<String>,
    pub will_import: WillImport,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct DatabaseImport {
    pub path: String,
    pub tables: BTreeMap<String, usize>,
    pub rows_total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Imported {
    #[serde(default)]
    pub env_keys: Vec<String>,
    #[serde(default)]
    pub database: Option<DatabaseImport>,
    #[serde(default)]
    pub strategies: Vec<String>,
    #[serde(default)]
    pub oauth_tokens: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApplyResult {
    pub imported: Imported,
    pub skipped: Vec<String>,
    pub backup_path: String,
}

/// Default legacy source directory: `DSA_LEGACY_IMPORT_DIR`, then
/// `$HOME/.daily_stock_analysis`, then `./.daily_stock_analysis`.
pub fn default_source_path() -> PathBuf {
    if let Ok(dir) = std::env::var(LEGACY_IMPORT_DIR_ENV) {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir.trim());
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home.trim()).join(DEFAULT_LEGACY_DIR);
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(DEFAULT_LEGACY_DIR)
}

pub fn resolve_source_path(input: Option<&str>) -> PathBuf {
    match input.map(str::trim) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => default_source_path(),
    }
}

/// Normalizes and validates the requested kinds; `None` or an empty list means
/// all four kinds.
pub fn resolve_kinds(kinds: Option<&[String]>) -> Result<Vec<String>> {
    let Some(kinds) = kinds else {
        return Ok(ALL_KINDS.iter().map(|k| (*k).to_owned()).collect());
    };
    let filtered: Vec<String> = kinds
        .iter()
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    if filtered.is_empty() {
        return Ok(ALL_KINDS.iter().map(|k| (*k).to_owned()).collect());
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for kind in filtered {
        if !ALL_KINDS.contains(&kind.as_str()) {
            return Err(ImportError::InvalidKind(kind));
        }
        if seen.insert(kind.clone()) {
            out.push(kind);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    Boolean,
    Number,
    Text,
}

fn known_keys() -> BTreeMap<String, KeyKind> {
    let mut map = BTreeMap::new();
    for field in common_schema().fields {
        let kind = match field.type_name.as_str() {
            "boolean" => KeyKind::Boolean,
            "number" => KeyKind::Number,
            _ => KeyKind::Text,
        };
        map.insert(field.key, kind);
    }
    let extra = [
        ("llm_provider", KeyKind::Text),
        ("llm_model", KeyKind::Text),
        ("llm_base_url", KeyKind::Text),
        ("llm_api_key", KeyKind::Text),
        ("agent_backend", KeyKind::Text),
        ("scheduler_enabled", KeyKind::Boolean),
        ("scheduler_interval_minutes", KeyKind::Number),
        ("screening_enabled", KeyKind::Boolean),
        ("portfolio_fx_refresh_enabled", KeyKind::Boolean),
        ("news_intel_retention_days", KeyKind::Number),
    ];
    for (key, kind) in extra {
        map.insert(key.to_owned(), kind);
    }
    map
}

fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("password")
        || lower.contains("secret")
        || lower.ends_with("_key")
        || lower == "api_key"
}

fn normalize_env_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    lower.strip_prefix("dsa_").unwrap_or(&lower).to_owned()
}

#[derive(Debug, Clone)]
struct EnvEntry {
    key: String,
    original_key: String,
    value: Value,
    raw: String,
}

#[derive(Debug, Clone)]
struct EnvInfo {
    path: PathBuf,
    entries: Vec<EnvEntry>,
    issues: Vec<String>,
}

#[derive(Debug, Clone)]
struct DbCandidate {
    path: PathBuf,
    tables: Vec<String>,
    known_tables: Vec<String>,
    issues: Vec<String>,
}

#[derive(Debug, Clone)]
struct StrategyFile {
    name: String,
    strategy_name: Option<String>,
    yaml: Option<String>,
    valid: bool,
    error: Option<String>,
}

/// Validates a legacy strategy YAML with the same rules agent-core applies
/// when loading custom strategies: a non-empty `name` without whitespace and
/// either `description` or `analysis_prompt`.
fn parse_strategy_yaml(content: &str) -> std::result::Result<(String, String), String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(content).map_err(|error| format!("YAML 无效：{error}"))?;
    if value.is_null() {
        return Err("YAML 文档为空".into());
    }
    let map = value
        .as_mapping()
        .ok_or_else(|| "策略 YAML 必须是映射对象".to_owned())?;
    let text = |key: &str| {
        map.get(serde_yaml::Value::String(key.to_owned()))
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    };
    let name = text("name");
    if name.is_empty() {
        return Err("缺少 name 字段".into());
    }
    if name.chars().any(char::is_whitespace) {
        return Err("策略名称不能包含空白字符".into());
    }
    if text("description").is_empty() && text("analysis_prompt").is_empty() {
        return Err("策略必须定义 description 或 analysis_prompt".into());
    }
    Ok((name.to_owned(), content.to_owned()))
}

#[derive(Debug, Clone)]
struct OAuthFile {
    path: PathBuf,
    name: String,
    parsed: Option<Value>,
    error: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct Inspection {
    dir: PathBuf,
    env: Option<EnvInfo>,
    database: Option<DbCandidate>,
    database_candidates: Vec<DbCandidate>,
    strategies: Option<(PathBuf, Vec<StrategyFile>)>,
    oauth: Vec<OAuthFile>,
}

fn parse_env_content(content: &str) -> (Vec<EnvEntry>, Vec<String>) {
    let schema = known_keys();
    let mut entries = Vec::new();
    let mut issues = Vec::new();
    for (index, line) in content.lines().enumerate() {
        let line_no = index + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let Some((raw_key, raw_value)) = trimmed.split_once('=') else {
            issues.push(format!("env 第 {line_no} 行缺少 '='"));
            continue;
        };
        let original_key = raw_key.trim().to_owned();
        if original_key.is_empty() {
            issues.push(format!("env 第 {line_no} 行键名为空"));
            continue;
        }
        let mut raw_value = raw_value.trim();
        if raw_value.len() >= 2
            && ((raw_value.starts_with('"') && raw_value.ends_with('"'))
                || (raw_value.starts_with('\'') && raw_value.ends_with('\'')))
        {
            raw_value = &raw_value[1..raw_value.len() - 1];
        }
        // Strip inline comments for unquoted values.
        if !raw_value.starts_with('"') && !raw_value.starts_with('\'') {
            if let Some((before, _)) = raw_value.split_once(" #") {
                raw_value = before.trim();
            }
        }
        let key = normalize_env_key(&original_key);
        let kind = schema.get(&key).copied().unwrap_or(KeyKind::Text);
        let value = match kind {
            KeyKind::Boolean => match raw_value.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Value::Bool(true),
                "false" | "0" | "no" | "off" => Value::Bool(false),
                _ => {
                    issues.push(format!(
                        "env 键 {original_key} 需要布尔值，实际为 '{raw_value}'"
                    ));
                    Value::String(raw_value.to_owned())
                }
            },
            KeyKind::Number => raw_value
                .parse::<i64>()
                .map(|n| json!(n))
                .or_else(|_| raw_value.parse::<f64>().map(|n| json!(n)))
                .unwrap_or_else(|_| {
                    issues.push(format!(
                        "env 键 {original_key} 需要数字，实际为 '{raw_value}'"
                    ));
                    Value::String(raw_value.to_owned())
                }),
            KeyKind::Text => Value::String(raw_value.to_owned()),
        };
        entries.push(EnvEntry {
            key,
            original_key,
            value,
            raw: raw_value.to_owned(),
        });
    }
    (entries, issues)
}

fn find_env_file(dir: &Path) -> Option<PathBuf> {
    for candidate in [dir.join(".env"), dir.join("config").join(".env")] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn inspect_env(dir: &Path) -> Option<EnvInfo> {
    let path = find_env_file(dir)?;
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) => {
            return Some(EnvInfo {
                path,
                entries: Vec::new(),
                issues: vec![format!("env 读取文件失败：{error}")],
            });
        }
    };
    let (entries, issues) = parse_env_content(&content);
    Some(EnvInfo {
        path,
        entries,
        issues,
    })
}

fn open_readonly(path: &Path) -> std::result::Result<Connection, rusqlite::Error> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn list_tables(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    rows.collect()
}

fn inspect_database_candidate(path: &Path) -> DbCandidate {
    let mut issues = Vec::new();
    match open_readonly(path) {
        Ok(conn) => {
            let tables = match list_tables(&conn) {
                Ok(tables) => tables,
                Err(error) => {
                    issues.push(format!("database 读取表列表失败：{error}"));
                    Vec::new()
                }
            };
            match conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)) {
                Ok(result) if result == "ok" => {}
                Ok(result) => issues.push(format!("database 完整性检查失败：{result}")),
                Err(error) => issues.push(format!("database 完整性检查出错：{error}")),
            }
            let known_tables = tables
                .iter()
                .filter(|t| KNOWN_TABLES.contains(&t.as_str()))
                .cloned()
                .collect();
            DbCandidate {
                path: path.to_path_buf(),
                tables,
                known_tables,
                issues,
            }
        }
        Err(error) => DbCandidate {
            path: path.to_path_buf(),
            tables: Vec::new(),
            known_tables: Vec::new(),
            issues: vec![format!("database 以只读方式打开失败：{error}")],
        },
    }
}

fn inspect_databases(dir: &Path) -> Vec<DbCandidate> {
    let mut paths = Vec::new();
    for sub in [dir.to_path_buf(), dir.join("data")] {
        let Ok(read) = fs::read_dir(&sub) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            if name.ends_with(".tmp") || name.ends_with("-wal") || name.ends_with("-shm") {
                continue;
            }
            if name.ends_with(".db") || name.ends_with(".sqlite") || name.ends_with(".sqlite3") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
        .iter()
        .map(|path| inspect_database_candidate(path))
        .collect()
}

fn inspect_strategies(dir: &Path) -> Option<(PathBuf, Vec<StrategyFile>)> {
    for candidate in [
        dir.join("strategies"),
        dir.join("config").join("strategies"),
        dir.join("data").join("strategies"),
        dir.join("strategy_packs"),
    ] {
        if !candidate.is_dir() {
            continue;
        }
        let mut paths = Vec::new();
        collect_yaml_files(&candidate, &mut paths);
        paths.sort();
        let files = paths
            .into_iter()
            .map(|path| {
                let name = path
                    .strip_prefix(&candidate)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                match fs::read_to_string(&path) {
                    Ok(content) => match parse_strategy_yaml(&content) {
                        Ok((strategy_name, yaml)) => StrategyFile {
                            name,
                            strategy_name: Some(strategy_name),
                            yaml: Some(yaml),
                            valid: true,
                            error: None,
                        },
                        Err(error) => StrategyFile {
                            name,
                            strategy_name: None,
                            yaml: None,
                            valid: false,
                            error: Some(error),
                        },
                    },
                    Err(error) => StrategyFile {
                        name,
                        strategy_name: None,
                        yaml: None,
                        valid: false,
                        error: Some(error.to_string()),
                    },
                }
            })
            .collect();
        return Some((candidate, files));
    }
    None
}

fn collect_yaml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_yaml_files(&path, out);
            continue;
        }
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if ext == "yaml" || ext == "yml" {
            out.push(path);
        }
    }
}

fn inspect_oauth(dir: &Path) -> Vec<OAuthFile> {
    let mut paths = Vec::new();
    for sub in [dir.to_path_buf(), dir.join("config"), dir.join("data")] {
        let Ok(read) = fs::read_dir(&sub) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            if name == ".env" || name.starts_with(".env.") {
                continue;
            }
            let ext = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            if !(ext == "json" || ext == "txt") {
                continue;
            }
            if name.contains("token") || name.contains("oauth") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .map(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            match fs::read_to_string(&path) {
                Ok(content) => {
                    let trimmed = content.trim();
                    if trimmed.is_empty() {
                        return OAuthFile {
                            path,
                            name,
                            parsed: None,
                            error: Some("token 文件为空".into()),
                        };
                    }
                    match serde_json::from_str::<Value>(trimmed) {
                        Ok(value) => OAuthFile {
                            path,
                            name,
                            parsed: Some(value),
                            error: None,
                        },
                        Err(error) => {
                            let ext = path
                                .extension()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_ascii_lowercase();
                            if ext == "txt" {
                                OAuthFile {
                                    path,
                                    name,
                                    parsed: Some(Value::String(trimmed.to_owned())),
                                    error: None,
                                }
                            } else {
                                OAuthFile {
                                    path,
                                    name,
                                    parsed: None,
                                    error: Some(error.to_string()),
                                }
                            }
                        }
                    }
                }
                Err(error) => OAuthFile {
                    path,
                    name,
                    parsed: None,
                    error: Some(error.to_string()),
                },
            }
        })
        .collect()
}

fn inspect(dir: &Path) -> Inspection {
    let env = inspect_env(dir);
    let database_candidates = inspect_databases(dir);
    let database = database_candidates
        .iter()
        .find(|candidate| !candidate.known_tables.is_empty())
        .or_else(|| database_candidates.first())
        .cloned();
    let strategies = inspect_strategies(dir);
    let oauth = inspect_oauth(dir);
    Inspection {
        dir: dir.to_path_buf(),
        env,
        database,
        database_candidates,
        strategies,
        oauth,
    }
}

fn require_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        return Err(ImportError::PathNotFound(path.to_path_buf()));
    }
    if !path.is_dir() {
        return Err(ImportError::InvalidPath(path.to_path_buf()));
    }
    Ok(())
}

/// Read-only scan of a legacy data directory. A missing directory is reported
/// as `exists: false` with all items `found: false`.
pub fn scan(path: &Path) -> Result<ScanResult> {
    if path.exists() && !path.is_dir() {
        return Err(ImportError::InvalidPath(path.to_path_buf()));
    }
    let source_path = path.to_string_lossy().into_owned();
    if !path.exists() {
        let items = ALL_KINDS
            .iter()
            .map(|kind| ScanItem {
                kind: (*kind).to_owned(),
                path: path.to_string_lossy().into_owned(),
                found: false,
                summary: "源目录不存在".into(),
                details: vec![format!("looked in {}", path.display())],
            })
            .collect();
        return Ok(ScanResult {
            source_path,
            exists: false,
            items,
        });
    }
    let inspection = inspect(path);
    let schema = known_keys();
    let items = ALL_KINDS
        .iter()
        .map(|kind| match *kind {
            KIND_ENV => {
                if let Some(env) = &inspection.env {
                    let recognized = env
                        .entries
                        .iter()
                        .filter(|entry| schema.contains_key(&entry.key))
                        .count();
                    let mut details: Vec<String> = env
                        .entries
                        .iter()
                        .map(|entry| {
                            if is_secret_key(&entry.key) || is_secret_key(&entry.original_key) {
                                format!("{}=***", entry.original_key)
                            } else {
                                format!("{}={}", entry.original_key, entry.raw)
                            }
                        })
                        .collect();
                    details.extend(env.issues.iter().map(|issue| format!("问题：{issue}")));
                    ScanItem {
                        kind: KIND_ENV.to_owned(),
                        path: env.path.to_string_lossy().into_owned(),
                        found: true,
                        summary: format!(
                            "{} keys ({} recognized)",
                            env.entries.len(),
                            recognized
                        ),
                        details,
                    }
                } else {
                    ScanItem {
                        kind: KIND_ENV.to_owned(),
                        path: path.join(".env").to_string_lossy().into_owned(),
                        found: false,
                        summary: "未找到".into(),
                        details: vec![format!(
                            "looked in {} and {}",
                            path.join(".env").display(),
                            path.join("config").join(".env").display()
                        )],
                    }
                }
            }
            KIND_DATABASE => {
                if let Some(db) = &inspection.database {
                    let mut details: Vec<String> = db
                        .tables
                        .iter()
                        .map(|table| {
                            if db.known_tables.contains(table) {
                                format!("{table} (known)")
                            } else {
                                table.clone()
                            }
                        })
                        .collect();
                    details.extend(db.issues.iter().map(|issue| format!("问题：{issue}")));
                    for other in &inspection.database_candidates {
                        if other.path != db.path {
                            details.push(format!(
                                "other candidate: {} ({} tables)",
                                other.path.display(),
                                other.tables.len()
                            ));
                        }
                    }
                    ScanItem {
                        kind: KIND_DATABASE.to_owned(),
                        path: db.path.to_string_lossy().into_owned(),
                        found: true,
                        summary: format!(
                            "{} tables ({} known)",
                            db.tables.len(),
                            db.known_tables.len()
                        ),
                        details,
                    }
                } else {
                    ScanItem {
                        kind: KIND_DATABASE.to_owned(),
                        path: path.to_string_lossy().into_owned(),
                        found: false,
                        summary: "未找到".into(),
                        details: vec![format!("{} 下没有 *.db/*.sqlite 文件", path.display())],
                    }
                }
            }
            KIND_STRATEGIES => {
                if let Some((dir, files)) = &inspection.strategies {
                    let valid = files.iter().filter(|file| file.valid).count();
                    let details = files
                        .iter()
                        .map(|file| {
                            if file.valid {
                                file.name.clone()
                            } else {
                                format!(
                                    "{}（无效：{}）",
                                    file.name,
                                    file.error.as_deref().unwrap_or("解析失败")
                                )
                            }
                        })
                        .collect();
                    ScanItem {
                        kind: KIND_STRATEGIES.to_owned(),
                        path: dir.to_string_lossy().into_owned(),
                        found: !files.is_empty(),
                        summary: format!("{} YAML files ({} valid)", files.len(), valid),
                        details,
                    }
                } else {
                    ScanItem {
                        kind: KIND_STRATEGIES.to_owned(),
                        path: path.join("strategies").to_string_lossy().into_owned(),
                        found: false,
                        summary: "未找到".into(),
                        details: vec![format!("{} 下没有 strategies/ YAML 目录", path.display())],
                    }
                }
            }
            KIND_OAUTH => {
                let parsed = inspection
                    .oauth
                    .iter()
                    .filter(|file| file.parsed.is_some())
                    .count();
                if !inspection.oauth.is_empty() {
                    let details = inspection
                        .oauth
                        .iter()
                        .map(|file| match &file.error {
                            Some(error) => format!("{}（无效：{error}）", file.name),
                            None => {
                                let keys = match &file.parsed {
                                    Some(Value::Object(map)) => map.keys().cloned().collect::<Vec<_>>().join(", "),
                                    _ => "opaque token".into(),
                                };
                                format!("{}（字段：{keys}）", file.name)
                            }
                        })
                        .collect();
                    ScanItem {
                        kind: KIND_OAUTH.to_owned(),
                        path: inspection.oauth[0].path.to_string_lossy().into_owned(),
                        found: true,
                        summary: format!("{} token files ({} parsed)", inspection.oauth.len(), parsed),
                        details,
                    }
                } else {
                    ScanItem {
                        kind: KIND_OAUTH.to_owned(),
                        path: path.join("token.json").to_string_lossy().into_owned(),
                        found: false,
                        summary: "未找到".into(),
                        details: vec![format!("{} 下没有 token/oauth JSON 文件", path.display())],
                    }
                }
            }
            _ => unreachable!(),
        })
        .collect();
    Ok(ScanResult {
        source_path,
        exists: true,
        items,
    })
}

fn collect_issues(inspection: &Inspection, kinds: &[String]) -> (Vec<String>, Vec<String>) {
    let schema = known_keys();
    let mut blocking = Vec::new();
    let mut warnings = Vec::new();
    let mut any_found = false;

    for kind in kinds {
        match kind.as_str() {
            KIND_ENV => match &inspection.env {
                Some(env) => {
                    any_found = true;
                    blocking.extend(env.issues.iter().cloned());
                    for entry in &env.entries {
                        match schema.get(&entry.key) {
                            None => warnings.push(format!(
                                "警告：env 未识别的键 {} 将按字符串导入",
                                entry.original_key
                            )),
                            Some(KeyKind::Boolean) | Some(KeyKind::Number) => {
                                if !(entry.value.is_boolean() || entry.value.is_number()) {
                                    blocking.push(format!(
                                        "env 键 {} 的值 '{}' 无效",
                                        entry.original_key, entry.raw
                                    ));
                                }
                            }
                            Some(KeyKind::Text) => {}
                        }
                    }
                }
                None => warnings.push(format!(
                    "警告：{} 下未找到 .env",
                    inspection.dir.display()
                )),
            },
            KIND_DATABASE => match &inspection.database {
                Some(db) => {
                    any_found = true;
                    blocking.extend(db.issues.iter().cloned());
                    if db.known_tables.is_empty() {
                        blocking.push(format!(
                            "database {} 没有已知表",
                            db.path.display()
                        ));
                    }
                }
                None => warnings.push(format!(
                    "警告：{} 下未找到 SQLite 数据库",
                    inspection.dir.display()
                )),
            },
            KIND_STRATEGIES => match &inspection.strategies {
                Some((_, files)) if !files.is_empty() => {
                    any_found = true;
                    for file in files {
                        if !file.valid {
                            warnings.push(format!(
                                "警告：策略文件 {} 无效，导入时将跳过：{}",
                                file.name,
                                file.error.as_deref().unwrap_or("解析失败")
                            ));
                        }
                    }
                }
                _ => warnings.push(format!(
                    "警告：{} 下未找到策略 YAML",
                    inspection.dir.display()
                )),
            },
            KIND_OAUTH => {
                if inspection.oauth.is_empty() {
                    warnings.push(format!(
                        "警告：{} 下未找到 token 文件",
                        inspection.dir.display()
                    ));
                } else {
                    any_found = true;
                    for file in &inspection.oauth {
                        if file.parsed.is_none() {
                            blocking.push(format!(
                                "oauth {} 不是有效的 JSON：{}",
                                file.name,
                                file.error.as_deref().unwrap_or("解析失败")
                            ));
                        }
                    }
                }
            }
            other => blocking.push(format!("未知的导入类型：{other}")),
        }
    }

    if !any_found {
        blocking.push(format!(
            "{} 下没有可导入的旧数据",
            inspection.dir.display()
        ));
    }
    (blocking, warnings)
}

fn will_import(inspection: &Inspection) -> WillImport {
    let env_keys: Vec<String> = inspection
        .env
        .as_ref()
        .map(|env| env.entries.iter().map(|entry| entry.key.clone()).collect())
        .unwrap_or_default();
    let database_tables = inspection
        .database
        .as_ref()
        .map(|db| db.known_tables.clone())
        .unwrap_or_default();
    let strategies: Vec<String> = inspection
        .strategies
        .as_ref()
        .map(|(_, files)| {
            files
                .iter()
                .filter(|file| file.valid)
                .map(|file| file.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let oauth: Vec<String> = inspection
        .oauth
        .iter()
        .filter(|file| file.parsed.is_some())
        .map(|file| file.name.clone())
        .collect();
    WillImport {
        env_keys: env_keys.len(),
        database_tables: database_tables.len(),
        strategies: strategies.len(),
        oauth: oauth.len(),
        database_path: inspection
            .database
            .as_ref()
            .map(|db| db.path.to_string_lossy().into_owned()),
        details: WillImportDetails {
            env_keys,
            database_tables,
            strategies,
            oauth,
        },
    }
}

/// Validates what would be imported without writing anything.
pub fn validate(path: &Path, kinds: Option<&[String]>) -> Result<ValidateResult> {
    require_dir(path)?;
    let kinds = resolve_kinds(kinds)?;
    let inspection = inspect(path);
    let (blocking, warnings) = collect_issues(&inspection, &kinds);
    let mut issues = blocking.clone();
    issues.extend(warnings);
    Ok(ValidateResult {
        valid: blocking.is_empty(),
        issues,
        will_import: will_import(&inspection),
    })
}

fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", quote_ident(table)))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    rows.collect()
}

fn merge_database(source_path: &Path, target: &Database) -> Result<BTreeMap<String, usize>> {
    let source = open_readonly(source_path)?;
    let source_tables = list_tables(&source)?;
    let mut conn = target.connection()?;
    let tx = conn.transaction()?;
    let mut counts = BTreeMap::new();
    for table in source_tables {
        if table.starts_with("sqlite_") || INTERNAL_TABLES.contains(&table.as_str()) {
            continue;
        }
        let dst_cols = table_columns(&tx, &table)?;
        if dst_cols.is_empty() {
            continue;
        }
        let dst_set: BTreeSet<&str> = dst_cols.iter().map(String::as_str).collect();
        let src_cols = table_columns(&source, &table)?;
        let cols: Vec<String> = src_cols
            .into_iter()
            .filter(|col| dst_set.contains(col.as_str()))
            .collect();
        if cols.is_empty() {
            continue;
        }
        let quoted_cols = cols
            .iter()
            .map(|col| quote_ident(col))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = vec!["?"; cols.len()].join(", ");
        let select_sql = format!(
            "SELECT {quoted_cols} FROM {}",
            quote_ident(&table)
        );
        let insert_sql = format!(
            "INSERT OR IGNORE INTO {} ({quoted_cols}) VALUES ({placeholders})",
            quote_ident(&table)
        );
        let mut select = source.prepare(&select_sql)?;
        let mut insert = tx.prepare(&insert_sql)?;
        let mut rows = select.query([])?;
        let mut inserted = 0usize;
        while let Some(row) = rows.next()? {
            let mut values = Vec::with_capacity(cols.len());
            for index in 0..cols.len() {
                values.push(row.get::<_, rusqlite::types::Value>(index)?);
            }
            inserted += insert.execute(rusqlite::params_from_iter(values))?;
        }
        counts.insert(table, inserted);
    }
    tx.commit()?;
    Ok(counts)
}

fn backup_current(db: &Database, config: &BTreeMap<String, Value>) -> Result<PathBuf> {
    let stamp = Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string();
    let base = if db.path() == Path::new(":memory:") {
        std::env::temp_dir().join("dsa-legacy-import-backups")
    } else {
        db.path()
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("backups")
    };
    let mut dir = base.join(format!("legacy-import-{stamp}"));
    let mut suffix = 1u32;
    while dir.exists() {
        dir = base.join(format!("legacy-import-{stamp}-{suffix}"));
        suffix += 1;
    }
    fs::create_dir_all(&dir)?;
    db.backup_to(dir.join("database.sqlite"))?;
    let raw = serde_json::to_string_pretty(config)?;
    fs::write(dir.join("system_config.json"), raw)?;
    Ok(dir)
}

/// Applies the selected legacy kinds. Requires `confirm = true`, validates the
/// source first, backs up the current database and system config, then imports.
pub fn apply(
    db: &Database,
    path: &Path,
    kinds: Option<&[String]>,
    confirm: bool,
) -> Result<ApplyResult> {
    if !confirm {
        return Err(ImportError::ConfirmRequired);
    }
    require_dir(path)?;
    let kinds = resolve_kinds(kinds)?;
    let inspection = inspect(path);
    let (blocking, warnings) = collect_issues(&inspection, &kinds);
    if !blocking.is_empty() {
        let mut issues = blocking;
        issues.extend(warnings);
        return Err(ImportError::Validation(issues));
    }

    let mut config = load_system_config(db);
    let backup = backup_current(db, &config)?;
    let mut imported = Imported::default();
    let mut skipped = Vec::new();

    for kind in &kinds {
        match kind.as_str() {
            KIND_ENV => match &inspection.env {
                Some(env) => {
                    let mut keys = Vec::new();
                    for entry in &env.entries {
                        config.insert(entry.key.clone(), entry.value.clone());
                        keys.push(entry.key.clone());
                    }
                    imported.env_keys = keys;
                }
                None => skipped.push(format!(
                    "env：{} 下未找到 .env",
                    path.display()
                )),
            },
            KIND_DATABASE => match &inspection.database {
                Some(db_info) => {
                    let counts = merge_database(&db_info.path, db)?;
                    let rows_total = counts.values().sum();
                    imported.database = Some(DatabaseImport {
                        path: db_info.path.to_string_lossy().into_owned(),
                        tables: counts,
                        rows_total,
                    });
                }
                None => skipped.push(format!(
                    "database：{} 下未找到 SQLite 数据库",
                    path.display()
                )),
            },
            KIND_STRATEGIES => match &inspection.strategies {
                Some((_, files)) if !files.is_empty() => {
                    let now = Utc::now().to_rfc3339();
                    let conn = db.connection()?;
                    for file in files {
                        if !file.valid {
                            skipped.push(format!(
                                "策略文件 {} 无效，已跳过：{}",
                                file.name,
                                file.error.as_deref().unwrap_or("解析失败")
                            ));
                            continue;
                        }
                        let Some(name) = file.strategy_name.as_deref() else {
                            skipped.push(format!("策略文件 {} 缺少名称，已跳过", file.name));
                            continue;
                        };
                        let Some(yaml) = file.yaml.as_deref() else {
                            skipped.push(format!("策略文件 {} 缺少内容，已跳过", file.name));
                            continue;
                        };
                        let exists: Option<String> = conn
                            .query_row(
                                "SELECT name FROM agent_custom_strategies WHERE name = ?1",
                                [name],
                                |row| row.get(0),
                            )
                            .optional()?;
                        if exists.is_some() {
                            skipped.push(format!("策略 {name} 已存在，未覆盖"));
                            continue;
                        }
                        conn.execute(
                            "INSERT INTO agent_custom_strategies(name, yaml, created_at) VALUES (?1, ?2, ?3)",
                            rusqlite::params![name, yaml, now],
                        )?;
                        imported.strategies.push(name.to_owned());
                    }
                }
                _ => skipped.push(format!(
                    "{} 下未找到策略 YAML",
                    path.display()
                )),
            },
            KIND_OAUTH => {
                let parsed: Vec<&OAuthFile> = inspection
                    .oauth
                    .iter()
                    .filter(|file| file.parsed.is_some())
                    .collect();
                if parsed.is_empty() {
                    skipped.push(format!(
                        "oauth：{} 下未找到 token 文件",
                        path.display()
                    ));
                } else {
                    let mut tokens = serde_json::Map::new();
                    let mut names = Vec::new();
                    for file in parsed {
                        tokens.insert(
                            file.name.clone(),
                            file.parsed.clone().unwrap_or(Value::Null),
                        );
                        names.push(file.name.clone());
                    }
                    config.insert(OAUTH_CONFIG_KEY.to_owned(), Value::Object(tokens));
                    imported.oauth_tokens = names;
                }
            }
            _ => unreachable!(),
        }
    }

    // Persist config once (covers env keys and OAuth tokens).
    let env_changed = !imported.env_keys.is_empty();
    let oauth_changed = !imported.oauth_tokens.is_empty();
    if env_changed || oauth_changed {
        save_system_config(db, &config)?;
    }

    Ok(ApplyResult {
        imported,
        skipped,
        backup_path: backup.to_string_lossy().into_owned(),
    })
}

/// Compiled-in plugin descriptor for the legacy import kernel.
#[derive(Debug, Clone)]
pub struct ImportCore {
    manifest: PluginManifest,
}

impl Default for ImportCore {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportCore {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builder("import-core")
                .name("Import Core")
                .description("Legacy .env/SQLite/strategy/OAuth import wizard backend")
                .provides("import.legacy")
                .capability("storage.sqlite:legacy_import")
                .build(),
        }
    }
}

#[async_trait]
impl Plugin for ImportCore {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join(".env"),
            "# legacy env\nexport DSA_LLM_API_KEY=\"sk-legacy\"\nDSA_LOG_LEVEL=debug\nDSA_SCHEDULER_ENABLED=true\nDSA_SCHEDULER_INTERVAL_MINUTES=15\nCUSTOM_FEATURE=on\n",
        )
        .unwrap();
        let conn = Connection::open(root.join("stock_analysis.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE analysis_history (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, name TEXT, created_at TEXT);\n\
             INSERT INTO analysis_history (code, name, created_at) VALUES ('600519', '贵州茅台', '2026-01-02T00:00:00Z'), ('000001', '平安银行', '2026-01-03T00:00:00Z');\n\
             CREATE TABLE stock_daily (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, date TEXT NOT NULL, close REAL);\n\
             INSERT INTO stock_daily (code, date, close) VALUES ('600519', '2026-01-02', 1500.0);",
        )
        .unwrap();
        fs::create_dir_all(root.join("strategies")).unwrap();
        fs::write(
            root.join("strategies").join("momentum.yaml"),
            "name: momentum\ndisplay_name: Momentum\ndescription: 动量策略\nanalysis_prompt: 结合均线交叉分析\n",
        )
        .unwrap();
        fs::write(
            root.join("strategies").join("broken.yaml"),
            "id: broken\nrules: [unclosed\n",
        )
        .unwrap();
        fs::write(
            root.join("token.json"),
            r#"{"access_token":"abc","refresh_token":"def"}"#,
        )
        .unwrap();
        dir
    }

    fn current_db(path: &Path) -> Database {
        let db = Database::open(path).unwrap();
        db.migrate().unwrap();
        db
    }

    #[test]
    fn manifest_declares_import_legacy() {
        let plugin = ImportCore::new();
        assert_eq!(plugin.manifest().id, "import-core");
        assert!(plugin.manifest().provides.contains(&"import.legacy".into()));
    }

    #[test]
    fn scan_detects_all_four_kinds_read_only() {
        let fixture = fixture();
        let result = scan(fixture.path()).unwrap();
        assert!(result.exists);
        let kinds: Vec<&str> = result.items.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(kinds, ALL_KINDS);
        for item in &result.items {
            assert!(item.found, "{} not found: {}", item.kind, item.summary);
        }
        let env = &result.items[0];
        assert_eq!(env.summary, "5 keys (4 recognized)");
        assert!(env.details.iter().any(|d| d == "DSA_LLM_API_KEY=***"));
        assert!(env.details.iter().all(|d| !d.contains("sk-legacy")));
        let db_item = &result.items[1];
        assert!(db_item.summary.contains("2 tables (2 known)"), "{}", db_item.summary);
        let strategies = &result.items[2];
        assert!(strategies.summary.contains("2 YAML files (1 valid)"), "{}", strategies.summary);
        let oauth = &result.items[3];
        assert!(oauth.summary.contains("1 token files (1 parsed)"), "{}", oauth.summary);
    }

    #[test]
    fn scan_missing_dir_reports_exists_false() {
        let result = scan(Path::new("/definitely/not/here/legacy")).unwrap();
        assert!(!result.exists);
        assert_eq!(result.items.len(), 4);
        assert!(result.items.iter().all(|item| !item.found));
    }

    #[test]
    fn validate_reports_issues_and_counts_without_writing() {
        let fixture = fixture();
        let before: Vec<_> = ["stock_analysis.db", ".env", "token.json"]
            .iter()
            .map(|name| fs::read(fixture.path().join(name)).unwrap())
            .collect();
        let result = validate(fixture.path(), None).unwrap();
        assert!(result.valid, "{:?}", result.issues);
        assert!(result
            .issues
            .iter()
            .any(|issue| issue.contains("broken.yaml") && issue.contains("无效")));
        assert!(result
            .issues
            .iter()
            .any(|issue| issue.contains("CUSTOM_FEATURE") && issue.contains("未识别")));
        assert_eq!(result.will_import.env_keys, 5);
        assert_eq!(result.will_import.database_tables, 2);
        assert_eq!(result.will_import.strategies, 1);
        assert_eq!(result.will_import.oauth, 1);
        assert_eq!(
            result.will_import.details.env_keys,
            vec![
                "llm_api_key",
                "log_level",
                "scheduler_enabled",
                "scheduler_interval_minutes",
                "custom_feature"
            ]
        );
        let after: Vec<_> = ["stock_analysis.db", ".env", "token.json"]
            .iter()
            .map(|name| fs::read(fixture.path().join(name)).unwrap())
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn validate_valid_when_fixture_has_no_broken_files() {
        let fixture = fixture();
        fs::remove_file(fixture.path().join("strategies").join("broken.yaml")).unwrap();
        let result = validate(fixture.path(), None).unwrap();
        assert!(result.valid, "{:?}", result.issues);
        assert_eq!(result.will_import.strategies, 1);
    }

    #[test]
    fn validate_missing_path_is_not_found() {
        let err = validate(Path::new("/no/such/legacy/dir"), None).unwrap_err();
        assert!(matches!(err, ImportError::PathNotFound(_)));
    }

    #[test]
    fn validate_rejects_unknown_kind() {
        let fixture = fixture();
        let err = validate(fixture.path(), Some(&["bogus".to_string()])).unwrap_err();
        assert!(matches!(err, ImportError::InvalidKind(_)));
    }

    fn current_db_in_temp() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = current_db(&dir.path().join("current.db"));
        (dir, db)
    }

    #[test]
    fn apply_requires_confirm() {
        let fixture = fixture();
        let (_db_dir, db) = current_db_in_temp();
        let err = apply(&db, fixture.path(), None, false).unwrap_err();
        assert!(matches!(err, ImportError::ConfirmRequired));
        assert!(load_system_config(&db).is_empty());
    }

    #[test]
    fn apply_imports_env_db_oauth_skips_strategies_and_backs_up() {
        let fixture = fixture();
        fs::remove_file(fixture.path().join("strategies").join("broken.yaml")).unwrap();
        let (_db_dir, db) = current_db_in_temp();

        // Snapshot legacy source bytes to prove read-only behavior.
        let source_files = [
            fixture.path().join(".env"),
            fixture.path().join("stock_analysis.db"),
            fixture.path().join("token.json"),
            fixture.path().join("strategies").join("momentum.yaml"),
        ];
        let before: Vec<_> = source_files.iter().map(|p| fs::read(p).unwrap()).collect();

        let result = apply(&db, fixture.path(), None, true).unwrap();
        assert_eq!(
            result.imported.env_keys,
            vec![
                "llm_api_key",
                "log_level",
                "scheduler_enabled",
                "scheduler_interval_minutes",
                "custom_feature"
            ]
        );
        let config = load_system_config(&db);
        assert_eq!(config["llm_api_key"], json!("sk-legacy"));
        assert_eq!(config["log_level"], json!("debug"));
        assert_eq!(config["scheduler_enabled"], json!(true));
        assert_eq!(config["scheduler_interval_minutes"], json!(15));
        assert_eq!(config["custom_feature"], json!("on"));
        assert_eq!(
            config[OAUTH_CONFIG_KEY]["token.json"]["access_token"],
            json!("abc")
        );

        let db_import = result.imported.database.as_ref().unwrap();
        assert_eq!(db_import.rows_total, 3);
        assert_eq!(db_import.tables["analysis_history"], 2);
        assert_eq!(db_import.tables["stock_daily"], 1);
        let count: i64 = {
            let conn = db.connection().unwrap();
            conn.query_row("SELECT COUNT(*) FROM analysis_history", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(count, 2);

        assert!(result.skipped.is_empty(), "{:?}", result.skipped);
        assert_eq!(result.imported.strategies, vec!["momentum".to_string()]);
        let stored_yaml: String = {
            let conn = db.connection().unwrap();
            conn.query_row(
                "SELECT yaml FROM agent_custom_strategies WHERE name = 'momentum'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(stored_yaml.contains("description: 动量策略"));

        let backup = PathBuf::from(&result.backup_path);
        assert!(backup.join("database.sqlite").is_file());
        assert!(backup.join("system_config.json").is_file());
        let backed_up = fs::read_to_string(backup.join("system_config.json")).unwrap();
        assert!(!backed_up.contains("sk-legacy"));

        // Legacy source untouched.
        let after: Vec<_> = source_files.iter().map(|p| fs::read(p).unwrap()).collect();
        assert_eq!(before, after);

        // Re-apply is idempotent for DB rows, config and custom strategies.
        let again = apply(&db, fixture.path(), None, true).unwrap();
        assert_eq!(again.imported.database.unwrap().rows_total, 0);
        assert!(again.imported.strategies.is_empty());
        assert!(again
            .skipped
            .iter()
            .any(|item| item.contains("momentum") && item.contains("已存在")));
        let count: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM analysis_history", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn apply_imports_valid_strategies_and_skips_invalid_files() {
        let fixture = fixture();
        let (_db_dir, db) = current_db_in_temp();
        let result = apply(&db, fixture.path(), Some(&["strategies".to_string()]), true).unwrap();
        assert_eq!(result.imported.strategies, vec!["momentum".to_string()]);
        assert_eq!(result.skipped.len(), 1);
        assert!(result.skipped[0].contains("broken.yaml"));
        assert!(result.skipped[0].contains("无效"));
        let count: i64 = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM agent_custom_strategies WHERE name = 'momentum'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn apply_selected_kinds_only() {
        let fixture = fixture();
        fs::remove_file(fixture.path().join("strategies").join("broken.yaml")).unwrap();
        let (_db_dir, db) = current_db_in_temp();
        let kinds = vec!["env".to_string()];
        let result = apply(&db, fixture.path(), Some(&kinds), true).unwrap();
        assert_eq!(result.imported.env_keys.len(), 5);
        assert!(result.imported.database.is_none());
        assert!(result.imported.oauth_tokens.is_empty());
        assert!(result.skipped.is_empty());
        let conn = db.connection().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM analysis_history", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn apply_rejects_invalid_source_without_backup() {
        let fixture = fixture();
        fs::write(
            fixture.path().join(".env"),
            "DSA_LOG_LEVEL=debug\nBROKEN_LINE\n",
        )
        .unwrap();
        let (db_dir, db) = current_db_in_temp();
        let err = apply(&db, fixture.path(), None, true).unwrap_err();
        assert!(matches!(err, ImportError::Validation(_)));
        assert!(!db_dir.path().join("backups").exists());
        assert!(load_system_config(&db).is_empty());
    }
}
