//! Bounded OOXML first-worksheet reader. No filesystem extraction or macros.
use super::stock_import::{InputError, InputResult, MAX_COLUMNS, MAX_ROWS, Row, invalid};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use xml::reader::{EventReader, XmlEvent};
use zip::ZipArchive;

const MAX_EXPANDED: u64 = 8 * 1024 * 1024;
const MAX_PARTS: usize = 256;
fn expansion() -> InputError {
    InputError {
        code: "xlsx_expansion_limit",
        message: "XLSX expanded content exceeds safe limits",
    }
}

fn part(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> InputResult<String> {
    let mut file = archive
        .by_name(name)
        .map_err(|_| invalid("missing XLSX part"))?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_EXPANDED + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("corrupt XLSX part"))?;
    if bytes.len() as u64 > MAX_EXPANDED {
        return Err(expansion());
    }
    String::from_utf8(bytes).map_err(|_| invalid("XLSX XML must be UTF-8"))
}

fn walk(text: &str, mut visit: impl FnMut(XmlEvent) -> InputResult<()>) -> InputResult<()> {
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err(invalid("DTD/entities are forbidden in XLSX"));
    }
    let mut depth = 0;
    for event in EventReader::new(text.as_bytes()) {
        let event = event.map_err(|_| invalid("invalid XLSX XML"))?;
        match &event {
            XmlEvent::StartElement { attributes, .. } => {
                depth += 1;
                if depth > 64 || attributes.len() > 64 {
                    return Err(expansion());
                }
            }
            XmlEvent::EndElement { .. } => {
                depth -= 1;
            }
            _ => {}
        }
        visit(event)?;
    }
    Ok(())
}

fn relationship_kind(kind: &str, expected: &str) -> bool {
    kind.strip_prefix("http://schemas.openxmlformats.org/officeDocument/2006/relationships/")
        .or_else(|| kind.strip_prefix("http://purl.oclc.org/ooxml/officeDocument/relationships/"))
        == Some(expected)
}

fn relationship_part(target: &str, external: bool) -> InputResult<String> {
    if external {
        return Err(invalid("external XLSX part is forbidden"));
    }
    // Resolve package-relative names only; never read/write filesystem paths.
    let target = if target.starts_with("/xl/") {
        target.trim_start_matches('/').to_owned()
    } else if target.starts_with('/') {
        return Err(invalid("invalid XLSX part target"));
    } else {
        format!("xl/{target}")
    };
    let mut components = Vec::new();
    for component in target.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.pop().is_none() {
                    return Err(invalid("invalid XLSX part target"));
                }
            }
            component => components.push(component),
        }
    }
    if components.first() != Some(&"xl") || components.iter().any(|p| p.contains('\\')) {
        return Err(invalid("invalid XLSX part target"));
    }
    Ok(components.join("/"))
}

pub fn read(bytes: &[u8]) -> InputResult<Vec<Row>> {
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid("invalid XLSX ZIP archive"))?;
    if archive.len() > MAX_PARTS {
        return Err(expansion());
    }
    let mut size = 0u64;
    let mut names = BTreeSet::new();
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|_| invalid("invalid XLSX ZIP entry"))?;
        size = size.checked_add(file.size()).ok_or_else(expansion)?;
        if size > MAX_EXPANDED {
            return Err(expansion());
        }
        if !names.insert(
            file.name()
                .map_err(|_| invalid("invalid XLSX part name"))?
                .into_owned(),
        ) {
            return Err(invalid("duplicate XLSX part names"));
        }
    }
    let workbook = part(&mut archive, "xl/workbook.xml")?;
    let mut sheet_ids = Vec::new();
    walk(&workbook, |event| {
        if let XmlEvent::StartElement {
            name, attributes, ..
        } = event
        {
            if name.local_name == "sheet" {
                let id = attributes
                    .iter()
                    .find(|a| a.name.local_name == "id")
                    .ok_or_else(|| invalid("missing XLSX sheet relationship"))?;
                sheet_ids.push(id.value.clone());
                if sheet_ids.len() > MAX_PARTS {
                    return Err(expansion());
                }
            }
        }
        Ok(())
    })?;
    let relationships = part(&mut archive, "xl/_rels/workbook.xml.rels")?;
    let mut related = BTreeMap::new();
    walk(&relationships, |event| {
        if let XmlEvent::StartElement {
            name, attributes, ..
        } = event
        {
            if name.local_name == "Relationship" {
                let attr = |key| {
                    attributes
                        .iter()
                        .find(|a| a.name.local_name == key)
                        .map(|a| a.value.clone())
                        .ok_or_else(|| invalid("invalid XLSX relationship"))
                };
                let id = attr("Id")?;
                let kind = attr("Type")?;
                let target = attr("Target")?;
                let external = attributes
                    .iter()
                    .any(|a| a.name.local_name == "TargetMode" && a.value == "External");
                if related.insert(id, (kind, target, external)).is_some() {
                    return Err(invalid("duplicate XLSX relationship"));
                }
                if related.len() > MAX_PARTS {
                    return Err(expansion());
                }
            }
        }
        Ok(())
    })?;
    let mut target = None;
    for id in sheet_ids {
        let (kind, path, external) = related
            .get(&id)
            .ok_or_else(|| invalid("missing XLSX sheet relationship"))?;
        if relationship_kind(kind, "worksheet") {
            target = Some(relationship_part(path, *external)?);
            break;
        }
    }
    let target = target.ok_or_else(|| invalid("XLSX has no first worksheet"))?;
    let mut shared_parts = related
        .values()
        .filter(|(kind, _, _)| relationship_kind(kind, "sharedStrings"));
    let shared = if let Some((_, path, external)) = shared_parts.next() {
        if shared_parts.next().is_some() {
            return Err(invalid("duplicate shared strings relationship"));
        }
        let path = relationship_part(path, *external)?;
        shared_strings(&part(&mut archive, &path)?)?
    } else {
        vec![]
    };
    worksheet(&part(&mut archive, &target)?, &shared)
}

fn shared_strings(text: &str) -> InputResult<Vec<String>> {
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_item = false;
    let mut in_text = false;
    let mut phonetic_depth = 0;
    let mut text_bytes = 0;
    walk(text, |event| {
        match event {
            XmlEvent::StartElement { name, .. } if name.local_name == "si" => {
                if in_item {
                    return Err(invalid("nested shared string"));
                }
                in_item = true;
                current.clear();
            }
            XmlEvent::StartElement { name, .. } if name.local_name == "rPh" => {
                phonetic_depth += 1;
            }
            XmlEvent::EndElement { name } if name.local_name == "rPh" => {
                phonetic_depth -= 1;
            }
            XmlEvent::StartElement { name, .. }
                if name.local_name == "t" && in_item && phonetic_depth == 0 =>
            {
                in_text = true
            }
            XmlEvent::Characters(value) | XmlEvent::CData(value) | XmlEvent::Whitespace(value)
                if in_text && phonetic_depth == 0 =>
            {
                charge_cell_text(&mut text_bytes, value.len())?;
                current.push_str(&value)
            }
            XmlEvent::EndElement { name } if name.local_name == "t" => in_text = false,
            XmlEvent::EndElement { name } if name.local_name == "si" => {
                strings.push(std::mem::take(&mut current));
                in_item = false;
                if strings.len() > MAX_ROWS * MAX_COLUMNS {
                    return Err(expansion());
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(strings)
}

fn column(reference: &str) -> InputResult<usize> {
    let letters = reference.bytes().take_while(|b| b.is_ascii_uppercase());
    let mut column = 0usize;
    for letter in letters {
        column = column
            .checked_mul(26)
            .and_then(|c| c.checked_add((letter - b'A' + 1) as usize))
            .ok_or_else(expansion)?;
        if column > MAX_COLUMNS {
            return Err(expansion());
        }
    }
    column
        .checked_sub(1)
        .ok_or_else(|| invalid("invalid XLSX cell reference"))
}

fn charge_cell_text(budget: &mut u64, bytes: usize) -> InputResult<()> {
    *budget = budget.checked_add(bytes as u64).ok_or_else(expansion)?;
    if *budget > MAX_EXPANDED {
        return Err(expansion());
    }
    Ok(())
}

fn worksheet(text: &str, shared: &[String]) -> InputResult<Vec<Row>> {
    let mut logical_text_bytes = 0u64;
    let mut rows = Vec::new();
    let mut cells = BTreeMap::new();
    let mut row_number = 0usize;
    let mut in_row = false;
    let mut in_cell = false;
    let mut phonetic_depth = 0;
    let mut capture = false;
    let mut cell_column = 0;
    let mut cell_type = String::new();
    let mut value = String::new();
    walk(text, |event| {
        match event {
            XmlEvent::StartElement {
                name, attributes, ..
            } if name.local_name == "row" => {
                if in_row {
                    return Err(invalid("nested XLSX row"));
                }
                in_row = true;
                cells.clear();
                row_number = match attributes.iter().find(|a| a.name.local_name == "r") {
                    Some(attribute) => attribute
                        .value
                        .parse::<usize>()
                        .map_err(|_| invalid("invalid XLSX row number"))?,
                    None => row_number
                        .checked_add(1)
                        .ok_or_else(|| invalid("invalid XLSX row number"))?,
                };
                if !(1..=1_048_576).contains(&row_number) {
                    return Err(invalid("invalid XLSX row number"));
                }
            }
            XmlEvent::StartElement {
                name, attributes, ..
            } if name.local_name == "c" => {
                if !in_row || in_cell {
                    return Err(invalid("invalid XLSX cell nesting"));
                }
                in_cell = true;
                value.clear();
                cell_type = attributes
                    .iter()
                    .find(|a| a.name.local_name == "t")
                    .map(|a| a.value.clone())
                    .unwrap_or_default();
                cell_column = attributes
                    .iter()
                    .find(|a| a.name.local_name == "r")
                    .map(|a| column(&a.value))
                    .transpose()?
                    .unwrap_or(cells.len());
                if cell_column >= MAX_COLUMNS || cells.contains_key(&cell_column) {
                    return Err(invalid("invalid or repeated XLSX cell column"));
                }
            }
            XmlEvent::StartElement { name, .. } if name.local_name == "rPh" => {
                phonetic_depth += 1;
            }
            XmlEvent::EndElement { name } if name.local_name == "rPh" => {
                phonetic_depth -= 1;
            }
            XmlEvent::StartElement { name, .. }
                if in_cell
                    && phonetic_depth == 0
                    && (name.local_name == "v" || name.local_name == "t") =>
            {
                capture = true
            }
            XmlEvent::Characters(text) | XmlEvent::CData(text) | XmlEvent::Whitespace(text)
                if capture && phonetic_depth == 0 =>
            {
                value.push_str(&text)
            }
            XmlEvent::EndElement { name } if name.local_name == "v" || name.local_name == "t" => {
                capture = false
            }
            XmlEvent::EndElement { name } if name.local_name == "c" => {
                let text = match cell_type.as_str() {
                    "s" => {
                        let shared_value = shared
                            .get(
                                value
                                    .trim()
                                    .parse::<usize>()
                                    .map_err(|_| invalid("invalid shared string index"))?,
                            )
                            .ok_or_else(|| invalid("missing shared string"))?;
                        // Charge each reference before cloning: a tiny worksheet can
                        // otherwise amplify one shared string into gigabytes of rows.
                        charge_cell_text(&mut logical_text_bytes, shared_value.len())?;
                        shared_value.clone()
                    }
                    "" | "n" | "str" | "inlineStr" | "d" => {
                        charge_cell_text(&mut logical_text_bytes, value.len())?;
                        std::mem::take(&mut value)
                    }
                    "b" | "e" => String::new(),
                    _ => return Err(invalid("unsupported XLSX cell type")),
                };
                cells.insert(cell_column, text);
                in_cell = false;
            }
            XmlEvent::EndElement { name } if name.local_name == "row" => {
                let width = cells.keys().next_back().map(|i| i + 1).unwrap_or(0);
                let values: Vec<_> = (0..width)
                    .map(|i| cells.remove(&i).unwrap_or_default())
                    .collect();
                if values.iter().any(|s| !s.is_empty()) {
                    rows.push(Row {
                        number: row_number,
                        raw: values.join("\t"),
                        cells: values,
                    });
                    if rows.len() > MAX_ROWS {
                        return Err(expansion());
                    }
                }
                in_row = false;
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(rows)
}
