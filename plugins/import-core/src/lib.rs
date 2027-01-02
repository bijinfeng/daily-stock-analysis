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
use chrono::{DateTime, NaiveDateTime, Utc};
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

/// Foreign keys that are enforced by portfolio services but are not declared
/// in SQLite (or are declared only on some tables). They must be checked too:
/// a valid numeric ID is not evidence that it identifies the same parent.
const IMPLICIT_FOREIGN_KEYS: &[(&str, &str, &str, &str)] = &[
    ("portfolio_trades", "account_id", "portfolio_accounts", "id"),
    ("portfolio_cash_ledger", "account_id", "portfolio_accounts", "id"),
    ("portfolio_corporate_actions", "account_id", "portfolio_accounts", "id"),
    ("portfolio_positions", "account_id", "portfolio_accounts", "id"),
    ("portfolio_position_lots", "account_id", "portfolio_accounts", "id"),
    ("portfolio_position_lots", "source_trade_id", "portfolio_trades", "id"),
    ("portfolio_daily_snapshots", "account_id", "portfolio_accounts", "id"),
];

/// Fields that are lifecycle/bookkeeping metadata rather than identity. Every
/// other shared, non-primary-key column is compared when the same key already
/// exists in the target. Unknown tables use all shared non-PK columns.
fn is_non_identity_column(table: &str, column: &str) -> bool {
    matches!(
        (table, column),
        ("portfolio_accounts", "is_active" | "updated_at")
            | ("portfolio_trades", "note" | "created_at")
    )
}

type SqlValue = rusqlite::types::Value;
type SqlRow = BTreeMap<String, SqlValue>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct UniqueKey {
    columns: Vec<String>,
    /// Columns that must be non-NULL for a partial `WHERE col IS NOT NULL`
    /// unique index to apply to a row.
    required_not_null: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnAffinity {
    Integer,
    Real,
    Text,
    Numeric,
    Blob,
}

#[derive(Debug, Clone)]
struct TargetTableMeta {
    columns: Vec<String>,
    primary_key: Vec<String>,
    unique_keys: Vec<UniqueKey>,
    /// Effective value of each target column when a legacy source omits it.
    defaults: BTreeMap<String, SqlValue>,
    /// Target column affinities, used to compare source values with what
    /// SQLite will store after inserting into the target schema.
    affinities: BTreeMap<String, ColumnAffinity>,
}

#[derive(Debug, Clone)]
struct ForeignKey {
    columns: Vec<String>,
    parent_table: String,
    parent_columns: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Insert,
    SameRowDuplicate,
    NaturalDuplicate,
    Conflict,
}

#[derive(Debug, Clone)]
struct PlannedRow {
    /// Shared source/target columns only; these are the columns inserted.
    values: SqlRow,
    /// Target-shaped row: shared columns normalized to target affinity plus
    /// target defaults for omitted columns. Used for identity/key comparison.
    effective_values: SqlRow,
    pk_values: Option<Vec<SqlValue>>,
    action: RowAction,
}

#[derive(Debug, Clone)]
struct TablePlan {
    table: String,
    columns: Vec<String>,
    meta: TargetTableMeta,
    identity_columns: Vec<String>,
    rows: Vec<PlannedRow>,
}

#[derive(Debug, Clone)]
struct MergePlan {
    tables: Vec<TablePlan>,
    /// Stable topological order of insert rows as (table index, row index).
    insert_order: Vec<(usize, usize)>,
}

/// Why a source row cannot be merged without risking a wrong identity link.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityConflictKind {
    /// The source and target rows share a primary key but not their identity.
    SamePrimaryKeyDifferentIdentity,
    /// A unique key resolves to a target row with a different identity.
    SameUniqueKeyDifferentIdentity,
    /// A child row references a parent whose identity differs in the target.
    ReferenceIdentityMismatch,
    /// A child row references a source parent that cannot be proven to map to
    /// the target record with the same key (no implicit ID remapping).
    UnresolvedReference,
    /// A write hit an unexpected uniqueness conflict after preflight.
    UnexpectedConstraintConflict,
}

/// A machine-readable identity conflict returned by legacy database import.
///
/// `key` identifies the source row (primary key, or the colliding unique key);
/// `fields` lists identity fields that differ from the target row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IdentityConflict {
    pub table: String,
    pub key: BTreeMap<String, Value>,
    pub kind: IdentityConflictKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referenced_table: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referenced_key: Option<BTreeMap<String, Value>>,
}

impl IdentityConflict {
    /// Human-readable summary used by the error message and API response.
    pub fn summary(&self) -> String {
        let key = format_key(self.key.iter().map(|(k, v)| (k.as_str(), v)));
        let fields = if self.fields.is_empty() {
            String::new()
        } else {
            format!("；不同字段：{}", self.fields.join(", "))
        };
        match self.kind {
            IdentityConflictKind::SamePrimaryKeyDifferentIdentity => format!(
                "{}[{key}] 与目标同 ID 记录身份不同{fields}",
                self.table
            ),
            IdentityConflictKind::SameUniqueKeyDifferentIdentity => format!(
                "{}[{key}] 与目标唯一键记录身份不同{fields}",
                self.table
            ),
            IdentityConflictKind::ReferenceIdentityMismatch => {
                let reference = self.referenced_table.as_deref().unwrap_or("未知表");
                let referenced_key = self
                    .referenced_key
                    .as_ref()
                    .map(|map| format_key(map.iter().map(|(k, v)| (k.as_str(), v))))
                    .unwrap_or_default();
                format!(
                    "{}[{key}] 的引用指向身份不同的 {reference}[{referenced_key}]{fields}",
                    self.table
                )
            }
            IdentityConflictKind::UnresolvedReference => {
                let reference = self.referenced_table.as_deref().unwrap_or("未知表");
                format!(
                    "{}[{key}] 引用 {reference} 的记录无法确认同身份，拒绝隐式重映射",
                    self.table
                )
            }
            IdentityConflictKind::UnexpectedConstraintConflict => format!(
                "{}[{key}] 写入时仍有未预检到的唯一约束冲突",
                self.table
            ),
        }
    }
}

fn format_key<'a>(parts: impl Iterator<Item = (&'a str, &'a Value)>) -> String {
    parts
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn format_identity_conflicts(conflicts: &[IdentityConflict]) -> String {
    conflicts
        .iter()
        .map(IdentityConflict::summary)
        .collect::<Vec<_>>()
        .join("；")
}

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
    #[error("旧数据导入存在身份冲突，已拒绝且未写入：{}", format_identity_conflicts(.0))]
    IdentityConflict(Vec<IdentityConflict>),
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

fn sql_value_to_json(value: &SqlValue) -> Value {
    match value {
        SqlValue::Null => Value::Null,
        SqlValue::Integer(number) => json!(number),
        SqlValue::Real(number) => serde_json::Number::from_f64(*number)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        SqlValue::Text(text) => json!(text),
        SqlValue::Blob(bytes) => json!(format!("<blob:{}bytes>", bytes.len())),
    }
}

fn row_key_map(columns: &[String], values: &[SqlValue]) -> BTreeMap<String, Value> {
    columns
        .iter()
        .cloned()
        .zip(values.iter().map(sql_value_to_json))
        .collect()
}

fn row_key_values(columns: &[String], row: &SqlRow) -> Option<Vec<SqlValue>> {
    if columns.is_empty() {
        return None;
    }
    let mut values = Vec::with_capacity(columns.len());
    for column in columns {
        let value = row.get(column)?.clone();
        if matches!(value, SqlValue::Null) {
            return None;
        }
        values.push(value);
    }
    Some(values)
}

fn planned_row_key(meta: &TargetTableMeta, row: &PlannedRow) -> BTreeMap<String, Value> {
    row.pk_values
        .as_ref()
        .map(|values| row_key_map(&meta.primary_key, values))
        .unwrap_or_default()
}

fn read_sql_row(row: &rusqlite::Row<'_>, columns: &[String]) -> rusqlite::Result<SqlRow> {
    let mut values = BTreeMap::new();
    for (index, column) in columns.iter().enumerate() {
        values.insert(column.clone(), row.get::<_, SqlValue>(index)?);
    }
    Ok(values)
}

fn find_target_row(
    conn: &Connection,
    table: &str,
    match_columns: &[String],
    match_values: &[SqlValue],
    select_columns: &[String],
) -> rusqlite::Result<Option<SqlRow>> {
    if match_columns.is_empty() || match_columns.len() != match_values.len() {
        return Ok(None);
    }
    let select = select_columns
        .iter()
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    let predicates = match_columns
        .iter()
        .enumerate()
        .map(|(index, column)| format!("{} = ?{}", quote_ident(column), index + 1))
        .collect::<Vec<_>>()
        .join(" AND ");
    let sql = format!(
        "SELECT {select} FROM {} WHERE {predicates} LIMIT 1",
        quote_ident(table)
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(match_values.iter()))?;
    match rows.next()? {
        Some(row) => Ok(Some(read_sql_row(row, select_columns)?)),
        None => Ok(None),
    }
}

fn load_source_rows(
    conn: &Connection,
    table: &str,
    columns: &[String],
) -> rusqlite::Result<Vec<SqlRow>> {
    let select = columns
        .iter()
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT {select} FROM {}", quote_ident(table));
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(read_sql_row(row, columns)?);
    }
    Ok(out)
}

fn table_primary_key(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let sql = format!("PRAGMA table_info({})", quote_ident(table));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(5)?, row.get::<_, String>(1)?))
    })?;
    let mut key_columns = rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|(order, _)| *order > 0)
        .collect::<Vec<_>>();
    key_columns.sort_by_key(|(order, _)| *order);
    Ok(key_columns.into_iter().map(|(_, name)| name).collect())
}

fn column_affinity(declared_type: &str) -> ColumnAffinity {
    let upper = declared_type.to_ascii_uppercase();
    if upper.contains("INT") {
        ColumnAffinity::Integer
    } else if upper.contains("CHAR") || upper.contains("CLOB") || upper.contains("TEXT") {
        ColumnAffinity::Text
    } else if upper.is_empty() || upper.contains("BLOB") {
        ColumnAffinity::Blob
    } else if upper.contains("REAL") || upper.contains("FLOA") || upper.contains("DOUB") {
        ColumnAffinity::Real
    } else {
        ColumnAffinity::Numeric
    }
}

fn numeric_affinity_value(value: SqlValue, prefer_real: bool) -> SqlValue {
    match value {
        SqlValue::Integer(number) if prefer_real => SqlValue::Real(number as f64),
        SqlValue::Real(number) if !prefer_real => {
            if number.is_finite()
                && number.fract() == 0.0
                && number >= i64::MIN as f64
                && number <= i64::MAX as f64
            {
                SqlValue::Integer(number as i64)
            } else {
                SqlValue::Real(number)
            }
        }
        SqlValue::Text(text) => {
            let trimmed = text.trim();
            if let Ok(number) = trimmed.parse::<i64>() {
                if prefer_real {
                    SqlValue::Real(number as f64)
                } else {
                    SqlValue::Integer(number)
                }
            } else if let Ok(number) = trimmed.parse::<f64>() {
                if number.is_finite() {
                    numeric_affinity_value(SqlValue::Real(number), prefer_real)
                } else {
                    SqlValue::Text(text)
                }
            } else {
                SqlValue::Text(text)
            }
        }
        other => other,
    }
}

fn apply_column_affinity(
    conn: &Connection,
    value: SqlValue,
    affinity: ColumnAffinity,
) -> rusqlite::Result<SqlValue> {
    Ok(match affinity {
        ColumnAffinity::Integer | ColumnAffinity::Numeric => {
            numeric_affinity_value(value, false)
        }
        ColumnAffinity::Real => numeric_affinity_value(value, true),
        ColumnAffinity::Text => match value {
            SqlValue::Integer(number) => SqlValue::Text(number.to_string()),
            // Use the same SQLite conversion as insertion into the TEXT column,
            // including scientific notation and SQLite's precision rules.
            SqlValue::Real(number) => {
                conn.query_row("SELECT CAST(?1 AS TEXT)", [number], |row| row.get(0))?
            }
            other => other,
        },
        ColumnAffinity::Blob => value,
    })
}

/// Recognizes the simple `WHERE col IS NOT NULL` predicates used by partial
/// unique indexes such as `ix_portfolio_cash_source_uid`. Unsupported partial
/// predicates are skipped here and still fail closed on insert if unexpected.
fn partial_index_not_null_columns(
    conn: &Connection,
    table: &str,
    index: &str,
) -> rusqlite::Result<Option<Vec<String>>> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1 AND tbl_name = ?2",
            rusqlite::params![index, table],
            |row| row.get(0),
        )
        .optional()?;
    let Some(sql) = sql else {
        return Ok(None);
    };
    let lower = sql.to_ascii_lowercase();
    let Some(position) = lower.find(" where ") else {
        return Ok(None);
    };
    let predicate = sql[position + " where ".len()..].trim().trim_end_matches(';');
    let mut required = Vec::new();
    for clause in predicate.split(" AND ") {
        let tokens = clause
            .trim()
            .trim_matches(['(', ')'])
            .split_whitespace()
            .collect::<Vec<_>>();
        if tokens.len() != 4
            || !tokens[1].eq_ignore_ascii_case("IS")
            || !tokens[2].eq_ignore_ascii_case("NOT")
            || !tokens[3].trim_matches(['(', ')']).eq_ignore_ascii_case("NULL")
        {
            return Ok(None);
        }
        let column = tokens[0]
            .trim_matches(['"', '`', '[', ']', '(', ')']);
        if column.is_empty() {
            return Ok(None);
        }
        required.push(column.to_owned());
    }
    if required.is_empty() {
        Ok(None)
    } else {
        Ok(Some(required))
    }
}

fn load_target_table_meta(
    conn: &Connection,
    table: &str,
) -> rusqlite::Result<TargetTableMeta> {
    let primary_key = table_primary_key(conn, table)?;
    let mut columns = Vec::new();
    let mut column_defaults = Vec::new();
    let mut affinities = BTreeMap::new();
    {
        let sql = format!("PRAGMA table_info({})", quote_ident(table));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (name, declared_type, default_expression) = row?;
            let affinity = column_affinity(&declared_type);
            columns.push(name.clone());
            affinities.insert(name, affinity);
            column_defaults.push((column_defaults.len(), default_expression));
        }
    }
    let mut defaults = BTreeMap::new();
    for (index, default_expression) in column_defaults {
        let column = &columns[index];
        let raw = match default_expression {
            Some(expression) => conn.query_row(
                &format!("SELECT {expression}"),
                [],
                |row| row.get::<_, SqlValue>(0),
            )?,
            None => SqlValue::Null,
        };
        let affinity = affinities.get(column).copied().unwrap_or(ColumnAffinity::Blob);
        defaults.insert(column.clone(), apply_column_affinity(conn, raw, affinity)?);
    }
    let mut unique_keys = Vec::new();

    let indexes = {
        let sql = format!("PRAGMA index_list({})", quote_ident(table));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)? != 0,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (name, unique, origin, partial) in indexes {
        if !unique || origin == "pk" {
            continue;
        }
        let required_not_null = if partial {
            match partial_index_not_null_columns(conn, table, &name)? {
                Some(columns) => columns,
                None => continue,
            }
        } else {
            Vec::new()
        };
        let sql = format!("PRAGMA index_info({})", quote_ident(&name));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(2)?))
        })?;
        let mut indexed = Vec::new();
        let mut valid = true;
        for item in rows {
            let (sequence, column) = item?;
            match column {
                Some(column) => indexed.push((sequence, column)),
                None => {
                    valid = false;
                    break;
                }
            }
        }
        if !valid {
            continue;
        }
        indexed.sort_by_key(|(sequence, _)| *sequence);
        let indexed: Vec<String> = indexed.into_iter().map(|(_, column)| column).collect();
        if indexed.is_empty() {
            continue;
        }
        let key = UniqueKey {
            columns: indexed,
            required_not_null,
        };
        if !unique_keys.contains(&key) {
            unique_keys.push(key);
        }
    }
    Ok(TargetTableMeta {
        columns,
        primary_key,
        unique_keys,
        defaults,
        affinities,
    })
}

fn identity_columns(table: &str, target_columns: &[String], meta: &TargetTableMeta) -> Vec<String> {
    target_columns
        .iter()
        .filter(|column| {
            !meta.primary_key.contains(column) && !is_non_identity_column(table, column)
        })
        .cloned()
        .collect()
}

fn differing_identity_fields(
    identity_columns: &[String],
    source: &SqlRow,
    target: &SqlRow,
) -> Vec<String> {
    identity_columns
        .iter()
        .filter(|column| source.get(*column) != target.get(*column))
        .cloned()
        .collect()
}

fn effective_row(
    conn: &Connection,
    meta: &TargetTableMeta,
    source: &SqlRow,
) -> rusqlite::Result<SqlRow> {
    let mut effective = meta.defaults.clone();
    for (column, value) in source {
        let affinity = meta
            .affinities
            .get(column)
            .copied()
            .unwrap_or(ColumnAffinity::Blob);
        effective.insert(
            column.clone(),
            apply_column_affinity(conn, value.clone(), affinity)?,
        );
    }
    Ok(effective)
}

fn key_token(values: &[SqlValue]) -> String {
    format!("{values:?}")
}

fn push_unique_foreign_key(out: &mut Vec<ForeignKey>, foreign_key: ForeignKey) {
    if !out.iter().any(|existing| {
        existing.columns == foreign_key.columns
            && existing.parent_table == foreign_key.parent_table
            && existing.parent_columns == foreign_key.parent_columns
    }) {
        out.push(foreign_key);
    }
}

fn load_foreign_keys(
    conn: &Connection,
    table: &str,
    target_columns: &[String],
) -> rusqlite::Result<Vec<ForeignKey>> {
    let mut out = Vec::new();
    let grouped = {
        let sql = format!("PRAGMA foreign_key_list({})", quote_ident(table));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut grouped: BTreeMap<i64, Vec<(i64, String, String, Option<String>)>> =
            BTreeMap::new();
        for row in rows {
            let (id, sequence, parent_table, from, to) = row?;
            grouped
                .entry(id)
                .or_default()
                .push((sequence, parent_table, from, to));
        }
        grouped
    };
    for (_, mut items) in grouped {
        items.sort_by_key(|(sequence, _, _, _)| *sequence);
        let parent_table = items[0].1.clone();
        let columns: Vec<String> = items.iter().map(|(_, _, from, _)| from.clone()).collect();
        let parent_columns = if items.iter().all(|(_, _, _, to)| to.is_some()) {
            items
                .iter()
                .map(|(_, _, _, to)| to.clone().unwrap_or_default())
                .collect::<Vec<_>>()
        } else {
            table_primary_key(conn, &parent_table)?
        };
        if columns.len() == parent_columns.len() && !columns.is_empty() {
            push_unique_foreign_key(
                &mut out,
                ForeignKey {
                    columns,
                    parent_table,
                    parent_columns,
                },
            );
        }
    }
    for (child, column, parent_table, parent_column) in IMPLICIT_FOREIGN_KEYS {
        if *child != table || !target_columns.contains(&column.to_string()) {
            continue;
        }
        let parent_columns = table_columns(conn, parent_table)?;
        if !parent_columns.contains(&parent_column.to_string()) {
            continue;
        }
        push_unique_foreign_key(
            &mut out,
            ForeignKey {
                columns: vec![(*column).to_owned()],
                parent_table: (*parent_table).to_owned(),
                parent_columns: vec![(*parent_column).to_owned()],
            },
        );
    }
    Ok(out)
}

fn find_source_parent<'a>(
    plans: &'a [TablePlan],
    parent_table: &str,
    parent_columns: &[String],
    values: &[SqlValue],
) -> Option<&'a PlannedRow> {
    let plan = plans.iter().find(|plan| plan.table == parent_table)?;
    plan.rows.iter().find(|row| {
        parent_columns
            .iter()
            .zip(values)
            .all(|(column, value)| row.effective_values.get(column) == Some(value))
    })
}

fn validate_references(
    target: &Connection,
    plans: &[TablePlan],
) -> Result<Vec<IdentityConflict>> {
    let mut conflicts = Vec::new();
    for plan in plans {
        let target_columns = table_columns(target, &plan.table)?;
        let foreign_keys = load_foreign_keys(target, &plan.table, &target_columns)?;
        if foreign_keys.is_empty() {
            continue;
        }
        for row in &plan.rows {
            if row.action != RowAction::Insert {
                continue;
            }
            let child_key = planned_row_key(&plan.meta, row);
            for foreign_key in &foreign_keys {
                let Some(values) = row_key_values(&foreign_key.columns, &row.effective_values) else {
                    // SQLite foreign keys allow NULL values.
                    continue;
                };
                let referenced_key = Some(row_key_map(&foreign_key.parent_columns, &values));
                let Some(parent_plan) = plans
                    .iter()
                    .find(|parent| parent.table == foreign_key.parent_table)
                else {
                    conflicts.push(IdentityConflict {
                        table: plan.table.clone(),
                        key: child_key.clone(),
                        kind: IdentityConflictKind::UnresolvedReference,
                        fields: foreign_key.columns.clone(),
                        referenced_table: Some(foreign_key.parent_table.clone()),
                        referenced_key,
                    });
                    continue;
                };
                let Some(source_parent) = find_source_parent(
                    plans,
                    &foreign_key.parent_table,
                    &foreign_key.parent_columns,
                    &values,
                ) else {
                    conflicts.push(IdentityConflict {
                        table: plan.table.clone(),
                        key: child_key.clone(),
                        kind: IdentityConflictKind::UnresolvedReference,
                        fields: foreign_key.columns.clone(),
                        referenced_table: Some(foreign_key.parent_table.clone()),
                        referenced_key,
                    });
                    continue;
                };
                if matches!(
                    source_parent.action,
                    RowAction::NaturalDuplicate | RowAction::Conflict
                ) {
                    // The source parent was/will be skipped under a different
                    // target key. Remapping FK values is not part of the
                    // legacy-import contract, so attaching by the old numeric
                    // ID would be ambiguous.
                    conflicts.push(IdentityConflict {
                        table: plan.table.clone(),
                        key: child_key.clone(),
                        kind: IdentityConflictKind::UnresolvedReference,
                        fields: foreign_key.columns.clone(),
                        referenced_table: Some(foreign_key.parent_table.clone()),
                        referenced_key,
                    });
                    continue;
                }
                let target_parent = find_target_row(
                    target,
                    &foreign_key.parent_table,
                    &foreign_key.parent_columns,
                    &values,
                    &parent_plan.meta.columns,
                )?;
                match (source_parent.action, target_parent) {
                    (RowAction::Insert, None) => {
                        // The parent row will be inserted later with the same
                        // source primary key, so this reference stays aligned.
                    }
                    (RowAction::Insert, Some(_)) => {
                        conflicts.push(IdentityConflict {
                            table: plan.table.clone(),
                            key: child_key.clone(),
                            kind: IdentityConflictKind::ReferenceIdentityMismatch,
                            fields: foreign_key.columns.clone(),
                            referenced_table: Some(foreign_key.parent_table.clone()),
                            referenced_key,
                        });
                    }
                    (RowAction::SameRowDuplicate, Some(target_parent)) => {
                        let fields = differing_identity_fields(
                            &parent_plan.identity_columns,
                            &source_parent.effective_values,
                            &target_parent,
                        );
                        let source_parent_pk =
                            row_key_values(&parent_plan.meta.primary_key, &source_parent.effective_values);
                        let target_parent_pk =
                            row_key_values(&parent_plan.meta.primary_key, &target_parent);
                        if !fields.is_empty() || source_parent_pk != target_parent_pk {
                            conflicts.push(IdentityConflict {
                                table: plan.table.clone(),
                                key: child_key.clone(),
                                kind: IdentityConflictKind::ReferenceIdentityMismatch,
                                fields: if fields.is_empty() {
                                    foreign_key.columns.clone()
                                } else {
                                    fields
                                },
                                referenced_table: Some(foreign_key.parent_table.clone()),
                                referenced_key,
                            });
                        }
                    }
                    (RowAction::SameRowDuplicate, None) => {
                        conflicts.push(IdentityConflict {
                            table: plan.table.clone(),
                            key: child_key.clone(),
                            kind: IdentityConflictKind::UnresolvedReference,
                            fields: foreign_key.columns.clone(),
                            referenced_table: Some(foreign_key.parent_table.clone()),
                            referenced_key,
                        });
                    }
                    _ => unreachable!("conflicting parent plans return before reference checks"),
                }
            }
        }
    }
    Ok(conflicts)
}

/// Original databases store messages without a session table. Derive only
/// missing parents, preserving IDs and using stable message timestamps rather
/// than the import clock. Explicit source parents still undergo full identity
/// checks; inferred parents are subject to exactly the same checks.
fn missing_legacy_sessions(
    source: &Connection,
    source_tables: &BTreeSet<String>,
    target: &Connection,
) -> Result<Vec<SqlRow>> {
    let parent_meta = load_target_table_meta(target, "conversation_sessions")?;
    let mut parent_ids = Vec::new();
    if source_tables.contains("conversation_sessions") {
        if !table_columns(source, "conversation_sessions")?.contains(&"id".into()) {
            return Err(ImportError::Validation(vec![
                "conversation_sessions.id column is required".into(),
            ]));
        }
        for row in load_source_rows(source, "conversation_sessions", &["id".into()])? {
            let effective = effective_row(target, &parent_meta, &row)?;
            let Some(SqlValue::Text(id)) = effective.get("id") else {
                return Err(ImportError::Validation(vec![
                    "conversation_sessions.id must be non-empty text after target affinity".into(),
                ]));
            };
            if id.trim().is_empty() {
                return Err(ImportError::Validation(vec![
                    "conversation_sessions.id must be non-empty text after target affinity".into(),
                ]));
            }
            parent_ids.push(SqlValue::Text(id.clone()));
        }
    }
    if !source_tables.contains("conversation_messages") {
        return Ok(Vec::new());
    }
    let message_columns = table_columns(source, "conversation_messages")?;
    if !message_columns.contains(&"session_id".into()) {
        return Err(ImportError::Validation(vec![
            "conversation_messages.session_id column is required".into(),
        ]));
    }
    // Select only real columns: SQLite can interpret an absent quoted name as
    // a string literal. Timestamps are required only when deriving a parent.
    let selected_columns = ["session_id", "created_at"]
        .into_iter()
        .filter(|column| message_columns.iter().any(|name| name == column))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let messages = load_source_rows(source, "conversation_messages", &selected_columns)?;
    let message_meta = load_target_table_meta(target, "conversation_messages")?;
    // Compare instants, retaining the exact source spelling. Equal instants
    // use lexical spelling as a deterministic, source-order-independent tie.
    // Legacy SQLite naive timestamps are interpreted as UTC.
    type TimestampBound = (DateTime<Utc>, String);
    let mut bounds: BTreeMap<String, (TimestampBound, TimestampBound)> = BTreeMap::new();
    for message in messages {
        let message = effective_row(target, &message_meta, &message)?;
        let Some(SqlValue::Text(id)) = message.get("session_id") else {
            return Err(ImportError::Validation(vec![
                "conversation_messages.session_id must be non-empty text".into(),
            ]));
        };
        if id.trim().is_empty() {
            return Err(ImportError::Validation(vec![
                "conversation_messages.session_id must be non-empty text".into(),
            ]));
        }
        if parent_ids.contains(&SqlValue::Text(id.clone())) {
            continue;
        }
        if !message_columns.contains(&"created_at".into()) {
            return Err(ImportError::Validation(vec![
                "conversation_messages.created_at column is required to derive a session".into(),
            ]));
        }
        let Some(SqlValue::Text(stamp)) = message.get("created_at") else {
            return Err(ImportError::Validation(vec![
                "conversation_messages.created_at is required to derive a session".into(),
            ]));
        };
        let instant = DateTime::parse_from_rfc3339(stamp)
            .map(|value| value.with_timezone(&Utc))
            .or_else(|_| {
                NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S%.f")
                    .or_else(|_| NaiveDateTime::parse_from_str(stamp, "%Y-%m-%dT%H:%M:%S%.f"))
                    .map(|value| value.and_utc())
            })
            .map_err(|_| ImportError::Validation(vec![
                "conversation_messages.created_at must be RFC3339 or a SQLite UTC timestamp to derive a session".into(),
            ]))?;
        let bound = (instant, stamp.clone());
        bounds
            .entry(id.clone())
            .and_modify(|(first, last)| {
                *first = first.clone().min(bound.clone());
                *last = last.clone().max(bound.clone());
            })
            .or_insert_with(|| (bound.clone(), bound));
    }
    Ok(bounds
        .into_iter()
        .map(|(id, ((_, first), (_, last)))| {
            BTreeMap::from([
                ("id".into(), SqlValue::Text(id)),
                ("title".into(), SqlValue::Null),
                ("kind".into(), SqlValue::Text("agent".into())),
                ("created_at".into(), SqlValue::Text(first)),
                ("updated_at".into(), SqlValue::Text(last)),
            ])
        })
        .collect())
}

/// Called only after reference identity validation: non-insert parents have
/// already been proven to exist under the same key in the target. Only actual
/// references to pending inserts create edges, including within a single table.
/// Never disable FK enforcement; cycles are rejected before backup or writes.
fn order_insert_rows(target: &Connection, plans: &[TablePlan]) -> Result<Vec<(usize, usize)>> {
    let mut nodes = Vec::new();
    let mut node_indices = BTreeMap::new();
    let mut table_indices = BTreeMap::new();
    for (table_index, plan) in plans.iter().enumerate() {
        table_indices.insert(plan.table.as_str(), table_index);
        for (row_index, row) in plan.rows.iter().enumerate() {
            if row.action == RowAction::Insert {
                node_indices.insert((table_index, row_index), nodes.len());
                nodes.push((table_index, row_index));
            }
        }
    }
    let mut incoming = vec![0usize; nodes.len()];
    let mut children = vec![Vec::new(); nodes.len()];
    for (table_index, plan) in plans.iter().enumerate() {
        let foreign_keys = load_foreign_keys(target, &plan.table, &plan.meta.columns)?;
        for (row_index, row) in plan.rows.iter().enumerate() {
            let Some(&child) = node_indices.get(&(table_index, row_index)) else {
                continue;
            };
            for key in &foreign_keys {
                let Some(values) = row_key_values(&key.columns, &row.effective_values) else {
                    // Any NULL component satisfies a SQLite FK without a parent.
                    continue;
                };
                let parent_table = table_indices[key.parent_table.as_str()];
                let parent_plan = &plans[parent_table];
                let parent_row = parent_plan
                    .rows
                    .iter()
                    .position(|parent| {
                        key.parent_columns
                            .iter()
                            .zip(&values)
                            .all(|(column, value)| {
                                parent.effective_values.get(column) == Some(value)
                            })
                    })
                    .expect("reference validation proved a matching source parent");
                if let Some(&parent) = node_indices.get(&(parent_table, parent_row)) {
                    // An immediate SQLite FK can reference the row being
                    // inserted: it exists when this statement completes.
                    if parent != child {
                        incoming[child] += 1;
                        children[parent].push(child);
                    }
                }
            }
        }
    }
    let mut ready: BTreeSet<usize> = incoming
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .collect();
    let mut ordered = Vec::with_capacity(nodes.len());
    while let Some(index) = ready.pop_first() {
        ordered.push(nodes[index]);
        for &child in &children[index] {
            incoming[child] -= 1;
            if incoming[child] == 0 {
                ready.insert(child);
            }
        }
    }
    if ordered.len() != nodes.len() {
        let blocked: BTreeSet<&str> = incoming
            .iter()
            .enumerate()
            .filter_map(|(index, count)| {
                (*count > 0).then_some(plans[nodes[index].0].table.as_str())
            })
            .collect();
        return Err(ImportError::Validation(vec![format!(
            "cyclic database import dependencies: {}",
            blocked.into_iter().collect::<Vec<_>>().join(", ")
        )]));
    }
    Ok(ordered)
}

fn build_merge_plan(source_path: &Path, target: &Connection) -> Result<MergePlan> {
    let source = open_readonly(source_path)?;
    let mut source_tables: BTreeSet<String> = list_tables(&source)?.into_iter().collect();
    let synthetic_sessions = missing_legacy_sessions(&source, &source_tables, target)?;
    if !synthetic_sessions.is_empty() {
        source_tables.insert("conversation_sessions".into());
    }
    let mut tables = Vec::new();
    let mut conflicts = Vec::new();

    for table in source_tables {
        if table.starts_with("sqlite_") || INTERNAL_TABLES.contains(&table.as_str()) {
            continue;
        }
        let target_columns = table_columns(target, &table)?;
        if target_columns.is_empty() {
            continue;
        }
        let target_set: BTreeSet<&str> = target_columns.iter().map(String::as_str).collect();
        let source_columns = table_columns(&source, &table)?;
        let mut columns: Vec<String> = source_columns
            .into_iter()
            .filter(|column| target_set.contains(column.as_str()))
            .collect();
        let mut source_rows = if columns.is_empty() {
            Vec::new()
        } else {
            load_source_rows(&source, &table, &columns)?
        };
        let meta = load_target_table_meta(target, &table)?;
        if table == "conversation_sessions" && !synthetic_sessions.is_empty() {
            for column in synthetic_sessions[0].keys() {
                if !columns.contains(column) {
                    columns.push(column.clone());
                    for row in &mut source_rows {
                        row.insert(column.clone(), meta.defaults[column].clone());
                    }
                }
            }
            source_rows.extend(synthetic_sessions.iter().cloned());
        }
        if columns.is_empty() {
            continue;
        }
        let identity_columns = identity_columns(&table, &meta.columns, &meta);
        let mut rows: Vec<PlannedRow> = Vec::with_capacity(source_rows.len());
        let mut planned_by_primary_key: BTreeMap<String, usize> = BTreeMap::new();
        let mut planned_by_unique_key: Vec<BTreeMap<String, usize>> =
            vec![BTreeMap::new(); meta.unique_keys.len()];

        for raw_row in source_rows {
            let effective = effective_row(target, &meta, &raw_row)?;
            let pk_values = row_key_values(&meta.primary_key, &effective);
            let mut action = RowAction::Insert;
            let mut matched_same_primary_key = false;

            if let Some(values) = &pk_values {
                if let Some(target_row) = find_target_row(
                    target,
                    &table,
                    &meta.primary_key,
                    values,
                    &meta.columns,
                )? {
                    matched_same_primary_key = true;
                    let fields =
                        differing_identity_fields(&identity_columns, &effective, &target_row);
                    if fields.is_empty() {
                        action = RowAction::SameRowDuplicate;
                    } else {
                        action = RowAction::Conflict;
                        conflicts.push(IdentityConflict {
                            table: table.clone(),
                            key: row_key_map(&meta.primary_key, values),
                            kind: IdentityConflictKind::SamePrimaryKeyDifferentIdentity,
                            fields,
                            referenced_table: None,
                            referenced_key: None,
                        });
                    }
                } else if let Some(&index) =
                    planned_by_primary_key.get(&key_token(values))
                {
                    matched_same_primary_key = true;
                    let existing = &rows[index];
                    let fields = differing_identity_fields(
                        &identity_columns,
                        &effective,
                        &existing.effective_values,
                    );
                    if fields.is_empty() {
                        action = RowAction::SameRowDuplicate;
                    } else {
                        action = RowAction::Conflict;
                        conflicts.push(IdentityConflict {
                            table: table.clone(),
                            key: row_key_map(&meta.primary_key, values),
                            kind: IdentityConflictKind::SamePrimaryKeyDifferentIdentity,
                            fields,
                            referenced_table: None,
                            referenced_key: None,
                        });
                    }
                }
            }

            if !matched_same_primary_key && action != RowAction::Conflict {
                for (key_index, unique_key) in meta.unique_keys.iter().enumerate() {
                    if !unique_key.required_not_null.is_empty()
                        && row_key_values(&unique_key.required_not_null, &effective).is_none()
                    {
                        // Boolean result is unknown/false for this partial index.
                        continue;
                    }
                    let Some(values) = row_key_values(&unique_key.columns, &effective) else {
                        // NULL values do not collide in SQLite UNIQUE indexes.
                        continue;
                    };
                    if let Some(target_row) = find_target_row(
                        target,
                        &table,
                        &unique_key.columns,
                        &values,
                        &meta.columns,
                    )? {
                        let target_pk =
                            row_key_values(&meta.primary_key, &target_row);
                        if pk_values.is_some() && pk_values == target_pk {
                            continue;
                        }
                        let fields =
                            differing_identity_fields(&identity_columns, &effective, &target_row);
                        if fields.is_empty() {
                            action = RowAction::NaturalDuplicate;
                        } else {
                            action = RowAction::Conflict;
                            conflicts.push(IdentityConflict {
                                table: table.clone(),
                                key: row_key_map(&unique_key.columns, &values),
                                kind: IdentityConflictKind::SameUniqueKeyDifferentIdentity,
                                fields,
                                referenced_table: None,
                                referenced_key: None,
                            });
                            break;
                        }
                    } else if let Some(&index) =
                        planned_by_unique_key[key_index].get(&key_token(&values))
                    {
                        let existing = &rows[index];
                        let fields = differing_identity_fields(
                            &identity_columns,
                            &effective,
                            &existing.effective_values,
                        );
                        if fields.is_empty() {
                            action = RowAction::NaturalDuplicate;
                        } else {
                            action = RowAction::Conflict;
                            conflicts.push(IdentityConflict {
                                table: table.clone(),
                                key: row_key_map(&unique_key.columns, &values),
                                kind: IdentityConflictKind::SameUniqueKeyDifferentIdentity,
                                fields,
                                referenced_table: None,
                                referenced_key: None,
                            });
                            break;
                        }
                    }
                }
            }

            let row_index = rows.len();
            if action == RowAction::Insert {
                if let Some(values) = &pk_values {
                    planned_by_primary_key.insert(key_token(values), row_index);
                }
                for (key_index, unique_key) in meta.unique_keys.iter().enumerate() {
                    if !unique_key.required_not_null.is_empty()
                        && row_key_values(&unique_key.required_not_null, &effective).is_none()
                    {
                        continue;
                    }
                    if let Some(values) = row_key_values(&unique_key.columns, &effective) {
                        planned_by_unique_key[key_index]
                            .insert(key_token(&values), row_index);
                    }
                }
            }
            rows.push(PlannedRow {
                values: raw_row,
                effective_values: effective,
                pk_values,
                action,
            });
        }
        tables.push(TablePlan {
            table,
            columns,
            meta,
            identity_columns,
            rows,
        });
    }

    if !conflicts.is_empty() {
        return Err(ImportError::IdentityConflict(conflicts));
    }
    let conflicts = validate_references(target, &tables)?;
    if !conflicts.is_empty() {
        return Err(ImportError::IdentityConflict(conflicts));
    }
    let insert_order = order_insert_rows(target, &tables)?;
    Ok(MergePlan {
        tables,
        insert_order,
    })
}

fn merge_database(source_path: &Path, target: &Database) -> Result<BTreeMap<String, usize>> {
    let mut conn = target.connection()?;
    let tx = conn.transaction()?;
    // Re-run the full identity preflight inside the write transaction. The
    // first check runs before backup in `apply`; this one closes the
    // check-then-write race and guarantees rollback on any conflict.
    let plan = build_merge_plan(source_path, &tx)?;
    let mut counts = BTreeMap::new();
    let mut inserts = Vec::with_capacity(plan.tables.len());
    for table in &plan.tables {
        let quoted_cols = table
            .columns
            .iter()
            .map(|column| quote_ident(column))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = vec!["?"; table.columns.len()].join(", ");
        let insert_sql = format!(
            "INSERT INTO {} ({quoted_cols}) VALUES ({placeholders}) ON CONFLICT DO NOTHING",
            quote_ident(&table.table)
        );
        inserts.push(tx.prepare(&insert_sql)?);
        counts.insert(table.table.clone(), 0usize);
    }
    for (table_index, row_index) in plan.insert_order {
        let table = &plan.tables[table_index];
        let row = &table.rows[row_index];
        let values: Vec<SqlValue> = table
            .columns
            .iter()
            .map(|column| row.values.get(column).cloned().unwrap_or(SqlValue::Null))
            .collect();
        let changed = inserts[table_index].execute(rusqlite::params_from_iter(values))?;
        if changed == 0 {
            return Err(ImportError::IdentityConflict(vec![IdentityConflict {
                table: table.table.clone(),
                key: planned_row_key(&table.meta, row),
                kind: IdentityConflictKind::UnexpectedConstraintConflict,
                fields: Vec::new(),
                referenced_table: None,
                referenced_key: None,
            }]));
        }
        *counts.get_mut(&table.table).unwrap() += changed;
    }
    drop(inserts);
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

    // Identity preflight runs before backup and before any kind writes.
    // `validate` stays a source-only check because it has no target database;
    // `apply` is the point where source IDs meet target identities.
    if kinds.iter().any(|kind| kind == KIND_DATABASE) {
        if let Some(db_info) = &inspection.database {
            let conn = db.connection()?;
            build_merge_plan(&db_info.path, &conn)?;
        }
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

    // Removing session-parent synthesis must break the two legacy-chat cases;
    // removing dependency ordering must break the intelligence import case.
    fn database_source(sql: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("stock_analysis.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE stock_daily(id INTEGER PRIMARY KEY, code TEXT NOT NULL, date TEXT NOT NULL, close REAL);",
        ).unwrap();
        conn.execute_batch(sql).unwrap();
        dir
    }

    const LEGACY_MESSAGES: &str = "
        CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, created_at TEXT);
        INSERT INTO conversation_messages VALUES(1,'legacy-session','user','first','2026-12-27 12:00:00');
        INSERT INTO conversation_messages VALUES(2,'legacy-session','assistant','second','2026-12-27 12:01:00');";

    const SESSION_SCHEMA: &str = "CREATE TABLE conversation_sessions(
        id TEXT PRIMARY KEY, title TEXT, kind TEXT NOT NULL DEFAULT 'agent', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);";

    const INTELLIGENCE_ROWS: &str = "
        CREATE TABLE intelligence_items(id INTEGER PRIMARY KEY, source_id INTEGER, title TEXT, url TEXT);
        INSERT INTO intelligence_items VALUES(2,1,'synthetic-item','https://example.invalid/item');
        CREATE TABLE intelligence_sources(id INTEGER PRIMARY KEY, name TEXT, url TEXT);
        INSERT INTO intelligence_sources VALUES(1,'synthetic-source','https://example.invalid/source');";

    fn database_apply(db: &Database, source: &Path) -> ApplyResult {
        apply(db, source, Some(&[KIND_DATABASE.into()]), true).unwrap()
    }

    fn table_count(db: &Database, table: &str) -> i64 {
        db.connection()
            .unwrap()
            .query_row(
                &format!("SELECT COUNT(*) FROM {}", quote_ident(table)),
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn assert_foreign_keys_valid(db: &Database) {
        let conn = db.connection().unwrap();
        assert_eq!(
            conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(!conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap());
    }

    fn assert_legacy_messages_imported(source: &Path) {
        let (_db_dir, db) = current_db_in_temp();
        let before = fs::read(source.join("stock_analysis.db")).unwrap();
        let first = database_apply(&db, source).imported.database.unwrap();
        assert_eq!(first.tables["conversation_sessions"], 1);
        assert_eq!(first.tables["conversation_messages"], 2);
        let conn = db.connection().unwrap();
        let parent: (String, Option<String>, String, String, String) = conn
            .query_row(
                "SELECT id,title,kind,created_at,updated_at FROM conversation_sessions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            parent,
            (
                "legacy-session".into(),
                None,
                "agent".into(),
                "2026-12-27 12:00:00".into(),
                "2026-12-27 12:01:00".into()
            )
        );
        let messages: Vec<(i64, String, String, String)> = conn.prepare(
            "SELECT m.id,m.session_id,m.role,m.content FROM conversation_messages m JOIN conversation_sessions s ON s.id=m.session_id ORDER BY m.id",
        ).unwrap().query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(
            messages,
            vec![
                (1, "legacy-session".into(), "user".into(), "first".into()),
                (
                    2,
                    "legacy-session".into(),
                    "assistant".into(),
                    "second".into()
                )
            ]
        );
        drop(conn);
        assert_eq!(
            database_apply(&db, source)
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 1);
        assert_foreign_keys_valid(&db);
        assert_eq!(fs::read(source.join("stock_analysis.db")).unwrap(), before);
    }

    #[test]
    fn legacy_chat_without_parent_table_imports_and_reimports() {
        let source = database_source(LEGACY_MESSAGES);
        assert_legacy_messages_imported(source.path());
    }

    #[test]
    fn legacy_chat_with_empty_parent_table_imports_and_reimports() {
        let source = database_source(&format!("{SESSION_SCHEMA}{LEGACY_MESSAGES}"));
        assert_legacy_messages_imported(source.path());
    }

    #[test]
    fn legacy_intelligence_imports_parent_before_alphabetic_child_and_reimports() {
        let source = database_source(INTELLIGENCE_ROWS);
        let (_db_dir, db) = current_db_in_temp();
        let first = database_apply(&db, source.path())
            .imported
            .database
            .unwrap();
        assert_eq!(first.tables["intelligence_sources"], 1);
        assert_eq!(first.tables["intelligence_items"], 1);
        let linked: (i64, String) = db.connection().unwrap().query_row(
            "SELECT i.source_id,s.name FROM intelligence_items i JOIN intelligence_sources s ON s.id=i.source_id", [],
            |r| Ok((r.get(0)?,r.get(1)?)),
        ).unwrap();
        assert_eq!(linked, (1, "synthetic-source".into()));
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
    }

    #[test]
    fn legacy_chat_preserves_explicit_parents_and_derives_only_missing_rows() {
        let source = database_source(&format!("{SESSION_SCHEMA}{LEGACY_MESSAGES}
            INSERT INTO conversation_sessions VALUES('legacy-session','explicit title','research','original-created','original-updated');
            INSERT INTO conversation_messages VALUES(3,'another-session','user','other','2026-12-28 12:00:00');"));
        let (_db_dir, db) = current_db_in_temp();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            5
        );
        let explicit: (String, String, String, String) = db.connection().unwrap().query_row(
            "SELECT title,kind,created_at,updated_at FROM conversation_sessions WHERE id='legacy-session'", [],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).unwrap();
        assert_eq!(
            explicit,
            (
                "explicit title".into(),
                "research".into(),
                "original-created".into(),
                "original-updated".into()
            )
        );
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
    }

    #[test]
    fn legacy_chat_rejects_inferred_parent_collision_before_side_effects() {
        let source = database_source(LEGACY_MESSAGES);
        let (db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(
            "INSERT INTO conversation_sessions VALUES('legacy-session','unrelated target','agent','other-time','other-time');",
        ).unwrap();
        let err = apply(&db, source.path(), Some(&[KIND_DATABASE.into()]), true).unwrap_err();
        let ImportError::IdentityConflict(conflicts) = err else {
            panic!("expected identity conflict: {err:?}");
        };
        assert!(conflicts.iter().any(|c| c.table == "conversation_sessions"
            && c.kind == IdentityConflictKind::SamePrimaryKeyDifferentIdentity));
        assert_eq!(table_count(&db, "conversation_sessions"), 1);
        assert_eq!(table_count(&db, "conversation_messages"), 0);
        assert_no_import_side_effects(&db, db_dir.path());
        assert_foreign_keys_valid(&db);
    }

    #[test]
    fn legacy_chat_rejects_malformed_parent_keys_and_missing_timestamps() {
        for values in [
            "NULL,'2026-12-27'",
            "'','2026-12-27'",
            "'  ','2026-12-27'",
            "X'313233','2026-12-27 12:00:00'",
            "'valid',NULL",
            "'valid',''",
        ] {
            let source = database_source(&format!("
                CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, created_at TEXT);
                INSERT INTO conversation_messages(id,session_id,role,content,created_at)
                    SELECT 1,session_id,'user','synthetic',created_at FROM (SELECT {} AS session_id, {} AS created_at);",
                values.split_once(',').unwrap().0, values.split_once(',').unwrap().1));
            let (db_dir, db) = current_db_in_temp();
            let err = apply(&db, source.path(), Some(&[KIND_DATABASE.into()]), true).unwrap_err();
            assert!(
                matches!(
                    err,
                    ImportError::Validation(_) | ImportError::IdentityConflict(_)
                ),
                "{values}: {err:?}"
            );
            assert_eq!(table_count(&db, "conversation_sessions"), 0);
            assert_eq!(table_count(&db, "conversation_messages"), 0);
            assert_no_import_side_effects(&db, db_dir.path());
        }
    }

    #[test]
    fn legacy_intelligence_rejects_missing_parent_instead_of_attaching_to_target_id() {
        let source = database_source("
            CREATE TABLE intelligence_items(id INTEGER PRIMARY KEY, source_id INTEGER, title TEXT, url TEXT);
            INSERT INTO intelligence_items VALUES(2,1,'synthetic-item','https://example.invalid/item');");
        let (db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(
            "INSERT INTO intelligence_sources(id,name,url) VALUES(1,'unrelated','https://example.invalid/unrelated');",
        ).unwrap();
        let err = apply(&db, source.path(), Some(&[KIND_DATABASE.into()]), true).unwrap_err();
        let ImportError::IdentityConflict(conflicts) = err else {
            panic!("expected identity conflict: {err:?}");
        };
        assert_eq!(conflicts[0].kind, IdentityConflictKind::UnresolvedReference);
        assert_eq!(
            conflicts[0].referenced_table.as_deref(),
            Some("intelligence_sources")
        );
        assert_eq!(table_count(&db, "intelligence_items"), 0);
        assert_eq!(table_count(&db, "intelligence_sources"), 1);
        assert_no_import_side_effects(&db, db_dir.path());
    }

    #[test]
    fn legacy_intelligence_rejects_conflicting_source_identity() {
        let source = database_source(INTELLIGENCE_ROWS);
        let (db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(
            "INSERT INTO intelligence_sources(id,name,url) VALUES(1,'unrelated','https://example.invalid/unrelated');",
        ).unwrap();
        let err = apply(&db, source.path(), Some(&[KIND_DATABASE.into()]), true).unwrap_err();
        let ImportError::IdentityConflict(conflicts) = err else {
            panic!("expected identity conflict: {err:?}");
        };
        assert!(conflicts.iter().any(|c| c.table == "intelligence_sources"
            && c.kind == IdentityConflictKind::SamePrimaryKeyDifferentIdentity));
        assert_eq!(table_count(&db, "intelligence_items"), 0);
        assert_no_import_side_effects(&db, db_dir.path());
    }

    const SKILL_ROWS: &str = "
        CREATE TABLE analysis_history(id INTEGER PRIMARY KEY, code TEXT);
        INSERT INTO analysis_history VALUES(1,'600519');
        CREATE TABLE skill_opinion_outcomes(id INTEGER PRIMARY KEY, skill_opinion_sample_id INTEGER, horizon TEXT, engine_version TEXT);
        INSERT INTO skill_opinion_outcomes VALUES(3,2,'1d','v1');
        CREATE TABLE skill_opinion_samples(id INTEGER PRIMARY KEY, analysis_history_id INTEGER, stock_code TEXT, skill_id TEXT, signal TEXT, confidence REAL, sample_schema_version TEXT);
        INSERT INTO skill_opinion_samples VALUES(2,1,'600519','synthetic-skill','buy',0.75,'v1');";

    #[test]
    fn legacy_skill_opinions_import_in_dependency_order_and_reimport() {
        let source = database_source(SKILL_ROWS);
        let (_db_dir, db) = current_db_in_temp();
        let first = database_apply(&db, source.path())
            .imported
            .database
            .unwrap();
        assert_eq!(first.tables["analysis_history"], 1);
        assert_eq!(first.tables["skill_opinion_samples"], 1);
        assert_eq!(first.tables["skill_opinion_outcomes"], 1);
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
    }

    #[test]
    fn legacy_constraint_failure_rolls_back_derived_sessions_and_dependency_writes() {
        let source = database_source(&format!(
            "{LEGACY_MESSAGES}{INTELLIGENCE_ROWS}{SKILL_ROWS}
            UPDATE skill_opinion_outcomes SET horizon='invalid';"
        ));
        let (_db_dir, db) = current_db_in_temp();
        let err = apply(&db, source.path(), Some(&[KIND_DATABASE.into()]), true).unwrap_err();
        assert!(matches!(err, ImportError::Sqlite(_)), "{err:?}");
        for table in [
            "analysis_history",
            "conversation_messages",
            "conversation_sessions",
            "intelligence_sources",
            "intelligence_items",
            "skill_opinion_samples",
            "skill_opinion_outcomes",
        ] {
            assert_eq!(table_count(&db, table), 0, "{table} must roll back");
        }
        assert_foreign_keys_valid(&db);
    }

    // These regressions catch missing explicit-key validation, raw affinity
    // comparison, table-level dependency blocking, and lexical timestamp bounds.
    fn assert_review_rejection(db: &Database, source: &Path, db_dir: &Path) -> ImportError {
        let before = fs::read(source.join("stock_analysis.db")).unwrap();
        let err = apply(db, source, Some(&[KIND_DATABASE.into()]), true).unwrap_err();
        assert_no_import_side_effects(db, db_dir);
        assert_foreign_keys_valid(db);
        assert_eq!(fs::read(source.join("stock_analysis.db")).unwrap(), before);
        err
    }

    fn assert_invalid_explicit_session_key(key: &str) {
        let source = database_source(&format!(
            "{SESSION_SCHEMA}{LEGACY_MESSAGES}
            INSERT INTO conversation_sessions VALUES({key},'bad','agent','original','original');"
        ));
        let (db_dir, db) = current_db_in_temp();
        db.connection()
            .unwrap()
            .execute_batch(
                "INSERT INTO conversation_sessions VALUES('kept','existing','agent','old','old');",
            )
            .unwrap();
        let err = assert_review_rejection(&db, source.path(), db_dir.path());
        let ImportError::Validation(errors) = err else {
            panic!("expected validation: {err:?}");
        };
        assert!(errors
            .iter()
            .any(|e| e.contains("conversation_sessions.id")));
        assert_eq!(table_count(&db, "conversation_sessions"), 1);
        assert_eq!(table_count(&db, "conversation_messages"), 0);
        let title: String = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT title FROM conversation_sessions WHERE id='kept'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "existing");
    }

    #[test]
    fn review_rejects_null_explicit_session_key_without_writes() {
        assert_invalid_explicit_session_key("NULL");
    }

    #[test]
    fn review_rejects_blank_explicit_session_key_without_writes() {
        assert_invalid_explicit_session_key("'  '");
    }

    #[test]
    fn review_normalizes_explicit_session_key_to_target_affinity() {
        let source = database_source("CREATE TABLE conversation_sessions(
            id INTEGER PRIMARY KEY,title TEXT,kind TEXT,created_at TEXT,updated_at TEXT);
            INSERT INTO conversation_sessions VALUES(123,'explicit','research','original','original');
            CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,content TEXT,created_at TEXT);
            INSERT INTO conversation_messages VALUES(1,'123','user','hello','not-needed-for-explicit');");
        let (_db_dir, db) = current_db_in_temp();
        let before = fs::read(source.path().join("stock_analysis.db")).unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            2
        );
        let parent: (String, String, String) = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT id,title,created_at FROM conversation_sessions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(parent, ("123".into(), "explicit".into(), "original".into()));
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 1);
        assert_foreign_keys_valid(&db);
        assert_eq!(
            fs::read(source.path().join("stock_analysis.db")).unwrap(),
            before
        );
    }

    // Numeric child keys must follow target affinity just like explicit parents.
    fn assert_rereview_numeric_message_key(explicit_parent: bool) {
        let parent_sql = if explicit_parent {
            "CREATE TABLE conversation_sessions(
                id INTEGER PRIMARY KEY,title TEXT,kind TEXT,created_at TEXT,updated_at TEXT);
                INSERT INTO conversation_sessions VALUES(123,'explicit','research','original','original');"
        } else {
            ""
        };
        let source = database_source(&format!(
            "{parent_sql}
            CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY,session_id INTEGER,role TEXT,content TEXT,created_at TEXT);
            INSERT INTO conversation_messages VALUES(1,123,'user','hello','2026-12-27 12:00:00');"
        ));
        let (_db_dir, db) = current_db_in_temp();
        let before = fs::read(source.path().join("stock_analysis.db")).unwrap();
        let imported = database_apply(&db, source.path())
            .imported
            .database
            .unwrap();
        assert_eq!(imported.tables["conversation_sessions"], 1);
        assert_eq!(imported.tables["conversation_messages"], 1);
        let joined: (String, String, Option<String>, String, String) = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT s.id,m.session_id,s.title,s.kind,s.created_at FROM conversation_sessions s JOIN conversation_messages m ON m.session_id=s.id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        let expected_parent = if explicit_parent {
            (
                Some("explicit".into()),
                "research".into(),
                "original".into(),
            )
        } else {
            (None, "agent".into(), "2026-12-27 12:00:00".into())
        };
        assert_eq!(
            joined,
            (
                "123".into(),
                "123".into(),
                expected_parent.0,
                expected_parent.1,
                expected_parent.2
            )
        );
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 1);
        assert_foreign_keys_valid(&db);
        assert_eq!(
            fs::read(source.path().join("stock_analysis.db")).unwrap(),
            before
        );
    }

    #[test]
    fn rereview_numeric_message_key_preserves_explicit_numeric_parent() {
        assert_rereview_numeric_message_key(true);
    }

    #[test]
    fn rereview_numeric_message_key_derives_text_parent() {
        assert_rereview_numeric_message_key(false);
    }

    // Catch REAL-to-TEXT formatting drift between derived keys, the planner,
    // and SQLite insertion, including existing explicit parents on reimport.
    fn assert_finalreview_scientific_real_session_key(explicit_parent: bool) {
        let parent_sql = if explicit_parent {
            "CREATE TABLE conversation_sessions(
                id REAL PRIMARY KEY,title TEXT,kind TEXT,created_at TEXT,updated_at TEXT);
                INSERT INTO conversation_sessions VALUES(1e20,'explicit','research','original','original');"
        } else {
            ""
        };
        let source = database_source(&format!(
            "{parent_sql}
            CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY,session_id REAL,role TEXT,content TEXT,created_at TEXT);
            INSERT INTO conversation_messages VALUES(1,1e20,'user','hello','2026-12-27 12:00:00');"
        ));
        let (_db_dir, db) = current_db_in_temp();
        let before = fs::read(source.path().join("stock_analysis.db")).unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            2
        );
        let joined: (String, String, Option<String>) = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT s.id,m.session_id,s.title FROM conversation_sessions s JOIN conversation_messages m ON m.session_id=s.id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            joined,
            (
                "1.0e+20".into(),
                "1.0e+20".into(),
                if explicit_parent {
                    Some("explicit".into())
                } else {
                    None
                }
            )
        );
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 1);
        assert_foreign_keys_valid(&db);
        assert_eq!(
            fs::read(source.path().join("stock_analysis.db")).unwrap(),
            before
        );
    }

    #[test]
    fn finalreview_scientific_real_message_key_derives_joinable_text_parent() {
        assert_finalreview_scientific_real_session_key(false);
    }

    #[test]
    fn finalreview_scientific_real_explicit_parent_reimports_without_conflicts() {
        assert_finalreview_scientific_real_session_key(true);
    }

    #[test]
    fn rereview_imports_direct_self_reference_and_reimports() {
        let schema = "CREATE TABLE tree(id TEXT PRIMARY KEY,parent_id TEXT REFERENCES tree(id));";
        let source = database_source(&format!("{schema} INSERT INTO tree VALUES('root','root');"));
        let (_db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(schema).unwrap();
        let before = fs::read(source.path().join("stock_analysis.db")).unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .tables["tree"],
            1
        );
        let joined: (String, String) = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT c.id,p.id FROM tree c JOIN tree p ON p.id=c.parent_id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(joined, ("root".into(), "root".into()));
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_eq!(table_count(&db, "tree"), 1);
        assert_foreign_keys_valid(&db);
        assert_eq!(
            fs::read(source.path().join("stock_analysis.db")).unwrap(),
            before
        );
    }

    #[test]
    fn rereview_rejects_missing_explicit_parent_id_column_before_side_effects() {
        let source = database_source(
            "CREATE TABLE conversation_sessions(
            title TEXT,kind TEXT,created_at TEXT,updated_at TEXT);
            INSERT INTO conversation_sessions VALUES('explicit','agent','original','original');",
        );
        let (db_dir, db) = current_db_in_temp();
        let err = assert_review_rejection(&db, source.path(), db_dir.path());
        let ImportError::Validation(errors) = err else {
            panic!("expected validation: {err:?}");
        };
        assert!(
            errors
                .iter()
                .any(|e| e.contains("conversation_sessions.id"))
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 0);
        assert_eq!(table_count(&db, "conversation_messages"), 0);
    }

    #[test]
    fn rereview_rejects_missing_message_session_id_column_before_side_effects() {
        let source = database_source(
            "CREATE TABLE conversation_messages(
            id INTEGER PRIMARY KEY,role TEXT,content TEXT,created_at TEXT);
            INSERT INTO conversation_messages VALUES(1,'user','hello','2026-12-27 12:00:00');",
        );
        let (db_dir, db) = current_db_in_temp();
        let err = assert_review_rejection(&db, source.path(), db_dir.path());
        let ImportError::Validation(errors) = err else {
            panic!("expected validation: {err:?}");
        };
        assert!(
            errors
                .iter()
                .any(|e| e.contains("conversation_messages.session_id"))
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 0);
        assert_eq!(table_count(&db, "conversation_messages"), 0);
    }

    #[test]
    fn rereview_rejects_missing_message_timestamp_column_when_deriving_parent() {
        let source = database_source(
            "CREATE TABLE conversation_messages(
            id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,content TEXT);
            INSERT INTO conversation_messages VALUES(1,'s','user','hello');",
        );
        let (db_dir, db) = current_db_in_temp();
        let err = assert_review_rejection(&db, source.path(), db_dir.path());
        let ImportError::Validation(errors) = err else {
            panic!("expected validation: {err:?}");
        };
        assert!(
            errors
                .iter()
                .any(|e| e.contains("conversation_messages.created_at") && e.contains("required"))
        );
        assert_eq!(table_count(&db, "conversation_sessions"), 0);
        assert_eq!(table_count(&db, "conversation_messages"), 0);
    }

    #[test]
    fn rereview_allows_missing_message_timestamp_with_explicit_parent_and_target_default() {
        let source = database_source(&format!("{SESSION_SCHEMA}
            INSERT INTO conversation_sessions VALUES('s','explicit','research','original','original');
            CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,content TEXT);
            INSERT INTO conversation_messages VALUES(1,'s','user','hello');"));
        let (_db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch("DROP TABLE conversation_messages;
            CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY,session_id TEXT REFERENCES conversation_sessions(id),role TEXT,content TEXT,created_at TEXT NOT NULL DEFAULT 'target-default');").unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            2
        );
        let stamp: String = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT created_at FROM conversation_messages WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stamp, "target-default");
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
    }

    fn assert_review_tree_import(rows: &str) {
        let schema = "CREATE TABLE tree(id TEXT PRIMARY KEY,parent_id TEXT REFERENCES tree(id));";
        let source = database_source(&format!("{schema} INSERT INTO tree VALUES {rows};"));
        let (_db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(schema).unwrap();
        let before = fs::read(source.path().join("stock_analysis.db")).unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .tables["tree"],
            2
        );
        let linked: String = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT p.id FROM tree c JOIN tree p ON p.id=c.parent_id WHERE c.id='2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(linked, "1");
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
        assert_eq!(
            fs::read(source.path().join("stock_analysis.db")).unwrap(),
            before
        );
    }

    #[test]
    fn review_orders_self_referencing_tree() {
        assert_review_tree_import("('1',NULL),('2','1')");
    }

    #[test]
    fn review_orders_reversed_self_referencing_tree() {
        assert_review_tree_import("('2','1'),('1',NULL)");
    }

    #[test]
    fn review_rejects_self_cycle_before_writes() {
        let schema = "CREATE TABLE tree(id TEXT PRIMARY KEY,parent_id TEXT REFERENCES tree(id));";
        let source = database_source(&format!(
            "{schema} INSERT INTO tree VALUES('1','2'),('2','1');"
        ));
        let (db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(schema).unwrap();
        assert!(matches!(
            assert_review_rejection(&db, source.path(), db_dir.path()),
            ImportError::Validation(_)
        ));
        assert_eq!(table_count(&db, "tree"), 0);
    }

    const REVIEW_CYCLE_SCHEMA: &str =
        "CREATE TABLE a(id INTEGER PRIMARY KEY,b_id INTEGER REFERENCES b(id));
        CREATE TABLE b(id INTEGER PRIMARY KEY,a_id INTEGER REFERENCES a(id));";

    #[test]
    fn review_rejects_genuine_two_table_cycle_before_writes() {
        let source_schema = REVIEW_CYCLE_SCHEMA
            .replace(" REFERENCES b(id)", "")
            .replace(" REFERENCES a(id)", "");
        let source = database_source(&format!(
            "{source_schema} INSERT INTO a VALUES(1,1); INSERT INTO b VALUES(1,1);"
        ));
        let (db_dir, db) = current_db_in_temp();
        db.connection()
            .unwrap()
            .execute_batch(REVIEW_CYCLE_SCHEMA)
            .unwrap();
        assert!(matches!(
            assert_review_rejection(&db, source.path(), db_dir.path()),
            ImportError::Validation(_)
        ));
        assert_eq!(table_count(&db, "a"), 0);
        assert_eq!(table_count(&db, "b"), 0);
    }

    #[test]
    fn review_target_parent_breaks_apparent_table_cycle() {
        let source_schema = REVIEW_CYCLE_SCHEMA
            .replace(" REFERENCES b(id)", "")
            .replace(" REFERENCES a(id)", "");
        let source = database_source(&format!(
            "{source_schema}
            INSERT INTO a VALUES(1,1); INSERT INTO b VALUES(1,NULL),(2,1);"
        ));
        let (_db_dir, db) = current_db_in_temp();
        db.connection()
            .unwrap()
            .execute_batch(&format!(
                "{REVIEW_CYCLE_SCHEMA} INSERT INTO b VALUES(1,NULL);"
            ))
            .unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            2
        );
        assert_eq!(table_count(&db, "a"), 1);
        assert_eq!(table_count(&db, "b"), 2);
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
    }

    #[test]
    fn review_orders_composite_foreign_keys_and_allows_partial_null() {
        let schema = "CREATE TABLE z_parent(k1 TEXT,k2 INTEGER,PRIMARY KEY(k1,k2));
            CREATE TABLE a_child(id INTEGER PRIMARY KEY,k1 TEXT,k2 INTEGER,FOREIGN KEY(k1,k2) REFERENCES z_parent(k1,k2));";
        let source = database_source(&format!(
            "{schema} INSERT INTO z_parent VALUES('key',2);
            INSERT INTO a_child VALUES(1,'key',2),(2,'absent',NULL);"
        ));
        let (_db_dir, db) = current_db_in_temp();
        db.connection().unwrap().execute_batch(schema).unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            3
        );
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
    }

    fn assert_review_timestamp_bounds(first: &str, second: &str, created: &str, updated: &str) {
        let source = database_source(&format!("CREATE TABLE conversation_messages(
            id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,content TEXT,created_at TEXT);
            INSERT INTO conversation_messages VALUES(1,'s','user','one','{first}'),(2,'s','assistant','two','{second}');"));
        let (_db_dir, db) = current_db_in_temp();
        let before = fs::read(source.path().join("stock_analysis.db")).unwrap();
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            3
        );
        let stamps: (String, String) = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT created_at,updated_at FROM conversation_sessions WHERE id='s'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stamps, (created.into(), updated.into()));
        assert_eq!(
            database_apply(&db, source.path())
                .imported
                .database
                .unwrap()
                .rows_total,
            0
        );
        assert_foreign_keys_valid(&db);
        assert_eq!(
            fs::read(source.path().join("stock_analysis.db")).unwrap(),
            before
        );
    }

    #[test]
    fn review_derives_timestamp_bounds_by_offset_instant() {
        assert_review_timestamp_bounds(
            "2026-12-27T02:00:00+02:00",
            "2026-12-27T01:00:00Z",
            "2026-12-27T02:00:00+02:00",
            "2026-12-27T01:00:00Z",
        );
    }

    #[test]
    fn review_derives_mixed_sqlite_fractional_and_rfc3339_bounds() {
        assert_review_timestamp_bounds(
            "2026-12-27T01:00:00Z",
            "2026-12-27 23:00:00.123",
            "2026-12-27T01:00:00Z",
            "2026-12-27 23:00:00.123",
        );
    }

    #[test]
    fn finalreview_derives_parent_from_naive_t_timestamp_as_utc() {
        assert_review_timestamp_bounds(
            "2026-12-27T12:00:00",
            "2026-12-27T11:30:00Z",
            "2026-12-27T11:30:00Z",
            "2026-12-27T12:00:00",
        );
    }

    #[test]
    fn finalreview_derives_parent_from_fractional_naive_t_timestamp_as_utc() {
        assert_review_timestamp_bounds(
            "2026-12-27T12:00:00.123",
            "2026-12-27 12:00:00.122",
            "2026-12-27 12:00:00.122",
            "2026-12-27T12:00:00.123",
        );
    }

    #[test]
    fn review_timestamp_ties_are_deterministic_and_preserve_source_strings() {
        assert_review_timestamp_bounds(
            "2026-12-27T01:00:00Z",
            "2026-12-27 01:00:00",
            "2026-12-27 01:00:00",
            "2026-12-27T01:00:00Z",
        );
        assert_review_timestamp_bounds(
            "2026-12-27 01:00:00",
            "2026-12-27T01:00:00Z",
            "2026-12-27 01:00:00",
            "2026-12-27T01:00:00Z",
        );
    }

    #[test]
    fn review_rejects_invalid_inferred_timestamps_before_writes() {
        for stamp in ["not-a-timestamp", "2026-02-30 12:00:00", "2026-12-27"] {
            let source = database_source(&format!(
                "CREATE TABLE conversation_messages(
                id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,content TEXT,created_at TEXT);
                INSERT INTO conversation_messages VALUES(1,'s','user','hello','{stamp}');"
            ));
            let (db_dir, db) = current_db_in_temp();
            let err = assert_review_rejection(&db, source.path(), db_dir.path());
            let ImportError::Validation(errors) = err else {
                panic!("expected validation: {err:?}");
            };
            assert!(errors
                .iter()
                .any(|e| e.contains("conversation_messages.created_at")));
            assert_eq!(table_count(&db, "conversation_sessions"), 0);
            assert_eq!(table_count(&db, "conversation_messages"), 0);
        }
    }

    const PORTFOLIO_TABLES: &[&str] = &[
        "portfolio_accounts",
        "portfolio_trades",
        "portfolio_cash_ledger",
        "portfolio_corporate_actions",
        "portfolio_positions",
        "portfolio_position_lots",
        "portfolio_daily_snapshots",
    ];

    const PORTFOLIO_SOURCE_SCHEMA: &str = r#"
        CREATE TABLE portfolio_accounts (
            id INTEGER PRIMARY KEY AUTOINCREMENT, owner_id TEXT, name TEXT NOT NULL,
            broker TEXT, market TEXT NOT NULL DEFAULT 'cn',
            base_currency TEXT NOT NULL DEFAULT 'CNY', is_active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT, updated_at TEXT
        );
        CREATE TABLE portfolio_trades (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE,
            trade_uid TEXT, symbol TEXT NOT NULL, market TEXT NOT NULL DEFAULT 'cn',
            currency TEXT NOT NULL DEFAULT 'CNY', trade_date TEXT NOT NULL, side TEXT NOT NULL,
            quantity REAL NOT NULL, price REAL NOT NULL, fee REAL NOT NULL DEFAULT 0,
            tax REAL NOT NULL DEFAULT 0, note TEXT, dedup_hash TEXT, created_at TEXT,
            UNIQUE(account_id, trade_uid), UNIQUE(account_id, dedup_hash)
        );
        CREATE TABLE portfolio_cash_ledger (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE,
            event_date TEXT NOT NULL, direction TEXT NOT NULL, amount REAL NOT NULL,
            currency TEXT NOT NULL DEFAULT 'CNY', note TEXT, source_uid TEXT, created_at TEXT
        );
        CREATE TABLE portfolio_corporate_actions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE,
            symbol TEXT NOT NULL, market TEXT NOT NULL DEFAULT 'cn',
            currency TEXT NOT NULL DEFAULT 'CNY', effective_date TEXT NOT NULL,
            action_type TEXT NOT NULL, cash_dividend_per_share REAL, split_ratio REAL,
            note TEXT, created_at TEXT
        );
        CREATE TABLE portfolio_positions (
            id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL,
            cost_method TEXT NOT NULL DEFAULT 'fifo', symbol TEXT NOT NULL,
            market TEXT NOT NULL, currency TEXT NOT NULL, quantity REAL NOT NULL DEFAULT 0,
            avg_cost REAL NOT NULL DEFAULT 0, total_cost REAL NOT NULL DEFAULT 0,
            last_price REAL NOT NULL DEFAULT 0, market_value_base REAL NOT NULL DEFAULT 0,
            unrealized_pnl_base REAL NOT NULL DEFAULT 0,
            valuation_currency TEXT NOT NULL DEFAULT 'CNY', updated_at TEXT
        );
        CREATE TABLE portfolio_position_lots (
            id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL,
            cost_method TEXT NOT NULL DEFAULT 'fifo', symbol TEXT NOT NULL,
            market TEXT NOT NULL, currency TEXT NOT NULL, open_date TEXT NOT NULL,
            remaining_quantity REAL NOT NULL DEFAULT 0, unit_cost REAL NOT NULL DEFAULT 0,
            source_trade_id INTEGER, updated_at TEXT
        );
        CREATE TABLE portfolio_daily_snapshots (
            id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL,
            snapshot_date TEXT NOT NULL, cost_method TEXT NOT NULL DEFAULT 'fifo',
            base_currency TEXT NOT NULL DEFAULT 'CNY', total_cash REAL NOT NULL DEFAULT 0,
            total_market_value REAL NOT NULL DEFAULT 0, total_equity REAL NOT NULL DEFAULT 0,
            unrealized_pnl REAL NOT NULL DEFAULT 0, realized_pnl REAL NOT NULL DEFAULT 0,
            fee_total REAL NOT NULL DEFAULT 0, tax_total REAL NOT NULL DEFAULT 0,
            fx_stale INTEGER NOT NULL DEFAULT 0, payload TEXT, created_at TEXT, updated_at TEXT
        );
    "#;

    fn portfolio_source(setup_sql: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("stock_analysis.db")).unwrap();
        conn.execute_batch(PORTFOLIO_SOURCE_SCHEMA).unwrap();
        if !setup_sql.trim().is_empty() {
            conn.execute_batch(setup_sql).unwrap();
        }
        dir
    }

    fn legacy_positions_source(setup_sql: &str) -> tempfile::TempDir {
        const LEGACY_POSITIONS_SCHEMA: &str = r#"
            CREATE TABLE portfolio_accounts (
                id INTEGER PRIMARY KEY AUTOINCREMENT, owner_id TEXT, name TEXT NOT NULL,
                broker TEXT, market TEXT NOT NULL DEFAULT 'cn',
                base_currency TEXT NOT NULL DEFAULT 'CNY', is_active INTEGER NOT NULL DEFAULT 1,
                created_at TEXT, updated_at TEXT
            );
            CREATE TABLE portfolio_positions (
                id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL,
                symbol TEXT NOT NULL, market TEXT NOT NULL, currency TEXT NOT NULL,
                quantity REAL NOT NULL DEFAULT 0, avg_cost REAL NOT NULL DEFAULT 0,
                total_cost REAL NOT NULL DEFAULT 0, last_price REAL NOT NULL DEFAULT 0,
                market_value_base REAL NOT NULL DEFAULT 0,
                unrealized_pnl_base REAL NOT NULL DEFAULT 0, updated_at TEXT
            );
        "#;
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("stock_analysis.db")).unwrap();
        conn.execute_batch(LEGACY_POSITIONS_SCHEMA).unwrap();
        if !setup_sql.trim().is_empty() {
            conn.execute_batch(setup_sql).unwrap();
        }
        dir
    }

    fn add_strategy_and_env(source: &Path) {
        fs::write(source.join(".env"), "DSA_LOG_LEVEL=debug\n").unwrap();
        fs::create_dir_all(source.join("strategies")).unwrap();
        fs::write(
            source.join("strategies").join("momentum.yaml"),
            "name: momentum\ndescription: 动量策略\nanalysis_prompt: test\n",
        )
        .unwrap();
    }

    fn strategy_count(db: &Database) -> i64 {
        db.connection()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM agent_custom_strategies",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn assert_no_import_side_effects(db: &Database, db_dir: &Path) {
        assert!(load_system_config(db).is_empty());
        assert_eq!(strategy_count(db), 0);
        assert!(!db_dir.join("backups").exists());
    }

    fn seed_target_account(
        db: &Database,
        id: i64,
        name: &str,
        broker: &str,
        created_at: &str,
    ) {
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO portfolio_accounts \
                 (id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (?1, 'owner', ?2, ?3, 'cn', 'CNY', ?4)",
                rusqlite::params![id, name, broker, created_at],
            )
            .unwrap();
    }

    fn portfolio_row_counts(db: &Database) -> BTreeMap<String, i64> {
        let conn = db.connection().unwrap();
        PORTFOLIO_TABLES
            .iter()
            .map(|table| {
                let count: i64 = conn
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
                    .unwrap();
                ((*table).to_owned(), count)
            })
            .collect()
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
    fn apply_rejects_same_account_id_with_different_identity_before_any_write() {
        let source = tempfile::tempdir().unwrap();
        let source_conn = Connection::open(source.path().join("stock_analysis.db")).unwrap();
        source_conn
            .execute_batch(
                "CREATE TABLE portfolio_accounts (\
                     id INTEGER PRIMARY KEY AUTOINCREMENT, owner_id TEXT, name TEXT NOT NULL, \
                     broker TEXT, market TEXT NOT NULL DEFAULT 'cn', base_currency TEXT NOT NULL DEFAULT 'CNY', \
                     is_active INTEGER NOT NULL DEFAULT 1, created_at TEXT, updated_at TEXT);\
                 CREATE TABLE portfolio_trades (\
                     id INTEGER PRIMARY KEY AUTOINCREMENT, \
                     account_id INTEGER NOT NULL REFERENCES portfolio_accounts(id) ON DELETE CASCADE, \
                     trade_uid TEXT, symbol TEXT NOT NULL, market TEXT NOT NULL DEFAULT 'cn', \
                     currency TEXT NOT NULL DEFAULT 'CNY', trade_date TEXT NOT NULL, side TEXT NOT NULL, \
                     quantity REAL NOT NULL, price REAL NOT NULL, fee REAL NOT NULL DEFAULT 0, \
                     tax REAL NOT NULL DEFAULT 0, note TEXT, dedup_hash TEXT, created_at TEXT);\
                 INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency) \
                     VALUES (1, 'owner', '源账户 B', 'source-broker', 'cn', 'CNY');\
                 INSERT INTO portfolio_trades(id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash) \
                     VALUES (77, 1, 'source-trade-1', '600519', '2026-01-02', 'buy', 100.0, 1500.0, 'source-hash-1');",
            )
            .unwrap();
        drop(source_conn);

        let (db_dir, db) = current_db_in_temp();
        {
            let conn = db.connection().unwrap();
            conn.execute(
                "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency) \
                 VALUES (1, 'owner', '目标账户 A', 'target-broker', 'cn', 'CNY')",
                [],
            )
            .unwrap();
        }
        let before = {
            let conn = db.connection().unwrap();
            let account: String = conn
                .query_row(
                    "SELECT name FROM portfolio_accounts WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let trade_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM portfolio_trades", [], |row| row.get(0))
                .unwrap();
            (account, trade_count)
        };

        let result = apply(
            &db,
            source.path(),
            Some(&["database".to_string()]),
            true,
        );

        let after = {
            let conn = db.connection().unwrap();
            let account: String = conn
                .query_row(
                    "SELECT name FROM portfolio_accounts WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let trades: Vec<(i64, i64, String)> = conn
                .prepare(
                    "SELECT t.id, t.account_id, a.name FROM portfolio_trades t \
                     JOIN portfolio_accounts a ON a.id = t.account_id",
                )
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            (account, trades)
        };
        let conflicts = match result {
            Err(ImportError::IdentityConflict(conflicts)) => conflicts,
            other => panic!(
                "same account id with a different identity must be rejected; got {other:?}; \
                 before={before:?}; after={after:?}"
            ),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_accounts");
        assert_eq!(
            conflicts[0].kind,
            IdentityConflictKind::SamePrimaryKeyDifferentIdentity
        );
        assert_eq!(conflicts[0].key.get("id"), Some(&json!(1)));
        assert_eq!(conflicts[0].fields, vec!["name", "broker"]);

        assert!(
            after.1.is_empty(),
            "source trade must not be attached to target account {}: {after:?}",
            after.0
        );
        assert_eq!(before, (after.0, 0));
        assert!(!db_dir.path().join("backups").exists());
        assert!(load_system_config(&db).is_empty());
    }

    #[test]
    fn apply_accepts_same_account_id_with_same_identity_and_is_idempotent() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_trades(id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash, created_at) \
                 VALUES (10, 1, 'src-uid-10', '600519', '2026-01-02', 'buy', 100.0, 1500.0, 'src-hash-10', '2026-01-02T00:00:00Z');\
             INSERT INTO portfolio_cash_ledger(id, account_id, event_date, direction, amount, source_uid, created_at) \
                 VALUES (20, 1, '2026-01-01', 'in', 1000.0, 'cash-uid-20', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_position_lots(id, account_id, symbol, market, currency, open_date, remaining_quantity, unit_cost, source_trade_id) \
                 VALUES (30, 1, '600519', 'cn', 'CNY', '2026-01-02', 100.0, 1500.0, 10);",
        );
        let (_db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        // Lifecycle metadata is intentionally excluded from account identity.
        db.connection()
            .unwrap()
            .execute(
                "UPDATE portfolio_accounts SET is_active = 0, updated_at = '2026-01-03T00:00:00Z' WHERE id = 1",
                [],
            )
            .unwrap();

        let result = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let database = result.imported.database.unwrap();
        assert_eq!(database.tables["portfolio_accounts"], 0);
        assert_eq!(database.tables["portfolio_trades"], 1);
        assert_eq!(database.tables["portfolio_cash_ledger"], 1);
        assert_eq!(database.tables["portfolio_position_lots"], 1);
        assert_eq!(database.rows_total, 3);
        {
            let conn = db.connection().unwrap();
            let (name, is_active): (String, i64) = conn
                .query_row(
                    "SELECT name, is_active FROM portfolio_accounts WHERE id = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(name, "账户 A");
            assert_eq!(is_active, 0);
            let trade_account: i64 = conn
                .query_row(
                    "SELECT account_id FROM portfolio_trades WHERE id = 10",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(trade_account, 1);
            let (lot_account, source_trade_id): (i64, i64) = conn
                .query_row(
                    "SELECT account_id, source_trade_id FROM portfolio_position_lots WHERE id = 30",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!((lot_account, source_trade_id), (1, 10));
        }

        let again = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        assert_eq!(again.imported.database.unwrap().rows_total, 0);
        assert_eq!(portfolio_row_counts(&db)["portfolio_trades"], 1);
        assert_eq!(portfolio_row_counts(&db)["portfolio_position_lots"], 1);
    }

    #[test]
    fn apply_rejects_account_conflict_before_attaching_any_portfolio_child() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '源账户 B', 'source-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_trades(id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash) \
                 VALUES (10, 1, 'src-uid', '600519', '2026-01-02', 'buy', 100.0, 1500.0, 'src-hash');\
             INSERT INTO portfolio_cash_ledger(id, account_id, event_date, direction, amount, source_uid) \
                 VALUES (20, 1, '2026-01-01', 'in', 1000.0, 'cash-uid');\
             INSERT INTO portfolio_corporate_actions(id, account_id, symbol, effective_date, action_type) \
                 VALUES (25, 1, '600519', '2026-01-03', 'dividend');\
             INSERT INTO portfolio_positions(id, account_id, symbol, market, currency) \
                 VALUES (30, 1, '600519', 'cn', 'CNY');\
             INSERT INTO portfolio_position_lots(id, account_id, symbol, market, currency, open_date, source_trade_id) \
                 VALUES (40, 1, '600519', 'cn', 'CNY', '2026-01-02', 10);\
             INSERT INTO portfolio_daily_snapshots(id, account_id, snapshot_date) \
                 VALUES (50, 1, '2026-01-02');",
        );
        let (db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "目标账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        let before = portfolio_row_counts(&db);

        let err = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_accounts");
        assert_eq!(
            conflicts[0].kind,
            IdentityConflictKind::SamePrimaryKeyDifferentIdentity
        );
        assert_eq!(before, portfolio_row_counts(&db));
        assert_eq!(
            portfolio_row_counts(&db)["portfolio_accounts"],
            1,
            "target account must remain untouched"
        );
        assert!(!db_dir.path().join("backups").exists());
    }

    #[test]
    fn apply_rejects_child_account_reference_without_source_parent_identity() {
        let source = portfolio_source(
            "INSERT INTO portfolio_positions(id, account_id, symbol, market, currency) \
                 VALUES (30, 1, '600519', 'cn', 'CNY');",
        );
        let (_db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "目标账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        let before = portfolio_row_counts(&db);

        let err = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_positions");
        assert_eq!(conflicts[0].kind, IdentityConflictKind::UnresolvedReference);
        assert_eq!(conflicts[0].fields, vec!["account_id"]);
        assert_eq!(conflicts[0].key.get("id"), Some(&json!(30)));
        assert_eq!(
            conflicts[0].referenced_table.as_deref(),
            Some("portfolio_accounts")
        );
        assert_eq!(
            conflicts[0]
                .referenced_key
                .as_ref()
                .and_then(|key| key.get("id")),
            Some(&json!(1))
        );
        assert_eq!(before, portfolio_row_counts(&db));
        assert_eq!(portfolio_row_counts(&db)["portfolio_positions"], 0);
    }

    #[test]
    fn apply_rejects_child_reference_when_parent_is_only_a_natural_key_duplicate() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_trades(id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash, note, created_at) \
                 VALUES (77, 1, 'dup-uid', '600519', '2026-01-02', 'buy', 100.0, 100.0, 'dup-hash', 'source-note', 'source-time');\
             INSERT INTO portfolio_position_lots(id, account_id, symbol, market, currency, open_date, source_trade_id) \
                 VALUES (30, 1, '600519', 'cn', 'CNY', '2026-01-02', 77);",
        );
        let (_db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        db.connection()
            .unwrap()
            .execute_batch(
                "INSERT INTO portfolio_trades \
                     (id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash, note, created_at) \
                     VALUES (5, 1, 'dup-uid', '600519', '2026-01-02', 'buy', 100.0, 100.0, 'dup-hash', 'target-note', 'target-time');",
            )
            .unwrap();
        let before = portfolio_row_counts(&db);

        let err = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_position_lots");
        assert_eq!(conflicts[0].kind, IdentityConflictKind::UnresolvedReference);
        assert_eq!(conflicts[0].fields, vec!["source_trade_id"]);
        assert_eq!(
            conflicts[0].referenced_table.as_deref(),
            Some("portfolio_trades")
        );
        assert_eq!(
            conflicts[0]
                .referenced_key
                .as_ref()
                .and_then(|key| key.get("id")),
            Some(&json!(77))
        );
        assert_eq!(before, portfolio_row_counts(&db));
        assert_eq!(portfolio_row_counts(&db)["portfolio_trades"], 1);
        assert_eq!(portfolio_row_counts(&db)["portfolio_position_lots"], 0);
    }

    #[test]
    fn apply_rejects_trade_uid_collision_with_different_identity() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_trades(id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash) \
                 VALUES (6, 1, 'dup-uid', '600519', '2026-01-02', 'buy', 100.0, 200.0, 'dup-hash');",
        );
        let (_db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO portfolio_trades \
                 (id, account_id, trade_uid, symbol, trade_date, side, quantity, price, dedup_hash) \
                 VALUES (5, 1, 'dup-uid', '600519', '2026-01-02', 'buy', 100.0, 100.0, 'dup-hash')",
                [],
            )
            .unwrap();
        let before = portfolio_row_counts(&db);

        let err = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_trades");
        assert_eq!(
            conflicts[0].kind,
            IdentityConflictKind::SameUniqueKeyDifferentIdentity
        );
        assert!(conflicts[0].fields.iter().any(|field| field == "price"));
        assert_eq!(before, portfolio_row_counts(&db));
    }

    #[test]
    fn apply_keeps_natural_key_dedup_for_identical_rows_with_different_ids() {
        let source = tempfile::tempdir().unwrap();
        let source_conn = Connection::open(source.path().join("stock_analysis.db")).unwrap();
        source_conn
            .execute_batch(
                "CREATE TABLE stock_daily (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, date TEXT NOT NULL, close REAL);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (5, '600519', '2026-01-02', 1500.0);",
            )
            .unwrap();
        drop(source_conn);
        let (_db_dir, db) = current_db_in_temp();
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO stock_daily(id, code, date, close) VALUES (100, '600519', '2026-01-02', 1500.0)",
                [],
            )
            .unwrap();

        let result = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let database = result.imported.database.unwrap();
        assert_eq!(database.rows_total, 0);
        assert_eq!(database.tables["stock_daily"], 0);
        let rows: Vec<(i64, String)> = db
            .connection()
            .unwrap()
            .prepare("SELECT id, code FROM stock_daily ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, vec![(100, "600519".to_string())]);
    }

    #[test]
    fn apply_identity_conflict_prevents_cross_kind_writes_and_backup() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '源账户 B', 'source-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');",
        );
        fs::write(source.path().join(".env"), "DSA_LOG_LEVEL=debug\n").unwrap();
        fs::create_dir_all(source.path().join("strategies")).unwrap();
        let strategy_path = source.path().join("strategies").join("momentum.yaml");
        fs::write(
            &strategy_path,
            "name: momentum\ndescription: 动量策略\nanalysis_prompt: test\n",
        )
        .unwrap();
        let source_env_before = fs::read(source.path().join(".env")).unwrap();
        let source_strategy_before = fs::read(&strategy_path).unwrap();

        let (db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "目标账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        let kinds = vec![
            "strategies".to_string(),
            "env".to_string(),
            "database".to_string(),
        ];
        let err = apply(&db, source.path(), Some(&kinds), true).unwrap_err();
        assert!(matches!(err, ImportError::IdentityConflict(_)), "{err:?}");
        assert!(load_system_config(&db).is_empty());
        let strategy_count: i64 = db
            .connection()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM agent_custom_strategies",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(strategy_count, 0);
        assert_eq!(portfolio_row_counts(&db)["portfolio_accounts"], 1);
        assert!(!db_dir.path().join("backups").exists());
        assert_eq!(fs::read(source.path().join(".env")).unwrap(), source_env_before);
        assert_eq!(fs::read(&strategy_path).unwrap(), source_strategy_before);
    }

    #[test]
    fn merge_database_rolls_back_earlier_writes_when_a_later_row_fails() {
        let source = tempfile::tempdir().unwrap();
        let source_conn = Connection::open(source.path().join("stock_analysis.db")).unwrap();
        source_conn
            .execute_batch(
                "CREATE TABLE analysis_history (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT, name TEXT, created_at TEXT);\
                 INSERT INTO analysis_history(id, code, name, created_at) VALUES (1, '600519', '贵州茅台', '2026-01-02T00:00:00Z');\
                 CREATE TABLE stock_daily (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT, date TEXT, close REAL);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (1, NULL, '2026-01-02', 1500.0);",
            )
            .unwrap();
        drop(source_conn);
        let (_db_dir, db) = current_db_in_temp();

        let err = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap_err();
        match err {
            ImportError::IdentityConflict(conflicts) => {
                assert_eq!(conflicts.len(), 1);
                assert_eq!(
                    conflicts[0].kind,
                    IdentityConflictKind::UnexpectedConstraintConflict
                );
            }
            ImportError::Sqlite(_) => {}
            other => panic!("expected a constraint failure, got {other:?}"),
        }
        let history_count: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM analysis_history", [], |row| row.get(0))
            .unwrap();
        let daily_count: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM stock_daily", [], |row| row.get(0))
            .unwrap();
        assert_eq!(history_count, 0, "earlier insert must roll back");
        assert_eq!(daily_count, 0);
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
    #[test]
    fn apply_dedups_identical_cash_row_matched_by_partial_unique_index() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_cash_ledger(id, account_id, event_date, direction, amount, source_uid) \
                 VALUES (5, 1, '2026-01-02', 'deposit', 100.0, 'cash-uid-1');",
        );
        let (_db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO portfolio_cash_ledger \
                 (id, account_id, event_date, direction, amount, source_uid) \
                 VALUES (100, 1, '2026-01-02', 'deposit', 100.0, 'cash-uid-1')",
                [],
            )
            .unwrap();
        let before = portfolio_row_counts(&db);

        let result = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let database = result.imported.database.unwrap();
        assert_eq!(database.rows_total, 0);
        assert_eq!(database.tables["portfolio_cash_ledger"], 0);
        assert_eq!(before, portfolio_row_counts(&db));
    }

    #[test]
    fn apply_rejects_partial_unique_cash_identity_conflict_before_side_effects() {
        let source = portfolio_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_cash_ledger(id, account_id, event_date, direction, amount, source_uid) \
                 VALUES (5, 1, '2026-01-02', 'deposit', 99.0, 'cash-uid-1');",
        );
        add_strategy_and_env(source.path());
        let (db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO portfolio_cash_ledger \
                 (id, account_id, event_date, direction, amount, source_uid) \
                 VALUES (100, 1, '2026-01-02', 'deposit', 100.0, 'cash-uid-1')",
                [],
            )
            .unwrap();
        let before = portfolio_row_counts(&db);
        let kinds = vec![
            "strategies".to_string(),
            "env".to_string(),
            "database".to_string(),
        ];

        let err = apply(&db, source.path(), Some(&kinds), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_cash_ledger");
        assert_eq!(
            conflicts[0].kind,
            IdentityConflictKind::SameUniqueKeyDifferentIdentity
        );
        assert_eq!(
            conflicts[0].key,
            BTreeMap::from([
                ("account_id".to_string(), json!(1)),
                ("source_uid".to_string(), json!("cash-uid-1")),
            ])
        );
        assert!(conflicts[0].fields.iter().any(|field| field == "amount"));
        assert_eq!(before, portfolio_row_counts(&db));
        assert_no_import_side_effects(&db, db_dir.path());
    }

    #[test]
    fn apply_dedups_identical_incoming_rows_before_inserting() {
        let source = tempfile::tempdir().unwrap();
        let source_conn = Connection::open(source.path().join("stock_analysis.db")).unwrap();
        source_conn
            .execute_batch(
                "CREATE TABLE stock_daily (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, date TEXT NOT NULL, close REAL);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (5, '600519', '2026-01-02', 1500.0);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (6, '600519', '2026-01-02', 1500.0);",
            )
            .unwrap();
        drop(source_conn);
        let (_db_dir, db) = current_db_in_temp();

        let result = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let database = result.imported.database.unwrap();
        assert_eq!(database.rows_total, 1);
        assert_eq!(database.tables["stock_daily"], 1);
        let rows: Vec<i64> = db
            .connection()
            .unwrap()
            .prepare("SELECT id FROM stock_daily ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, vec![5]);
    }

    #[test]
    fn apply_rejects_conflicting_incoming_rows_before_side_effects() {
        let source = tempfile::tempdir().unwrap();
        let source_conn = Connection::open(source.path().join("stock_analysis.db")).unwrap();
        source_conn
            .execute_batch(
                "CREATE TABLE stock_daily (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, date TEXT NOT NULL, close REAL);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (5, '600519', '2026-01-02', 1500.0);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (6, '600519', '2026-01-02', 1600.0);",
            )
            .unwrap();
        drop(source_conn);
        add_strategy_and_env(source.path());
        let (db_dir, db) = current_db_in_temp();
        let kinds = vec![
            "strategies".to_string(),
            "env".to_string(),
            "database".to_string(),
        ];

        let err = apply(&db, source.path(), Some(&kinds), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "stock_daily");
        assert_eq!(
            conflicts[0].kind,
            IdentityConflictKind::SameUniqueKeyDifferentIdentity
        );
        assert_eq!(
            conflicts[0].key,
            BTreeMap::from([
                ("code".to_string(), json!("600519")),
                ("date".to_string(), json!("2026-01-02")),
            ])
        );
        assert!(conflicts[0].fields.iter().any(|field| field == "close"));
        let daily_count: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM stock_daily", [], |row| row.get(0))
            .unwrap();
        assert_eq!(daily_count, 0);
        assert_no_import_side_effects(&db, db_dir.path());
    }

    #[test]
    fn apply_reimport_is_idempotent_across_numeric_to_real_affinity() {
        let source = tempfile::tempdir().unwrap();
        let source_conn = Connection::open(source.path().join("stock_analysis.db")).unwrap();
        source_conn
            .execute_batch(
                "CREATE TABLE stock_daily (id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, date TEXT NOT NULL, close NUMERIC);\
                 INSERT INTO stock_daily(id, code, date, close) VALUES (5, '600519', '2026-01-02', 1500);",
            )
            .unwrap();
        drop(source_conn);
        let (_db_dir, db) = current_db_in_temp();

        let first = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let first_database = first.imported.database.unwrap();
        assert_eq!(first_database.rows_total, 1);
        assert_eq!(first_database.tables["stock_daily"], 1);
        let stored_type: String = db
            .connection()
            .unwrap()
            .query_row("SELECT typeof(close) FROM stock_daily", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored_type, "real");

        let second = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let second_database = second.imported.database.unwrap();
        assert_eq!(second_database.rows_total, 0);
        assert_eq!(second_database.tables["stock_daily"], 0);
        let count: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM stock_daily", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn apply_uses_target_defaults_for_legacy_position_dedup_and_conflict() {
        let source = legacy_positions_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_positions(id, account_id, symbol, market, currency, quantity) \
                 VALUES (5, 1, '600519', 'cn', 'CNY', 100.0);",
        );
        let (_db_dir, db) = current_db_in_temp();
        seed_target_account(
            &db,
            1,
            "账户 A",
            "target-broker",
            "2026-01-01T00:00:00Z",
        );
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO portfolio_positions(id, account_id, symbol, market, currency, quantity) \
                 VALUES (100, 1, '600519', 'cn', 'CNY', 100.0)",
                [],
            )
            .unwrap();
        let before = portfolio_row_counts(&db);

        let result = apply(&db, source.path(), Some(&["database".to_string()]), true).unwrap();
        let database = result.imported.database.unwrap();
        assert_eq!(database.rows_total, 0);
        assert_eq!(database.tables["portfolio_positions"], 0);
        assert_eq!(before, portfolio_row_counts(&db));

        let conflict_source = legacy_positions_source(
            "INSERT INTO portfolio_accounts(id, owner_id, name, broker, market, base_currency, created_at) \
                 VALUES (1, 'owner', '账户 A', 'target-broker', 'cn', 'CNY', '2026-01-01T00:00:00Z');\
             INSERT INTO portfolio_positions(id, account_id, symbol, market, currency, quantity) \
                 VALUES (5, 1, '600519', 'cn', 'CNY', 200.0);",
        );
        add_strategy_and_env(conflict_source.path());
        let backups_before = fs::read_dir(_db_dir.path().join("backups"))
            .unwrap()
            .count();
        let kinds = vec![
            "strategies".to_string(),
            "env".to_string(),
            "database".to_string(),
        ];
        let err = apply(&db, conflict_source.path(), Some(&kinds), true).unwrap_err();
        let conflicts = match err {
            ImportError::IdentityConflict(conflicts) => conflicts,
            other => panic!("expected identity conflict, got {other:?}"),
        };
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].table, "portfolio_positions");
        assert_eq!(
            conflicts[0].kind,
            IdentityConflictKind::SameUniqueKeyDifferentIdentity
        );
        assert_eq!(
            conflicts[0].key,
            BTreeMap::from([
                ("account_id".to_string(), json!(1)),
                ("symbol".to_string(), json!("600519")),
                ("market".to_string(), json!("cn")),
                ("currency".to_string(), json!("CNY")),
                ("cost_method".to_string(), json!("fifo")),
            ])
        );
        assert!(conflicts[0].fields.iter().any(|field| field == "quantity"));
        assert_eq!(before, portfolio_row_counts(&db));
        assert!(load_system_config(&db).is_empty());
        assert_eq!(strategy_count(&db), 0);
        assert_eq!(
            fs::read_dir(_db_dir.path().join("backups"))
                .unwrap()
                .count(),
            backups_before,
            "conflict must not create another backup"
        );
    }

}
