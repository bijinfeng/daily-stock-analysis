//! Stock-list parsing, separate from portfolio/legacy data import.
use market_core::stock_input::{StockInputItem, StockInputResponse, StockNameResolver};
use std::collections::BTreeSet;

pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 100 * 1024;
pub const MAX_ROWS: usize = 20_000;
pub const MAX_COLUMNS: usize = 128;

#[derive(Debug)]
pub struct InputError {
    pub code: &'static str,
    pub message: &'static str,
}
pub type InputResult<T> = Result<T, InputError>;
pub fn invalid(message: &'static str) -> InputError {
    InputError {
        code: "parse_failed",
        message,
    }
}

#[derive(Debug)]
pub struct Row {
    pub number: usize,
    pub cells: Vec<String>,
    pub raw: String,
}

pub fn parse_file(
    filename: &str,
    mime: &str,
    bytes: &[u8],
    resolver: Option<&StockNameResolver>,
) -> InputResult<StockInputResponse> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(InputError {
            code: "file_too_large",
            message: "file exceeds 2MiB limit",
        });
    }
    let extension = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if extension == "xls" {
        return Err(invalid("legacy .xls is unsupported; save as .xlsx"));
    }
    if ![
        "",
        "text/plain",
        "text/csv",
        "text/tab-separated-values",
        "application/csv",
        "application/octet-stream",
        "application/vnd.ms-excel",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ]
    .contains(&mime)
    {
        return Err(InputError {
            code: "unsupported_type",
            message: "unsupported stock import MIME type",
        });
    }
    if bytes.starts_with(b"%PDF-")
        || bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"RIFF")
        || bytes.starts_with(b"\xd0\xcf\x11\xe0")
    {
        return Err(InputError {
            code: "unsupported_type",
            message: "binary document is not a stock-list text/XLSX file",
        });
    }
    let rows = if bytes.starts_with(b"PK\x03\x04") {
        super::stock_xlsx::read(bytes)?
    } else {
        text_rows(&decode(bytes)?)?
    };
    rows_to_response(rows, resolver)
}

pub fn parse_text(
    text: &str,
    resolver: Option<&StockNameResolver>,
) -> InputResult<StockInputResponse> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(InputError {
            code: "text_too_large",
            message: "text exceeds 100KiB UTF-8 byte limit",
        });
    }
    if text.trim().is_empty() {
        return Err(invalid("text is required"));
    }
    validate_text(text)?;
    rows_to_response(text_rows(text.trim_start_matches('\u{feff}'))?, resolver)
}

fn decode(bytes: &[u8]) -> InputResult<String> {
    if bytes.starts_with(&[0xff, 0xfe, 0, 0]) || bytes.starts_with(&[0, 0, 0xfe, 0xff]) {
        return Err(invalid("UTF-32 is unsupported"));
    }
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        if bytes.len() % 2 != 0 {
            return Err(invalid("truncated UTF-16"));
        }
        let little = bytes[0] == 0xff;
        let words = bytes[2..].chunks_exact(2).map(|pair| {
            if little {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        });
        char::decode_utf16(words)
            .collect::<Result<String, _>>()
            .map_err(|_| invalid("invalid UTF-16"))?
    } else {
        let has_utf8_bom = bytes.starts_with(b"\xef\xbb\xbf");
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) if has_utf8_bom => return Err(invalid("invalid BOM-declared UTF-8")),
            Err(_) => encoding_rs::GB18030
                .decode_without_bom_handling_and_without_replacement(bytes)
                .ok_or_else(|| invalid("invalid UTF-8/GB18030 encoding"))?
                .into_owned(),
        }
    };
    validate_text(&text)?;
    Ok(text)
}

fn validate_text(text: &str) -> InputResult<()> {
    if text
        .chars()
        .any(|c| c.is_control() && !['\r', '\n', '\t'].contains(&c))
    {
        return Err(invalid(
            "binary/control characters are not valid stock-list text",
        ));
    }
    Ok(())
}

// Distinguish whitespace code candidates from multiword company names without
// requiring that every candidate passes canonical validation.
fn symbol_field(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && (value.len() <= 5
            || value.bytes().any(|b| b.is_ascii_digit())
            || value == value.to_ascii_uppercase())
}

fn list_shaped(cells: &[String]) -> bool {
    // Empty trailing columns do not change a code/name pair into a list.
    let end = cells
        .iter()
        .rposition(|cell| !cell.is_empty())
        .map_or(0, |i| i + 1);
    match &cells[..end] {
        [_, name] => name.is_empty() || canonical_code(name).is_some(),
        [_, names @ ..] if names.len() > 1 => {
            // Token-shaped fields form a list regardless of case or validity.
            // Nonempty alphanumeric components allow qualified/class symbols,
            // but not prose punctuation such as a name fragment ending in '.'.
            names.iter().all(|name| {
                name.is_empty()
                    || name.split(['.', '-']).all(|part| {
                        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric())
                    })
            }) || names
                .iter()
                .skip(1)
                .any(|name| canonical_code(name).is_some())
                || names
                    .iter()
                    .any(|name| symbol_field(name) && *name == name.to_ascii_uppercase())
        }
        _ => true,
    }
}

fn header_columns(cells: &[String]) -> (Option<usize>, Option<usize>) {
    let aliases: Vec<_> = cells
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    (
        aliases.iter().position(|s| {
            ["code", "股票代码", "代码", "stock_code", "symbol"].contains(&s.as_str())
        }),
        aliases
            .iter()
            .position(|s| ["name", "股票名称", "名称", "stock_name"].contains(&s.as_str())),
    )
}

fn text_rows(text: &str) -> InputResult<Vec<Row>> {
    let first = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let mut quoted = false;
    let mut separators = BTreeSet::new();
    for c in first.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && [',', '\t', ';'].contains(&c) {
            separators.insert(c);
        }
    }
    let delimiter = [',', '\t', ';']
        .into_iter()
        .find(|c| separators.contains(c));
    // Single-column CSV still requires unquoting; a declared name column must
    // keep spaces inside its values rather than interpreting them as separators.
    let single_column_csv = first.contains('"')
        || [
            "code",
            "股票代码",
            "代码",
            "stock_code",
            "symbol",
            "name",
            "股票名称",
            "名称",
            "stock_name",
        ]
        .contains(&first.trim().to_ascii_lowercase().as_str());
    if delimiter.is_none() && !single_column_csv {
        let mut rows = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let mut parts: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
            if parts.len() > 2 && parts[1..].iter().any(|s| !symbol_field(s)) {
                let name = parts[1..].join(" ");
                parts.truncate(1);
                parts.push(name);
            }
            if parts.len() > MAX_ROWS
                || (parts.len() > MAX_COLUMNS && !parts.iter().all(|c| canonical_code(c).is_some()))
            {
                return Err(invalid("too many columns/occurrences"));
            }
            rows.push(Row {
                number: index + 1,
                cells: parts,
                raw: line.into(),
            });
            if rows.len() > MAX_ROWS {
                return Err(invalid("too many stock rows"));
            }
        }
        return Ok(rows);
    }
    // NUL is forbidden by validate_text, so it is a safe sentinel for a
    // single CSV column with no field separator.
    let delimiter = delimiter.unwrap_or('\0');
    // Strict CSV quoting, including doubled quotes and quoted multiline values.
    let mut rows = Vec::new();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut raw = String::new();
    let mut quoted = false;
    let mut closed = false;
    let mut line = 1;
    let mut start_line = 1;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            raw.push(c);
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    raw.push('"');
                    cell.push('"');
                } else {
                    quoted = false;
                    closed = true;
                }
            } else {
                cell.push(c);
                if c == '\n' {
                    line += 1;
                }
            }
            continue;
        }
        if c == '\r' && chars.peek() == Some(&'\n') {
            continue;
        }
        if c == delimiter || c == '\n' || c == '\r' {
            cells.push(cell.trim().to_owned());
            cell.clear();
            closed = false;
            if cells.len() > MAX_ROWS {
                return Err(invalid("too many stock occurrences"));
            }
            if c == delimiter {
                raw.push(c);
            } else {
                if cells.iter().any(|c| !c.is_empty()) {
                    rows.push(Row {
                        number: start_line,
                        cells: std::mem::take(&mut cells),
                        raw: std::mem::take(&mut raw),
                    });
                } else {
                    cells.clear();
                    raw.clear();
                }
                line += 1;
                start_line = line;
                if rows.len() > MAX_ROWS {
                    return Err(invalid("too many stock rows"));
                }
            }
        } else if c == '"' {
            if !cell.trim().is_empty() || closed {
                return Err(invalid("unexpected CSV quote"));
            }
            raw.push(c);
            quoted = true;
        } else {
            if closed && !c.is_whitespace() {
                return Err(invalid("characters after closing CSV quote"));
            }
            raw.push(c);
            cell.push(c);
        }
    }
    if quoted {
        return Err(invalid("unclosed CSV quote"));
    }
    cells.push(cell.trim().to_owned());
    if cells.iter().any(|c| !c.is_empty()) {
        rows.push(Row {
            number: start_line,
            cells,
            raw,
        });
    }
    if rows.len() > MAX_ROWS {
        return Err(invalid("too many stock rows"));
    }
    let has_header = rows
        .first()
        .is_some_and(|r| header_columns(&r.cells) != (None, None));
    let flat_list = !has_header && rows.iter().all(|r| list_shaped(&r.cells));
    if rows
        .iter()
        .any(|r| r.cells.len() > MAX_ROWS || (!flat_list && r.cells.len() > MAX_COLUMNS))
    {
        return Err(invalid("too many columns/occurrences"));
    }
    if !flat_list {
        if let Some(width) = rows.first().map(|r| r.cells.len()) {
            if rows.iter().any(|r| r.cells.len() != width) {
                return Err(invalid("inconsistent CSV column count"));
            }
        }
    }
    if !has_header {
        for row in &mut rows {
            if !list_shaped(&row.cells) {
                while row.cells.last().is_some_and(String::is_empty) {
                    row.cells.pop();
                }
                // Rejoin unquoted human-name fragments with their separator;
                // quoted commas are already contained in a single decoded cell.
                let name = row.cells[1..].join(&format!("{delimiter} "));
                row.cells.truncate(1);
                row.cells.push(name);
            }
        }
    }
    Ok(rows)
}

fn name_key(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| {
            if ('\u{ff01}'..='\u{ff5e}').contains(&c) {
                char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
            } else {
                c
            }
        })
        .collect::<String>()
        .to_lowercase()
}

fn resolve_name(name: &str, resolver: Option<&StockNameResolver>) -> Result<String, &'static str> {
    let key = name_key(name);
    let mut candidates: BTreeSet<String> = super::stock_names::STOCK_NAMES
        .iter()
        .filter(|(_, n)| name_key(n) == key)
        .filter_map(|(c, _)| canonical_code(c))
        .collect();
    if let Some(resolver) = resolver {
        candidates.extend(
            resolver
                .0
                .candidates(name)
                .iter()
                .filter_map(|c| canonical_code(c)),
        );
    }
    match candidates.len() {
        0 => Err("unresolved_name"),
        1 => Ok(candidates.into_iter().next().unwrap()),
        _ => Err("ambiguous_name"),
    }
}

pub fn canonical_code(raw: &str) -> Option<String> {
    if !raw.is_ascii() {
        return None;
    }
    let upper = raw.trim().to_ascii_uppercase();
    if [
        "CODE",
        "NAME",
        "SYMBOL",
        "HIGH",
        "LOW",
        "MEDIUM",
        "JSON",
        "CONFIDENCE",
        "PRICE",
        "DATE",
        "STOCK",
    ]
    .contains(&upper.as_str())
    {
        return None;
    }
    // Provider normalization is intentionally permissive; input validation must
    // reject contradictory explicit exchange qualifiers before using it.
    for exchange in ["SH", "SS", "SZ", "BJ", "HK"] {
        let dotted = format!("{exchange}.");
        let suffix = format!(".{exchange}");
        let explicit = upper
            .strip_prefix(&dotted)
            .or_else(|| upper.strip_suffix(&suffix))
            .or_else(|| {
                upper
                    .strip_prefix(exchange)
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            });
        if let Some(base) = explicit {
            if !base.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            if exchange == "HK" {
                if !(1..=5).contains(&base.len()) {
                    return None;
                }
            } else {
                if base.len() != 6 {
                    return None;
                }
                let beijing = ["92", "43", "81", "82", "83", "87", "88"]
                    .iter()
                    .any(|p| base.starts_with(p));
                let inferred = if beijing {
                    "BJ"
                } else if matches!(base.as_bytes()[0], b'5' | b'6' | b'9') {
                    "SH"
                } else {
                    "SZ"
                };
                if (if exchange == "SS" { "SH" } else { exchange }) != inferred {
                    return None;
                }
            }
            break;
        }
    }
    let upper = upper
        .strip_prefix("HK.")
        .map(|s| format!("HK{s}"))
        .unwrap_or(upper);
    let normalized = market_core::symbol::normalize(&upper).to_ascii_uppercase();
    let normalized = normalized
        .strip_prefix("HK")
        .filter(|s| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
        .unwrap_or(normalized);
    if (5..=6).contains(&normalized.len()) && normalized.bytes().all(|b| b.is_ascii_digit()) {
        return Some(normalized);
    }
    if let Some((base, suffix)) = normalized.rsplit_once('.') {
        let numeric = base.bytes().all(|b| b.is_ascii_digit());
        if numeric
            && match suffix {
                "T" => (4..=5).contains(&base.len()),
                "KS" | "KQ" => base.len() == 6,
                "TW" | "TWO" => (4..=6).contains(&base.len()),
                _ => false,
            }
        {
            return Some(normalized);
        }
        if suffix == "AX"
            && (1..=6).contains(&base.len())
            && base.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Some(normalized);
        }
        if suffix == "US"
            && (1..=5).contains(&base.len())
            && base.bytes().all(|b| b.is_ascii_alphabetic())
        {
            return Some(base.into());
        }
    }
    let mut parts = normalized.split(['.', '-']);
    let base = parts.next().unwrap_or("");
    let class = parts.next();
    if (1..=5).contains(&base.len())
        && base.bytes().all(|b| b.is_ascii_alphabetic())
        && class.is_none_or(|p| {
            (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic())
        })
        && parts.next().is_none()
    {
        return Some(normalized);
    }
    None
}

fn item(
    code: Option<&str>,
    name: Option<&str>,
    row: &Row,
    resolver: Option<&StockNameResolver>,
) -> StockInputItem {
    let mut name = name
        .filter(|n| !n.trim().is_empty())
        .map(|n| n.trim().to_owned());
    let mut canonical = code.and_then(canonical_code);
    if canonical.is_none() && name.is_none() {
        if let Some(raw) = code.filter(|s| !s.trim().is_empty()) {
            name = Some(raw.trim().into());
        }
    }
    if canonical.is_none() {
        canonical = name.as_deref().and_then(canonical_code);
        if canonical.is_some() {
            name = None;
        }
    }
    let reason = if canonical.is_none() {
        match name.as_deref().map(|n| resolve_name(n, resolver)) {
            Some(Ok(found)) => {
                canonical = Some(found);
                None
            }
            Some(Err(reason)) => Some(reason.into()),
            None => Some("invalid_code".into()),
        }
    } else {
        None
    };
    StockInputItem {
        code: canonical,
        name,
        confidence: "medium".into(),
        source_row: row.number,
        raw_input: row.raw.clone(),
        rejected_reason: reason,
    }
}

fn rows_to_response(
    rows: Vec<Row>,
    resolver: Option<&StockNameResolver>,
) -> InputResult<StockInputResponse> {
    let Some(first) = rows.first() else {
        return Ok(StockInputResponse::from_items(vec![], None));
    };
    let (code_index, name_index) = header_columns(&first.cells);
    let header = code_index.is_some() || name_index.is_some();
    let mut items = Vec::new();
    for row in rows.iter().skip(usize::from(header)) {
        if row.cells.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        if !header && list_shaped(&row.cells) {
            for code in &row.cells {
                let occurrence = Row {
                    number: row.number,
                    cells: Vec::new(),
                    raw: code.clone(),
                };
                items.push(item(Some(code), None, &occurrence, resolver));
            }
        } else if header {
            items.push(item(
                code_index
                    .and_then(|i| row.cells.get(i))
                    .map(String::as_str),
                name_index
                    .and_then(|i| row.cells.get(i))
                    .map(String::as_str),
                row,
                resolver,
            ));
        } else {
            let name = row
                .cells
                .iter()
                .skip(1)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            items.push(item(
                row.cells.first().map(String::as_str),
                Some(&name),
                row,
                resolver,
            ));
        }
        if items.len() > MAX_ROWS {
            return Err(invalid("too many stock occurrences"));
        }
    }
    Ok(StockInputResponse::from_items(items, None))
}
