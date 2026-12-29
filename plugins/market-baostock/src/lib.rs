//! Baostock TCP protocol adapter.
//!
//! Wire format (verified against `baostock 0.9.4` and a live server):
//! a 21-character header `version \x01 type \x01 body_length`, the body, then
//! `\x01<crc32>` and a trailing newline. Compressed responses (`96`, `99`,
//! `9b`, `9d`) carry a zlib stream inside the boundary and append the literal
//! `<![CDATA[]]>` marker after a 13-byte checksum tail.
//!
//! The server keeps per-connection login state, so a session must reuse one
//! socket: login, query, logout.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

const SERVER: &str = "public-api.baostock.com:10030";
const VIP_SERVER: &str = "vip-api.baostock.com:10030";
const CLIENT_VERSION: &str = "00.9.40";
const SPLIT: char = '\u{1}';
const QUERY_HISTORY_K: &str = "95";
const LOGOUT: &str = "02";
const CDATA_END: &[u8] = b"<![CDATA[]]>\n";

/// Pluggable transport so fixtures can validate the framing without a socket.
/// A single call performs the whole session over one logical connection.
pub trait BaostockIo: Send + Sync {
    fn history_session(&self, symbol: &str, days: usize, api_key: Option<&str>)
        -> Result<String>;
}

fn io_error(message: impl Into<String>) -> PluginError {
    PluginError::Lifecycle {
        plugin: "market.baostock".into(),
        phase: dsa_plugin_api::LifecyclePhase::Start,
        message: message.into(),
    }
}

pub struct TcpIo {
    server: String,
    timeout: Duration,
}

impl TcpIo {
    pub fn new(server: impl Into<String>) -> Self {
        Self {
            server: server.into(),
            timeout: Duration::from_secs(12),
        }
    }

    fn connect(&self, api_key: Option<&str>) -> std::result::Result<TcpStream, String> {
        let host = if api_key.is_some_and(|key| key.starts_with("bs-")) {
            VIP_SERVER
        } else {
            &self.server
        };
        let stream = TcpStream::connect(host).map_err(|e| format!("connect failed: {e}"))?;
        stream.set_read_timeout(Some(self.timeout)).ok();
        stream.set_write_timeout(Some(self.timeout)).ok();
        Ok(stream)
    }
}

impl BaostockIo for TcpIo {
    fn history_session(
        &self,
        symbol: &str,
        days: usize,
        api_key: Option<&str>,
    ) -> Result<String> {
        let mut stream = self.connect(api_key).map_err(io_error)?;
        let login = BaostockProvider::frame(
            "00",
            &format!(
                "login{SPLIT}anonymous{SPLIT}123456{SPLIT}{}",
                api_key.filter(|key| key.starts_with("bs-")).unwrap_or("0")
            ),
        );
        let login_reply = exchange(&mut stream, &login)?;
        check_success(&login_reply, "login")?;

        let query = BaostockProvider::history_frame(symbol, days);
        let reply = exchange(&mut stream, &query)?;

        let now = chrono::Local::now().format("%Y%m%d%H%M%S");
        let logout = BaostockProvider::frame(
            LOGOUT,
            &format!("logout{SPLIT}anonymous{SPLIT}{now}"),
        );
        let _ = exchange(&mut stream, &logout);
        Ok(reply)
    }
}

fn exchange(stream: &mut TcpStream, request: &str) -> Result<String> {
    stream
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|e| io_error(format!("write failed: {e}")))?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buffer.extend_from_slice(&chunk[..n]);
                if buffer.ends_with(CDATA_END) {
                    break;
                }
            }
            Err(error) => return Err(io_error(format!("read failed: {error}"))),
        }
    }
    decode_reply(&buffer)
}

/// Decodes one Baostock reply into a plain payload string.
///
/// Uncompressed replies are returned verbatim after the 21-char header. For
/// compressed replies the boundary is really `<stream>\x01<crc32>` followed
/// by a 13-byte tail; zlib stops at its own end marker, so decoding the whole
/// body slice is enough and avoids depending on the tail's exact layout.
pub fn decode_reply(raw: &[u8]) -> Result<String> {
    if raw.len() < 21 {
        return Err(io_error("baostock reply shorter than its header"));
    }
    let header = std::str::from_utf8(&raw[..21])
        .map_err(|e| io_error(format!("invalid header utf-8: {e}")))?;
    let parts: Vec<&str> = header.split(SPLIT).collect();
    if parts.len() != 3 {
        return Err(io_error("unexpected baostock header layout"));
    }
    if matches!(parts[1], "96" | "99" | "9B" | "9D") {
        let end = raw.len().saturating_sub(CDATA_END.len());
        let body = &raw[21..end];
        let mut decoded = vec![0u8; 64 * 1024];
        let mut decoder = flate2::bufread::ZlibDecoder::new(body);
        let mut out = Vec::new();
        loop {
            let n = decoder
                .read(&mut decoded)
                .map_err(|e| io_error(format!("decompress failed: {e}")))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&decoded[..n]);
        }
        return String::from_utf8(out).map_err(|e| io_error(format!("invalid utf-8 body: {e}")));
    }
    let body = &raw[21..];
    let body = body.strip_suffix(b"\n".as_slice()).unwrap_or(body);
    String::from_utf8(body.to_vec()).map_err(|e| io_error(format!("invalid utf-8 body: {e}")))
}

fn check_success(reply: &str, phase: &str) -> Result<()> {
    let first = reply.split(SPLIT).next().unwrap_or("");
    if first == "0" {
        Ok(())
    } else {
        let message = reply.split(SPLIT).nth(1).unwrap_or("unknown error");
        Err(io_error(format!("{phase} failed: code {first} {message}")))
    }
}

#[derive(Clone)]
pub struct BaostockProvider {
    manifest: PluginManifest,
    io: Arc<dyn BaostockIo>,
    api_key: Option<String>,
}

impl BaostockProvider {
    pub fn new(io: Arc<dyn BaostockIo>, api_key: Option<String>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.baostock")
                .name("Baostock")
                .description("Baostock A-share daily data over its native TCP protocol")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.sockets:public-api.baostock.com:10030")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {"apiKey": {"type": "string", "secret": true}}
                }))
                .build(),
            io,
            api_key,
        }
    }

    /// Builds the 21-char header plus CRC32 trailer.
    pub fn frame(message_type: &str, body: &str) -> String {
        let header = format!("{CLIENT_VERSION}{SPLIT}{message_type}{SPLIT}{:010}", body.len());
        let framed = format!("{header}{body}");
        let crc = crc32(framed.as_bytes());
        format!("{framed}{SPLIT}{crc}")
    }

    /// Builds the `query_history_k_data_plus` request body (no login/logout).
    ///
    /// Field order matches upstream's `date,open,high,low,close,preclose,
    /// volume,amount,pctChg`; `adjustflag=2` selects forward adjustment, the
    /// same value `BaostockFetcher._fetch_raw_data` uses.
    pub fn history_frame(symbol: &str, days: usize) -> String {
        let code = Self::bs_code(symbol);
        let end = chrono::Local::now().date_naive();
        let start = end - chrono::Duration::days((days as i64).max(1) + 20);
        let fields = "date,open,high,low,close,preclose,volume,amount,pctChg";
        let body = format!(
            "query_history_k_data_plus{SPLIT}anonymous{SPLIT}1{SPLIT}10000{SPLIT}{code}{SPLIT}{fields}{SPLIT}{}{SPLIT}{}{SPLIT}d{SPLIT}2",
            start.format("%Y-%m-%d"),
            end.format("%Y-%m-%d"),
        );
        Self::frame(QUERY_HISTORY_K, &body)
    }

    /// `600519` -> `sh.600519`, `000001` -> `sz.000001`.
    ///
    /// Mirrors `BaostockFetcher._convert_stock_code`: Shanghai is
    /// `60xxxx`/`68xxxx`, Shenzhen is everything upstream accepts there.
    pub fn bs_code(raw: &str) -> String {
        let code = market_core::symbol::normalize(raw);
        if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) {
            let prefix = if code.starts_with("60") || code.starts_with("68") {
                "sh"
            } else {
                "sz"
            };
            return format!("{prefix}.{code}");
        }
        code
    }

    /// Parses the JSON `record` rows produced by `query_history_k_data_plus`.
    ///
    /// `reply` is the decoded payload (header stripped): seven `\x01`-separated
    /// fields where index 0 is `0` (success), 1 is `success`, and 6 is the JSON
    /// document `{"record": [[...], ...]}`.
    pub fn parse_history(symbol: &str, reply: &str) -> Result<Vec<DailyBar>> {
        let mut parts = reply.split(SPLIT);
        let code = parts.next().unwrap_or("");
        if code != "0" {
            let message = parts.next().unwrap_or("unknown error");
            return Err(io_error(format!(
                "baostock query failed: code {code} {message}"
            )));
        }
        let _status = parts.next();
        let _method = parts.next();
        let _user = parts.next();
        let _page = parts.next();
        let _page_size = parts.next();
        let document = parts.next().ok_or_else(|| io_error("baostock reply missing document"))?;
        let parsed: serde_json::Value = serde_json::from_str(document)
            .map_err(|e| io_error(format!("invalid history JSON: {e}")))?;
        let rows = parsed
            .get("record")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut bars: Vec<DailyBar> = Vec::with_capacity(rows.len());
        for row in rows {
            let cells: Vec<&str> = row
                .as_array()
                .map(|cells| cells.iter().filter_map(|c| c.as_str()).collect())
                .unwrap_or_default();
            if cells.len() < 8 {
                continue;
            }
            let num = |index: usize| cells.get(index).and_then(|v| v.parse::<f64>().ok());
            let (Some(open), Some(high), Some(low), Some(close)) =
                (num(1), num(2), num(3), num(4))
            else {
                continue;
            };
            bars.push(DailyBar {
                symbol: market_core::symbol::normalize(symbol),
                trade_date: cells[0].to_owned(),
                open,
                high,
                low,
                close,
                volume: num(6).unwrap_or(0.0),
                amount: num(7),
                source: "market.baostock".into(),
                prev_close: num(5),
            });
        }
        bars.sort_by(|a, b| a.trade_date.cmp(&b.trade_date));
        Ok(bars)
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn supports_a_share(raw: &str) -> bool {
    let code = market_core::symbol::normalize(raw);
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Upstream excludes Beijing Stock Exchange codes from this source.
    !(code.starts_with("92")
        || code.starts_with("43")
        || code.starts_with("83")
        || code.starts_with("87")
        || code.starts_with("88")
        || code.starts_with("81")
        || code.starts_with("82")
        || code.starts_with("889"))
}

#[async_trait]
impl MarketDataProvider for BaostockProvider {
    fn id(&self) -> &str {
        "market.baostock"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let bars = self.history(symbol, 2).await?;
        let last = bars.last().ok_or_else(|| io_error("Baostock returned no bars"))?;
        let prev_close = last.prev_close.unwrap_or(last.close);
        let market = market_core::symbol::market_of(symbol);
        let change = last.close - prev_close;
        Ok(Quote {
            symbol: market_core::symbol::normalize(symbol),
            name: String::new(),
            price: last.close,
            prev_close,
            change,
            change_percent: if prev_close != 0.0 {
                change / prev_close * 100.0
            } else {
                0.0
            },
            open: Some(last.open),
            high: Some(last.high),
            low: Some(last.low),
            volume: last.volume,
            amount: last.amount,
            source: "market.baostock".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: last.trade_date.clone(),
        })
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        if !supports_a_share(symbol) {
            return Err(io_error("Baostock supports A-share codes only"));
        }
        let io = self.io.clone();
        let symbol = symbol.to_owned();
        let api_key = self.api_key.clone();
        market_core::run_provider(move || {
            let reply = io.history_session(&symbol, days, api_key.as_deref())?;
            Self::parse_history(&symbol, &reply)
        })
        .await
    }

    fn supports(&self, symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        supports_a_share(symbol)
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: self.id().into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }
}

#[async_trait]
impl Plugin for BaostockProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_is_21_chars_and_crc_is_appended() {
        let frame = BaostockProvider::frame("00", "login");
        assert_eq!(frame[..21].chars().count(), 21);
        assert!(frame.contains(SPLIT));
        let boundary = frame[..frame.len() - 1].rfind(SPLIT).unwrap();
        let expected = crc32(frame[..boundary].as_bytes()).to_string();
        assert_eq!(&frame[boundary + 1..], expected);
    }

    #[test]
    fn maps_bs_codes_like_upstream() {
        assert_eq!(BaostockProvider::bs_code("600519"), "sh.600519");
        assert_eq!(BaostockProvider::bs_code("688981"), "sh.688981");
        assert_eq!(BaostockProvider::bs_code("000001"), "sz.000001");
        assert_eq!(BaostockProvider::bs_code("300750"), "sz.300750");
    }

    #[test]
    fn parses_live_shape_json_record() {
        let reply = format!(
            "0{SPLIT}success{SPLIT}query_history_k_data_plus{SPLIT}anonymous{SPLIT}1{SPLIT}5{SPLIT}{{\"record\":[[\"2026-12-21\",\"11.7300\",\"11.8500\",\"11.7000\",\"11.7700\",\"11.7000\",\"107766812\",\"1270585914.8500\",\"0.5983\"],[\"2026-12-22\",\"11.7600\",\"11.9500\",\"11.6800\",\"11.9200\",\"11.7700\",\"143612088\",\"1696702929.1900\",\"1.2744\"]]}}{SPLIT}sz.000001"
        );
        let bars = BaostockProvider::parse_history("000001", &reply).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].trade_date, "2026-12-21");
        assert_eq!(bars[0].open, 11.73);
        assert_eq!(bars[0].prev_close, Some(11.70));
        assert_eq!(bars[0].volume, 107_766_812.0);
        assert_eq!(bars[1].change_percent().unwrap().abs() > 1.0, true);
    }

    #[test]
    fn surfaces_protocol_error_code() {
        let reply = format!("10004006{SPLIT}请求参数不正确{SPLIT}query");
        let error = BaostockProvider::parse_history("000001", &reply).unwrap_err();
        assert!(error.to_string().contains("10004006"));
    }

    #[test]
    fn rejects_invalid_symbols_and_excludes_beijing() {
        assert!(supports_a_share("600519"));
        assert!(supports_a_share("000001"));
        assert!(!supports_a_share("920748"));
        assert!(!supports_a_share("AAPL"));
        assert!(!supports_a_share("00700"));
    }

    #[test]
    fn decodes_compressed_wire_reply() {
        // Captured from `query_history_k_data_plus` for sz.000001 on 2026-12-28.
        let wire = concat!(
            "30302e392e3130013936013030303030303032333078018550d16e83300c947f25cf01d94e81",
            "64affb8c0a2114a2528d1246605337eddf978c6a1d7d995f72e7d8bed32184d55a1702bcae6e",
            "be36fd392c3ebe2f4dd72e6d330d6b8076f4e3f5e2232228e053cccefab9134fc7a360e43223",
            "cef820a420ce51e3ad364ec59e233df072cf7fbf31ee6b5569a32a934e219152541acaab3813",
            "3b19e64a615c17b5fce3a3d874f14197d45ee73f1fe9f056c907a2e183493e4ca999587195c4",
            "930dcc6f6375fd05e1636304313c27fde446d99f4fbd1cfcbbb4830f4e4e31bc1ff0e687f5e2",
            "641b731d1739d9e5b93fc13dce3bd4d0017f03ab5d63ee01313336363433363832360a3c215b",
            "43444154415b5d5d3e0a"
        );
        let raw: Vec<u8> = (0..wire.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&wire[i..i + 2], 16).unwrap())
            .collect();
        let reply = decode_reply(&raw).unwrap();
        let bars = BaostockProvider::parse_history("000001", &reply).unwrap();
        assert!(!bars.is_empty());
        assert!(bars.iter().all(|bar| bar.close > 0.0 && bar.volume > 0.0));
    }
}
