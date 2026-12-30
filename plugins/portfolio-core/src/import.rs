//! Broker CSV parsing with upstream-compatible column hints and dedup hashes.

use std::collections::HashSet;

use chrono::NaiveDate;
use encoding_rs::GBK;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::service::{PortfolioError, PortfolioService, Result, TradeInput};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportFormatInfo {
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brokers: Option<Vec<String>>,
    pub description: String,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportRecord {
    pub trade_date: String,
    pub symbol: String,
    pub side: String,
    pub quantity: f64,
    pub price: f64,
    pub fee: f64,
    pub tax: f64,
    pub trade_uid: Option<String>,
    pub dedup_hash: String,
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParseResponse {
    pub broker: String,
    pub record_count: usize,
    pub skipped_count: usize,
    pub error_count: usize,
    pub records: Vec<ImportRecord>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitResponse {
    pub account_id: i64,
    pub record_count: usize,
    pub inserted_count: usize,
    pub duplicate_count: usize,
    pub failed_count: usize,
    pub dry_run: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrokerInfo {
    pub broker: String,
    pub aliases: Vec<String>,
    pub display_name: Option<String>,
}

#[derive(Clone, Copy)]
struct BrokerSpec {
    broker: &'static str,
    aliases: &'static [&'static str],
    display_name: &'static str,
    date: &'static [&'static str],
    symbol: &'static [&'static str],
    side: &'static [&'static str],
    quantity: &'static [&'static str],
    price: &'static [&'static str],
    uid: &'static [&'static str],
    fee: &'static [&'static str],
    tax: &'static [&'static str],
    currency: &'static [&'static str],
}

const DEFAULT_FEE_COLUMNS: &[&str] = &["手续费", "佣金", "交易费", "规费", "过户费"];
const DEFAULT_TAX_COLUMNS: &[&str] = &["印花税", "税费", "其他税费"];
const DEFAULT_CURRENCY_COLUMNS: &[&str] = &["币种", "货币"];

const BROKERS: &[BrokerSpec] = &[
    BrokerSpec {
        broker: "huatai",
        aliases: &[],
        display_name: "华泰",
        date: &["成交日期", "成交时间", "发生日期", "日期"],
        symbol: &["证券代码", "股票代码", "代码"],
        side: &["买卖标志", "买卖方向", "操作"],
        quantity: &["成交数量", "数量", "成交股数"],
        price: &["成交均价", "成交价格", "价格", "成交价", "均价"],
        uid: &["成交编号", "成交序号", "流水号"],
        fee: DEFAULT_FEE_COLUMNS,
        tax: DEFAULT_TAX_COLUMNS,
        currency: DEFAULT_CURRENCY_COLUMNS,
    },
    BrokerSpec {
        broker: "citic",
        aliases: &["zhongxin"],
        display_name: "中信",
        date: &["发生日期", "成交日期", "日期"],
        symbol: &["证券代码", "股票代码", "代码"],
        side: &["买卖方向", "买卖标志", "业务名称"],
        quantity: &["成交数量", "数量", "成交股数"],
        price: &["成交价格", "成交均价", "价格", "成交价"],
        uid: &["合同编号", "成交编号", "委托编号"],
        fee: DEFAULT_FEE_COLUMNS,
        tax: DEFAULT_TAX_COLUMNS,
        currency: DEFAULT_CURRENCY_COLUMNS,
    },
    BrokerSpec {
        broker: "cmb",
        aliases: &["zhaoshang", "cmbchina"],
        display_name: "招商",
        date: &["日期", "成交日期", "发生日期"],
        symbol: &["证券代码", "股票代码", "代码"],
        side: &["交易方向", "买卖方向", "买卖标志"],
        quantity: &["成交股数", "成交数量", "数量"],
        price: &["成交价", "成交价格", "成交均价", "均价"],
        uid: &["流水号", "成交编号", "成交序号"],
        fee: DEFAULT_FEE_COLUMNS,
        tax: DEFAULT_TAX_COLUMNS,
        currency: DEFAULT_CURRENCY_COLUMNS,
    },
];

/// Header hints for Excel sheets and pasted tables that do not carry a broker id.
const GENERIC_BROKER: BrokerSpec = BrokerSpec {
    broker: "generic",
    aliases: &[],
    display_name: "通用",
    date: &[
        "成交日期", "发生日期", "日期", "交易日期", "成交时间", "date", "trade_date",
        "tradeDate", "Date",
    ],
    symbol: &[
        "证券代码", "股票代码", "代码", "symbol", "Symbol", "ticker", "Ticker", "code",
        "Code",
    ],
    side: &[
        "买卖标志", "买卖方向", "操作", "方向", "side", "Side", "action", "buySell",
    ],
    quantity: &[
        "成交数量", "数量", "成交股数", "quantity", "Quantity", "qty", "shares",
    ],
    price: &[
        "成交均价", "成交价格", "价格", "成交价", "均价", "price", "Price",
        "tradePrice", "avg_price",
    ],
    uid: &[
        "成交编号", "成交序号", "流水号", "trade_id", "tradeID", "tradeId", "id", "ID",
    ],
    fee: &[
        "手续费", "佣金", "交易费", "规费", "过户费", "fee", "fees", "commission",
    ],
    tax: &["印花税", "税费", "其他税费", "tax", "taxes"],
    currency: &["币种", "货币", "currency", "Currency"],
};

pub fn list_formats() -> Vec<ImportFormatInfo> {
    vec![
        ImportFormatInfo {
            format: "csv".into(),
            brokers: Some(
                list_brokers()
                    .into_iter()
                    .map(|broker| broker.broker)
                    .collect(),
            ),
            description: "券商 CSV（华泰/中信/招商，UTF-8/GBK）".into(),
            available: true,
        },
        ImportFormatInfo {
            format: "flex".into(),
            brokers: None,
            description: "IBKR Flex Query XML 或 IBKR Activity Statement CSV".into(),
            available: true,
        },
        ImportFormatInfo {
            format: "xlsx".into(),
            brokers: None,
            description: "Excel .xlsx 首个工作表（日期/代码/方向/数量/价格表头）".into(),
            available: true,
        },
        ImportFormatInfo {
            format: "text".into(),
            brokers: None,
            description: "粘贴文本/剪贴板（如 600519 买入 100 1500.00 2025-01-02）".into(),
            available: true,
        },
        ImportFormatInfo {
            format: "image".into(),
            brokers: None,
            description: "图片 OCR 解析：当前离线无 OCR 引擎，暂不可用".into(),
            available: false,
        },
    ]
}

pub fn list_brokers() -> Vec<BrokerInfo> {
    let mut brokers: Vec<BrokerInfo> = BROKERS
        .iter()
        .map(|spec| BrokerInfo {
            broker: spec.broker.into(),
            aliases: spec.aliases.iter().map(|alias| (*alias).into()).collect(),
            display_name: Some(spec.display_name.into()),
        })
        .collect();
    brokers.sort_by(|a, b| a.broker.cmp(&b.broker));
    brokers
}

fn normalize_broker(raw: &str) -> Result<&'static BrokerSpec> {
    let broker = raw.trim().to_lowercase();
    BROKERS
        .iter()
        .find(|spec| spec.broker == broker || spec.aliases.contains(&broker.as_str()))
        .ok_or_else(|| {
            PortfolioError::Validation("broker must be one of: citic, cmb, huatai".into())
        })
}

fn resolve_broker(raw: Option<&str>) -> Result<&'static BrokerSpec> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => normalize_broker(value),
        None => Ok(&GENERIC_BROKER),
    }
}

pub fn parse_csv(broker: &str, content: &[u8]) -> Result<ParseResponse> {
    let spec = normalize_broker(broker)?;
    let text = decode_csv(content);
    let rows = parse_rows(&text)?;
    parse_table(spec, &rows, 2)
}

fn parse_table(spec: &BrokerSpec, rows: &[Vec<String>], line_offset: usize) -> Result<ParseResponse> {
    let Some((header, body)) = rows.split_first() else {
        return Ok(ParseResponse {
            broker: spec.broker.into(),
            record_count: 0,
            skipped_count: 0,
            error_count: 0,
            records: Vec::new(),
            errors: Vec::new(),
        });
    };
    let mut records = Vec::new();
    let mut skipped = 0;
    for (index, row) in body.iter().enumerate() {
        let line_number = index + line_offset;
        if row.iter().all(|cell| cell.trim().is_empty()) {
            skipped += 1;
            continue;
        }
        let Some(trade_date) = parse_date(pick(row, header, spec.date).or_else(|| {
            pick(row, header, &["成交日期", "发生日期", "日期", "成交时间", "date", "trade_date"])
        })) else {
            skipped += 1;
            continue;
        };
        let Some(symbol) = pick(row, header, spec.symbol)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(canonical_symbol)
        else {
            skipped += 1;
            continue;
        };
        let Some(side) = pick(row, header, spec.side).and_then(normalize_side) else {
            skipped += 1;
            continue;
        };
        let quantity = match parse_float(
            pick(row, header, spec.quantity)
                .or_else(|| pick(row, header, &["成交数量", "数量", "成交股数", "quantity", "qty"])),
            "quantity",
        ) {
            Ok(Some(value)) if value > 0.0 => value,
            Ok(_) => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let price = match parse_float(
            pick(row, header, spec.price)
                .or_else(|| {
                    pick(
                        row,
                        header,
                        &["成交均价", "成交价格", "价格", "成交价", "均价", "price"],
                    )
                }),
            "price",
        ) {
            Ok(Some(value)) if value > 0.0 => value,
            Ok(_) => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut fee = 0.0;
        for column in spec.fee {
            fee += parse_float(pick_exact(row, header, column), column)?.unwrap_or(0.0);
        }
        let mut tax = 0.0;
        for column in spec.tax {
            tax += parse_float(pick_exact(row, header, column), column)?.unwrap_or(0.0);
        }
        if !fee.is_finite() || !tax.is_finite() {
            return Err(PortfolioError::Validation(
                "fee and tax must be finite".into(),
            ));
        }
        let uid = pick(row, header, spec.uid)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let currency = pick(row, header, spec.currency)
            .map(|value| value.trim().to_uppercase())
            .filter(|value| !value.is_empty());
        let mut record = ImportRecord {
            trade_date: trade_date.to_string(),
            symbol,
            side,
            quantity,
            price,
            fee,
            tax,
            trade_uid: uid,
            dedup_hash: String::new(),
            currency,
        };
        record.dedup_hash = build_dedup_hash(&record, line_number);
        records.push(record);
    }
    Ok(ParseResponse {
        broker: spec.broker.into(),
        record_count: records.len(),
        skipped_count: skipped,
        error_count: 0,
        records,
        errors: Vec::new(),
    })
}

/// Parse an IBKR Flex Query XML export or an IBKR Activity Statement CSV.
pub fn parse_flex(content: &[u8]) -> Result<ParseResponse> {
    let text = decode_csv(content);
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(ParseResponse {
            broker: "flex".into(),
            record_count: 0,
            skipped_count: 0,
            error_count: 0,
            records: Vec::new(),
            errors: Vec::new(),
        });
    }
    if trimmed.starts_with('<') {
        parse_flex_xml(trimmed)
    } else {
        parse_flex_csv(trimmed)
    }
}

fn attr_value<'a>(node: roxmltree::Node<'a, '_>, names: &[&str]) -> Option<&'a str> {
    for name in names {
        if let Some(value) = node.attribute(*name) {
            return Some(value);
        }
        if let Some(attribute) = node
            .attributes()
            .find(|attribute| attribute.name().eq_ignore_ascii_case(name))
        {
            return Some(attribute.value());
        }
    }
    None
}

fn first_float_attr(
    node: roxmltree::Node<'_, '_>,
    names: &[&str],
    field: &str,
) -> Result<Option<f64>> {
    for name in names {
        if let Some(value) = attr_value(node, &[name]) {
            if let Some(number) = parse_float(Some(value), field)? {
                return Ok(Some(number));
            }
        }
    }
    Ok(None)
}

fn parse_flex_xml(text: &str) -> Result<ParseResponse> {
    let document = roxmltree::Document::parse(text)
        .map_err(|error| PortfolioError::Validation(format!("invalid IBKR Flex XML: {error}")))?;
    let root_name = document.root_element().tag_name().name();
    let mut records = Vec::new();
    let mut skipped = 0usize;
    for (index, node) in document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("Trade"))
        .enumerate()
    {
        let Some(symbol) = attr_value(node, &["symbol", "localSymbol", "underlyingSymbol"])
            .map(canonical_symbol)
            .filter(|value| !value.is_empty())
        else {
            skipped += 1;
            continue;
        };
        let Some(trade_date) = parse_date(attr_value(
            node,
            &["tradeDate", "dateTime", "tradeDateTime", "date"],
        )) else {
            skipped += 1;
            continue;
        };
        let quantity_raw = match parse_float(attr_value(node, &["quantity", "qty"]), "quantity") {
            Ok(Some(value)) => value,
            Ok(None) => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        if quantity_raw == 0.0 {
            skipped += 1;
            continue;
        }
        let side = attr_value(node, &["buySell", "side", "action"])
            .and_then(normalize_side)
            .or_else(|| {
                Some(if quantity_raw > 0.0 {
                    "buy".to_owned()
                } else {
                    "sell".to_owned()
                })
            });
        let Some(side) = side else {
            skipped += 1;
            continue;
        };
        let price = match parse_float(
            attr_value(node, &["tradePrice", "price", "trade_price"]),
            "price",
        ) {
            Ok(Some(value)) if value > 0.0 => value,
            Ok(_) => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let fee = first_float_attr(node, &["ibCommission", "commission", "commFee", "fee"], "fee")?
            .unwrap_or(0.0)
            .abs();
        let tax = first_float_attr(node, &["taxes", "tax"], "tax")?
            .unwrap_or(0.0)
            .abs();
        let currency = attr_value(node, &["currency", "currencyPrimary"])
            .map(|value| value.trim().to_uppercase())
            .filter(|value| !value.is_empty());
        let trade_uid = attr_value(node, &["tradeID", "ibExecID", "transactionID", "execID"])
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let mut record = ImportRecord {
            trade_date: trade_date.to_string(),
            symbol,
            side,
            quantity: quantity_raw.abs(),
            price,
            fee,
            tax,
            trade_uid,
            dedup_hash: String::new(),
            currency,
        };
        record.dedup_hash = build_dedup_hash(&record, index + 2);
        records.push(record);
    }
    let accepted_root = matches!(
        root_name.to_ascii_lowercase().as_str(),
        "flexqueryresponse" | "flexstatements" | "flexstatement"
    );
    if records.is_empty() && skipped == 0 && !accepted_root {
        return Err(PortfolioError::Validation(format!(
            "unrecognized IBKR Flex XML root element: {root_name}"
        )));
    }
    Ok(ParseResponse {
        broker: "flex".into(),
        record_count: records.len(),
        skipped_count: skipped,
        error_count: 0,
        records,
        errors: Vec::new(),
    })
}

fn parse_flex_csv(text: &str) -> Result<ParseResponse> {
    let rows = parse_rows(text)?;
    let mut header: Option<Vec<String>> = None;
    let mut header_row = 0usize;
    for (index, row) in rows.iter().enumerate() {
        let trades = row
            .iter()
            .any(|cell| cell.trim().eq_ignore_ascii_case("Trades"));
        let header_marker = row
            .iter()
            .position(|cell| cell.trim().eq_ignore_ascii_case("Header"));
        if trades {
            if let Some(marker) = header_marker {
                header = Some(
                    row[marker + 1..]
                        .iter()
                        .map(|cell| cell.trim().to_owned())
                        .collect(),
                );
                header_row = index;
                break;
            }
        }
    }
    let Some(header) = header else {
        return Err(PortfolioError::Validation(
            "unrecognized IBKR Flex content: expected FlexQueryResponse XML or IBKR Activity Statement CSV"
                .into(),
        ));
    };
    let mut records = Vec::new();
    let mut skipped = 0usize;
    for (offset, row) in rows.iter().enumerate().skip(header_row + 1) {
        let section = row.first().map(|cell| cell.trim()).unwrap_or_default();
        let kind = row.get(1).map(|cell| cell.trim()).unwrap_or_default();
        if !section.eq_ignore_ascii_case("Trades") {
            continue;
        }
        if !kind.eq_ignore_ascii_case("Data") {
            continue;
        }
        let data = if row.len() > 2 { &row[2..] } else { &[][..] };
        let asset = pick(data, &header, &["Asset Category"])
            .map(|value| value.trim().to_ascii_lowercase());
        if let Some(asset) = asset.as_deref() {
            if !asset.is_empty() && !asset.contains("stock") {
                skipped += 1;
                continue;
            }
        }
        let Some(symbol) = pick(data, &header, &["Symbol"])
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(canonical_symbol)
        else {
            skipped += 1;
            continue;
        };
        let Some(trade_date) = parse_date(pick(data, &header, &["Date/Time", "Date", "Trade Date"]))
        else {
            skipped += 1;
            continue;
        };
        let quantity_raw = match parse_float(
            pick(data, &header, &["Quantity", "Qty"]),
            "quantity",
        ) {
            Ok(Some(value)) => value,
            Ok(None) => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        if quantity_raw == 0.0 {
            skipped += 1;
            continue;
        }
        let price = match parse_float(
            pick(data, &header, &["T. Price", "Trade Price", "Price"]),
            "price",
        ) {
            Ok(Some(value)) if value > 0.0 => value,
            Ok(_) => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let fee = parse_float(
            pick(data, &header, &["Comm/Fee", "Commission", "Fee"]),
            "fee",
        )?
        .unwrap_or(0.0)
        .abs();
        let tax = parse_float(pick(data, &header, &["Taxes", "Tax"]), "tax")?
            .unwrap_or(0.0)
            .abs();
        let currency = pick(data, &header, &["Currency"])
            .map(|value| value.trim().to_uppercase())
            .filter(|value| !value.is_empty());
        let trade_uid = pick(data, &header, &["TradeID", "IBExecID", "OrderID"])
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let mut record = ImportRecord {
            trade_date: trade_date.to_string(),
            symbol,
            side: if quantity_raw > 0.0 {
                "buy".into()
            } else {
                "sell".into()
            },
            quantity: quantity_raw.abs(),
            price,
            fee,
            tax,
            trade_uid,
            dedup_hash: String::new(),
            currency,
        };
        record.dedup_hash = build_dedup_hash(&record, offset + 1);
        records.push(record);
    }
    Ok(ParseResponse {
        broker: "flex".into(),
        record_count: records.len(),
        skipped_count: skipped,
        error_count: 0,
        records,
        errors: Vec::new(),
    })
}

/// Parse the first worksheet of an `.xlsx` workbook into trade rows.
pub fn parse_xlsx(content: &[u8], broker: Option<&str>) -> Result<ParseResponse> {
    let spec = resolve_broker(broker)?;
    let cursor = std::io::Cursor::new(content);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|error| PortfolioError::Validation(format!("invalid xlsx archive: {error}")))?;
    let sheet_path = xlsx_first_sheet_path(&mut archive)?;
    let sheet_xml = read_zip_entry(&mut archive, &sheet_path)?.ok_or_else(|| {
        PortfolioError::Validation(format!("xlsx is missing worksheet: {sheet_path}"))
    })?;
    let shared = match read_zip_entry(&mut archive, "xl/sharedStrings.xml")? {
        Some(bytes) => parse_shared_strings(&bytes)?,
        None => Vec::new(),
    };
    let mut rows = parse_worksheet_rows(&sheet_xml, &shared)?;
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    if rows.is_empty() {
        return Ok(ParseResponse {
            broker: spec.broker.into(),
            record_count: 0,
            skipped_count: 0,
            error_count: 0,
            records: Vec::new(),
            errors: Vec::new(),
        });
    }
    convert_excel_date_column(&mut rows, spec);
    parse_table(spec, &rows, 2)
}

fn read_zip_entry<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    match archive.by_name(name) {
        Ok(mut file) => {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(|error| {
                PortfolioError::Validation(format!("failed to read xlsx entry {name}: {error}"))
            })?;
            Ok(Some(bytes))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(error) => Err(PortfolioError::Validation(format!(
            "invalid xlsx archive: {error}"
        ))),
    }
}

fn xlsx_first_sheet_path<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<String> {
    let Some(workbook) = read_zip_entry(archive, "xl/workbook.xml")? else {
        return Ok("xl/worksheets/sheet1.xml".into());
    };
    let workbook_text = String::from_utf8_lossy(&workbook);
    let document = roxmltree::Document::parse(&workbook_text)
        .map_err(|error| PortfolioError::Validation(format!("invalid xlsx workbook.xml: {error}")))?;
    let rel_id = document
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "sheet")
        .and_then(|sheet| {
            sheet
                .attributes()
                .find(|attribute| attribute.name() == "id")
                .map(|attribute| attribute.value().to_owned())
        });
    let Some(rel_id) = rel_id else {
        return Ok("xl/worksheets/sheet1.xml".into());
    };
    let Some(rels) = read_zip_entry(archive, "xl/_rels/workbook.xml.rels")? else {
        return Ok("xl/worksheets/sheet1.xml".into());
    };
    let rels_text = String::from_utf8_lossy(&rels);
    if let Ok(document) = roxmltree::Document::parse(&rels_text) {
        for node in document
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
        {
            if node.attribute("Id") != Some(rel_id.as_str()) {
                continue;
            }
            if let Some(target) = node.attribute("Target") {
                let target = target.trim().trim_start_matches('/');
                return Ok(if target.starts_with("xl/") {
                    target.to_owned()
                } else {
                    format!("xl/{target}")
                });
            }
        }
    }
    Ok("xl/worksheets/sheet1.xml".into())
}

fn parse_shared_strings(bytes: &[u8]) -> Result<Vec<String>> {
    let text = String::from_utf8_lossy(bytes);
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| PortfolioError::Validation(format!("invalid xlsx sharedStrings.xml: {error}")))?;
    let mut strings = Vec::new();
    for item in document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "si")
    {
        let mut value = String::new();
        for text_node in item
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "t")
        {
            if let Some(text) = text_node.text() {
                value.push_str(text);
            }
        }
        strings.push(value);
    }
    Ok(strings)
}

fn parse_worksheet_rows(bytes: &[u8], shared: &[String]) -> Result<Vec<Vec<String>>> {
    let text = String::from_utf8_lossy(bytes);
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| PortfolioError::Validation(format!("invalid xlsx worksheet: {error}")))?;
    let mut rows = Vec::new();
    for row_node in document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "row")
    {
        let mut row: Vec<String> = Vec::new();
        let mut next_column = 0usize;
        for cell in row_node
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "c")
        {
            let column = cell
                .attribute("r")
                .and_then(column_index)
                .unwrap_or(next_column);
            next_column = column + 1;
            let value = match cell.attribute("t").unwrap_or("") {
                "s" => cell
                    .children()
                    .find(|node| node.is_element() && node.tag_name().name() == "v")
                    .and_then(|node| node.text())
                    .and_then(|raw| raw.trim().parse::<usize>().ok())
                    .and_then(|index| shared.get(index).cloned())
                    .unwrap_or_default(),
                "inlineStr" => {
                    let mut value = String::new();
                    for text_node in cell
                        .descendants()
                        .filter(|node| node.is_element() && node.tag_name().name() == "t")
                    {
                        if let Some(text) = text_node.text() {
                            value.push_str(text);
                        }
                    }
                    value
                }
                "b" => cell
                    .children()
                    .find(|node| node.is_element() && node.tag_name().name() == "v")
                    .and_then(|node| node.text())
                    .map(|raw| {
                        if raw.trim() == "1" {
                            "TRUE".to_owned()
                        } else {
                            "FALSE".to_owned()
                        }
                    })
                    .unwrap_or_default(),
                _ => cell
                    .children()
                    .find(|node| node.is_element() && node.tag_name().name() == "v")
                    .and_then(|node| node.text())
                    .unwrap_or_default()
                    .to_owned(),
            };
            if column >= row.len() {
                row.resize(column + 1, String::new());
            }
            row[column] = value;
        }
        rows.push(row);
    }
    Ok(rows)
}

fn column_index(reference: &str) -> Option<usize> {
    let letters: String = reference
        .chars()
        .take_while(|character| character.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() {
        return None;
    }
    let mut index = 0usize;
    for character in letters.chars() {
        index = index * 26 + (character.to_ascii_uppercase() as usize - 'A' as usize + 1);
    }
    Some(index - 1)
}

fn convert_excel_date_column(rows: &mut [Vec<String>], spec: &BrokerSpec) {
    if rows.is_empty() {
        return;
    }
    let header = rows[0].clone();
    let date_names: Vec<&str> = spec
        .date
        .iter()
        .copied()
        .chain(["成交日期", "发生日期", "日期", "date", "trade_date", "tradeDate"])
        .collect();
    let Some(date_column) = date_names.iter().find_map(|name| {
        header
            .iter()
            .position(|column| column.trim().eq_ignore_ascii_case(name))
    }) else {
        return;
    };
    for row in rows.iter_mut().skip(1) {
        if let Some(cell) = row.get_mut(date_column) {
            if let Some(converted) = excel_serial_to_date(cell.trim()) {
                *cell = converted;
            }
        }
    }
}

fn excel_serial_to_date(raw: &str) -> Option<String> {
    let value: f64 = raw.parse().ok()?;
    if !(20000.0..=80000.0).contains(&value) {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(1899, 12, 30)?
        .checked_add_days(chrono::Days::new(value.trunc() as u64))?;
    Some(date.format("%Y-%m-%d").to_string())
}

/// Parse pasted broker text / clipboard lines into trade rows.
pub fn parse_text(content: &str, broker: Option<&str>) -> Result<ParseResponse> {
    let spec = resolve_broker(broker)?;
    let mut records = Vec::new();
    let mut skipped = 0usize;
    let mut errors = Vec::new();
    let mut error_count = 0usize;
    for (index, raw_line) in content.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || is_text_header(line) {
            continue;
        }
        match parse_text_line(line, line_number) {
            Ok(Some(record)) => records.push(record),
            Ok(None) => skipped += 1,
            Err(message) => {
                error_count += 1;
                if errors.len() < 20 {
                    errors.push(format!("line {line_number}: {message}"));
                }
            }
        }
    }
    Ok(ParseResponse {
        broker: spec.broker.into(),
        record_count: records.len(),
        skipped_count: skipped,
        error_count,
        records,
        errors,
    })
}

fn is_text_header(line: &str) -> bool {
    const WORDS: &[&str] = &[
        "成交日期", "证券代码", "股票代码", "买卖方向", "买卖标志", "成交数量", "成交价格",
        "成交均价", "日期", "代码", "方向", "数量", "价格", "手续费", "佣金", "date", "symbol",
        "side", "quantity", "price", "fee", "qty", "action",
    ];
    split_text_tokens(line)
        .iter()
        .filter(|token| {
            let lower = token.trim().to_lowercase();
            WORDS.iter().any(|word| lower == *word)
        })
        .count()
        >= 2
}

fn split_text_tokens(line: &str) -> Vec<String> {
    let characters: Vec<char> = line.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    for (index, character) in characters.iter().copied().enumerate() {
        let separator = character.is_whitespace()
            || matches!(character, '，' | ';' | '；' | '|' | '\t')
            || (character == ',' && !is_thousand_separator(&characters, index));
        if separator {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn is_thousand_separator(characters: &[char], index: usize) -> bool {
    if characters.get(index) != Some(&',')
        || index == 0
        || !characters[index - 1].is_ascii_digit()
    {
        return false;
    }
    let mut digits = 0usize;
    for character in characters.iter().skip(index + 1) {
        if character.is_ascii_digit() {
            digits += 1;
            if digits > 3 {
                return false;
            }
        } else {
            break;
        }
    }
    digits == 3
}

#[derive(Clone, Copy)]
enum TextLabel {
    Date,
    Symbol,
    Side,
    Quantity,
    Price,
    Fee,
    Tax,
    Currency,
    Uid,
}

fn parse_label(raw: &str) -> Option<TextLabel> {
    match raw.trim().to_lowercase().as_str() {
        "日期" | "成交日期" | "发生日期" | "交易日期" | "时间" | "date" | "trade_date"
        | "tradedate" => Some(TextLabel::Date),
        "代码" | "证券代码" | "股票代码" | "symbol" | "code" | "ticker" => Some(TextLabel::Symbol),
        "方向" | "买卖" | "买卖方向" | "买卖标志" | "side" | "action" | "buysell" => {
            Some(TextLabel::Side)
        }
        "数量" | "成交数量" | "股数" | "quantity" | "qty" | "shares" => {
            Some(TextLabel::Quantity)
        }
        "价格" | "成交价" | "成交价格" | "成交均价" | "均价" | "price" => Some(TextLabel::Price),
        "手续费" | "佣金" | "fee" | "fees" | "commission" => Some(TextLabel::Fee),
        "印花税" | "税费" | "税" | "tax" | "taxes" => Some(TextLabel::Tax),
        "币种" | "货币" | "currency" => Some(TextLabel::Currency),
        "编号" | "流水号" | "成交编号" | "uid" | "trade_id" | "trade_uid" | "tradeid" => {
            Some(TextLabel::Uid)
        }
        _ => None,
    }
}

fn split_label(token: &str) -> Option<(TextLabel, &str)> {
    for separator in [':', '：', '='] {
        if let Some((label, value)) = token.split_once(separator) {
            if let Some(parsed) = parse_label(label) {
                return Some((parsed, value.trim()));
            }
        }
    }
    None
}

fn split_prefix_label(token: &str) -> Option<(TextLabel, &str)> {
    const PREFIXES: &[(&str, TextLabel)] = &[
        ("成交日期", TextLabel::Date),
        ("日期", TextLabel::Date),
        ("证券代码", TextLabel::Symbol),
        ("股票代码", TextLabel::Symbol),
        ("代码", TextLabel::Symbol),
        ("买卖方向", TextLabel::Side),
        ("买卖标志", TextLabel::Side),
        ("方向", TextLabel::Side),
        ("成交数量", TextLabel::Quantity),
        ("数量", TextLabel::Quantity),
        ("股数", TextLabel::Quantity),
        ("成交均价", TextLabel::Price),
        ("成交价格", TextLabel::Price),
        ("成交价", TextLabel::Price),
        ("价格", TextLabel::Price),
        ("均价", TextLabel::Price),
        ("手续费", TextLabel::Fee),
        ("佣金", TextLabel::Fee),
        ("印花税", TextLabel::Tax),
        ("税费", TextLabel::Tax),
        ("币种", TextLabel::Currency),
        ("货币", TextLabel::Currency),
        ("成交编号", TextLabel::Uid),
        ("流水号", TextLabel::Uid),
        ("编号", TextLabel::Uid),
    ];
    for (prefix, label) in PREFIXES {
        if let Some(rest) = token.strip_prefix(prefix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                return Some((*label, rest));
            }
        }
    }
    None
}

fn parse_text_line(line: &str, line_number: usize) -> std::result::Result<Option<ImportRecord>, String> {
    let mut trade_date = None;
    let mut symbol: Option<String> = None;
    let mut side: Option<String> = None;
    let mut quantity: Option<f64> = None;
    let mut price: Option<f64> = None;
    let mut fee: Option<f64> = None;
    let mut tax: Option<f64> = None;
    let mut currency: Option<String> = None;
    let mut uid: Option<String> = None;
    let mut numbers: Vec<f64> = Vec::new();
    for raw in split_text_tokens(line) {
        let token = raw
            .trim()
            .trim_matches(|character| {
                matches!(character, '"' | '\'' | '(' | ')' | '（' | '）' | '[' | ']')
            });
        if token.is_empty() {
            continue;
        }
        if let Some((label, value)) = split_label(token).or_else(|| split_prefix_label(token)) {
            match label {
                TextLabel::Date => {
                    trade_date = Some(
                        parse_date(Some(value))
                            .ok_or_else(|| format!("invalid date: {value}"))?,
                    );
                }
                TextLabel::Symbol => {
                    if value.is_empty() {
                        return Err("symbol must not be empty".into());
                    }
                    symbol = Some(canonical_symbol(value));
                }
                TextLabel::Side => {
                    side = Some(
                        normalize_side(value)
                            .ok_or_else(|| format!("invalid side: {value}"))?,
                    );
                }
                TextLabel::Quantity => {
                    let (value, _) = parse_text_number(value)
                        .ok_or_else(|| format!("invalid quantity: {value}"))?;
                    quantity = Some(value);
                }
                TextLabel::Price => {
                    let (value, _) = parse_text_number(value)
                        .ok_or_else(|| format!("invalid price: {value}"))?;
                    price = Some(value);
                }
                TextLabel::Fee => {
                    let (value, _) =
                        parse_text_number(value).ok_or_else(|| format!("invalid fee: {value}"))?;
                    fee = Some(value.abs());
                }
                TextLabel::Tax => {
                    let (value, _) =
                        parse_text_number(value).ok_or_else(|| format!("invalid tax: {value}"))?;
                    tax = Some(value.abs());
                }
                TextLabel::Currency => currency = Some(currency_code(value)),
                TextLabel::Uid => {
                    if !value.is_empty() {
                        uid = Some(value.to_owned());
                    }
                }
            }
            continue;
        }
        if side.is_none() {
            if let Some(parsed) = normalize_side(token) {
                side = Some(parsed);
                continue;
            }
        }
        if trade_date.is_none() {
            if let Some(parsed) = parse_date(Some(token)) {
                trade_date = Some(parsed);
                continue;
            }
        }
        if symbol.is_none() && is_symbol_token(token) {
            symbol = Some(canonical_symbol(token));
            continue;
        }
        if let Some(code) = currency_from_token(token) {
            currency = Some(code);
            continue;
        }
        if let Some((value, _)) = parse_text_number(token) {
            numbers.push(value);
        }
    }
    let mut consumed = 0usize;
    if quantity.is_none() && price.is_none() {
        if numbers.len() < 2 {
            return Ok(None);
        }
        let first = numbers[0];
        let second = numbers[1];
        let first_is_integer = first.fract().abs() < 1e-9;
        let second_is_integer = second.fract().abs() < 1e-9;
        if !first_is_integer && second_is_integer {
            price = Some(first);
            quantity = Some(second);
        } else {
            quantity = Some(first);
            price = Some(second);
        }
        consumed = 2;
    } else if quantity.is_none() {
        quantity = numbers.first().copied();
        consumed = 1;
    } else if price.is_none() {
        price = numbers.first().copied();
        consumed = 1;
    }
    let (Some(trade_date), Some(symbol), Some(side)) = (trade_date, symbol, side) else {
        return Ok(None);
    };
    let (Some(quantity), Some(price)) = (quantity, price) else {
        return Ok(None);
    };
    if !quantity.is_finite() || !price.is_finite() || quantity <= 0.0 || price <= 0.0 {
        return Err("quantity and price must be positive".into());
    }
    let mut extras: Vec<f64> = numbers
        .into_iter()
        .skip(consumed)
        .map(f64::abs)
        .collect();
    let amount = quantity * price;
    if let Some(first) = extras.first().copied() {
        if (first - amount).abs() <= (amount.abs() * 0.001).max(0.01) {
            extras.remove(0);
        }
    }
    if fee.is_none() {
        fee = extras.first().copied();
    }
    if tax.is_none() {
        tax = extras.get(1).copied();
    }
    let mut record = ImportRecord {
        trade_date: trade_date.to_string(),
        symbol,
        side,
        quantity,
        price,
        fee: fee.unwrap_or(0.0).abs(),
        tax: tax.unwrap_or(0.0).abs(),
        trade_uid: uid,
        dedup_hash: String::new(),
        currency,
    };
    record.dedup_hash = build_dedup_hash(&record, line_number);
    Ok(Some(record))
}

fn parse_text_number(raw: &str) -> Option<(f64, bool)> {
    let mut token = raw
        .trim()
        .trim_matches(|character| {
            matches!(character, '"' | '\'' | '(' | ')' | '（' | '）')
        });
    let mut lots = false;
    if let Some(stripped) = token.strip_suffix('手') {
        lots = true;
        token = stripped.trim();
    } else if let Some(stripped) = token.strip_suffix('股') {
        token = stripped.trim();
    }
    for suffix in ['元', '份'] {
        if let Some(stripped) = token.strip_suffix(suffix) {
            token = stripped.trim();
        }
    }
    let cleaned = token
        .trim_start_matches(['¥', '￥', '$'])
        .trim()
        .replace(',', "");
    if cleaned.is_empty()
        || !cleaned
            .chars()
            .all(|character| character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
    {
        return None;
    }
    let value: f64 = cleaned.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some((if lots { value * 100.0 } else { value }, lots))
}

fn is_symbol_token(raw: &str) -> bool {
    let token = raw.trim().trim_matches(|character| {
        matches!(character, '"' | '\'' | '(' | ')' | '（' | '）' | '[' | ']')
    });
    if token.is_empty() {
        return false;
    }
    let upper = token.to_ascii_uppercase();
    let stripped = upper
        .strip_suffix(".SH")
        .or_else(|| upper.strip_suffix(".SZ"))
        .or_else(|| upper.strip_suffix(".BJ"))
        .or_else(|| upper.strip_suffix(".HK"))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            for prefix in ["SH", "SZ", "BJ", "HK"] {
                if let Some(rest) = upper.strip_prefix(prefix) {
                    if !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit()) {
                        return rest.to_owned();
                    }
                }
            }
            upper.clone()
        });
    if stripped.chars().all(|character| character.is_ascii_digit()) {
        return stripped.len() == 6
            || (matches!(stripped.len(), 4..=5) && stripped.starts_with('0'));
    }
    token.len() <= 8
        && token.chars().any(|character| character.is_ascii_alphabetic())
        && token
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
}

fn currency_from_token(raw: &str) -> Option<String> {
    let token = raw.trim().to_ascii_uppercase();
    let code = match token.as_str() {
        "CNY" | "RMB" | "人民币" => "CNY",
        "USD" | "美元" => "USD",
        "HKD" | "港币" | "港元" => "HKD",
        "EUR" | "欧元" => "EUR",
        "GBP" => "GBP",
        "JPY" | "日元" => "JPY",
        "CAD" => "CAD",
        "AUD" => "AUD",
        "SGD" => "SGD",
        _ => return None,
    };
    Some(code.to_owned())
}

fn currency_code(raw: &str) -> String {
    currency_from_token(raw).unwrap_or_else(|| raw.trim().to_uppercase())
}

fn commit_label(raw: &str) -> Result<String> {
    if let Ok(spec) = normalize_broker(raw) {
        return Ok(spec.broker.to_owned());
    }
    let label = raw.trim().to_lowercase();
    if matches!(label.as_str(), "flex" | "xlsx" | "text" | "generic") {
        return Ok(label);
    }
    Err(PortfolioError::Validation(
        "broker must be one of: citic, cmb, huatai, flex, xlsx, text, generic".into(),
    ))
}

pub fn commit(
    service: &PortfolioService,
    account_id: i64,
    broker: &str,
    records: &[ImportRecord],
    dry_run: bool,
) -> Result<CommitResponse> {
    let label = commit_label(broker)?;
    let conn = service.db.connection()?;
    let mut inserted = 0;
    let mut duplicate = 0;
    let mut failed = 0;
    let mut errors = Vec::new();
    let mut seen_uids = HashSet::new();
    let mut seen_hashes = HashSet::new();
    drop(conn);
    for (index, record) in records.iter().enumerate() {
        let existing = {
            let conn = service.db.connection()?;
            let by_uid: Option<i64> = match record.trade_uid.as_deref().filter(|v| !v.is_empty()) {
                Some(uid) => conn
                    .query_row(
                        "SELECT id FROM portfolio_trades WHERE account_id=?1 AND trade_uid=?2",
                        rusqlite::params![account_id, uid],
                        |row| row.get(0),
                    )
                    .ok(),
                None => None,
            };
            let by_hash: Option<i64> = conn
                .query_row(
                    "SELECT id FROM portfolio_trades WHERE account_id=?1 AND dedup_hash=?2",
                    rusqlite::params![account_id, record.dedup_hash],
                    |row| row.get(0),
                )
                .ok();
            by_uid.is_some() || by_hash.is_some()
        };
        if existing
            || record
                .trade_uid
                .as_ref()
                .is_some_and(|uid| seen_uids.contains(uid))
            || seen_hashes.contains(&record.dedup_hash)
        {
            duplicate += 1;
            continue;
        }
        if dry_run {
            inserted += 1;
            if let Some(uid) = &record.trade_uid {
                seen_uids.insert(uid.clone());
            }
            seen_hashes.insert(record.dedup_hash.clone());
            continue;
        }
        let date = match NaiveDate::parse_from_str(&record.trade_date, "%Y-%m-%d") {
            Ok(value) => value,
            Err(error) => {
                failed += 1;
                errors.push(format!("idx={index}: invalid date: {error}"));
                continue;
            }
        };
        let input = TradeInput {
            account_id,
            symbol: record.symbol.clone(),
            trade_date: date,
            side: record.side.clone(),
            quantity: record.quantity,
            price: record.price,
            fee: record.fee,
            tax: record.tax,
            market: None,
            currency: record.currency.clone(),
            trade_uid: record.trade_uid.clone(),
            note: Some(if matches!(label.as_str(), "huatai" | "citic" | "cmb") {
                format!("csv_import:{label}")
            } else {
                format!("import:{label}")
            }),
            dedup_hash: Some(record.dedup_hash.clone()),
        };
        match service.record_trade(&input) {
            Ok(_) => {
                inserted += 1;
                if let Some(uid) = &record.trade_uid {
                    seen_uids.insert(uid.clone());
                }
                seen_hashes.insert(record.dedup_hash.clone());
            }
            Err(PortfolioError::Conflict(_)) => duplicate += 1,
            Err(error) => {
                failed += 1;
                if errors.len() < 20 {
                    errors.push(format!("idx={index}: {error}"));
                }
            }
        }
    }
    Ok(CommitResponse {
        account_id,
        record_count: records.len(),
        inserted_count: inserted,
        duplicate_count: duplicate,
        failed_count: failed,
        dry_run,
        errors,
    })
}

fn decode_csv(content: &[u8]) -> String {
    if content.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&content[3..]).into_owned();
    }
    if let Ok(text) = std::str::from_utf8(content) {
        return text.to_owned();
    }
    let (text, _, _) = GBK.decode(content);
    text.into_owned()
}

fn parse_rows(text: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(character) = chars.next() {
        match character {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                row.push(std::mem::take(&mut cell));
            }
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
            }
            other => cell.push(other),
        }
    }
    if quoted {
        return Err(PortfolioError::Validation("malformed CSV: unclosed quote".into()));
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    Ok(rows)
}

fn pick<'a>(row: &'a [String], header: &[String], names: &[&str]) -> Option<&'a str> {
    for name in names {
        if let Some(value) = pick_exact(row, header, name) {
            if !value.trim().is_empty() && !value.trim().eq_ignore_ascii_case("nan") {
                return Some(value);
            }
        }
    }
    None
}

fn pick_exact<'a>(row: &'a [String], header: &[String], name: &str) -> Option<&'a str> {
    header
        .iter()
        .position(|column| column.trim().eq_ignore_ascii_case(name))
        .and_then(|index| row.get(index).map(String::as_str))
}

fn parse_float(value: Option<&str>, field: &str) -> Result<Option<f64>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let text = value.trim().replace(',', "");
    if text.is_empty() || text.eq_ignore_ascii_case("nan") {
        return Ok(None);
    }
    let number = text
        .parse::<f64>()
        .map_err(|_| PortfolioError::Validation(format!("invalid {field}: {value}")))?;
    if !number.is_finite() {
        return Err(PortfolioError::Validation(format!("{field} must be finite")));
    }
    Ok(Some(number))
}

fn parse_date(value: Option<&str>) -> Option<NaiveDate> {
    let value = value?.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("nan") {
        return None;
    }
    let head = value.split([';', 'T']).next().unwrap_or(value).trim();
    let normalized = head
        .replace(',', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let value = normalized.as_str();
    for format in ["%Y-%m-%d", "%Y/%m/%d", "%Y%m%d", "%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(date) = chrono::NaiveDateTime::parse_from_str(value, format) {
            return Some(date.date());
        }
        if let Ok(date) = NaiveDate::parse_from_str(value, format) {
            return Some(date);
        }
    }
    let prefix = value.get(..10)?;
    NaiveDate::parse_from_str(prefix, "%Y-%m-%d").ok()
}

fn normalize_side(value: &str) -> Option<String> {
    let compact: String = value
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if compact.is_empty() {
        return None;
    }
    if matches!(
        compact.as_str(),
        "buy" | "b" | "买" | "买入" | "证券买入" | "普通买入"
    ) || compact.contains("买入")
        || compact.starts_with('买')
    {
        Some("buy".into())
    } else if matches!(
        compact.as_str(),
        "sell" | "s" | "卖" | "卖出" | "证券卖出" | "普通卖出"
    ) || compact.contains("卖出")
        || compact.starts_with('卖')
    {
        Some("sell".into())
    } else {
        None
    }
}

fn canonical_symbol(raw: &str) -> String {
    let value = raw.trim().to_uppercase();
    for (suffix, prefix) in [(".SH", "SH"), (".SZ", "SZ"), (".BJ", "BJ")] {
        if let Some(code) = value.strip_suffix(suffix) {
            return format!("{prefix}{code}");
        }
    }
    value
}

fn build_dedup_hash(record: &ImportRecord, source_line: usize) -> String {
    let payload = format!(
        "{}|{}|{}|{:.8}|{:.8}|{:.8}|{:.8}|{}|{}",
        record.trade_date,
        record.symbol,
        record.side,
        record.quantity,
        record.price,
        record.fee,
        record.tax,
        record.currency.as_deref().unwrap_or(""),
        source_line
    );
    Sha256::digest(payload.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huatai_csv_matches_upstream_parse_and_hash() {
        let csv = "成交日期,证券代码,买卖标志,成交数量,成交均价,成交编号,手续费,印花税\n2026-01-02,000001,买入,\"1,000\",1e2,,0\n";
        let parsed = parse_csv("huatai", csv.as_bytes()).unwrap();
        assert_eq!(parsed.record_count, 1);
        let record = &parsed.records[0];
        assert_eq!(record.quantity, 1000.0);
        assert_eq!(record.price, 100.0);
        assert_eq!(record.symbol, "000001");
        assert_eq!(record.side, "buy");
        assert_eq!(record.fee, 0.0);
        assert_eq!(record.tax, 0.0);
        assert_eq!(
            record.dedup_hash,
            "4993f6530f0d1ac20c32802fcec24a41aed98e807c4ff017b12fe4ce677693e3"
        );
    }

    #[test]
    fn gbk_and_aliases_are_supported() {
        let csv = "成交日期,证券代码,买卖方向,成交数量,成交价格\n2026/01/02,600519,卖出,100,20\n";
        let (encoded, _, _) = GBK.encode(csv);
        let parsed = parse_csv("zhongxin", &encoded).unwrap();
        assert_eq!(parsed.records[0].side, "sell");
        assert_eq!(parsed.records[0].trade_date, "2026-01-02");
    }

    #[test]
    fn flex_query_xml_parses_trades_and_is_stable() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FlexQueryResponse queryName="Trades" type="AF">
  <FlexStatements count="1">
    <FlexStatement accountId="U123" fromDate="2025-01-01" toDate="2025-12-31">
      <Trades>
        <Trade symbol="AAPL" tradeDate="20250102" quantity="100" tradePrice="150.5" buySell="BUY" ibCommission="-1.25" currency="USD" tradeID="T1"/>
        <Trade symbol="600519" dateTime="20250103;093000" quantity="-200" tradePrice="1500" buySell="SELL" ibCommission="-3" taxes="-0.5" currency="CNY" tradeID="T2"/>
      </Trades>
    </FlexStatement>
  </FlexStatements>
</FlexQueryResponse>"#;
        let parsed = parse_flex(xml.as_bytes()).unwrap();
        assert_eq!(parsed.broker, "flex");
        assert_eq!(parsed.record_count, 2);
        assert_eq!(parsed.skipped_count, 0);
        let first = &parsed.records[0];
        assert_eq!(first.symbol, "AAPL");
        assert_eq!(first.trade_date, "2025-01-02");
        assert_eq!(first.side, "buy");
        assert_eq!(first.quantity, 100.0);
        assert_eq!(first.price, 150.5);
        assert_eq!(first.fee, 1.25);
        assert_eq!(first.currency.as_deref(), Some("USD"));
        assert_eq!(first.trade_uid.as_deref(), Some("T1"));
        let second = &parsed.records[1];
        assert_eq!(second.symbol, "600519");
        assert_eq!(second.trade_date, "2025-01-03");
        assert_eq!(second.side, "sell");
        assert_eq!(second.quantity, 200.0);
        assert_eq!(second.fee, 3.0);
        assert_eq!(second.tax, 0.5);
        let again = parse_flex(xml.as_bytes()).unwrap();
        assert_eq!(parsed.records[0].dedup_hash, again.records[0].dedup_hash);
        assert_eq!(parsed.records[1].dedup_hash, again.records[1].dedup_hash);
    }

    #[test]
    fn ibkr_activity_csv_parses_signed_quantities() {
        let csv = "\"Trades\",\"Header\",\"DataDiscriminator\",\"Asset Category\",\"Currency\",\"Symbol\",\"Date/Time\",\"Quantity\",\"T. Price\",\"Proceeds\",\"Comm/Fee\",\"Basis\",\"Realized P/L\",\"MTM P/L\",\"Code\"\n\
\"Trades\",\"Data\",\"Order\",\"Stocks\",\"USD\",\"AAPL\",\"2025-01-02, 09:30:00\",100,150.00,-15000,-1.00,15000,0,0,\n\
\"Trades\",\"Data\",\"Order\",\"Stocks\",\"USD\",\"MSFT\",\"2025-01-03, 10:00:00\",-50,300.00,15000,-1.50,-14000,1000,0,\n\
\"Trades\",\"SubTotal\",\"Stocks\",\"USD\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\"\n";
        let parsed = parse_flex(csv.as_bytes()).unwrap();
        assert_eq!(parsed.record_count, 2);
        assert_eq!(parsed.records[0].side, "buy");
        assert_eq!(parsed.records[0].fee, 1.0);
        assert_eq!(parsed.records[1].side, "sell");
        assert_eq!(parsed.records[1].quantity, 50.0);
        assert_eq!(parsed.records[1].trade_date, "2025-01-03");
    }

    #[test]
    fn flex_rejects_unknown_content() {
        let error = parse_flex(b"not a flex export").unwrap_err();
        assert!(error.to_string().contains("unrecognized IBKR Flex"));
    }

    fn minimal_xlsx() -> Vec<u8> {
        use std::io::Write;
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file("xl/workbook.xml", options).unwrap();
            writer
                .write_all(
                    br#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Trades" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
                )
                .unwrap();
            writer
                .start_file("xl/_rels/workbook.xml.rels", options)
                .unwrap();
            writer
                .write_all(
                    br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
                )
                .unwrap();
            writer
                .start_file("xl/sharedStrings.xml", options)
                .unwrap();
            writer
                .write_all(
                    r#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>成交日期</t></si><si><t>证券代码</t></si><si><t>买卖方向</t></si><si><t>成交数量</t></si><si><t>成交价格</t></si><si><t>买入</t></si><si><t>卖出</t></si></sst>"#.as_bytes(),
                )
                .unwrap();
            writer
                .start_file("xl/worksheets/sheet1.xml", options)
                .unwrap();
            writer
                .write_all(
                    br#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c><c r="D1" t="s"><v>3</v></c><c r="E1" t="s"><v>4</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>2025-01-02</t></is></c><c r="B2" t="inlineStr"><is><t>600519</t></is></c><c r="C2" t="s"><v>5</v></c><c r="D2"><v>100</v></c><c r="E2"><v>1500.5</v></c></row><row r="3"><c r="A3"><v>45660</v></c><c r="B3" t="inlineStr"><is><t>000001</t></is></c><c r="C3" t="s"><v>6</v></c><c r="D3"><v>200</v></c><c r="E3"><v>10.25</v></c></row></sheetData></worksheet>"#,
                )
                .unwrap();
            writer.finish().unwrap();
        }
        buffer.into_inner()
    }

    #[test]
    fn xlsx_first_sheet_parses_shared_strings_and_serial_dates() {
        let bytes = minimal_xlsx();
        let parsed = parse_xlsx(&bytes, None).unwrap();
        assert_eq!(parsed.broker, "generic");
        assert_eq!(parsed.record_count, 2);
        assert_eq!(parsed.records[0].trade_date, "2025-01-02");
        assert_eq!(parsed.records[0].symbol, "600519");
        assert_eq!(parsed.records[0].side, "buy");
        assert_eq!(parsed.records[0].quantity, 100.0);
        assert_eq!(parsed.records[0].price, 1500.5);
        assert_eq!(parsed.records[1].trade_date, "2025-01-03");
        assert_eq!(parsed.records[1].symbol, "000001");
        assert_eq!(parsed.records[1].side, "sell");
        assert_eq!(parsed.records[1].quantity, 200.0);
        assert_eq!(parsed.records[1].price, 10.25);
    }

    #[test]
    fn text_clipboard_supports_multiple_layouts() {
        let text = "\
成交日期 证券代码 买卖方向 成交数量 成交价格
600519 买入 100 1500.00 2025-01-02
2025-01-03,000001,卖出,200,10.5,手续费5
600519 买入 1手 1500.00 2025-01-02 5.00
代码:600519 方向:买入 数量:100 价格:1500 日期:2025-01-04 佣金:2.5
";
        let parsed = parse_text(text, None).unwrap();
        assert_eq!(parsed.broker, "generic");
        assert_eq!(parsed.record_count, 4, "{parsed:?}");
        assert_eq!(parsed.records[0].symbol, "600519");
        assert_eq!(parsed.records[0].side, "buy");
        assert_eq!(parsed.records[0].quantity, 100.0);
        assert_eq!(parsed.records[0].price, 1500.0);
        assert_eq!(parsed.records[0].trade_date, "2025-01-02");
        assert_eq!(parsed.records[1].symbol, "000001");
        assert_eq!(parsed.records[1].side, "sell");
        assert_eq!(parsed.records[1].fee, 5.0);
        assert_eq!(parsed.records[2].quantity, 100.0);
        assert_eq!(parsed.records[2].fee, 5.0);
        assert_eq!(parsed.records[3].trade_date, "2025-01-04");
        assert_eq!(parsed.records[3].fee, 2.5);
    }

    #[test]
    fn formats_report_image_as_unavailable() {
        let formats = list_formats();
        let ids: Vec<&str> = formats.iter().map(|item| item.format.as_str()).collect();
        assert_eq!(ids, vec!["csv", "flex", "xlsx", "text", "image"]);
        let csv = formats.iter().find(|item| item.format == "csv").unwrap();
        assert!(csv
            .brokers
            .as_ref()
            .unwrap()
            .contains(&"huatai".to_string()));
        let image = formats.iter().find(|item| item.format == "image").unwrap();
        assert!(!image.available);
    }
}
