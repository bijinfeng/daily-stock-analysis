//! PytDX adapter: the Tongdaxin binary quote protocol over TCP.
//!
//! Every request is answered with a 16-byte header (`<IIIHH`: magic, sequence,
//! reserved, zip size, unzip size) and a body that is zlib-compressed whenever
//! the two sizes differ. Prices and volumes use TDX's variable-length integer
//! encoding, ported from the upstream `pytdx` helpers so fixtures can be
//! compared field by field against the Python implementation.

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginError, PluginManifest, Result};
use market_core::{DailyBar, MarketDataProvider, ProviderHealth, Quote};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

/// The three handshake frames every TDX server expects after `connect`.
const SETUP_FRAMES: [&[u8]; 3] = [
    &[
        0x0c, 0x02, 0x18, 0x93, 0x00, 0x01, 0x03, 0x00, 0x03, 0x00, 0x0d, 0x00, 0x01,
    ],
    &[
        0x0c, 0x02, 0x18, 0x94, 0x00, 0x01, 0x03, 0x00, 0x03, 0x00, 0x0d, 0x00, 0x02,
    ],
    &[
        0x0c, 0x03, 0x18, 0x99, 0x00, 0x01, 0x20, 0x00, 0x20, 0x00, 0xdb, 0x0f, 0xd5, 0xd0,
        0xc9, 0xcc, 0xd6, 0xa4, 0xa8, 0xaf, 0x00, 0x00, 0x00, 0x8f, 0xc2, 0x25, 0x40, 0x13,
        0x00, 0x00, 0xd5, 0x00, 0xc9, 0xcc, 0xbd, 0xf0, 0xd7, 0xea, 0x00, 0x00, 0x00, 0x02,
    ],
];

const DEFAULT_SERVERS: &[&str] = &["115.238.56.198:7709", "180.153.18.170:7709"];
const RSP_HEADER_LEN: usize = 16;

pub trait TdxIo: Send + Sync {
    /// Sends one already-framed request (after the handshake) and returns the
    /// decoded body. Fixtures implement this directly.
    fn request(&self, frame: &[u8]) -> Result<Vec<u8>>;
    /// Sends a request on a fresh connection after performing the handshake.
    fn request_with_handshake(&self, frame: &[u8]) -> Result<Vec<u8>> {
        self.request(frame)
    }
}

pub struct TcpTdxIo {
    servers: Vec<String>,
    timeout: Duration,
}

impl TcpTdxIo {
    pub fn new(servers: Vec<String>) -> Self {
        Self {
            servers: if servers.is_empty() {
                DEFAULT_SERVERS.iter().map(|s| (*s).to_owned()).collect()
            } else {
                servers
            },
            timeout: Duration::from_secs(6),
        }
    }

    fn request_one(
        &self,
        server: &str,
        frame: &[u8],
        handshake: bool,
    ) -> std::result::Result<Vec<u8>, String> {
        let mut stream = TcpStream::connect(server).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(self.timeout)).ok();
        stream.set_write_timeout(Some(self.timeout)).ok();
        if handshake {
            for setup in SETUP_FRAMES {
                stream.write_all(setup).map_err(|e| e.to_string())?;
                read_package(&mut stream)?;
            }
        }
        stream.write_all(frame).map_err(|e| e.to_string())?;
        read_package(&mut stream)
    }
}

fn read_package(stream: &mut TcpStream) -> std::result::Result<Vec<u8>, String> {
    let mut header = [0u8; RSP_HEADER_LEN];
    stream.read_exact(&mut header).map_err(|e| e.to_string())?;
    let zip_size = u16::from_le_bytes([header[12], header[13]]) as usize;
    let unzip_size = u16::from_le_bytes([header[14], header[15]]) as usize;
    let mut body = vec![0u8; zip_size];
    stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    if zip_size == unzip_size {
        return Ok(body);
    }
    let mut decoder = flate2::read::ZlibDecoder::new(body.as_slice());
    let mut decoded = Vec::with_capacity(unzip_size);
    decoder.read_to_end(&mut decoded).map_err(|e| e.to_string())?;
    Ok(decoded)
}

impl TdxIo for TcpTdxIo {
    fn request(&self, frame: &[u8]) -> Result<Vec<u8>> {
        let mut last_error = String::new();
        for server in &self.servers {
            match self.request_one(server, frame, true) {
                Ok(body) => return Ok(body),
                Err(message) => last_error = format!("{server}: {message}"),
            }
        }
        Err(PluginError::Lifecycle {
            plugin: "market.pytdx".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: format!("all TDX servers failed: {last_error}"),
        })
    }
}

#[derive(Clone)]
pub struct PytdxProvider {
    manifest: PluginManifest,
    io: Arc<dyn TdxIo>,
}

impl PytdxProvider {
    pub fn new(io: Arc<dyn TdxIo>) -> Self {
        Self {
            manifest: PluginManifest::builder("market.pytdx")
                .name("PytDX (通达信)")
                .description("通达信 binary quote protocol over TCP")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.sockets:115.238.56.198:7709")
                .capability("network.sockets:180.153.18.170:7709")
                .build(),
            io,
        }
    }

    /// `600519` -> (1, "600519"), `000001` -> (0, "000001").
    ///
    /// Mirrors upstream: Shanghai is `60/68/51/52/56/58`, everything else is
    /// Shenzhen; Beijing Stock Exchange codes are rejected because upstream
    /// explicitly excludes them from this source.
    pub fn market_and_code(raw: &str) -> Option<(u8, String)> {
        let code = market_core::symbol::normalize(raw);
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if is_bse(&code) {
            return None;
        }
        let market = if code.starts_with("60")
            || code.starts_with("68")
            || code.starts_with("51")
            || code.starts_with("52")
            || code.starts_with("56")
            || code.starts_with("58")
        {
            1
        } else {
            0
        };
        Some((market, code))
    }

    /// One `get_security_quotes` request (command 0x10c, flag 0x02006320).
    pub fn quote_frame(market: u8, code: &str) -> Vec<u8> {
        let pkg_data_len: u16 = 7 + 12;
        let mut frame = Vec::with_capacity(29);
        frame.extend_from_slice(&0x10cu16.to_le_bytes());
        frame.extend_from_slice(&0x02006320u32.to_le_bytes());
        frame.extend_from_slice(&pkg_data_len.to_le_bytes());
        frame.extend_from_slice(&pkg_data_len.to_le_bytes());
        frame.extend_from_slice(&0x5053eu32.to_le_bytes());
        frame.extend_from_slice(&0u32.to_le_bytes());
        frame.extend_from_slice(&0u16.to_le_bytes());
        frame.extend_from_slice(&1u16.to_le_bytes());
        frame.push(market);
        let mut code_bytes = [0u8; 6];
        code_bytes.copy_from_slice(&code.as_bytes()[..6]);
        frame.extend_from_slice(&code_bytes);
        frame
    }

    /// One `get_security_bars` request (command 0x10c, flag 0x052d, daily).
    pub fn bars_frame(market: u8, code: &str, start: u16, count: u16) -> Vec<u8> {
        let mut frame = Vec::with_capacity(38);
        frame.extend_from_slice(&0x10cu16.to_le_bytes());
        frame.extend_from_slice(&0x01016408u32.to_le_bytes());
        frame.extend_from_slice(&0x1cu16.to_le_bytes());
        frame.extend_from_slice(&0x1cu16.to_le_bytes());
        frame.extend_from_slice(&0x052du16.to_le_bytes());
        frame.extend_from_slice(&u16::from(market).to_le_bytes());
        let mut code_bytes = [0u8; 6];
        code_bytes.copy_from_slice(&code.as_bytes()[..6]);
        frame.extend_from_slice(&code_bytes);
        frame.extend_from_slice(&9u16.to_le_bytes());
        frame.extend_from_slice(&1u16.to_le_bytes());
        frame.extend_from_slice(&start.to_le_bytes());
        frame.extend_from_slice(&count.to_le_bytes());
        frame.extend_from_slice(&[0u8; 10]);
        frame
    }

    /// Decodes the body of `get_security_quotes`.
    ///
    /// Field order mirrors upstream `GetSecurityQuotesCmd.parseResponse`:
    /// header (9 bytes), price, last-close diff, open/high/low diffs,
    /// reversed0, reversed1, then volume, current volume and raw amount.
    pub fn parse_quote(code: &str, body: &[u8]) -> Result<Quote> {
        let truncated = || PluginError::Lifecycle {
            plugin: "market.pytdx".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "TDX quote response truncated".into(),
        };
        if body.len() < 4 {
            return Err(truncated());
        }
        let count = u16::from_le_bytes([body[2], body[3]]);
        if count == 0 {
            return Err(PluginError::Lifecycle {
                plugin: "market.pytdx".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "TDX returned no quotes".into(),
            });
        }
        if body.len() < 13 {
            return Err(truncated());
        }
        let mut pos = 4 + 9;
        let (price, next) = read_price(body, pos);
        pos = next;
        let (prev_diff, next) = read_price(body, pos);
        pos = next;
        let (open_diff, next) = read_price(body, pos);
        pos = next;
        let (high_diff, next) = read_price(body, pos);
        pos = next;
        let (low_diff, next) = read_price(body, pos);
        pos = next;
        let (_reversed0, next) = read_price(body, pos);
        pos = next;
        let (_reversed1, next) = read_price(body, pos);
        pos = next;
        let (vol, next) = read_price(body, pos);
        pos = next;
        let (_cur_vol, next) = read_price(body, pos);
        pos = next;
        if body.len() < pos + 4 {
            return Err(truncated());
        }
        let amount_raw = u32::from_le_bytes([body[pos], body[pos + 1], body[pos + 2], body[pos + 3]]);

        // Upstream `_cal_price(base, diff)` is `(base + diff) / 100`.
        let unit = |value: i64| value as f64 / 100.0;
        let price_f = unit(price);
        let prev_close = unit(price + prev_diff);
        let open = unit(price + open_diff);
        let high = unit(price + high_diff);
        let low = unit(price + low_diff);
        let change = price_f - prev_close;
        let market = market_core::symbol::market_of(code);
        Ok(Quote {
            symbol: market_core::symbol::normalize(code),
            name: String::new(),
            price: price_f,
            prev_close,
            change,
            change_percent: if prev_close != 0.0 { change / prev_close * 100.0 } else { 0.0 },
            open: Some(open),
            high: Some(high),
            low: Some(low),
            volume: vol as f64,
            amount: Some(read_volume(amount_raw)),
            source: "market.pytdx".into(),
            market: Some(market.as_str().into()),
            currency: Some(market.currency().into()),
            as_of: String::new(),
        })
    }

    /// Decodes the body of `get_security_bars`; upstream walks the delta chain
    /// `pre_diff_base -> open -> close -> high/low`.
    pub fn parse_bars(code: &str, body: &[u8]) -> Result<Vec<DailyBar>> {
        let truncated = || PluginError::Lifecycle {
            plugin: "market.pytdx".into(),
            phase: dsa_plugin_api::LifecyclePhase::Start,
            message: "TDX bars response truncated".into(),
        };
        if body.len() < 2 {
            return Err(truncated());
        }
        let count = u16::from_le_bytes([body[0], body[1]]) as usize;
        let mut pos = 2;
        let mut bars: Vec<DailyBar> = Vec::with_capacity(count);
        let mut base: i64 = 0;
        for _ in 0..count {
            if body.len() < pos + 4 {
                break;
            }
            // Daily bars (category 9) carry `YYYYMMDD` as a little-endian u32;
            // intraday categories use a packed zip-day + minute pair instead.
            let packed_date = u32::from_le_bytes([
                body[pos],
                body[pos + 1],
                body[pos + 2],
                body[pos + 3],
            ]);
            pos += 4;
            let (open_diff, next) = read_price(body, pos);
            pos = next;
            let (close_diff, next) = read_price(body, pos);
            pos = next;
            let (high_diff, next) = read_price(body, pos);
            pos = next;
            let (low_diff, next) = read_price(body, pos);
            pos = next;
            if body.len() < pos + 8 {
                break;
            }
            let vol_raw = u32::from_le_bytes([body[pos], body[pos + 1], body[pos + 2], body[pos + 3]]);
            pos += 4;
            let amount_raw =
                u32::from_le_bytes([body[pos], body[pos + 1], body[pos + 2], body[pos + 3]]);
            pos += 4;

            let open_base = base + open_diff;
            let open = open_base as f64 / 1000.0;
            let close = (open_base + close_diff) as f64 / 1000.0;
            let high = (open_base + high_diff) as f64 / 1000.0;
            let low = (open_base + low_diff) as f64 / 1000.0;
            base = open_base + close_diff;

            let year = packed_date / 10_000;
            let month = (packed_date % 10_000) / 100;
            let day = packed_date % 100;
            let prev_close = bars.last().map(|previous: &DailyBar| previous.close);
            bars.push(DailyBar {
                symbol: market_core::symbol::normalize(code),
                trade_date: format!("{year:04}-{month:02}-{day:02}"),
                open,
                high,
                low,
                close,
                volume: read_volume(vol_raw),
                amount: Some(read_volume(amount_raw)),
                source: "market.pytdx".into(),
                prev_close,
            });
        }
        Ok(bars)
    }
}

fn is_bse(code: &str) -> bool {
    code.starts_with("92")
        || code.starts_with("43")
        || code.starts_with("83")
        || code.starts_with("87")
        || code.starts_with("88")
        || code.starts_with("81")
        || code.starts_with("82")
        || code.starts_with("889")
}

/// TDX variable-length signed integer (port of `pytdx.helper.get_price`).
fn read_price(data: &[u8], mut pos: usize) -> (i64, usize) {
    let mut shift = 6;
    let first = data.get(pos).copied().unwrap_or(0);
    let mut value = i64::from(first & 0x3f);
    let negative = (first & 0x40) != 0;
    let mut byte = first;
    if (byte & 0x80) != 0 {
        loop {
            pos += 1;
            byte = data.get(pos).copied().unwrap_or(0);
            value += i64::from(byte & 0x7f) << shift;
            shift += 7;
            if (byte & 0x80) == 0 {
                break;
            }
        }
    }
    pos += 1;
    if negative {
        value = -value;
    }
    (value, pos)
}

/// TDX four-byte integer-to-float volume encoding (port of `pytdx.helper.get_volume`).
fn read_volume(raw: u32) -> f64 {
    let logpoint = (raw >> 24) as i32;
    let hleax = ((raw >> 16) & 0xff) as i32;
    let lheax = ((raw >> 8) & 0xff) as i32;
    let lleax = (raw & 0xff) as i32;
    let dw_ecx = logpoint * 2 - 0x7f;
    let dw_edx = logpoint * 2 - 0x86;
    let dw_esi = logpoint * 2 - 0x8e;
    let dw_eax = logpoint * 2 - 0x96;
    let mut result = 2f64.powi(dw_ecx.abs());
    if dw_ecx < 0 {
        result = 1.0 / result;
    }
    result += if hleax > 0x80 {
        2f64.powi(dw_edx) * 128.0 + f64::from(hleax & 0x7f) * 2f64.powi(dw_edx + 1)
    } else if dw_edx >= 0 {
        2f64.powi(dw_edx) * f64::from(hleax)
    } else {
        (1.0 / 2f64.powi(-dw_edx)) * f64::from(hleax)
    };
    let mut xmm3 = 2f64.powi(dw_esi) * f64::from(lheax);
    let mut xmm1 = 2f64.powi(dw_eax) * f64::from(lleax);
    if hleax & 0x80 != 0 {
        xmm3 *= 2.0;
        xmm1 *= 2.0;
    }
    result + xmm3 + xmm1
}

#[async_trait]
impl MarketDataProvider for PytdxProvider {
    fn id(&self) -> &str {
        "market.pytdx"
    }

    async fn quote(&self, symbol: &str) -> Result<Quote> {
        let io = self.io.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let (market, code) = Self::market_and_code(&symbol).ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.pytdx".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "PytDX supports non-Beijing A-share codes only".into(),
            })?;
            let body = io.request(&Self::quote_frame(market, &code))?;
            Self::parse_quote(&symbol, &body)
        })
        .await
    }

    async fn history(&self, symbol: &str, days: usize) -> Result<Vec<DailyBar>> {
        let io = self.io.clone();
        let symbol = symbol.to_owned();
        market_core::run_provider(move || {
            let (market, code) = Self::market_and_code(&symbol).ok_or_else(|| PluginError::Lifecycle {
                plugin: "market.pytdx".into(),
                phase: dsa_plugin_api::LifecyclePhase::Start,
                message: "PytDX supports non-Beijing A-share codes only".into(),
            })?;
            let count = days.clamp(1, 800) as u16;
            let body = io.request(&Self::bars_frame(market, &code, 0, count))?;
            Self::parse_bars(&symbol, &body)
        })
        .await
    }

    fn supports(&self, symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        Self::market_and_code(symbol).is_some()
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
impl Plugin for PytdxProvider {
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

    /// The 186-byte `get_security_bars` sample embedded in upstream
    /// `pytdx/parser/get_security_bars.py`.
    const UPSTREAM_BARS: &str = concat!(
        "b1cb74000c01086401002d05aa00aa000a006ec73301b28c011e3254a081ad4816d6984d6f",
        "c7330154ae0182024ab0a51d4978090c4e70c733015414285e8003bb488b59a64d71c73301",
        "140086015ec059274945cb154e74c73301006828724060f648ae0edc4d75c73301000a1e7c",
        "40f6da48a37dc24d76c7330100680ad0018052b748ad68a24d77c7330100680072a0f0a4",
        "48f8b9914d78c733010054285ee0a48b48c294764d7bc733010aa401b8014a001def4874",
        "abd44d"
    );

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn quote_frame_matches_upstream_bytes() {
        let frame = PytdxProvider::quote_frame(1, "600519");
        assert_eq!(frame.len(), 29);
        assert_eq!(&frame[..2], &0x10cu16.to_le_bytes());
        assert_eq!(&frame[2..6], &0x02006320u32.to_le_bytes());
        assert_eq!(&frame[10..14], &0x5053eu32.to_le_bytes());
        assert_eq!(&frame[20..22], &1u16.to_le_bytes());
        assert_eq!(&frame[23..29], b"600519");
    }

    #[test]
    fn bars_frame_matches_upstream_bytes() {
        let frame = PytdxProvider::bars_frame(0, "000001", 0, 10);
        assert_eq!(frame.len(), 38);
        assert_eq!(
            hex(&frame.iter().map(|b| format!("{b:02x}")).collect::<String>()),
            hex("0c01086401011c001c002d0500003030303030310900010000000a0000000000000000000000")
        );
    }

    #[test]
    fn parse_bars_matches_upstream_golden_rows() {
        let packet = hex(UPSTREAM_BARS);
        let bars = PytdxProvider::parse_bars("000001", &packet[16..]).unwrap();
        assert_eq!(bars.len(), 10);
        let first = &bars[0];
        assert_eq!(first.trade_date, "2017-06-06");
        assert_eq!(first.open, 9.01);
        assert_eq!(first.high, 9.06);
        assert_eq!(first.low, 8.99);
        assert_eq!(first.close, 9.04);
        assert_eq!(first.volume, 355341.0);
        assert_eq!(first.amount, Some(320520896.0));
        let last = bars.last().unwrap();
        assert_eq!(last.trade_date, "2017-06-19");
        assert_eq!(last.close, 9.13);
        assert_eq!(last.volume, 489704.0);
        assert_eq!(bars[1].prev_close, Some(9.04));
    }

    #[test]
    fn read_price_decodes_varints() {
        assert_eq!(read_price(&[0x3f], 0), (63, 1));
        assert_eq!(read_price(&[0x81, 0x01], 0), (65, 2));
        assert_eq!(read_price(&[0xc0, 0x01], 0), (-64, 2));
    }

    #[test]
    fn read_volume_zero_and_known_bytes() {
        // Upstream's formula has a non-zero floor for a zero raw value.
        assert!((read_volume(0) - 5.877_471_754_111_438e-39).abs() < 1e-45);
        // Same raw value as upstream's first golden bar (bytes `a0 81 ad 48`).
        assert_eq!(read_volume(u32::from_le_bytes([0xa0, 0x81, 0xad, 0x48])), 355341.0);
    }

    #[test]
    fn market_mapping_follows_upstream_prefixes() {
        assert_eq!(PytdxProvider::market_and_code("600519").unwrap(), (1, "600519".into()));
        assert_eq!(PytdxProvider::market_and_code("688981").unwrap(), (1, "688981".into()));
        assert_eq!(PytdxProvider::market_and_code("510300").unwrap(), (1, "510300".into()));
        assert_eq!(PytdxProvider::market_and_code("000001").unwrap(), (0, "000001".into()));
        assert_eq!(PytdxProvider::market_and_code("300750").unwrap(), (0, "300750".into()));
        assert!(PytdxProvider::market_and_code("920748").is_none());
        assert!(PytdxProvider::market_and_code("AAPL").is_none());
    }
}
