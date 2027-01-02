use super::*;
use market_core::stock_input::{LocalStockNameResolver, StockNameResolver};
use market_core::vision::{VisionError, VisionImage, VisionProvider, VisionRegistry};

// A real 1x1 RGBA PNG generated offline with valid IHDR/IDAT/IEND CRCs.
const VALID_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\x0bIDATx\x9cc`\x00\x02\x00\x00\x05\x00\x01z^\xab?\x00\x00\x00\x00IEND\xaeB`\x82";

fn attach_vision(state: &Arc<ApiState>, provider: Arc<dyn VisionProvider>) {
    let registry = Arc::new(VisionRegistry::default());
    registry.register(provider);
    state.extensions.insert_arc(registry);
}

fn multipart(uri: &str, filename: &str, mime: &str, bytes: &[u8]) -> Request<Body> {
    let mut body = format!("--stock-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n").into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--stock-boundary--\r\n");
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            "content-type",
            "multipart/form-data; boundary=stock-boundary",
        )
        .body(Body::from(body))
        .unwrap()
}

async fn import_file(filename: &str, bytes: &[u8]) -> Response {
    router_with(test_state(Arc::new(MarketRegistry::default())), routes())
        .oneshot(multipart(
            "/api/v1/stocks/parse-import",
            filename,
            "text/csv",
            bytes,
        ))
        .await
        .unwrap()
}

#[tokio::test]
async fn pasted_code_lists_and_whitespace_code_name_rows_remain_supported() {
    for text in [
        "600519,00700,AAPL",
        "600519 00700\nAAPL",
        "600519\n00700\nAAPL",
    ] {
        let response = import_file("list.txt", text.as_bytes()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(
            body["codes"],
            json!(["600519", "00700", "AAPL"]),
            "{text}: {body}"
        );
        assert_eq!(body["items"].as_array().unwrap().len(), 3);
    }
    let response = import_file("list.txt", "600519 贵州茅台".as_bytes()).await;
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519"]));
    assert_eq!(body["items"][0]["name"], "贵州茅台");
}

async fn final_fix_json(text: &str) -> Response {
    router_with(test_state(Arc::new(MarketRegistry::default())), routes())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/stocks/parse-import")
                .header("content-type", "application/json")
                .body(Body::from(json!({"text": text}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn pr32_import(text: &str, file: bool) -> Value {
    let response = if file {
        import_file("names.csv", text.as_bytes()).await
    } else {
        final_fix_json(text).await
    };
    assert_eq!(response.status(), StatusCode::OK, "{text}");
    body_json(response).await
}

fn pr32_assert_name_row(body: &Value, raw: &str, name: &str) {
    assert_eq!(body["codes"], json!(["AAPL"]), "{raw}: {body}");
    assert_eq!(
        body["items"],
        json!([{
            "code": "AAPL", "name": name, "confidence": "medium",
            "source_row": 1, "raw_input": raw, "rejected_reason": null
        }]),
        "{raw}: {body}"
    );
    assert_eq!(body["raw_text"], Value::Null);
}

#[tokio::test]
async fn pr32_literal_unquoted_name_trailing_column_json_is_one_occurrence() {
    let raw = "AAPL, Apple, Inc.,";
    pr32_assert_name_row(&pr32_import(raw, false).await, raw, "Apple, Inc.");
}

#[tokio::test]
async fn pr32_literal_unquoted_name_trailing_column_file_is_one_occurrence() {
    let raw = "AAPL, Apple, Inc.,";
    pr32_assert_name_row(&pr32_import(raw, true).await, raw, "Apple, Inc.");
}

#[tokio::test]
async fn pr32_quoted_name_trailing_column_json_is_one_occurrence() {
    let raw = "AAPL,\"Apple, Inc.\",";
    pr32_assert_name_row(&pr32_import(raw, false).await, raw, "Apple, Inc.");
}

#[tokio::test]
async fn pr32_quoted_name_trailing_column_file_is_one_occurrence() {
    let raw = "AAPL,\"Apple, Inc.\",";
    pr32_assert_name_row(&pr32_import(raw, true).await, raw, "Apple, Inc.");
}

#[tokio::test]
async fn pr32_name_column_boundaries_preserve_punctuation_and_quotes() {
    for file in [false, true] {
        for (raw, name) in [
            ("AAPL,Apple Inc.", "Apple Inc."),
            ("AAPL,Apple Inc.,", "Apple Inc."),
            ("AAPL,Apple Inc.,,,", "Apple Inc."),
            ("AAPL,Apple Inc.,\"\",\"\"", "Apple Inc."),
            ("AAPL, Apple, Inc.", "Apple, Inc."),
            ("AAPL, Apple, Inc.,,,", "Apple, Inc."),
            ("AAPL,\"Apple, Inc.\"", "Apple, Inc."),
            ("AAPL,\"Apple, Inc.\",\"\",", "Apple, Inc."),
            (
                "AAPL,\"Apple, \"\"Special\"\" Inc.\",,",
                "Apple, \"Special\" Inc.",
            ),
            ("AAPL,APPLEINC,", "APPLEINC"),
        ] {
            for ending in ["", "\n", "\r\n"] {
                let text = format!("{raw}{ending}");
                pr32_assert_name_row(&pr32_import(&text, file).await, raw, name);
            }
        }
    }
}

#[tokio::test]
async fn pr32_duplicate_names_and_rejected_row_keep_full_provenance() {
    for file in [false, true] {
        for ending in ["\n", "\r\n"] {
            let rows = [
                "AAPL,\"Apple, Inc.\",",
                "AAPL,\"Apple, Inc.\",",
                "INVALID,Unknown Company,",
            ];
            let body = pr32_import(&rows.join(ending), file).await;
            assert_eq!(body["codes"], json!(["AAPL"]), "{body}");
            assert_eq!(
                body["items"],
                json!([
                    {"code": "AAPL", "name": "Apple, Inc.", "confidence": "medium", "source_row": 1, "raw_input": rows[0], "rejected_reason": null},
                    {"code": "AAPL", "name": "Apple, Inc.", "confidence": "medium", "source_row": 2, "raw_input": rows[1], "rejected_reason": null},
                    {"code": null, "name": "Unknown Company", "confidence": "medium", "source_row": 3, "raw_input": rows[2], "rejected_reason": "unresolved_name"}
                ]),
                "{body}"
            );
        }
    }
}

#[tokio::test]
async fn pr32_header_name_code_rows_ignore_empty_columns() {
    for file in [false, true] {
        for ending in ["\n", "\r\n"] {
            let raw = "\"Apple, Inc.\",AAPL,,";
            let text = format!("name,code,,{ending}{raw}");
            let body = pr32_import(&text, file).await;
            assert_eq!(body["codes"], json!(["AAPL"]));
            assert_eq!(
                body["items"],
                json!([{
                    "code": "AAPL", "name": "Apple, Inc.", "confidence": "medium",
                    "source_row": 2, "raw_input": raw, "rejected_reason": null
                }])
            );
        }
    }
}

#[tokio::test]
async fn pr32_code_lists_keep_invalid_duplicates_and_later_genuine_stocks() {
    for file in [false, true] {
        for (text, codes, tokens) in [
            (
                "600519,00700",
                json!(["600519", "00700"]),
                vec!["600519", "00700"],
            ),
            (
                "600519,00700,AAPL",
                json!(["600519", "00700", "AAPL"]),
                vec!["600519", "00700", "AAPL"],
            ),
            (
                "600519,INVALID,00700",
                json!(["600519", "00700"]),
                vec!["600519", "INVALID", "00700"],
            ),
            (
                "600519,00700,600519,,",
                json!(["600519", "00700"]),
                vec!["600519", "00700", "600519", "", ""],
            ),
            (
                "600519,00700,\"\",\"\"",
                json!(["600519", "00700"]),
                vec!["600519", "00700", "", ""],
            ),
            (
                "aapl,invalid,msft",
                json!(["AAPL", "MSFT"]),
                vec!["aapl", "invalid", "msft"],
            ),
            (
                "aapl,,msft",
                json!(["AAPL", "MSFT"]),
                vec!["aapl", "", "msft"],
            ),
            (
                "AAPL,Apple,MSFT,",
                json!(["AAPL", "APPLE", "MSFT"]),
                vec!["AAPL", "Apple", "MSFT", ""],
            ),
        ] {
            let body = pr32_import(text, file).await;
            assert_eq!(body["codes"], codes, "{text}: {body}");
            assert_eq!(
                body["items"].as_array().unwrap().len(),
                tokens.len(),
                "{body}"
            );
            for (index, token) in tokens.iter().enumerate() {
                let occurrence = &body["items"][index];
                assert_eq!(occurrence["raw_input"], *token);
                assert_eq!(occurrence["source_row"], 1);
                assert_eq!(occurrence["confidence"], "medium");
                if ["INVALID", "invalid"].contains(token) {
                    assert_eq!(occurrence["code"], Value::Null);
                    assert_eq!(occurrence["rejected_reason"], "unresolved_name");
                } else if token.is_empty() {
                    assert_eq!(occurrence["code"], Value::Null);
                    assert_eq!(occurrence["rejected_reason"], "invalid_code");
                } else {
                    assert_eq!(occurrence["rejected_reason"], Value::Null);
                }
            }
        }
    }
}

fn pr32_round1_assert_list(body: &Value, tokens: &[(&str, Option<&str>)], text: &str) {
    let mut codes = Vec::new();
    let mut items = Vec::new();
    for &(raw, code) in tokens {
        if let Some(code) = code {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        items.push(json!({
            "code": code,
            "name": if code.is_none() && !raw.is_empty() { Some(raw) } else { None },
            "confidence": "medium", "source_row": 1, "raw_input": raw,
            "rejected_reason": if code.is_some() { None } else if raw.is_empty() {
                Some("invalid_code")
            } else { Some("unresolved_name") }
        }));
    }
    assert_eq!(body["codes"], json!(codes), "{text}: {body}");
    assert_eq!(
        body["items"].as_array().unwrap().len(),
        tokens.len(),
        "{text}: {body}"
    );
    assert_eq!(body["items"], json!(items), "{text}: {body}");
    assert_eq!(body["raw_text"], Value::Null, "{text}: {body}");
}

async fn pr32_round1_reported_order(file: bool, duplicate: bool) {
    let second = if duplicate { "aapl" } else { "msft" };
    let code = if duplicate { "AAPL" } else { "MSFT" };
    for suffix in ["", ","] {
        let text = format!("aapl,{second},invalid{suffix}");
        let mut tokens = vec![
            ("aapl", Some("AAPL")),
            (second, Some(code)),
            ("invalid", None),
        ];
        if !suffix.is_empty() {
            tokens.push(("", None));
        }
        pr32_round1_assert_list(&pr32_import(&text, file).await, &tokens, &text);
    }
}

#[tokio::test]
async fn pr32_round1_lowercase_second_stock_json_preserves_rejection() {
    pr32_round1_reported_order(false, false).await;
}

#[tokio::test]
async fn pr32_round1_lowercase_second_stock_file_preserves_rejection() {
    pr32_round1_reported_order(true, false).await;
}

#[tokio::test]
async fn pr32_round1_lowercase_duplicate_json_preserves_rejection() {
    pr32_round1_reported_order(false, true).await;
}

#[tokio::test]
async fn pr32_round1_lowercase_duplicate_file_preserves_rejection() {
    pr32_round1_reported_order(true, true).await;
}

#[tokio::test]
async fn pr32_round1_symbol_invalid_permutations_preserve_every_occurrence() {
    // Hand-specified identities, never expectations derived from parser helpers.
    // Three stock pairs (distinct, duplicate, dotted), three case styles, all
    // six indexed orders, four trailing-empty shapes, and both HTTP entrypoints.
    let fixtures = [
        [
            ("AAPL", Some("AAPL")),
            ("MSFT", Some("MSFT")),
            ("INVALID", None),
        ],
        [
            ("aapl", Some("AAPL")),
            ("msft", Some("MSFT")),
            ("invalid", None),
        ],
        [
            ("AaPl", Some("AAPL")),
            ("mSfT", Some("MSFT")),
            ("InVaLiD", None),
        ],
        [
            ("AAPL", Some("AAPL")),
            ("AAPL", Some("AAPL")),
            ("INVALID", None),
        ],
        [
            ("aapl", Some("AAPL")),
            ("aapl", Some("AAPL")),
            ("invalid", None),
        ],
        [
            ("AaPl", Some("AAPL")),
            ("aApL", Some("AAPL")),
            ("InVaLiD", None),
        ],
        [
            ("BRK.B", Some("BRK.B")),
            ("AAPL", Some("AAPL")),
            ("INVALID", None),
        ],
        [
            ("brk.b", Some("BRK.B")),
            ("aapl", Some("AAPL")),
            ("invalid", None),
        ],
        [
            ("bRk.B", Some("BRK.B")),
            ("AaPl", Some("AAPL")),
            ("InVaLiD", None),
        ],
    ];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut requests = 0;
    for file in [false, true] {
        for fixture in fixtures {
            for order in orders {
                for (suffix, empties) in [("", 0), (",", 1), (",,", 2), (",\"\"", 1)] {
                    let mut tokens: Vec<_> = order.iter().map(|&i| fixture[i]).collect();
                    let text = format!(
                        "{}{suffix}",
                        tokens.iter().map(|t| t.0).collect::<Vec<_>>().join(",")
                    );
                    tokens.extend(std::iter::repeat_n(("", None), empties));
                    pr32_round1_assert_list(&pr32_import(&text, file).await, &tokens, &text);
                    requests += 1;
                }
            }
        }
    }
    assert_eq!(requests, 432);
}

#[tokio::test]
async fn final_fix_invalid_list_occurrence_does_not_hide_later_stock() {
    let body = body_json(import_file("list.csv", b"600519,INVALID,00700").await).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    assert_eq!(body["items"][1]["raw_input"], "INVALID");
    assert_eq!(body["items"][1]["code"], Value::Null);
    assert!(body["items"][1]["rejected_reason"].is_string());
    assert_eq!(body["items"][2]["source_row"], 1);
}

#[tokio::test]
async fn final_fix_headerless_code_name_pairs_keep_non_ticker_company_names() {
    for text in ["AAPL,APPLEINC", "AAPL Apple Company", "600519 贵 州 茅 台"] {
        let response = import_file("names.txt", text.as_bytes()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        let expected = if text.starts_with("AAPL") {
            "AAPL"
        } else {
            "600519"
        };
        let name = match text {
            "AAPL,APPLEINC" => "APPLEINC",
            "AAPL Apple Company" => "Apple Company",
            _ => "贵 州 茅 台",
        };
        assert_eq!(body["codes"], json!([expected]), "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 1, "{body}");
        assert_eq!(body["items"][0]["name"], name);
    }
}

#[tokio::test]
async fn final_fix_trailing_empty_list_field_does_not_hide_stock() {
    let body = body_json(import_file("list.csv", b"600519,00700,").await).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
    assert_eq!(body["items"][0]["raw_input"], "600519");
    assert_eq!(body["items"][1]["raw_input"], "00700");
}

#[tokio::test]
async fn final_fix_quoted_single_column_file_lf_and_crlf() {
    for ending in ["\n", "\r\n"] {
        let text = ["\"code\"", "\"600519\"", "\"00700\""].join(ending);
        let response = import_file("list.csv", text.as_bytes()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 2);
        assert_eq!(body["items"][0]["source_row"], 2);
    }
}

#[tokio::test]
async fn final_fix_quoted_single_column_json_lf_and_crlf() {
    for ending in ["\n", "\r\n"] {
        let text = ["\"code\"", "\"600519\"", "\"00700\""].join(ending);
        let response = final_fix_json(&text).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 2);
    }
}

#[tokio::test]
async fn final_fix_spaced_name_header_file_preserves_full_name() {
    let body = body_json(import_file("names.csv", "名称\n五 粮 液".as_bytes()).await).await;
    assert_eq!(body["codes"], json!(["000858"]), "{body}");
    assert_eq!(body["items"][0]["name"], "五 粮 液");
}

#[tokio::test]
async fn final_fix_spaced_name_header_json_preserves_full_name() {
    let body = body_json(final_fix_json("名称\n五 粮 液").await).await;
    assert_eq!(body["codes"], json!(["000858"]), "{body}");
    assert_eq!(body["items"][0]["name"], "五 粮 液");
}

#[tokio::test]
async fn final_fix_semicolon_separator_ignores_quoted_comma() {
    let response = import_file("list.csv", b"AAPL;\"Apple, Inc.\"").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["AAPL"]));
    assert_eq!(body["items"][0]["name"], "Apple, Inc.");
}

#[tokio::test]
async fn final_fix_tab_separator_ignores_quoted_comma() {
    let response = import_file("list.tsv", b"AAPL\t\"Apple, Inc.\"").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["AAPL"]));
    assert_eq!(body["items"][0]["name"], "Apple, Inc.");
}

#[tokio::test]
async fn final_fix_pk_tickers_match_json_text_without_zip_detection() {
    for (text, expected) in [
        ("PKG\nAAPL\n", json!(["PKG", "AAPL"])),
        ("PK\n600519\n", json!(["PK", "600519"])),
    ] {
        let response = router_with(test_state(Arc::new(MarketRegistry::default())), routes())
            .oneshot(multipart(
                "/api/v1/stocks/parse-import",
                "stocks.txt",
                "text/plain",
                text.as_bytes(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_json(response).await["codes"], expected);
        assert_eq!(
            body_json(final_fix_json(text).await).await["codes"],
            expected
        );
    }
}

const ENCODED_TEXT: &str = "名称,股票代码\n贵州茅台,600519.SH\n腾讯控股,HK00700\n贵州茅台,600519\n";

async fn assert_encoded_import(bytes: &[u8]) {
    let response = import_file("stocks.csv", bytes).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 3, "{body}");
    assert_eq!(body["items"][0]["name"], "贵州茅台");
    assert_eq!(body["items"][1]["name"], "腾讯控股");
    assert_eq!(body["items"][0]["confidence"], "medium");
    assert_eq!(body["items"][2]["source_row"], 4);
    assert!(
        body["items"][2]["raw_input"]
            .as_str()
            .unwrap()
            .contains("600519")
    );
    assert_eq!(body["raw_text"], Value::Null);
}

#[tokio::test]
async fn gb18030_four_byte_character_is_not_corrupted() {
    // GB18030 95 32 82 36 is U+20000, outside GBK's repertoire.
    let response = import_file(
        "stocks.csv",
        b"code,name\n600519,\xb9\xf3\xd6\xdd\xc3\xa9\xcc\xa8\x95\x32\x82\x36",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["items"][0]["name"], "贵州茅台𠀀");
}

#[tokio::test]
async fn utf8_bom_headers_names_and_duplicate_occurrences_are_preserved() {
    assert_encoded_import(&[b"\xef\xbb\xbf".as_slice(), ENCODED_TEXT.as_bytes()].concat()).await;
}

fn utf16(little: bool) -> Vec<u8> {
    let mut bytes = if little {
        vec![0xff, 0xfe]
    } else {
        vec![0xfe, 0xff]
    };
    for c in ENCODED_TEXT.encode_utf16() {
        bytes.extend_from_slice(&if little {
            c.to_le_bytes()
        } else {
            c.to_be_bytes()
        });
    }
    bytes
}

#[tokio::test]
async fn utf16_le_headers_names_and_duplicate_occurrences_are_preserved() {
    assert_encoded_import(&utf16(true)).await;
}

#[tokio::test]
async fn utf16_be_headers_names_and_duplicate_occurrences_are_preserved() {
    assert_encoded_import(&utf16(false)).await;
}

#[tokio::test]
async fn gbk_names_and_duplicate_occurrences_are_preserved() {
    assert_encoded_import(b"name,code\n\xb9\xf3\xd6\xdd\xc3\xa9\xcc\xa8,600519.SH\n\xcc\xda\xd1\xb6\xbf\xd8\xb9\xc9,HK00700\n\xb9\xf3\xd6\xdd\xc3\xa9\xcc\xa8,600519\n").await;
}

// A real stored ZIP fixture, independent of the production XLSX reader/dependencies.
fn zip(entries: &[(&str, &str)]) -> Vec<u8> {
    zip_compressed(entries, None)
}

fn deflate(text: &[u8]) -> Vec<u8> {
    let mut compressed = Vec::new();
    let mut accumulator = 0u32;
    let mut count = 0u32;
    let mut bits = |value: u32, width: u32| {
        accumulator |= value << count;
        count += width;
        while count >= 8 {
            compressed.push(accumulator as u8);
            accumulator >>= 8;
            count -= 8;
        }
    };
    fn literal(byte: u8) -> (u32, u32) {
        if byte <= 143 {
            (0x30 + byte as u32, 8)
        } else {
            (0x190 + byte as u32 - 144, 9)
        }
    }
    bits(3, 3);
    let mut index = 0;
    while index < text.len() {
        let byte = text[index];
        let (code, width) = literal(byte);
        bits(code.reverse_bits() >> (32 - width), width);
        index += 1;
        let mut run = 0;
        while index + run < text.len() && text[index + run] == byte {
            run += 1;
        }
        index += run;
        while run >= 258 {
            bits(0xc5u32.reverse_bits() >> 24, 8);
            bits(0, 5);
            run -= 258;
        }
        for _ in 0..run {
            bits(code.reverse_bits() >> (32 - width), width);
        }
    }
    bits(0, 7);
    if count > 0 {
        compressed.push(accumulator as u8);
    }
    compressed
}

fn zip_compressed(entries: &[(&str, &str)], compress_name: Option<&str>) -> Vec<u8> {
    fn u16le(v: &mut Vec<u8>, n: u16) {
        v.extend(n.to_le_bytes());
    }
    fn u32le(v: &mut Vec<u8>, n: u32) {
        v.extend(n.to_le_bytes());
    }
    let mut bytes = Vec::new();
    let mut central = Vec::new();
    for (name, text) in entries {
        let mut crc = !0u32;
        for b in text.bytes() {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320u32 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        crc = !crc;
        let offset = bytes.len() as u32;
        let len = text.len() as u32;
        let method = if compress_name == Some(*name) { 8 } else { 0 };
        let data = if method == 8 {
            deflate(text.as_bytes())
        } else {
            text.as_bytes().to_vec()
        };
        let compressed_len = data.len() as u32;
        u32le(&mut bytes, 0x04034b50);
        for n in [20, 0, method, 0, 0] {
            u16le(&mut bytes, n);
        }
        for n in [crc, compressed_len, len] {
            u32le(&mut bytes, n);
        }
        u16le(&mut bytes, name.len() as u16);
        u16le(&mut bytes, 0);
        bytes.extend(name.as_bytes());
        bytes.extend(data);
        u32le(&mut central, 0x02014b50);
        for n in [20, 20, 0, method, 0, 0] {
            u16le(&mut central, n);
        }
        for n in [crc, compressed_len, len] {
            u32le(&mut central, n);
        }
        for n in [name.len() as u16, 0, 0, 0, 0] {
            u16le(&mut central, n);
        }
        u32le(&mut central, 0);
        u32le(&mut central, offset);
        central.extend(name.as_bytes());
    }
    let start = bytes.len() as u32;
    let len = central.len() as u32;
    bytes.extend(central);
    u32le(&mut bytes, 0x06054b50);
    for n in [0, 0, entries.len() as u16, entries.len() as u16] {
        u16le(&mut bytes, n);
    }
    u32le(&mut bytes, len);
    u32le(&mut bytes, start);
    u16le(&mut bytes, 0);
    bytes
}

fn xlsx() -> Vec<u8> {
    zip(&[
        (
            "[Content_Types].xml",
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet7.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/><Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/></Types>",
        ),
        (
            "_rels/.rels",
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>",
        ),
        (
            "xl/workbook.xml",
            "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"first\" sheetId=\"7\" r:id=\"rId2\"/><sheet name=\"ignored\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        ),
        (
            "xl/_rels/workbook.xml.rels",
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet7.xml\"/><Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/></Relationships>",
        ),
        (
            "xl/sharedStrings.xml",
            "<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><si><t>名称</t></si><si><t>code</t></si><si><r><t>贵州</t></r><r><t>茅台</t></r></si><si><t>00700</t></si></sst>",
        ),
        (
            "xl/worksheets/sheet7.xml",
            "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"C1\" t=\"s\"><v>1</v></c><c r=\"A1\" t=\"s\"><v>0</v></c></row><row r=\"2\"><c r=\"C2\" t=\"inlineStr\"><is><t>600519.SH</t></is></c><c r=\"A2\" t=\"s\"><v>2</v></c></row><row r=\"3\"><c r=\"A3\" t=\"inlineStr\"><is><t>腾讯控股</t></is></c><c r=\"C3\" t=\"s\"><v>3</v></c></row></sheetData></worksheet>",
        ),
        (
            "xl/worksheets/sheet1.xml",
            "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row><c t=\"inlineStr\"><is><t>TSLA</t></is></c></row></sheetData></worksheet>",
        ),
    ])
}

fn compressed_bomb() -> Vec<u8> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(xlsx())).unwrap();
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        if name == "xl/worksheets/sheet7.xml" {
            // Otherwise valid OOXML first worksheet and stocks, plus a compressible XML comment.
            text = text.replace(
                "</worksheet>",
                &format!("<!--{}--></worksheet>", "A".repeat(9 * 1024 * 1024)),
            );
        }
        entries.push((name, text));
    }
    let bytes = zip_compressed(
        &entries
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect::<Vec<_>>(),
        Some("xl/worksheets/sheet7.xml"),
    );
    // Independent ZIP decompressor validates method, CRC and actual expanded XML.
    let mut check = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let mut xml = String::new();
    check
        .by_name("xl/worksheets/sheet7.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("600519.SH") && xml.len() > 9 * 1024 * 1024);
    for event in xml::reader::EventReader::new(xml.as_bytes()) {
        event.unwrap();
    }
    bytes
}

#[tokio::test]
async fn compressed_xlsx_expansion_is_bounded() {
    let bytes = compressed_bomb();
    assert!(bytes.len() < 2 * 1024 * 1024);
    let response = import_file("bomb.xlsx", &bytes).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "xlsx_expansion_limit");
}

fn xlsx_replacing_first_sheet(old: &str, new: &str) -> Vec<u8> {
    xlsx_replacing_part(&xlsx(), "xl/worksheets/sheet7.xml", old, new)
}

fn xlsx_replacing_part(original: &[u8], part: &str, old: &str, new: &str) -> Vec<u8> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(original)).unwrap();
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut value = String::new();
        entry.read_to_string(&mut value).unwrap();
        if name == part {
            value = value.replace(old, new);
        }
        entries.push((name, value));
    }
    zip(&entries
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect::<Vec<_>>())
}

fn final_fix_xlsx_edit(edit: impl FnOnce(&mut Vec<(String, String)>)) -> Vec<u8> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(xlsx())).unwrap();
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        entries.push((name, text));
    }
    edit(&mut entries);
    // Every edited fixture remains a complete XML package, rather than fake ZIP-shaped bytes.
    for (_, text) in &entries {
        for event in xml::reader::EventReader::new(text.as_bytes()) {
            event.unwrap();
        }
    }
    zip(&entries
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect::<Vec<_>>())
}

#[tokio::test]
async fn final_fix_shared_string_phonetics_are_not_displayed_name() {
    let bytes = final_fix_xlsx_edit(|entries| {
        for (name, text) in entries {
            if name == "xl/sharedStrings.xml" {
                *text = text.replace("<r><t>贵州</t></r><r><t>茅台</t></r>", "<r><t>贵州</t></r><r><t>茅台</t></r><rPh sb=\"0\" eb=\"4\"><t>guizhoumaotai</t></rPh>");
            } else if name == "xl/worksheets/sheet7.xml" {
                *text = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c></row><row r=\"2\"><c r=\"A2\" t=\"s\"><v>2</v></c></row></sheetData></worksheet>".into();
            }
        }
    });
    let body = body_json(import_file("names.xlsx", &bytes).await).await;
    assert_eq!(body["codes"], json!(["600519"]), "{body}");
    assert_eq!(body["items"][0]["name"], "贵州茅台");
}

#[tokio::test]
async fn final_fix_inline_string_phonetics_are_not_displayed_name() {
    let bytes = final_fix_xlsx_edit(|entries| {
        for (name, text) in entries {
            if name == "xl/worksheets/sheet7.xml" {
                *text = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>名称</t></is></c></row><row r=\"2\"><c r=\"A2\" t=\"inlineStr\"><is><r><t>贵州</t></r><r><t>茅台</t></r><rPh sb=\"0\" eb=\"4\"><t>guizhoumaotai</t></rPh></is></c></row></sheetData></worksheet>".into();
            }
        }
    });
    let body = body_json(import_file("names.xlsx", &bytes).await).await;
    assert_eq!(body["codes"], json!(["600519"]), "{body}");
    assert_eq!(body["items"][0]["name"], "贵州茅台");
}

#[tokio::test]
async fn final_fix_iso_date_metadata_does_not_reject_stock_columns() {
    let bytes = xlsx_replacing_first_sheet(
        "<row r=\"2\">",
        "<row r=\"2\"><c r=\"D2\" t=\"d\"><v>2027-01-02T00:00:00</v></c>",
    );
    let response = import_file("dates.xlsx", &bytes).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]));
    assert_eq!(body["items"][0]["name"], "贵州茅台");
    assert_eq!(body["items"][1]["name"], "腾讯控股");
}

#[tokio::test]
async fn final_fix_relocated_shared_string_relationship_is_followed() {
    let bytes = final_fix_xlsx_edit(|entries| {
        for (name, text) in entries {
            if name == "xl/sharedStrings.xml" {
                *name = "xl/tables/strings.xml".into();
            }
            if name == "[Content_Types].xml" {
                *text = text.replace("/xl/sharedStrings.xml", "/xl/tables/strings.xml");
            }
            if name == "xl/_rels/workbook.xml.rels" {
                *text = text.replace(
                    "Target=\"sharedStrings.xml\"",
                    "Target=\"tables/strings.xml\"",
                );
            }
        }
    });
    let response = import_file("relocated.xlsx", &bytes).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]));
    assert_eq!(body["items"][0]["name"], "贵州茅台");
    assert_eq!(body["items"][1]["name"], "腾讯控股");
}

fn final_fix_chartsheet_workbook() -> Vec<u8> {
    final_fix_xlsx_edit(|entries| {
        for (name, text) in entries.iter_mut() {
            if name == "[Content_Types].xml" {
                *text = text.replace("</Types>", "<Override PartName=\"/xl/chartsheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml\"/><Override PartName=\"/xl/drawings/drawing1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/><Override PartName=\"/xl/charts/chart1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/></Types>");
            } else if name == "xl/workbook.xml" {
                *text = text.replace("<sheets>", "<bookViews><workbookView/></bookViews><sheets><sheet name=\"chart\" sheetId=\"8\" r:id=\"rIdChart\"/>");
            } else if name == "xl/_rels/workbook.xml.rels" {
                *text = text.replace("</Relationships>", "<Relationship Id=\"rIdChart\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet\" Target=\"chartsheets/sheet1.xml\"/></Relationships>");
            }
        }
        for (name, text) in [
            (
                "xl/chartsheets/sheet1.xml",
                r#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetViews><sheetView workbookViewId="0"/></sheetViews><drawing r:id="rIdDrawing"/></chartsheet>"#,
            ),
            (
                "xl/chartsheets/_rels/sheet1.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdDrawing" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
            ),
            (
                "xl/drawings/drawing1.xml",
                r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="9144000" cy="6858000"/><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="1" name="Chart 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="9144000" cy="6858000"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rIdChart"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#,
            ),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdChart" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/></Relationships>"#,
            ),
            (
                "xl/charts/chart1.xml",
                r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:layout/><c:pieChart><c:varyColors val="1"/><c:ser><c:idx val="0"/><c:order val="0"/><c:cat><c:strLit><c:ptCount val="1"/><c:pt idx="0"><c:v>Stocks</c:v></c:pt></c:strLit></c:cat><c:val><c:numLit><c:formatCode>General</c:formatCode><c:ptCount val="1"/><c:pt idx="0"><c:v>1</c:v></c:pt></c:numLit></c:val></c:ser></c:pieChart></c:plotArea><c:plotVisOnly val="1"/></c:chart></c:chartSpace>"#,
            ),
        ] {
            entries.push((name.into(), text.into()));
        }
    })
}

#[tokio::test]
async fn final_fix_leading_chartsheet_selects_first_actual_worksheet() {
    let response = import_file("chart-first.xlsx", &final_fix_chartsheet_workbook()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(body["items"][0]["name"], "贵州茅台");
}

#[tokio::test]
async fn shared_string_logical_expansion_is_bounded_before_cell_cloning() {
    let shared = xlsx_replacing_part(
        &xlsx(),
        "xl/sharedStrings.xml",
        "</sst>",
        &format!("<si><t>{}</t></si></sst>", "界".repeat(22_000)),
    );
    let mut repeated = String::new();
    for row in 4..204 {
        repeated.push_str(&format!("<row r=\"{row}\"><c r=\"A{row}\" t=\"s\"><v>4</v></c><c r=\"C{row}\" t=\"inlineStr\"><is><t>600519</t></is></c></row>"));
    }
    let bytes = xlsx_replacing_part(
        &shared,
        "xl/worksheets/sheet7.xml",
        "</sheetData>",
        &format!("{repeated}</sheetData>"),
    );
    assert!(bytes.len() < 200_000); // Archive expansion itself is well below8MiB.
    let response = import_file("shared.xlsx", &bytes).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "xlsx_expansion_limit");
}

#[tokio::test]
async fn malicious_xlsx_row_number_is_rejected_without_panicking() {
    let bytes = xlsx_replacing_first_sheet("<row r=\"1\">", &format!("<row r=\"{}\">", usize::MAX));
    let response = import_file("bad.xlsx", &bytes).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn xlsx_uses_first_workbook_sheet_sparse_columns_and_shared_strings() {
    let response = import_file("stocks.xlsx", &xlsx()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]), "{body}");
    assert_eq!(body["items"][0]["name"], "贵州茅台");
    assert_eq!(body["items"][1]["name"], "腾讯控股");
}

#[tokio::test]
async fn offline_name_only_import_resolves_seed_names_and_rejects_ambiguity() {
    let response = import_file(
        "names.csv",
        "名称\n贵州茅台\n中芯国际\n不存在的公司\n".as_bytes(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519"]));
    assert_eq!(body["items"][1]["rejected_reason"], "ambiguous_name");
    assert_eq!(body["items"][2]["rejected_reason"], "unresolved_name");
}

struct LocalNames;
impl LocalStockNameResolver for LocalNames {
    fn candidates(&self, name: &str) -> Vec<String> {
        match name {
            "本地公司" => vec!["123456".into()],
            "多义公司" => vec!["123456".into(), "654321".into()],
            _ => vec![],
        }
    }
}

#[tokio::test]
async fn name_only_import_consults_injected_local_resolver() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    state
        .extensions
        .insert(StockNameResolver(Arc::new(LocalNames)));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/parse-import",
            "names.csv",
            "text/csv",
            "名称\n本地公司\n多义公司\n".as_bytes(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["123456"]));
    assert_eq!(body["items"][1]["rejected_reason"], "ambiguous_name");
}

macro_rules! rejected_file {
    ($name:ident, $file:expr, $bytes:expr) => {
        #[tokio::test]
        async fn $name() {
            let response = import_file($file, &$bytes).await;
            assert!(
                response.status().is_client_error(),
                "{}: {}",
                $file,
                response.status()
            );
        }
    };
}
rejected_file!(
    unclosed_csv_quotes_are_rejected,
    "bad.csv",
    b"code,name\n600519,\"broken".to_vec()
);
rejected_file!(
    truncated_utf16_is_rejected,
    "bad.csv",
    b"\xff\xfe\x31".to_vec()
);
rejected_file!(
    utf32_is_rejected,
    "bad.csv",
    b"\xff\xfe\x00\x00\x31\x00\x00\x00".to_vec()
);
rejected_file!(nul_binary_is_rejected, "bad.csv", b"600519\0AAPL".to_vec());
rejected_file!(
    broken_zip_is_rejected,
    "bad.xlsx",
    b"PK\x03\x04garbage".to_vec()
);
rejected_file!(legacy_xls_is_rejected, "bad.xls", b"600519".to_vec());
rejected_file!(
    oversized_import_is_rejected,
    "large.csv",
    vec![b'X'; 2 * 1024 * 1024 + 1]
);
rejected_file!(
    truncated_gb18030_is_rejected,
    "bad.csv",
    b"code,name\n600519,\x95\x32\x82".to_vec()
);
rejected_file!(
    utf8_bom_does_not_fall_back_to_gbk,
    "bad.csv",
    b"\xef\xbb\xbfcode,name\n600519,\xb9\xf3".to_vec()
);

#[tokio::test]
async fn flat_lists_are_not_artificially_limited_to_table_column_count() {
    let text = format!("{}\nAAPL", vec!["600519"; 200].join(","));
    let response = import_file("codes.txt", text.as_bytes()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "AAPL"]));
    assert_eq!(body["items"].as_array().unwrap().len(), 201);
}

#[tokio::test]
async fn flat_list_provenance_is_per_occurrence_not_an_amplified_row_copy() {
    let response = import_file("codes.txt", b"600519,00700,600519").await;
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]));
    assert_eq!(body["items"][0]["raw_input"], "600519");
    assert_eq!(body["items"][1]["raw_input"], "00700");
    assert_eq!(body["items"][2]["raw_input"], "600519");
    assert_eq!(body["items"][2]["source_row"], 1);
}
rejected_file!(
    pdf_disguised_as_csv_is_rejected,
    "bad.csv",
    b"%PDF-1.7\n600519".to_vec()
);

#[tokio::test]
async fn invalid_exchange_qualifiers_do_not_invent_valid_codes() {
    let response = import_file(
        "stocks.csv",
        b"code\n600519.SZ\nSH000001\nHK.00700\n600519.SH\n",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["00700", "600519"]));
    assert_eq!(body["items"][0]["code"], Value::Null);
    assert_eq!(body["items"][1]["code"], Value::Null);
}

#[tokio::test]
async fn exact_import_file_limit_allows_multipart_envelope() {
    let mut bytes = b"600519".to_vec();
    bytes.resize(2 * 1024 * 1024, b' ');
    let response = import_file("limit.txt", &bytes).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["codes"], json!(["600519"]));
}

#[tokio::test]
async fn image_larger_than_default_axum_limit_reaches_vision() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(EmptyVision));
    let mut bytes = VALID_PNG.to_vec();
    bytes.resize(5 * 1024 * 1024, 0);
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            &bytes,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["codes"], json!([]));
}

#[tokio::test]
async fn oversized_image_is_structured_file_too_large() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    let mut bytes = VALID_PNG.to_vec();
    bytes.resize(5 * 1024 * 1024 + 1, 0);
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            &bytes,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "file_too_large");
}

#[tokio::test]
async fn json_text_limit_is_enforced_in_utf8_bytes() {
    let app = router_with(test_state(Arc::new(MarketRegistry::default())), routes());
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/stocks/parse-import")
                .header("content-type", "application/json")
                .body(Body::from(json!({"text": "贵".repeat(35_000)}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], "text_too_large");
}

#[tokio::test]
async fn image_requires_a_nonempty_upload_filename() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(EmptyVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn valid_image_without_a_provider_is_truthfully_unavailable() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stocks.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = body_json(response).await;
    assert_eq!(body["error"], "service_unavailable");
    assert_eq!(body["codes"], Value::Null);
}

#[tokio::test]
async fn image_magic_must_match_mime_before_provider_lookup() {
    let app = router_with(test_state(Arc::new(MarketRegistry::default())), routes());
    let response = app
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "bad.png",
            "image/png",
            b"this is not a png",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

// The initial behavioral RED proves that a host extension is ignored by the old handler.
// This fixture gains the production VisionProvider implementation after that RED.
const VISION_RAW: &str = r#"[{"code":"600519","name":"贵州茅台","confidence":"high"},{"code":"HK00700","name":"腾讯控股","confidence":"low"},{"code":"600519","confidence":"medium"},{"code":"INVALID","name":"未知","confidence":"nonsense"}]"#;
struct MockVision;
struct FailedVision;
struct EmptyVision;
struct MalformedVision;
struct LegacyVision;
struct FencedVision;

#[async_trait]
impl VisionProvider for MockVision {
    async fn extract(&self, image: VisionImage) -> Result<String, VisionError> {
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.bytes, VALID_PNG);
        Ok(VISION_RAW.into())
    }
}

macro_rules! vision_fixture {
    ($ty:ty, $result:expr) => {
        #[async_trait]
        impl VisionProvider for $ty {
            async fn extract(&self, image: VisionImage) -> Result<String, VisionError> {
                assert_eq!(image.mime_type, "image/png");
                assert!(image.bytes.starts_with(VALID_PNG));
                $result
            }
        }
    };
}
vision_fixture!(
    FailedVision,
    Err(VisionError::ProviderFailed(
        "private-token upstream failure".into()
    ))
);
vision_fixture!(EmptyVision, Ok("[]".into()));
vision_fixture!(MalformedVision, Ok("not JSON and no stock list".into()));
vision_fixture!(LegacyVision, Ok(r#"["600519","HK00700","600519"]"#.into()));
vision_fixture!(
    FencedVision,
    Ok(
        "```json\n[{\"code\":\"600519\",\"name\":\"贵州茅台\",\"confidence\":\"HIGH\"}]\n```"
            .into()
    )
);

#[tokio::test]
async fn fenced_json_vision_items_are_supported() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(FencedVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519"]));
    assert_eq!(body["items"][0]["confidence"], "high");
}

#[tokio::test]
async fn legacy_vision_code_arrays_are_supported_without_losing_duplicates() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(LegacyVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]));
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    assert_eq!(body["items"][0]["confidence"], "medium");
}

#[tokio::test]
async fn provider_failure_is_structured_not_empty_success() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(FailedVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = body_json(response).await;
    assert_eq!(body["error"], "bad_gateway");
    assert!(!body.to_string().contains("private-token"));
    assert_eq!(body["codes"], Value::Null);
}

#[tokio::test]
async fn legitimate_empty_vision_array_is_success() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(EmptyVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await,
        json!({"codes": [], "items": [], "raw_text": null})
    );
}

#[tokio::test]
async fn malformed_vision_output_is_error_not_empty_success() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(MalformedVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(body_json(response).await["error"], "bad_gateway");
}

#[tokio::test]
async fn valid_image_uses_injected_vision_instead_of_unconditional_unavailable() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(MockVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image?include_raw=true",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]));
    assert_eq!(body["items"][0]["confidence"], "high");
    assert_eq!(body["raw_text"], VISION_RAW);
    assert_eq!(body["items"].as_array().unwrap().len(), 4);
    assert_eq!(body["items"][1]["confidence"], "low");
    assert_eq!(body["items"][3]["rejected_reason"], "invalid_code");
    assert_eq!(body["items"][3]["confidence"], "medium");
}

#[tokio::test]
async fn nonempty_vision_response_does_not_leak_raw_by_default() {
    let state = test_state(Arc::new(MarketRegistry::default()));
    attach_vision(&state, Arc::new(MockVision));
    let response = router_with(state, routes())
        .oneshot(multipart(
            "/api/v1/stocks/extract-from-image",
            "stock.png",
            "image/png",
            VALID_PNG,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["codes"], json!(["600519", "00700"]));
    assert_eq!(body["raw_text"], Value::Null);
}
