//! Broker CSV parsing with upstream-compatible column hints and dedup hashes.

use std::collections::HashSet;

use chrono::NaiveDate;
use encoding_rs::GBK;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::service::{PortfolioError, PortfolioService, Result, TradeInput};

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
}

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
    },
];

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

pub fn parse_csv(broker: &str, content: &[u8]) -> Result<ParseResponse> {
    let spec = normalize_broker(broker)?;
    let text = decode_csv(content);
    let rows = parse_rows(&text)?;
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
        let line_number = index + 2;
        if row.iter().all(|cell| cell.trim().is_empty()) {
            skipped += 1;
            continue;
        }
        let Some(trade_date) = parse_date(pick(row, header, spec.date).or_else(|| {
            pick(row, header, &["成交日期", "发生日期", "日期", "成交时间"])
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
                .or_else(|| pick(row, header, &["成交数量", "数量", "成交股数"])),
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
                .or_else(|| pick(row, header, &["成交均价", "成交价格", "价格", "成交价", "均价"])),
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
        for column in ["手续费", "佣金", "交易费", "规费", "过户费"] {
            fee += parse_float(pick_exact(row, header, column), column)?.unwrap_or(0.0);
        }
        let mut tax = 0.0;
        for column in ["印花税", "税费", "其他税费"] {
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
        let currency = pick(row, header, &["币种", "货币"])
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

pub fn commit(
    service: &PortfolioService,
    account_id: i64,
    broker: &str,
    records: &[ImportRecord],
    dry_run: bool,
) -> Result<CommitResponse> {
    let spec = normalize_broker(broker)?;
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
            note: Some(format!("csv_import:{}", spec.broker)),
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
        .position(|column| column.trim() == name)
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
}
