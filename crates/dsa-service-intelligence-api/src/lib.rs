//! Intelligence source and item API backed by `intelligence_sources` /
//! `intelligence_items` and the shared HTTP transport.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, TimeZone, Utc};
use dsa_service_api::{ApiError, ApiState};
use dsa_service_http::HttpClient;
use dsa_service_llm_api::LlmProbe;
use dsa_service_storage::Database;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use search_core::{SearchError, SearchRegistry, SearchRequest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const NULL_SCOPE_SENTINEL: &str = "__dsa_null_scope_value__";
const RETENTION_DAYS: i64 = 30;

const SOURCE_TYPES: &[&str] = &["rss", "atom", "newsnow", "search"];
const SCOPE_TYPES: &[&str] = &["symbol", "market", "sector"];
const MARKETS: &[&str] = &["cn", "hk", "us", "jp", "kr", "tw", "au", "global"];

#[derive(Debug, Clone)]
struct SourceTemplate {
    template_id: &'static str,
    name: &'static str,
    source_type: &'static str,
    url: &'static str,
    scope_type: &'static str,
    market: &'static str,
    description: &'static str,
}

const BUILTIN_TEMPLATES: &[SourceTemplate] = &[
    SourceTemplate {
        template_id: "sec-company-news",
        name: "SEC Latest Filings",
        source_type: "rss",
        url: "https://www.sec.gov/news/pressreleases.rss",
        scope_type: "market",
        market: "us",
        description: "SEC official press release RSS feed for US market evidence.",
    },
    SourceTemplate {
        template_id: "hkex-news",
        name: "HKEX Market News",
        source_type: "rss",
        url: "https://www.hkex.com.hk/Services/RSS-Feeds/News-Releases?sc_lang=en",
        scope_type: "market",
        market: "hk",
        description: "HKEX public news entry for Hong Kong market evidence. Test before enabling.",
    },
    SourceTemplate {
        template_id: "global-marketwatch",
        name: "MarketWatch Top Stories",
        source_type: "rss",
        url: "https://feeds.content.dowjones.io/public/rss/mw_topstories",
        scope_type: "market",
        market: "global",
        description: "Public market news RSS for global market context. Test before enabling.",
    },
    SourceTemplate {
        template_id: "newsnow-cls-hot",
        name: "NewsNow 财联社热门",
        source_type: "newsnow",
        url: "https://newsnow.busiyi.world/api/s?id=cls-hot",
        scope_type: "market",
        market: "cn",
        description: "NewsNow 财联社热门财经资讯，适合 A 股大盘和题材热点。",
    },
    SourceTemplate {
        template_id: "newsnow-xueqiu-hotstock",
        name: "NewsNow 雪球热门股票",
        source_type: "newsnow",
        url: "https://newsnow.busiyi.world/api/s?id=xueqiu-hotstock",
        scope_type: "market",
        market: "cn",
        description: "NewsNow 雪球热门股票，适合捕捉 A 股和港美股散户关注度。",
    },
    SourceTemplate {
        template_id: "newsnow-wallstreetcn-quick",
        name: "NewsNow 华尔街见闻快讯",
        source_type: "newsnow",
        url: "https://newsnow.busiyi.world/api/s?id=wallstreetcn-quick",
        scope_type: "market",
        market: "cn",
        description: "NewsNow 华尔街见闻快讯，适合宏观、商品和市场事件上下文。",
    },
    SourceTemplate {
        template_id: "newsnow-jin10",
        name: "NewsNow 金十数据",
        source_type: "newsnow",
        url: "https://newsnow.busiyi.world/api/s?id=jin10",
        scope_type: "market",
        market: "global",
        description: "NewsNow 金十数据实时财经消息，适合全球宏观和外盘事件。",
    },
    SourceTemplate {
        template_id: "newsnow-gelonghui",
        name: "NewsNow 格隆汇事件",
        source_type: "newsnow",
        url: "https://newsnow.busiyi.world/api/s?id=gelonghui",
        scope_type: "market",
        market: "hk",
        description: "NewsNow 格隆汇事件资讯，适合港股和中概股市场上下文。",
    },
    SourceTemplate {
        template_id: "search-market-news",
        name: "Search Market News",
        source_type: "search",
        url: "A股 市场 最新 新闻",
        scope_type: "market",
        market: "cn",
        description: "Search-provider backed market news query; requires a configured search provider.",
    },
];

#[derive(Debug, Clone, Serialize)]
struct Source {
    id: i64,
    name: String,
    source_type: String,
    url: String,
    enabled: bool,
    scope_type: String,
    scope_value: Option<String>,
    market: String,
    description: Option<String>,
    last_status: Option<String>,
    last_error: Option<String>,
    last_fetched_at: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
}

const SOURCE_COLUMNS: &str = "id, name, source_type, url, enabled, scope_type, scope_value, \
    market, description, last_status, last_error, last_fetched_at, created_at, updated_at";

fn source_from_row(row: &Row<'_>) -> rusqlite::Result<Source> {
    Ok(Source {
        id: row.get(0)?,
        name: row.get(1)?,
        source_type: row.get(2)?,
        url: row.get(3)?,
        enabled: row.get::<_, i64>(4)? != 0,
        scope_type: row.get(5)?,
        scope_value: row.get(6)?,
        market: row.get(7)?,
        description: row.get(8)?,
        last_status: row.get(9)?,
        last_error: row.get(10)?,
        last_fetched_at: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct SourceInput {
    name: String,
    url: String,
    query: Option<String>,
    source_type: String,
    enabled: bool,
    scope_type: String,
    scope_value: Option<String>,
    market: String,
    description: Option<String>,
}

impl Default for SourceInput {
    fn default() -> Self {
        Self {
            name: String::new(),
            url: String::new(),
            query: None,
            source_type: "rss".into(),
            enabled: true,
            scope_type: "market".into(),
            scope_value: None,
            market: "cn".into(),
            description: None,
        }
    }
}

fn validation_error(message: impl Into<String>) -> ApiError {
    ApiError::bad_request_code("validation_error", message)
}

fn json_rejection(error: JsonRejection) -> ApiError {
    validation_error(format!("invalid JSON body: {error}"))
}

fn normalize_source(mut input: SourceInput) -> Result<SourceInput, ApiError> {
    input.name = input.name.trim().to_owned();
    input.url = input.url.trim().to_owned();
    input.query = input
        .query
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    input.source_type = input.source_type.trim().to_ascii_lowercase();
    input.scope_type = input.scope_type.trim().to_ascii_lowercase();
    input.market = input.market.trim().to_ascii_lowercase();
    input.scope_value = input
        .scope_value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if input.source_type.is_empty() {
        input.source_type = "rss".into();
    }
    if input.scope_type.is_empty() {
        input.scope_type = "market".into();
    }
    if input.market.is_empty() {
        input.market = "cn".into();
    }
    if input.name.is_empty() || input.name.chars().count() > 100 {
        return Err(validation_error(
            "source name must be between 1 and 100 characters",
        ));
    }
    if !SOURCE_TYPES.contains(&input.source_type.as_str()) {
        return Err(validation_error(format!(
            "unsupported source_type: {}",
            input.source_type
        )));
    }
    if input.source_type == "search" {
        let query = input.query.take().unwrap_or_else(|| input.url.clone());
        let query = query.trim().to_owned();
        if query.is_empty() || query.chars().count() > 1000 {
            return Err(validation_error(
                "search query must be between 1 and 1000 characters",
            ));
        }
        input.url = query;
    } else {
        if input.url.is_empty() || input.url.chars().count() > 1000 {
            return Err(validation_error(
                "source url must be between 1 and 1000 characters",
            ));
        }
        if !(input.url.starts_with("http://") || input.url.starts_with("https://")) {
            return Err(validation_error("source url must use http or https"));
        }
    }
    if !SCOPE_TYPES.contains(&input.scope_type.as_str()) {
        return Err(validation_error(format!(
            "unsupported scope_type: {}",
            input.scope_type
        )));
    }
    if !MARKETS.contains(&input.market.as_str()) {
        return Err(validation_error(format!(
            "unsupported market: {}",
            input.market
        )));
    }
    if input.scope_value.as_ref().is_some_and(|value| value.chars().count() > 64) {
        return Err(validation_error("scope_value must be at most 64 characters"));
    }
    input.description = input
        .description
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    Ok(input)
}

fn database(state: &ApiState) -> Result<Arc<Database>, ApiError> {
    state
        .extension::<Database>()
        .ok_or_else(|| ApiError::service_unavailable("database is not attached"))
}

fn transport(state: &ApiState) -> Result<Arc<dyn HttpClient>, ApiError> {
    state
        .extension::<LlmProbe>()
        .map(|probe| probe.transport.clone())
        .ok_or_else(|| ApiError::service_unavailable("http transport is not attached"))
}

fn storage_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal_error(format!("storage: {error}"))
}

fn source_exists(conn: &Connection, name: &str) -> Result<bool, ApiError> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM intelligence_sources WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_error)?;
    Ok(existing.is_some())
}

fn insert_source(conn: &Connection, input: &SourceInput) -> Result<Source, ApiError> {
    if source_exists(conn, &input.name)? {
        return Err(validation_error(format!(
            "intelligence source already exists: {}",
            input.name
        )));
    }
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO intelligence_sources(name, source_type, url, enabled, scope_type, \
         scope_value, market, description, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![
            input.name,
            input.source_type,
            input.url,
            if input.enabled { 1 } else { 0 },
            input.scope_type,
            input.scope_value,
            input.market,
            input.description,
            now
        ],
    )
    .map_err(storage_error)?;
    let id = conn.last_insert_rowid();
    let source = conn
        .query_row(
            &format!("SELECT {SOURCE_COLUMNS} FROM intelligence_sources WHERE id = ?1"),
            [id],
            source_from_row,
        )
        .map_err(storage_error)?;
    Ok(source)
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SourceListQuery {
    enabled: Option<bool>,
    source_type: Option<String>,
    scope_type: Option<String>,
    market: Option<String>,
    page: Option<i64>,
    page_size: Option<i64>,
}

fn paging(page: Option<i64>, page_size: Option<i64>) -> (i64, i64) {
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(50).clamp(1, 100);
    (page, page_size)
}

async fn list_sources(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SourceListQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let (page, page_size) = paging(query.page, query.page_size);
    let mut filter_sql = String::from(" WHERE 1=1");
    let mut args: Vec<SqlValue> = Vec::new();
    if let Some(enabled) = query.enabled {
        filter_sql.push_str(" AND enabled = ?");
        args.push(SqlValue::Integer(if enabled { 1 } else { 0 }));
    }
    if let Some(source_type) = query
        .source_type
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND source_type = ?");
        args.push(SqlValue::Text(source_type));
    }
    if let Some(scope_type) = query
        .scope_type
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND scope_type = ?");
        args.push(SqlValue::Text(scope_type));
    }
    if let Some(market) = query
        .market
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND market = ?");
        args.push(SqlValue::Text(market));
    }
    let conn = db.connection().map_err(storage_error)?;
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM intelligence_sources{filter_sql}"),
            params_from_iter(args.iter()),
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    let mut page_args = args.clone();
    page_args.push(SqlValue::Integer(page_size));
    page_args.push(SqlValue::Integer((page - 1) * page_size));
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SOURCE_COLUMNS} FROM intelligence_sources{filter_sql} \
             ORDER BY id ASC LIMIT ? OFFSET ?"
        ))
        .map_err(storage_error)?;
    let items = stmt
        .query_map(params_from_iter(page_args.iter()), source_from_row)
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    })))
}

async fn create_source(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<SourceInput>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let normalized = normalize_source(input)?;
    let conn = db.connection().map_err(storage_error)?;
    let source = insert_source(&conn, &normalized)?;
    Ok(Json(serde_json::to_value(source).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TemplateQuery {
    source_type: Option<String>,
    market: Option<String>,
}

fn template_json(template: &SourceTemplate) -> Value {
    json!({
        "template_id": template.template_id,
        "name": template.name,
        "source_type": template.source_type,
        "url": template.url,
        "scope_type": template.scope_type,
        "scope_value": null,
        "market": template.market,
        "description": template.description,
    })
}

async fn list_templates(Query(query): Query<TemplateQuery>) -> Json<Value> {
    let market = query
        .market
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    let source_type = query
        .source_type
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    let items: Vec<Value> = BUILTIN_TEMPLATES
        .iter()
        .filter(|template| {
            market.as_deref().is_none_or(|m| template.market == m)
                && source_type
                    .as_deref()
                    .is_none_or(|t| template.source_type == t)
        })
        .map(template_json)
        .collect();
    Json(json!({ "total": items.len(), "items": items }))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct TemplateOverrides {
    name: Option<String>,
    enabled: Option<bool>,
    scope_type: Option<String>,
    scope_value: Option<String>,
    market: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SourceManagementRequest {
    source: Option<SourceInput>,
    template_id: Option<String>,
    overrides: TemplateOverrides,
}

fn source_from_template(
    template_id: &str,
    overrides: TemplateOverrides,
) -> Result<SourceInput, ApiError> {
    let Some(template) = BUILTIN_TEMPLATES
        .iter()
        .find(|template| template.template_id == template_id)
    else {
        return Err(ApiError::not_found(format!(
            "intelligence source template not found: {template_id}"
        )));
    };
    Ok(SourceInput {
        name: overrides
            .name
            .unwrap_or_else(|| template.name.to_owned()),
        url: template.url.to_owned(),
        query: None,
        source_type: template.source_type.to_owned(),
        enabled: overrides.enabled.unwrap_or(true),
        scope_type: overrides
            .scope_type
            .unwrap_or_else(|| template.scope_type.to_owned()),
        scope_value: overrides.scope_value,
        market: overrides
            .market
            .unwrap_or_else(|| template.market.to_owned()),
        description: overrides
            .description
            .or_else(|| Some(template.description.to_owned())),
    })
}

fn resolve_source_management(
    request: SourceManagementRequest,
) -> Result<SourceInput, ApiError> {
    match (request.source, request.template_id) {
        (Some(_), Some(_)) => Err(validation_error(
            "source and template_id cannot be provided together",
        )),
        (Some(source), None) => normalize_source(source),
        (None, Some(template_id)) => {
            normalize_source(source_from_template(&template_id, request.overrides)?)
        }
        (None, None) => Err(validation_error(
            "source or template_id is required",
        )),
    }
}

fn parse_optional_json<T: Default + for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, ApiError> {
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body)
        .map_err(|error| validation_error(format!("invalid JSON body: {error}")))
}

async fn create_from_template(
    State(state): State<Arc<ApiState>>,
    Path(template_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let overrides: TemplateOverrides = parse_optional_json(&body)?;
    let normalized = normalize_source(source_from_template(&template_id, overrides)?)?;
    let db = database(&state)?;
    let conn = db.connection().map_err(storage_error)?;
    let source = insert_source(&conn, &normalized)?;
    Ok(Json(serde_json::to_value(source).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct DefaultsBody {
    enabled: Option<bool>,
}

async fn create_defaults(
    State(state): State<Arc<ApiState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: DefaultsBody = parse_optional_json(&body)?;
    let enabled = request.enabled.unwrap_or(false);
    let db = database(&state)?;
    let conn = db.connection().map_err(storage_error)?;
    let mut items = Vec::new();
    let mut created_count = 0;
    for template in BUILTIN_TEMPLATES {
        if let Some(existing) = conn
            .query_row(
                &format!("SELECT {SOURCE_COLUMNS} FROM intelligence_sources WHERE name = ?1"),
                [template.name],
                source_from_row,
            )
            .optional()
            .map_err(storage_error)?
        {
            items.push(json!({ "created": false, "source": existing }));
            continue;
        }
        let input = SourceInput {
            name: template.name.to_owned(),
            url: template.url.to_owned(),
            query: None,
            source_type: template.source_type.to_owned(),
            enabled,
            scope_type: template.scope_type.to_owned(),
            scope_value: None,
            market: template.market.to_owned(),
            description: Some(template.description.to_owned()),
        };
        match insert_source(&conn, &normalize_source(input)?) {
            Ok(source) => {
                created_count += 1;
                items.push(json!({ "created": true, "source": source }));
            }
            Err(error) => return Err(error),
        }
    }
    let total = items.len();
    Ok(Json(json!({
        "items": items,
        "created_count": created_count,
        "total": total,
    })))
}

#[derive(Debug, Clone)]
struct FeedEntry {
    title: String,
    summary: Option<String>,
    url: String,
    source: Option<String>,
    published_at: Option<String>,
    provider: Option<String>,
}

impl FeedEntry {
    fn to_sample_json(&self) -> Value {
        json!({
            "title": self.title,
            "summary": self.summary,
            "url": self.url,
            "source": self.source,
            "published_at": self.published_at,
            "provider": self.provider,
        })
    }
}

fn strip_cdata(value: &str) -> String {
    let mut out = value.trim().to_owned();
    if let Some(start) = out.find("<![CDATA[") {
        if let Some(end) = out[start..].find("]]>") {
            out = out[start + 9..start + end].to_owned();
        }
    }
    out
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn strip_tags(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_tag = false;
    for ch in value.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out).trim().to_owned()
}

fn tag_text_candidates(block: &str, tags: &[&str]) -> Vec<String> {
    tags.iter()
        .filter_map(|tag| {
            let open = format!("<{tag}");
            let start = block.find(&open)?;
            let after = &block[start + open.len()..];
            let gt = after.find('>')?;
            let rest = &after[gt + 1..];
            let close = format!("</{tag}>");
            let end = rest.find(&close)?;
            let raw = strip_cdata(&rest[..end]);
            let text = strip_tags(&raw);
            (!text.is_empty()).then_some(text)
        })
        .collect()
}

fn tag_text(block: &str, tags: &[&str]) -> Option<String> {
    tag_text_candidates(block, tags).into_iter().next()
}

fn atom_link(block: &str) -> Option<String> {
    let start = block.find("<link")?;
    let after = &block[start..];
    let gt = after.find('>')?;
    let head = &after[..gt];
    if let Some(href_start) = head.find("href=") {
        let value = &head[href_start + 5..];
        let quote = value.chars().next()?;
        if quote == '"' || quote == '\'' {
            let rest = &value[1..];
            let end = rest.find(quote)?;
            return Some(decode_entities(&rest[..end]));
        }
    }
    tag_text(block, &["link"])
}

fn blocks<'a>(xml: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(open) {
        let after = &rest[start..];
        let Some(end) = after.find(close) else {
            break;
        };
        out.push(&after[..end + close.len()]);
        rest = &after[end + close.len()..];
    }
    out
}

fn normalize_published_at(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let parsed = DateTime::parse_from_rfc3339(value)
        .map(|date| date.with_timezone(&Utc))
        .or_else(|_| DateTime::parse_from_rfc2822(value).map(|date| date.with_timezone(&Utc)))
        .or_else(|_| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|date| Utc.from_utc_datetime(&date))
                .ok_or(())
        })
        .ok()?;
    Some(parsed.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn normalize_newsnow_timestamp(value: &Value) -> Option<String> {
    let millis = match value {
        Value::Number(number) => number.as_i64()?,
        Value::String(text) => text.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    Utc.timestamp_millis_opt(millis)
        .single()
        .map(|date| date.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn normalize_newsnow_date(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => normalize_published_at(text)
            .or_else(|| normalize_newsnow_timestamp(value)),
        Value::Number(_) => normalize_newsnow_timestamp(value),
        _ => None,
    }
}

fn parse_xml_feed(body: &str) -> Vec<FeedEntry> {
    let mut raw_blocks = blocks(body, "<item", "</item>");
    if raw_blocks.is_empty() {
        raw_blocks = blocks(body, "<entry", "</entry>");
    }
    raw_blocks
        .into_iter()
        .filter_map(|block| {
            let title = tag_text(block, &["title"]).unwrap_or_default();
            let url = tag_text(block, &["link"])
                .or_else(|| atom_link(block))
                .unwrap_or_default();
            if title.is_empty() && url.is_empty() {
                return None;
            }
            let summary = tag_text(block, &["description", "summary", "content"]);
            let published_at = tag_text_candidates(block, &["pubDate", "published", "updated"])
                .into_iter()
                .find_map(|value| normalize_published_at(&value));
            let source = tag_text(block, &["source"]);
            Some(FeedEntry {
                title,
                summary,
                url,
                source,
                published_at,
                provider: None,
            })
        })
        .collect()
}

fn parse_newsnow(body: &str) -> Vec<FeedEntry> {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| value.as_array());
    let Some(items) = items else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let url = ["url", "link", "mobileUrl"]
                .iter()
                .find_map(|key| item.get(*key).and_then(Value::as_str))
                .unwrap_or_default()
                .trim()
                .to_owned();
            if title.is_empty() && url.is_empty() {
                return None;
            }
            let summary = ["summary", "content", "snippet", "description"]
                .iter()
                .find_map(|key| item.get(*key).and_then(Value::as_str))
                .map(|text| text.trim().to_owned());
            let source = item
                .get("source")
                .or_else(|| item.get("sourceName"))
                .and_then(Value::as_str)
                .map(|text| text.trim().to_owned());
            let published_at = ["publishedAt", "pubDate", "time"]
                .iter()
                .find_map(|key| item.get(*key).and_then(normalize_newsnow_date))
                .or_else(|| item.get("timestamp").and_then(normalize_newsnow_timestamp));
            Some(FeedEntry {
                title,
                summary,
                url,
                source,
                published_at,
                provider: None,
            })
        })
        .collect()
}

fn fetch_entries(
    transport: &Arc<dyn HttpClient>,
    source_type: &str,
    url: &str,
    limit: usize,
) -> Result<Vec<FeedEntry>, String> {
    let response = transport.send("GET", url, None)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("upstream HTTP {}", response.status));
    }
    let mut entries = if source_type == "newsnow" {
        parse_newsnow(&response.body)
    } else {
        parse_xml_feed(&response.body)
    };
    entries.truncate(limit);
    Ok(entries)
}

#[derive(Debug)]
struct SourceFetchError {
    error: ApiError,
    message: String,
}

fn map_search_error(error: &SearchError) -> ApiError {
    match error {
        SearchError::NoProvider | SearchError::NotConfigured(_) => {
            ApiError::service_unavailable(error.to_string())
        }
        SearchError::InvalidRequest(_) => validation_error(error.to_string()),
        _ => ApiError::bad_gateway(format!("source fetch failed: {error}")),
    }
}

fn feed_entries_from_search(response: search_core::SearchResponse) -> Vec<FeedEntry> {
    let provider = Some(response.provider);
    response
        .results
        .into_iter()
        .map(|result| FeedEntry {
            title: result.title,
            summary: (!result.snippet.trim().is_empty()).then_some(result.snippet),
            url: result.url,
            source: (!result.source.trim().is_empty()).then_some(result.source),
            published_at: result
                .published_at
                .as_deref()
                .and_then(normalize_published_at),
            provider: provider.clone(),
        })
        .collect()
}

async fn fetch_search_entries(
    registry: SearchRegistry,
    query: String,
    limit: usize,
) -> Result<Vec<FeedEntry>, SourceFetchError> {
    let outcome = tokio::task::spawn_blocking(move || {
        registry.search_with(None, &SearchRequest::new(query, limit))
    })
    .await
    .map_err(|error| SourceFetchError {
        message: error.to_string(),
        error: ApiError::internal_error(error.to_string()),
    })?;
    match outcome {
        Ok(response) => Ok(feed_entries_from_search(response)),
        Err(error) => {
            let message = error.to_string();
            let api_error = map_search_error(&error);
            Err(SourceFetchError {
                error: api_error,
                message,
            })
        }
    }
}

async fn fetch_entries_for_source(
    state: &ApiState,
    source_type: &str,
    url_or_query: &str,
    limit: usize,
) -> Result<Vec<FeedEntry>, SourceFetchError> {
    if source_type == "search" {
        let Some(registry) = state.extension::<SearchRegistry>() else {
            let message = "search registry is not attached";
            return Err(SourceFetchError {
                error: ApiError::service_unavailable(message),
                message: message.to_owned(),
            });
        };
        return fetch_search_entries((*registry).clone(), url_or_query.to_owned(), limit).await;
    }
    let transport = transport(state).map_err(|error| SourceFetchError {
        message: "http transport is not attached".into(),
        error,
    })?;
    let source_type = source_type.to_owned();
    let url = url_or_query.to_owned();
    let outcome = tokio::task::spawn_blocking(move || {
        fetch_entries(&transport, &source_type, &url, limit)
    })
    .await
    .map_err(|error| SourceFetchError {
        message: error.to_string(),
        error: ApiError::internal_error(error.to_string()),
    })?;
    outcome.map_err(|message| SourceFetchError {
        error: ApiError::bad_gateway(format!("source fetch failed: {message}")),
        message,
    })
}

async fn test_source(
    State(state): State<Arc<ApiState>>,
    Json(input): Json<SourceInput>,
) -> Result<Json<Value>, ApiError> {
    let normalized = normalize_source(input)?;
    let entries = fetch_entries_for_source(&state, &normalized.source_type, &normalized.url, 5)
        .await
        .map_err(|failure| failure.error)?;
    let sample_items: Vec<Value> = entries.iter().map(FeedEntry::to_sample_json).collect();
    Ok(Json(json!({
        "ok": true,
        "source": {
            "name": normalized.name,
            "source_type": normalized.source_type,
            "url": normalized.url,
            "enabled": normalized.enabled,
            "scope_type": normalized.scope_type,
            "scope_value": normalized.scope_value,
            "market": normalized.market,
            "description": normalized.description,
        },
        "fetched_count": entries.len(),
        "sample_items": sample_items,
    })))
}

async fn validate_source(
    request: Result<Json<SourceManagementRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = request.map_err(json_rejection)?;
    let source = resolve_source_management(request)?;
    Ok(Json(json!({
        "valid": true,
        "source": source,
    })))
}

async fn preview_source(
    State(state): State<Arc<ApiState>>,
    request: Result<Json<SourceManagementRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = request.map_err(json_rejection)?;
    let source = resolve_source_management(request)?;
    let entries = fetch_entries_for_source(&state, &source.source_type, &source.url, 5)
        .await
        .map_err(|failure| failure.error)?;
    let sample_items: Vec<Value> = entries.iter().map(FeedEntry::to_sample_json).collect();
    Ok(Json(json!({
        "ok": true,
        "source": source,
        "fetched_count": entries.len(),
        "sample_items": sample_items,
    })))
}

async fn apply_source(
    State(state): State<Arc<ApiState>>,
    request: Result<Json<SourceManagementRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = request.map_err(json_rejection)?;
    let source = resolve_source_management(request)?;
    let db = database(&state)?;
    let conn = db.connection().map_err(storage_error)?;
    let source = insert_source(&conn, &source)?;
    Ok(Json(serde_json::to_value(source).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct FetchQuery {
    dry_run: bool,
}

fn upsert_items(
    conn: &Connection,
    source: &Source,
    entries: &[FeedEntry],
    fetched_at: &str,
) -> Result<usize, ApiError> {
    let mut saved = 0;
    let scope_value = source
        .scope_value
        .clone()
        .unwrap_or_else(|| NULL_SCOPE_SENTINEL.to_owned());
    for entry in entries {
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO intelligence_items(source_id, source_name, source_type, \
                 title, summary, url, source, published_at, fetched_at, scope_type, scope_value, \
                 market) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    source.id,
                    source.name,
                    source.source_type,
                    entry.title,
                    entry.summary,
                    entry.url,
                    entry.source,
                    entry.published_at,
                    fetched_at,
                    source.scope_type,
                    scope_value,
                    source.market,
                ],
            )
            .map_err(storage_error)?;
        saved += changed;
    }
    Ok(saved)
}

fn upsert_news_intel(
    conn: &Connection,
    source: &Source,
    entries: &[FeedEntry],
    fetched_at: &str,
) -> Result<usize, ApiError> {
    if source.source_type != "search" || source.scope_type != "symbol" {
        return Ok(0);
    }
    let Some(code) = source
        .scope_value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(0);
    };
    let code = code.to_ascii_uppercase();
    let query_id = format!("intelligence-{}", source.id);
    let mut saved = 0;
    for entry in entries {
        let provider = entry.provider.as_deref().unwrap_or("search");
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO news_intel(query_id, code, name, dimension, query, \
                 provider, title, snippet, url, source, published_date, fetched_at, query_source) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'intelligence_search')",
                params![
                    query_id,
                    code,
                    source.name,
                    "search",
                    source.url,
                    provider,
                    entry.title,
                    entry.summary,
                    entry.url,
                    entry.source,
                    entry.published_at,
                    fetched_at,
                ],
            )
            .map_err(storage_error)?;
        saved += changed;
    }
    Ok(saved)
}

fn apply_retention(conn: &Connection) -> Result<usize, ApiError> {
    let cutoff = (Utc::now() - Duration::days(RETENTION_DAYS)).to_rfc3339();
    conn.execute(
        "DELETE FROM intelligence_items WHERE fetched_at IS NOT NULL AND fetched_at < ?1",
        [cutoff],
    )
    .map_err(storage_error)
}

async fn fetch_source(
    State(state): State<Arc<ApiState>>,
    Path(source_id): Path<i64>,
    Query(query): Query<FetchQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let source = {
        let conn = db.connection().map_err(storage_error)?;
        conn.query_row(
            &format!("SELECT {SOURCE_COLUMNS} FROM intelligence_sources WHERE id = ?1"),
            [source_id],
            source_from_row,
        )
        .optional()
        .map_err(storage_error)?
        .ok_or_else(|| ApiError::not_found(format!("intelligence source not found: {source_id}")))?
    };
    if !source.enabled {
        return Err(validation_error(format!(
            "intelligence source is disabled: {source_id}"
        )));
    }
    let entries = match fetch_entries_for_source(&state, &source.source_type, &source.url, 100).await
    {
        Ok(entries) => entries,
        Err(failure) => {
            if !query.dry_run {
                let now = Utc::now().to_rfc3339();
                let conn = db.connection().map_err(storage_error)?;
                let _ = conn.execute(
                    "UPDATE intelligence_sources SET last_status = 'failed', last_error = ?1, \
                     updated_at = ?2 WHERE id = ?3",
                    params![failure.message, now, source.id],
                );
            }
            return Err(failure.error);
        }
    };
    let now = Utc::now().to_rfc3339();
    let conn = db.connection().map_err(storage_error)?;
    let saved = if query.dry_run {
        0
    } else {
        upsert_items(&conn, &source, &entries, &now)?
    };
    let news_saved = if query.dry_run {
        0
    } else {
        upsert_news_intel(&conn, &source, &entries, &now)?
    };
    let deleted = if query.dry_run {
        0
    } else {
        apply_retention(&conn)?
    };
    if !query.dry_run {
        conn.execute(
            "UPDATE intelligence_sources SET last_status = 'success', last_error = NULL, \
             last_fetched_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![now, source.id],
        )
        .map_err(storage_error)?;
    }
    let sample_items: Vec<Value> =
        entries.iter().take(5).map(FeedEntry::to_sample_json).collect();
    Ok(Json(json!({
        "ok": true,
        "source_id": source.id,
        "fetched_count": entries.len(),
        "saved_count": saved,
        "news_intel_saved_count": news_saved,
        "retention_deleted": deleted,
        "dry_run": query.dry_run,
        "sample_items": sample_items,
    })))
}

fn mark_source_failed(
    conn: &Connection,
    source_id: i64,
    message: &str,
    now: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE intelligence_sources SET last_status = 'failed', last_error = ?1, \
         updated_at = ?2 WHERE id = ?3",
        params![message, now, source_id],
    )
    .map_err(storage_error)?;
    Ok(())
}

fn mark_source_success(
    conn: &Connection,
    source_id: i64,
    now: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE intelligence_sources SET last_status = 'success', last_error = NULL, \
         last_fetched_at = ?1, updated_at = ?1 WHERE id = ?2",
        params![now, source_id],
    )
    .map_err(storage_error)?;
    Ok(())
}

fn append_status_persistence_error(message: String, result: Result<(), ApiError>) -> String {
    match result {
        Ok(()) => message,
        Err(error) => format!("{message}; status persistence failed: {error:?}"),
    }
}

async fn fetch_enabled(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let sources = {
        let conn = db.connection().map_err(storage_error)?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {SOURCE_COLUMNS} FROM intelligence_sources WHERE enabled = 1 ORDER BY id"
            ))
            .map_err(storage_error)?;
        stmt.query_map([], source_from_row)
            .map_err(storage_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_error)?
    };
    let mut results = Vec::new();
    let mut saved_total = 0usize;
    for source in &sources {
        let fetched =
            fetch_entries_for_source(&state, &source.source_type, &source.url, 100).await;
        let now = Utc::now().to_rfc3339();
        let conn = match db.connection() {
            Ok(conn) => conn,
            Err(error) => {
                results.push(json!({
                    "ok": false,
                    "source_id": source.id,
                    "error": error.to_string(),
                }));
                continue;
            }
        };
        match fetched {
            Err(failure) => {
                let fetch_message = failure.message;
                let message = append_status_persistence_error(
                    fetch_message.clone(),
                    mark_source_failed(&conn, source.id, &fetch_message, &now),
                );
                results.push(json!({
                    "ok": false,
                    "source_id": source.id,
                    "error": message,
                }));
            }
            Ok(entries) => {
                let persisted = (|| {
                    let saved = upsert_items(&conn, source, &entries, &now)?;
                    let news_saved = if source.source_type == "search" {
                        upsert_news_intel(&conn, source, &entries, &now)?
                    } else {
                        0
                    };
                    apply_retention(&conn)?;
                    Ok::<_, ApiError>((saved, news_saved))
                })();
                match persisted {
                    Err(error) => {
                        let message = format!("{error:?}");
                        let message = append_status_persistence_error(
                            message.clone(),
                            mark_source_failed(&conn, source.id, &message, &now),
                        );
                        results.push(json!({
                            "ok": false,
                            "source_id": source.id,
                            "error": message,
                        }));
                    }
                    Ok((saved, news_saved)) => {
                        saved_total += saved;
                        if let Err(error) = mark_source_success(&conn, source.id, &now) {
                            let message = format!("status persistence failed: {error:?}");
                            let message = append_status_persistence_error(
                                message.clone(),
                                mark_source_failed(&conn, source.id, &message, &now),
                            );
                            results.push(json!({
                                "ok": false,
                                "source_id": source.id,
                                "error": message,
                            }));
                        } else {
                            results.push(json!({
                                "ok": true,
                                "source_id": source.id,
                                "fetched_count": entries.len(),
                                "saved_count": saved,
                                "news_intel_saved_count": news_saved,
                            }));
                        }
                    }
                }
            }
        }
    }
    Ok(Json(json!({
        "ok": true,
        "source_count": sources.len(),
        "results": results,
        "saved_count": saved_total,
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ItemListQuery {
    scope_type: Option<String>,
    scope_value: Option<String>,
    market: Option<String>,
    query: Option<String>,
    days: Option<i64>,
    page: Option<i64>,
    page_size: Option<i64>,
}

fn item_from_row(row: &Row<'_>) -> rusqlite::Result<Value> {
    let scope_value: Option<String> = row.get(9)?;
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "source_id": row.get::<_, Option<i64>>(1)?,
        "source_name": row.get::<_, Option<String>>(2)?,
        "source_type": row.get::<_, String>(3)?,
        "title": row.get::<_, String>(4)?,
        "summary": row.get::<_, Option<String>>(5)?,
        "url": row.get::<_, String>(6)?,
        "source": row.get::<_, Option<String>>(7)?,
        "published_at": row.get::<_, Option<String>>(8)?,
        "scope_value": scope_value.filter(|value| value != NULL_SCOPE_SENTINEL),
        "scope_type": row.get::<_, String>(10)?,
        "fetched_at": row.get::<_, Option<String>>(11)?,
        "market": row.get::<_, String>(12)?,
    }))
}

async fn list_items(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<ItemListQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = database(&state)?;
    let (page, page_size) = paging(query.page, query.page_size);
    let mut filter_sql = String::from(" WHERE 1=1");
    let mut args: Vec<SqlValue> = Vec::new();
    if let Some(scope_type) = query
        .scope_type
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND scope_type = ?");
        args.push(SqlValue::Text(scope_type));
    }
    if let Some(scope_value) = query
        .scope_value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND scope_value = ?");
        args.push(SqlValue::Text(scope_value));
    }
    if let Some(market) = query
        .market
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND market = ?");
        args.push(SqlValue::Text(market));
    }
    if let Some(search) = query
        .query
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        filter_sql.push_str(" AND (title LIKE ? OR COALESCE(summary, '') LIKE ?)");
        let pattern = format!("%{search}%");
        args.push(SqlValue::Text(pattern.clone()));
        args.push(SqlValue::Text(pattern));
    }
    if let Some(days) = query.days.filter(|days| *days >= 1) {
        let cutoff = (Utc::now() - Duration::days(days)).to_rfc3339();
        filter_sql.push_str(" AND COALESCE(published_at, fetched_at, '') >= ?");
        args.push(SqlValue::Text(cutoff));
    }
    let conn = db.connection().map_err(storage_error)?;
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM intelligence_items{filter_sql}"),
            params_from_iter(args.iter()),
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    let mut page_args = args.clone();
    page_args.push(SqlValue::Integer(page_size));
    page_args.push(SqlValue::Integer((page - 1) * page_size));
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id, source_id, source_name, source_type, title, summary, url, source, \
             published_at, scope_value, scope_type, fetched_at, market \
             FROM intelligence_items{filter_sql} \
             ORDER BY COALESCE(published_at, fetched_at) DESC, id DESC LIMIT ? OFFSET ?"
        ))
        .map_err(storage_error)?;
    let items = stmt
        .query_map(params_from_iter(page_args.iter()), item_from_row)
        .map_err(storage_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage_error)?;
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    })))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SearchQuery {
    q: Option<String>,
    limit: Option<usize>,
}

fn require_search_registry(state: &ApiState) -> Result<SearchRegistry, ApiError> {
    state
        .extension::<SearchRegistry>()
        .map(|registry| (*registry).clone())
        .ok_or_else(|| ApiError::service_unavailable("search registry is not attached"))
}

fn run_search(
    registry: SearchRegistry,
    preferred: Option<String>,
    query: String,
    limit: usize,
) -> Result<search_core::SearchResponse, ApiError> {
    let outcome = registry.search_with(preferred.as_deref(), &SearchRequest::new(query, limit));
    outcome.map_err(|error| map_search_error(&error))
}

fn search_result_json(result: &search_core::SearchResult) -> Value {
    json!({
        "title": result.title,
        "url": result.url,
        "snippet": result.snippet,
        "source": result.source,
        "published_at": result.published_at,
        "provider": result.provider,
    })
}

async fn search(
    State(state): State<Arc<ApiState>>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let registry = require_search_registry(&state)?;
    let q = query.q.unwrap_or_default().trim().to_owned();
    if q.is_empty() {
        return Err(validation_error("q is required"));
    }
    let limit = query.limit.unwrap_or(10);
    if !(1..=50).contains(&limit) {
        return Err(validation_error("limit must be between 1 and 50"));
    }
    let response = tokio::task::spawn_blocking(move || run_search(registry, None, q, limit))
        .await
        .map_err(|error| ApiError::internal_error(error.to_string()))??;
    let results: Vec<Value> = response.results.iter().map(search_result_json).collect();
    Ok(Json(json!({
        "query": response.query,
        "provider": response.provider,
        "count": results.len(),
        "results": results,
    })))
}

fn parse_sentiment_score(snippet: &str) -> Option<f64> {
    let lower = snippet.to_lowercase();
    let index = lower.find("sentiment:")?;
    let rest = snippet[index + "sentiment:".len()..].trim_start();
    let token: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+'))
        .collect();
    token.parse::<f64>().ok()
}

async fn sentiment(
    State(state): State<Arc<ApiState>>,
    Path(stock_code): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let registry = require_search_registry(&state)?;
    let code = stock_code.trim().to_owned();
    if code.is_empty() || code.len() > 32 || !code.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-') {
        return Err(validation_error("invalid stock_code"));
    }
    let query = format!("{code} stock sentiment");
    let response = tokio::task::spawn_blocking(move || {
        run_search(registry, Some("sentiment".into()), query, 10)
    })
    .await
    .map_err(|error| ApiError::internal_error(error.to_string()))??;
    let items: Vec<Value> = response.results.iter().map(search_result_json).collect();
    let scores: Vec<f64> = response
        .results
        .iter()
        .filter_map(|result| parse_sentiment_score(&result.snippet))
        .collect();
    let score = (!scores.is_empty()).then(|| scores.iter().sum::<f64>() / scores.len() as f64);
    Ok(Json(json!({
        "stock_code": code,
        "provider": response.provider,
        "count": items.len(),
        "score": score,
        "items": items,
    })))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/intelligence/search", get(search))
        .route("/api/v1/intelligence/sentiment/{stock_code}", get(sentiment))
        .route(
            "/api/v1/intelligence/sources",
            get(list_sources).post(create_source),
        )
        .route(
            "/api/v1/intelligence/sources/templates",
            get(list_templates),
        )
        .route(
            "/api/v1/intelligence/sources/templates/{template_id}",
            post(create_from_template),
        )
        .route(
            "/api/v1/intelligence/sources/defaults",
            post(create_defaults),
        )
        .route("/api/v1/intelligence/sources/test", post(test_source))
        .route(
            "/api/v1/intelligence/sources/validate",
            post(validate_source),
        )
        .route(
            "/api/v1/intelligence/sources/preview",
            post(preview_source),
        )
        .route(
            "/api/v1/intelligence/sources/apply",
            post(apply_source),
        )
        .route(
            "/api/v1/intelligence/sources/fetch-enabled",
            post(fetch_enabled),
        )
        .route(
            "/api/v1/intelligence/sources/{source_id}/fetch",
            post(fetch_source),
        )
        .route("/api/v1/intelligence/items", get(list_items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{router_with, AuthState, DesktopProof};
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use search_core::{
        SearchProvider, SearchProviderDescriptor, SearchResponse, SearchResult,
    };
    use std::collections::HashMap;
    use std::sync::RwLock;
    use tower::ServiceExt;

    struct SearchStub {
        configured: bool,
    }

    impl SearchProvider for SearchStub {
        fn descriptor(&self) -> SearchProviderDescriptor {
            SearchProviderDescriptor {
                id: "stub".into(),
                plugin_id: "search.stub".into(),
                display_name: "Stub Search".into(),
                configured: self.configured,
                enabled: true,
                requires_key: false,
                priority: 10,
                endpoint: "https://search.example.test".into(),
            }
        }

        fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
            Ok(SearchResponse::ok(
                request.query.clone(),
                "stub",
                vec![SearchResult::new(
                    "Stub headline",
                    "https://example.com/stub",
                    "Stub snippet",
                    "Stub Source",
                )
                .with_published_at(Some("Wed, 30 Dec 2026 00:00:00 GMT".into()))],
            ))
        }
    }

    struct FailingSearchStub;

    impl SearchProvider for FailingSearchStub {
        fn descriptor(&self) -> SearchProviderDescriptor {
            SearchProviderDescriptor {
                id: "failing".into(),
                plugin_id: "search.failing".into(),
                display_name: "Failing Search".into(),
                configured: true,
                enabled: true,
                requires_key: false,
                priority: 10,
                endpoint: "https://search.example.test/failing".into(),
            }
        }

        fn search(&self, _request: &SearchRequest) -> Result<SearchResponse, SearchError> {
            Err(SearchError::Upstream("stub failure".into()))
        }
    }

    fn state() -> (Arc<ApiState>, Arc<FixtureTransport>) {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let transport = Arc::new(FixtureTransport::default());
        let state = ApiState::new(
            Arc::new(PluginHost::new()),
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert_arc(db);
        state
            .extensions
            .insert(LlmProbe::new(transport.clone()));
        (Arc::new(state), transport)
    }

    async fn call(
        state: Arc<ApiState>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        let body = if let Some(body) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(body.to_string())
        } else {
            Body::empty()
        };
        let response = router_with(state, routes())
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn call_raw(
        state: Arc<ApiState>,
        method: &str,
        uri: &str,
        body: &str,
    ) -> (StatusCode, String, Value) {
        let response = router_with(state, routes())
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            content_type,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn templates_and_defaults_are_available() {
        let (state, _) = state();
        let (status, templates) = call(
            state.clone(),
            "GET",
            "/api/v1/intelligence/sources/templates",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(templates["total"], 9);
        let (status, defaults) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/defaults",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{defaults}");
        assert_eq!(defaults["created_count"], 9);
        let (_, defaults_again) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/defaults",
            None,
        )
        .await;
        assert_eq!(defaults_again["created_count"], 0);
    }

    #[tokio::test]
    async fn source_create_fetch_and_list_items() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/feed.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Hello &amp; world</title>\
                       <link>https://example.com/a</link><description>Body</description>\
                       <pubDate>2026-12-30T00:00:00Z</pubDate></item></channel></rss>"
                    .into(),
            },
        );
        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Example",
                "url": "https://example.com/feed.xml",
                "source_type": "rss",
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["id"].as_i64().unwrap();
        let (status, fetched) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/intelligence/sources/{id}/fetch"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{fetched}");
        assert_eq!(fetched["fetched_count"], 1);
        assert_eq!(fetched["saved_count"], 1);
        let (status, items) = call(
            state,
            "GET",
            "/api/v1/intelligence/items?query=Hello",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(items["total"], 1);
        assert_eq!(items["items"][0]["title"], "Hello & world");
    }

    #[tokio::test]
    async fn search_source_test_fetch_and_news_intel() {
        let (state, _) = state();
        let registry = SearchRegistry::default();
        registry.register(Arc::new(SearchStub { configured: true }));
        state.extensions.insert(registry);

        let (status, tested) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/test",
            Some(json!({
                "name": "Search Probe",
                "source_type": "search",
                "query": "A股 最新 新闻",
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{tested}");
        assert_eq!(tested["fetched_count"], 1);
        assert_eq!(tested["sample_items"][0]["title"], "Stub headline");

        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Symbol Search",
                "source_type": "search",
                "query": "贵州茅台 最新 消息",
                "scope_type": "symbol",
                "scope_value": "600519",
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["id"].as_i64().unwrap();

        let (status, fetched) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/intelligence/sources/{id}/fetch"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{fetched}");
        assert_eq!(fetched["fetched_count"], 1);
        assert_eq!(fetched["saved_count"], 1);
        assert_eq!(fetched["news_intel_saved_count"], 1);

        let (status, items) = call(
            state.clone(),
            "GET",
            "/api/v1/intelligence/items?scope_value=600519",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(items["total"], 1);
        assert_eq!(items["items"][0]["source_type"], "search");

        let db = state.extension::<Database>().unwrap();
        let conn = db.connection().unwrap();
        let (code, query_source, url, published_date): (String, String, String, Option<String>) = conn
            .query_row(
                "SELECT code, query_source, url, published_date FROM news_intel WHERE code = '600519'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(code, "600519");
        assert_eq!(query_source, "intelligence_search");
        assert_eq!(url, "https://example.com/stub");
        assert_eq!(published_date.as_deref(), Some("2026-12-30T00:00:00Z"));
    }

    #[tokio::test]
    async fn search_source_without_registry_returns_503() {
        let (state, _) = state();
        let (status, tested) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/test",
            Some(json!({
                "name": "Search Probe",
                "source_type": "search",
                "query": "A股 最新 新闻"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{tested}");
        assert_eq!(tested["error"], "service_unavailable");

        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Search Source",
                "source_type": "search",
                "query": "A股 最新 新闻"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["id"].as_i64().unwrap();

        let (status, fetched) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/intelligence/sources/{id}/fetch"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{fetched}");
        assert_eq!(fetched["error"], "service_unavailable");

        let (status, enabled) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{enabled}");
        assert_eq!(enabled["ok"], true);
        assert_eq!(enabled["source_count"], 1);
        assert_eq!(enabled["results"][0]["ok"], false);
    }

    #[tokio::test]
    async fn search_source_without_configured_provider_returns_503() {
        let (state, _) = state();
        let registry = SearchRegistry::default();
        registry.register(Arc::new(SearchStub { configured: false }));
        state.extensions.insert(registry);

        let (status, tested) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/test",
            Some(json!({
                "name": "Search Probe",
                "source_type": "search",
                "query": "A股 最新 新闻"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{tested}");
        assert_eq!(tested["error"], "service_unavailable");
    }

    #[tokio::test]
    async fn search_endpoint_uses_registry_and_requires_it() {
        let (state, _) = state();
        let (status, body) = call(
            state.clone(),
            "GET",
            "/api/v1/intelligence/search?q=market&limit=5",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

        let registry = SearchRegistry::default();
        registry.register(Arc::new(SearchStub { configured: true }));
        state.extensions.insert(registry);

        let (status, body) = call(
            state.clone(),
            "GET",
            "/api/v1/intelligence/search?q=market&limit=5",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["query"], "market");
        assert_eq!(body["count"], 1);
        assert_eq!(body["results"][0]["title"], "Stub headline");
        assert_eq!(body["results"][0]["url"], "https://example.com/stub");

        let (status, body) = call(
            state,
            "GET",
            "/api/v1/intelligence/search?q=",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    #[tokio::test]
    async fn sentiment_endpoint_returns_items_and_requires_registry() {
        let (state, _) = state();
        let (status, body) = call(
            state.clone(),
            "GET",
            "/api/v1/intelligence/sentiment/TSLA",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

        let registry = SearchRegistry::default();
        registry.register(Arc::new(SearchStub { configured: true }));
        state.extensions.insert(registry);

        let (status, body) = call(
            state,
            "GET",
            "/api/v1/intelligence/sentiment/TSLA",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["stock_code"], "TSLA");
        assert_eq!(body["count"], 1);
        assert_eq!(body["items"][0]["title"], "Stub headline");
        assert!(body["score"].is_null());
    }

    #[tokio::test]
    async fn fetch_enabled_skips_disabled_sources() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/enabled.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Enabled item</title>\
                       <link>https://example.com/enabled-item</link></item></channel></rss>"
                    .into(),
            },
        );
        let (status, disabled) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Disabled failing source",
                "url": "https://example.com/disabled.xml",
                "enabled": false,
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{disabled}");
        let disabled_id = disabled["id"].as_i64().unwrap();
        let (status, enabled) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Enabled source",
                "url": "https://example.com/enabled.xml",
                "enabled": true,
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{enabled}");
        let enabled_id = enabled["id"].as_i64().unwrap();

        let (status, result) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["source_count"], 1);
        assert_eq!(result["results"].as_array().unwrap().len(), 1);
        assert_eq!(result["results"][0]["source_id"], enabled_id);
        assert_eq!(result["results"][0]["ok"], true);
        assert!(result["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["source_id"] != disabled_id));

        let (_, listed) = call(
            state,
            "GET",
            "/api/v1/intelligence/sources",
            None,
        )
        .await;
        let disabled_row = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == disabled_id)
            .unwrap();
        assert!(disabled_row["last_status"].is_null());
    }

    #[tokio::test]
    async fn fetch_enabled_isolates_source_failures() {
        let (state_with_registry, transport) = state();
        transport.add(
            "GET https://example.com/healthy.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Healthy item</title>\
                       <link>https://example.com/healthy-item</link></item></channel></rss>"
                    .into(),
            },
        );
        let registry = SearchRegistry::default();
        registry.register(Arc::new(FailingSearchStub));
        state_with_registry.extensions.insert(registry);
        let (_, search) = call(
            state_with_registry.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Failing search",
                "source_type": "search",
                "query": "failure",
                "market": "cn"
            })),
        )
        .await;
        let search_id = search["id"].as_i64().unwrap();
        let (_, healthy) = call(
            state_with_registry.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Healthy RSS",
                "url": "https://example.com/healthy.xml",
                "market": "cn"
            })),
        )
        .await;
        let healthy_id = healthy["id"].as_i64().unwrap();

        let (status, result) = call(
            state_with_registry.clone(),
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["source_count"], 2);
        let results = result["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        let failed = results.iter().find(|item| item["source_id"] == search_id).unwrap();
        let succeeded = results.iter().find(|item| item["source_id"] == healthy_id).unwrap();
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["error"], "upstream error: stub failure");
        assert_eq!(succeeded["ok"], true);

        let (state_without_registry, transport) = state();
        transport.add(
            "GET https://example.com/healthy-without-search.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Still healthy</title>\
                       <link>https://example.com/still-healthy</link></item></channel></rss>"
                    .into(),
            },
        );
        let (_, _) = call(
            state_without_registry.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Unavailable search",
                "source_type": "search",
                "query": "unavailable",
                "market": "cn"
            })),
        )
        .await;
        let (_, _) = call(
            state_without_registry.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Healthy without search",
                "url": "https://example.com/healthy-without-search.xml",
                "market": "cn"
            })),
        )
        .await;
        let (status, result) = call(
            state_without_registry,
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["source_count"], 2);
        assert!(result["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["ok"] == true));
        assert!(result["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["ok"] == false));
    }

    #[tokio::test]
    async fn source_management_rejects_ambiguous_or_invalid_requests() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/preview-failure.xml",
            FixtureResponse {
                status: 500,
                headers: HashMap::new(),
                body: "upstream failure".into(),
            },
        );
        let (status, both) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/validate",
            Some(json!({
                "source": {"name": "Both", "url": "https://example.com/a"},
                "template_id": "sec-company-news"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{both}");
        assert_eq!(both["error"], "validation_error");

        let (status, neither) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/validate",
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{neither}");
        assert_eq!(neither["error"], "validation_error");

        let (status, content_type, invalid_json) = call_raw(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/preview",
            "{",
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid_json}");
        assert!(content_type.starts_with("application/json"), "{content_type}");
        assert_eq!(invalid_json["error"], "validation_error");

        let (status, preview_failure) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/preview",
            Some(json!({
                "source": {
                    "name": "Preview failure",
                    "url": "https://example.com/preview-failure.xml",
                    "market": "cn"
                }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{preview_failure}");
        assert_eq!(preview_failure["error"], "bad_gateway");

        let db = state.extension::<Database>().unwrap();
        db.connection()
            .unwrap()
            .execute("DROP TABLE intelligence_sources", [])
            .unwrap();
        let (status, apply_failure) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/apply",
            Some(json!({
                "source": {
                    "name": "Apply storage failure",
                    "url": "https://example.com/apply-failure.xml",
                    "market": "cn"
                }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{apply_failure}");
        assert_eq!(apply_failure["error"], "internal_error");
    }

    #[tokio::test]
    async fn fetch_enabled_persists_failure_then_clears_it_on_retry() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/retry.xml",
            FixtureResponse {
                status: 500,
                headers: HashMap::new(),
                body: "first failure".into(),
            },
        );
        transport.add(
            "GET https://example.com/retry.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Recovered</title>\
                       <link>https://example.com/recovered</link></item></channel></rss>"
                    .into(),
            },
        );
        let (_, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Retry source",
                "url": "https://example.com/retry.xml",
                "market": "cn"
            })),
        )
        .await;
        let id = created["id"].as_i64().unwrap();

        let (status, first) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["results"][0]["ok"], false);
        let (_, listed) = call(
            state.clone(),
            "GET",
            "/api/v1/intelligence/sources",
            None,
        )
        .await;
        let failed = listed["items"].as_array().unwrap().iter().find(|item| item["id"] == id).unwrap();
        assert_eq!(failed["last_status"], "failed");
        assert!(failed["last_error"].as_str().unwrap().contains("500"));

        let (status, second) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{second}");
        assert_eq!(second["results"][0]["ok"], true);
        let (_, listed) = call(state, "GET", "/api/v1/intelligence/sources", None).await;
        let recovered = listed["items"].as_array().unwrap().iter().find(|item| item["id"] == id).unwrap();
        assert_eq!(recovered["last_status"], "success");
        assert!(recovered["last_error"].is_null());
    }

    #[tokio::test]
    async fn fetch_enabled_continues_after_persistence_errors() {
        let (state, transport) = state();
        for url in ["https://example.com/persist-a.xml", "https://example.com/persist-b.xml"] {
            transport.add(
                format!("GET {url}"),
                FixtureResponse {
                    status: 200,
                    headers: HashMap::new(),
                    body: "<rss><channel><item><title>Persist item</title>\
                           <link>https://example.com/persist-item</link></item></channel></rss>"
                        .into(),
                },
            );
        }
        for (name, url) in [
            ("Persistence A", "https://example.com/persist-a.xml"),
            ("Persistence B", "https://example.com/persist-b.xml"),
        ] {
            let (_, created) = call(
                state.clone(),
                "POST",
                "/api/v1/intelligence/sources",
                Some(json!({"name": name, "url": url, "market": "cn"})),
            )
            .await;
            assert!(created["id"].is_number());
        }
        state
            .extension::<Database>()
            .unwrap()
            .connection()
            .unwrap()
            .execute("DROP TABLE intelligence_items", [])
            .unwrap();

        let (status, result) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["source_count"], 2);
        assert_eq!(result["results"].as_array().unwrap().len(), 2);
        assert!(result["results"].as_array().unwrap().iter().all(|item| item["ok"] == false));
    }

    #[tokio::test]
    async fn fetch_enabled_reports_status_update_errors() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/status-error.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Status item</title>\
                       <link>https://example.com/status-item</link></item></channel></rss>"
                    .into(),
            },
        );
        let (_, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Status update error",
                "url": "https://example.com/status-error.xml",
                "market": "cn"
            })),
        )
        .await;
        assert!(created["id"].is_number());
        state
            .extension::<Database>()
            .unwrap()
            .connection()
            .unwrap()
            .execute(
                "CREATE TRIGGER fail_intelligence_source_status BEFORE UPDATE ON intelligence_sources BEGIN SELECT RAISE(ABORT, 'status update blocked'); END",
                [],
            )
            .unwrap();

        let (status, result) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["source_count"], 1);
        assert_eq!(result["results"][0]["ok"], false);
        assert!(result["results"][0]["error"]
            .as_str()
            .unwrap()
            .contains("status update blocked"));
    }

    #[test]
    fn normalizes_rss_atom_newsnow_and_search_dates() {
        let xml = "<rss><channel>\
            <item><title>RFC3339</title><link>https://example.com/1</link>\
            <pubDate>2026-12-30T08:00:00+08:00</pubDate></item>\
            <item><title>RFC2822</title><link>https://example.com/2</link>\
            <pubDate>Wed, 30 Dec 2026 00:00:00 GMT</pubDate></item>\
            <item><title>Date only</title><link>https://example.com/3</link>\
            <pubDate>2026-12-30</pubDate></item>\
            <item><title>Epoch seconds</title><link>https://example.com/4</link>\
            <pubDate>1798588800</pubDate></item>\
            <item><title>Fallback published</title><link>https://example.com/5</link>\
            <published>not-a-date</published><updated>2026-12-30T00:00:00Z</updated></item>\
            </channel></rss>";
        let entries = parse_xml_feed(xml);
        let dates: Vec<_> = entries
            .iter()
            .map(|entry| entry.published_at.as_deref())
            .collect();
        assert_eq!(dates[0], Some("2026-12-30T00:00:00Z"));
        assert_eq!(dates[1], Some("2026-12-30T00:00:00Z"));
        assert_eq!(dates[2], Some("2026-12-30T00:00:00Z"));
        assert_eq!(dates[3], None);
        assert_eq!(dates[4], Some("2026-12-30T00:00:00Z"));

        let atom = "<feed><entry><title>Atom item</title>\
            <link href=\"https://example.com/atom\"/><updated>2026-12-30T08:00:00+08:00</updated>\
            </entry></feed>";
        let atom_entries = parse_xml_feed(atom);
        assert_eq!(atom_entries.len(), 1);
        assert_eq!(atom_entries[0].url, "https://example.com/atom");
        assert_eq!(
            atom_entries[0].published_at.as_deref(),
            Some("2026-12-30T00:00:00Z")
        );

        let newsnow = parse_newsnow(
            r#"[{"title":"NewsNow millis","url":"https://example.com/5","timestamp":1798588800000},
                {"title":"NewsNow lower millis","url":"https://example.com/6","timestamp":99999999999},
                {"title":"NewsNow upper millis","url":"https://example.com/7","timestamp":100000000000},
                {"title":"NewsNow negative millis","url":"https://example.com/8","timestamp":-1000},
                {"title":"NewsNow too large","url":"https://example.com/9","timestamp":9223372036854775807},
                {"title":"NewsNow numeric pubDate","url":"https://example.com/10","pubDate":1798588800000},
                {"title":"NewsNow fallback field","url":"https://example.com/11","publishedAt":"not-a-date","pubDate":"2026-12-30"},
                {"title":"NewsNow date","url":"https://example.com/12","publishedAt":"2026-12-30"}]"#,
        );
        assert_eq!(
            newsnow[0].published_at.as_deref(),
            Some("2026-12-30T00:00:00Z")
        );
        assert_eq!(
            newsnow[1].published_at.as_deref(),
            Some("1973-03-03T09:46:39Z")
        );
        assert_eq!(
            newsnow[2].published_at.as_deref(),
            Some("1973-03-03T09:46:40Z")
        );
        assert_eq!(
            newsnow[3].published_at.as_deref(),
            Some("1969-12-31T23:59:59Z")
        );
        assert_eq!(newsnow[4].published_at, None);
        assert_eq!(
            newsnow[5].published_at.as_deref(),
            Some("2026-12-30T00:00:00Z")
        );
        assert_eq!(
            newsnow[6].published_at.as_deref(),
            Some("2026-12-30T00:00:00Z")
        );
        assert_eq!(
            newsnow[7].published_at.as_deref(),
            Some("2026-12-30T00:00:00Z")
        );

        let response = SearchResponse::ok(
            "dates",
            "stub",
            vec![SearchResult::new(
                "Search date",
                "https://example.com/7",
                "snippet",
                "source",
            )
            .with_published_at(Some("Wed, 30 Dec 2026 00:00:00 GMT".into()))],
        );
        let search = feed_entries_from_search(response);
        assert_eq!(
            search[0].published_at.as_deref(),
            Some("2026-12-30T00:00:00Z")
        );
    }

    #[tokio::test]
    async fn malformed_dates_are_not_persisted() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/malformed.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Malformed date</title>\
                       <link>https://example.com/malformed-item</link>\
                       <pubDate>not-a-date</pubDate></item></channel></rss>"
                    .into(),
            },
        );
        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Malformed date source",
                "url": "https://example.com/malformed.xml",
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["id"].as_i64().unwrap();
        let (status, fetched) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/intelligence/sources/{id}/fetch"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{fetched}");
        let (status, items) = call(state, "GET", "/api/v1/intelligence/items", None).await;
        assert_eq!(status, StatusCode::OK, "{items}");
        assert_eq!(items["items"][0]["published_at"], Value::Null);
    }

    #[tokio::test]
    async fn newsnow_timestamp_contract_persists_milliseconds() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/newsnow.json",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: r#"[{"title":"Boundary timestamp","url":"https://example.com/boundary","timestamp":99999999999},
                    {"title":"Unknown timestamp","url":"https://example.com/unknown","timestamp":9223372036854775807}]"#
                    .into(),
            },
        );
        let (status, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "NewsNow boundary source",
                "source_type": "newsnow",
                "url": "https://example.com/newsnow.json",
                "market": "cn"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["id"].as_i64().unwrap();
        let (status, fetched) = call(
            state.clone(),
            "POST",
            &format!("/api/v1/intelligence/sources/{id}/fetch"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{fetched}");
        let (status, items) = call(state, "GET", "/api/v1/intelligence/items", None).await;
        assert_eq!(status, StatusCode::OK, "{items}");
        let rows = items["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let boundary = rows.iter().find(|item| item["title"] == "Boundary timestamp").unwrap();
        let unknown = rows.iter().find(|item| item["title"] == "Unknown timestamp").unwrap();
        assert_eq!(boundary["published_at"], "1973-03-03T09:46:39Z");
        assert!(unknown["published_at"].is_null());
    }

    #[tokio::test]
    async fn fetch_enabled_reports_failure_status_persistence_errors() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/status-failure.xml",
            FixtureResponse {
                status: 500,
                headers: HashMap::new(),
                body: "upstream failure".into(),
            },
        );
        let (_, created) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources",
            Some(json!({
                "name": "Status failure persistence",
                "url": "https://example.com/status-failure.xml",
                "market": "cn"
            })),
        )
        .await;
        assert!(created["id"].is_number());
        state
            .extension::<Database>()
            .unwrap()
            .connection()
            .unwrap()
            .execute(
                "CREATE TRIGGER fail_intelligence_source_failure_status BEFORE UPDATE ON intelligence_sources BEGIN SELECT RAISE(ABORT, 'failure status blocked'); END",
                [],
            )
            .unwrap();

        let (status, result) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/fetch-enabled",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["results"][0]["ok"], false);
        let error = result["results"][0]["error"].as_str().unwrap();
        assert!(error.contains("upstream HTTP 500"));
        assert!(error.contains("status persistence failed"));
    }

    #[tokio::test]
    async fn source_management_validate_preview_apply_new_source() {
        let (state, transport) = state();
        transport.add(
            "GET https://example.com/manage.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "<rss><channel><item><title>Managed headline</title>\
                       <link>https://example.com/managed</link><pubDate>Wed, 31 Dec 2026 00:00:00 GMT</pubDate>\
                       </item></channel></rss>"
                    .into(),
            },
        );
        let db = state.extension::<Database>().unwrap();
        let count = |db: &Database, table: &str| -> i64 {
            db.connection()
                .unwrap()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(count(&db, "intelligence_sources"), 0);
        assert_eq!(count(&db, "intelligence_items"), 0);
        let draft = json!({
            "source": {
                "name": "  Managed source  ",
                "url": " https://example.com/manage.xml ",
                "source_type": "RSS",
                "scope_type": "market",
                "market": "CN"
            }
        });

        let (status, validated) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/validate",
            Some(draft.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{validated}");
        assert_eq!(validated["valid"], true);
        assert_eq!(validated["source"]["name"], "Managed source");
        assert_eq!(validated["source"]["source_type"], "rss");
        assert_eq!(count(&db, "intelligence_sources"), 0);
        assert_eq!(count(&db, "intelligence_items"), 0);

        let (status, preview) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/preview",
            Some(draft.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["ok"], true);
        assert_eq!(preview["fetched_count"], 1);
        assert_eq!(preview["sample_items"][0]["title"], "Managed headline");
        assert_eq!(count(&db, "intelligence_sources"), 0);
        assert_eq!(count(&db, "intelligence_items"), 0);

        let (status, applied) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/apply",
            Some(draft),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{applied}");
        assert_eq!(applied["name"], "Managed source");
        assert_eq!(applied["enabled"], true);
        assert_eq!(count(&db, "intelligence_sources"), 1);
        assert_eq!(count(&db, "intelligence_items"), 0);
    }

    #[tokio::test]
    async fn source_management_template_override_isolated() {
        let (state, _) = state();
        let (status, first) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/apply",
            Some(json!({
                "template_id": "sec-company-news",
                "overrides": {
                    "name": "SEC CN override",
                    "enabled": false,
                    "scope_value": "cn-feed",
                    "market": "cn"
                }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["name"], "SEC CN override");
        assert_eq!(first["enabled"], false);
        assert_eq!(first["scope_value"], "cn-feed");
        assert_eq!(first["market"], "cn");

        let (status, second) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/apply",
            Some(json!({
                "template_id": "hkex-news",
                "overrides": {
                    "name": "HK override",
                    "enabled": true,
                    "scope_value": "hk-feed"
                }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{second}");
        assert_eq!(second["name"], "HK override");
        assert_eq!(second["enabled"], true);
        assert_eq!(second["scope_value"], "hk-feed");
        assert_eq!(second["market"], "hk");

        let (status, unknown) = call(
            state.clone(),
            "POST",
            "/api/v1/intelligence/sources/validate",
            Some(json!({"template_id": "missing-template"})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");

        let (status, malformed) = call(
            state,
            "POST",
            "/api/v1/intelligence/sources/validate",
            Some(json!({
                "template_id": "hkex-news",
                "overrides": {"scope_type": "invalid"}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{malformed}");
    }
}
