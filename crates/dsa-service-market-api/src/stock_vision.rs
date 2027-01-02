use super::stock_import::{InputError, InputResult, MAX_ROWS, canonical_code};
use market_core::stock_input::{StockInputItem, StockInputResponse};
use market_core::vision::VisionError;
use serde_json::Value;

pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

pub fn validate_image(mime: &str, bytes: &[u8]) -> InputResult<()> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(InputError {
            code: "file_too_large",
            message: "image exceeds 5MiB limit",
        });
    }
    if !["image/jpeg", "image/png", "image/gif", "image/webp"].contains(&mime) {
        return Err(InputError {
            code: "unsupported_type",
            message: "unsupported image MIME type",
        });
    }
    let valid = bytes.len() >= 12
        && match mime {
            "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
            "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
            "image/webp" => bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
            _ => false,
        };
    if !valid {
        return Err(InputError {
            code: "invalid_image",
            message: "image content does not match declared MIME type",
        });
    }
    Ok(())
}

pub fn parse_output(raw: String, include_raw: bool) -> Result<StockInputResponse, VisionError> {
    if raw.len() > 100 * 1024 {
        return Err(VisionError::InvalidOutput);
    }
    let mut cleaned = raw.trim();
    if cleaned.starts_with("```") {
        cleaned = cleaned
            .strip_prefix("```json")
            .or_else(|| cleaned.strip_prefix("```"))
            .ok_or(VisionError::InvalidOutput)?
            .trim();
        cleaned = cleaned
            .strip_suffix("```")
            .ok_or(VisionError::InvalidOutput)?
            .trim();
    }
    let data: Vec<Value> = serde_json::from_str(cleaned).map_err(|_| VisionError::InvalidOutput)?;
    if data.len() > MAX_ROWS {
        return Err(VisionError::InvalidOutput);
    }
    let mut items = Vec::new();
    for (index, value) in data.into_iter().enumerate() {
        let (code_raw, name, confidence) = match &value {
            Value::String(code) => (code.as_str(), None, "medium".to_owned()),
            Value::Object(object) => {
                let code = object
                    .get("code")
                    .and_then(Value::as_str)
                    .ok_or(VisionError::InvalidOutput)?;
                let name = object
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let confidence = object
                    .get("confidence")
                    .and_then(Value::as_str)
                    .unwrap_or("medium")
                    .to_ascii_lowercase();
                let confidence = if ["high", "medium", "low"].contains(&confidence.as_str()) {
                    confidence
                } else {
                    "medium".into()
                };
                (code, name, confidence)
            }
            _ => return Err(VisionError::InvalidOutput),
        };
        let code = canonical_code(code_raw);
        let rejected_reason = code.is_none().then(|| "invalid_code".into());
        items.push(StockInputItem {
            code,
            name,
            confidence,
            source_row: index + 1,
            raw_input: value.to_string(),
            rejected_reason,
        });
    }
    Ok(StockInputResponse::from_items(
        items,
        include_raw.then_some(raw),
    ))
}
