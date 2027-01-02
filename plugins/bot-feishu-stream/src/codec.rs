//! Bounded pbbp2 subset from the pinned official SDK; see PROTOCOL.md.
//! No compression or encryption algorithm is inferred from the schema.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use bot_core::BotError;
use serde_json::Value;

pub(crate) const MAX_FRAME: usize = 2 * 1024 * 1024;
const MAX_MESSAGE: usize = 1024 * 1024;
const MAX_FRAGMENTS: usize = 128;
const MAX_PENDING: usize = 64;
const MAX_BUFFERED: usize = 4 * MAX_MESSAGE;
const MAX_COMPLETED: usize = 1024;
const FRAGMENT_TTL: Duration = Duration::from_secs(5);
const REPLAY_TTL: Duration = Duration::from_secs(300);

fn invalid(message: &str) -> BotError {
    BotError::InvalidEvent(format!("feishu protobuf: {message}"))
}

fn varint(input: &[u8], pos: &mut usize) -> Result<u64, BotError> {
    let mut out = 0;
    for shift in (0..70).step_by(7) {
        let b = *input.get(*pos).ok_or_else(|| invalid("truncated varint"))?;
        *pos += 1;
        if shift == 63 && b > 1 {
            return Err(invalid("varint overflow"));
        }
        out |= ((b & 127) as u64) << shift;
        if b & 128 == 0 {
            return Ok(out);
        }
    }
    Err(invalid("varint overflow"))
}
fn put_varint(mut n: u64, out: &mut Vec<u8>) {
    while n > 127 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn put_bytes(tag: u8, data: &[u8], out: &mut Vec<u8>) {
    out.push(tag);
    put_varint(data.len() as u64, out);
    out.extend_from_slice(data);
}

struct Field<'a> {
    number: u32,
    wire: u8,
    value: &'a [u8],
    raw: &'a [u8],
}
fn fields(input: &[u8]) -> Result<Vec<Field<'_>>, BotError> {
    let mut pos = 0;
    let mut out = Vec::new();
    while pos < input.len() {
        // A small frame can otherwise produce millions of empty unknown fields.
        if out.len() >= 256 {
            return Err(invalid("too many fields"));
        }
        let start = pos;
        let tag = varint(input, &mut pos)?;
        let number = tag >> 3;
        if number == 0 || number > 0x1fff_ffff {
            return Err(invalid("invalid field tag"));
        }
        let wire = (tag & 7) as u8;
        let (value_start, len) = match wire {
            0 => {
                let s = pos;
                varint(input, &mut pos)?;
                (s, pos - s)
            }
            1 => (pos, 8),
            2 => {
                let len = usize::try_from(varint(input, &mut pos)?)
                    .map_err(|_| invalid("length overflow"))?;
                (pos, len)
            }
            5 => (pos, 4),
            _ => return Err(invalid("unsupported protobuf wire type")),
        };
        let end = value_start
            .checked_add(len)
            .filter(|end| *end <= input.len())
            .ok_or_else(|| invalid("truncated field"))?;
        pos = end;
        out.push(Field {
            number: number as u32,
            wire,
            value: &input[value_start..end],
            raw: &input[start..end],
        });
    }
    Ok(out)
}
fn text(field: &Field<'_>) -> Result<String, BotError> {
    if field.wire != 2 {
        return Err(invalid("wrong string wire type"));
    }
    std::str::from_utf8(field.value)
        .map(str::to_owned)
        .map_err(|_| invalid("invalid UTF-8 field"))
}
fn header(data: &[u8]) -> Result<(String, String), BotError> {
    let mut key = None;
    let mut value = None;
    for f in fields(data)? {
        match f.number {
            1 if key.is_none() => key = Some(text(&f)?),
            2 if value.is_none() => value = Some(text(&f)?),
            1 | 2 => return Err(invalid("duplicate header field")),
            _ => {}
        }
    }
    Ok((
        key.ok_or_else(|| invalid("missing header key"))?,
        value.ok_or_else(|| invalid("missing header value"))?,
    ))
}

struct Frame<'a> {
    method: u64,
    service: u64,
    headers: HashMap<String, String>,
    encoding: String,
    payload_type: String,
    payload: &'a [u8],
    raw: Vec<Field<'a>>,
}
impl<'a> Frame<'a> {
    fn decode(data: &'a [u8]) -> Result<Self, BotError> {
        if data.len() > MAX_FRAME {
            return Err(invalid("frame size limit"));
        }
        let raw = fields(data)?;
        let mut required = [None; 4];
        let mut headers = HashMap::new();
        let mut encoding = String::new();
        let mut payload_type = String::new();
        let mut payload = &[][..];
        let mut seen = [false; 10];
        let mut metadata_bytes = 0;
        for f in &raw {
            if f.number != 8 {
                metadata_bytes += f.raw.len();
                if metadata_bytes > 64 * 1024 {
                    return Err(invalid("metadata size limit"));
                }
            }
            if matches!(f.number, 6 | 7 | 9) && f.value.len() > 512 {
                return Err(invalid("metadata string size limit"));
            }
            if (1..=9).contains(&f.number) && f.number != 5 {
                if seen[f.number as usize] {
                    return Err(invalid("duplicate frame field"));
                }
                seen[f.number as usize] = true;
            }
            match f.number {
                1..=4 => {
                    if f.wire != 0 {
                        return Err(invalid("wrong integer wire type"));
                    }
                    required[f.number as usize - 1] = Some(varint(f.value, &mut 0)?);
                }
                5 => {
                    if f.wire != 2 {
                        return Err(invalid("wrong header wire type"));
                    }
                    if headers.len() >= 128 {
                        return Err(invalid("too many headers"));
                    }
                    let (k, v) = header(f.value)?;
                    if k.len() > 512 || v.len() > 512 {
                        return Err(invalid("header string size limit"));
                    }
                    if headers.insert(k, v).is_some() {
                        return Err(invalid("duplicate header key"));
                    }
                }
                6 => encoding = text(f)?,
                7 => payload_type = text(f)?,
                8 => {
                    if f.wire != 2 {
                        return Err(invalid("wrong payload wire type"));
                    }
                    payload = f.value;
                }
                9 => {
                    text(f)?;
                }
                _ => {} // Forward-compatible fields are retained verbatim in ACKs.
            }
        }
        if required.iter().any(Option::is_none) {
            return Err(invalid("missing required frame field"));
        }
        let service = required[2].unwrap();
        let method = required[3].unwrap();
        if service > i32::MAX as u64 || method > 1 {
            return Err(invalid("invalid service or method"));
        }
        if !encoding.is_empty() {
            return Err(BotError::Unsupported(
                "feishu payload_encoding is not supported".into(),
            ));
        }
        Ok(Self {
            method,
            service,
            headers,
            encoding,
            payload_type,
            payload,
            raw,
        })
    }
    fn get(&self, name: &str) -> Result<&str, BotError> {
        self.headers
            .get(name)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("missing event header"))
    }
    fn ack(&self, elapsed: u128) -> Vec<u8> {
        let mut out = Vec::new();
        for f in &self.raw {
            if f.number == 8 {
                continue;
            }
            if f.number == 5 && header(f.value).is_ok_and(|(k, _)| k == "biz_rt") {
                continue;
            }
            out.extend_from_slice(f.raw);
        }
        let mut h = Vec::new();
        put_bytes(10, b"biz_rt", &mut h);
        put_bytes(18, elapsed.to_string().as_bytes(), &mut h);
        put_bytes(42, &h, &mut out);
        put_bytes(66, br#"{"code":200}"#, &mut out);
        out
    }
    fn signature(&self, count: usize) -> Signature {
        Signature {
            service: self.service,
            count,
            trace: self.headers.get("trace_id").cloned().unwrap_or_default(),
            encoding: self.encoding.clone(),
            payload_type: self.payload_type.clone(),
        }
    }
}

#[derive(PartialEq, Eq)]
struct Signature {
    service: u64,
    count: usize,
    trace: String,
    encoding: String,
    payload_type: String,
}
struct Pending {
    signature: Signature,
    parts: Vec<Option<Vec<u8>>>,
    bytes: usize,
    updated: Instant,
}
struct Completed {
    signature: Signature,
    at: Instant,
}
#[derive(Default)]
pub(crate) struct Codec {
    pending: HashMap<String, Pending>,
    completed: HashMap<String, Completed>,
}
pub(crate) enum Incoming {
    Pending,
    Control(Option<Duration>),
    Event { value: Option<Value>, ack: Vec<u8> },
}
impl Codec {
    pub(crate) fn receive(&mut self, data: &[u8], now: Instant) -> Result<Incoming, BotError> {
        self.pending
            .retain(|_, p| now.saturating_duration_since(p.updated) < FRAGMENT_TTL);
        self.completed
            .retain(|_, c| now.saturating_duration_since(c.at) < REPLAY_TTL);
        let frame = Frame::decode(data)?;
        if frame.method == 0 {
            return match frame.get("type")? {
                "pong" if !frame.payload.is_empty() => {
                    let conf: Value = serde_json::from_slice(frame.payload)
                        .map_err(|_| invalid("invalid pong config"))?;
                    Ok(Incoming::Control(ping_interval(conf.get("PingInterval"))?))
                }
                "pong" | "ping" => Ok(Incoming::Control(None)),
                _ => Err(BotError::Unsupported(
                    "feishu control type is not supported".into(),
                )),
            };
        }
        if frame.get("type")? != "event" {
            return Err(BotError::Unsupported(
                "feishu data type is not supported".into(),
            ));
        }
        let id = frame.get("message_id")?.to_owned();
        frame.get("trace_id")?;
        let count = frame
            .get("sum")?
            .parse::<usize>()
            .map_err(|_| invalid("invalid fragment count"))?;
        let seq = frame
            .get("seq")?
            .parse::<usize>()
            .map_err(|_| invalid("invalid fragment seq"))?;
        if count == 0 || count > MAX_FRAGMENTS || seq >= count {
            return Err(invalid("fragment count/seq limit"));
        }
        if frame.payload.len() > MAX_MESSAGE {
            return Err(invalid("message size limit"));
        }
        let signature = frame.signature(count);
        if let Some(done) = self.completed.get(&id) {
            if done.signature != signature {
                return Err(invalid("conflicting completed packet"));
            }
            return Ok(Incoming::Event {
                value: None,
                ack: frame.ack(0),
            });
        }
        let payload = if count == 1 {
            frame.payload.to_vec()
        } else {
            if let Some(p) = self.pending.get_mut(&id) {
                if p.signature != signature {
                    return Err(invalid("conflicting fragment metadata"));
                }
                if let Some(old) = &p.parts[seq] {
                    if old != frame.payload {
                        return Err(invalid("conflicting duplicate fragment"));
                    }
                    p.updated = now;
                    return Ok(Incoming::Pending);
                }
            } else {
                if self.pending.len() >= MAX_PENDING {
                    return Err(invalid("pending message limit"));
                }
                self.pending.insert(
                    id.clone(),
                    Pending {
                        signature,
                        parts: vec![None; count],
                        bytes: 0,
                        updated: now,
                    },
                );
            }
            let total: usize = self.pending.values().map(|p| p.bytes).sum();
            let p = self.pending.get_mut(&id).unwrap();
            if p.bytes + frame.payload.len() > MAX_MESSAGE
                || total + frame.payload.len() > MAX_BUFFERED
            {
                self.pending.remove(&id);
                return Err(invalid("fragment buffer size limit"));
            }
            p.bytes += frame.payload.len();
            p.updated = now;
            p.parts[seq] = Some(frame.payload.to_vec());
            if p.parts.iter().any(Option::is_none) {
                return Ok(Incoming::Pending);
            }
            let p = self.pending.remove(&id).unwrap();
            p.parts.into_iter().flat_map(|p| p.unwrap()).collect()
        };
        let start = Instant::now();
        let value = serde_json::from_slice(&payload).map_err(|_| invalid("invalid event JSON"))?;
        // ACK means accepted by this quick codec callback, not business commit.
        let ack = frame.ack(start.elapsed().as_millis());
        if self.completed.len() >= MAX_COMPLETED {
            if let Some(oldest) = self
                .completed
                .iter()
                .min_by_key(|(_, c)| c.at)
                .map(|(id, _)| id.clone())
            {
                self.completed.remove(&oldest);
            }
        }
        self.completed.insert(
            id,
            Completed {
                signature: frame.signature(count),
                at: now,
            },
        );
        Ok(Incoming::Event {
            value: Some(value),
            ack,
        })
    }
}

pub(crate) fn ping_interval(value: Option<&Value>) -> Result<Option<Duration>, BotError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=86400).contains(n))
            .map(|n| Some(Duration::from_secs(n)))
            .ok_or_else(|| invalid("invalid PingInterval seconds")),
    }
}
pub(crate) fn ping(service: u32) -> Vec<u8> {
    let mut out = vec![8, 0, 16, 0, 24];
    put_varint(service as u64, &mut out);
    out.extend([32, 0]);
    let mut h = Vec::new();
    put_bytes(10, b"type", &mut h);
    put_bytes(18, b"ping", &mut h);
    put_bytes(42, &h, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport_tests::{fixture, fixture_named};

    fn event(codec: &mut Codec, bytes: &[u8], at: Instant) -> (Option<Value>, Vec<u8>) {
        match codec.receive(bytes, at).unwrap() {
            Incoming::Event { value, ack } => (value, ack),
            _ => panic!("expected completed event"),
        }
    }
    #[test]
    fn malformed_protobuf_is_rejected_without_panics() {
        let now = Instant::now();
        for bytes in [
            vec![],
            vec![0],
            vec![8],
            vec![8, 128],
            vec![42, 255],
            vec![11],
            vec![8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 2],
            vec![8, 0, 16, 0, 24, 0, 32, 0, 42, 2, 10, 0],
            vec![10, 0, 16, 0, 24, 0, 32, 0],
        ] {
            assert!(Codec::default().receive(&bytes, now).is_err(), "{bytes:?}");
        }
        let mut bad = fixture(1, 0, b"{}");
        bad.pop();
        assert!(Codec::default().receive(&bad, now).is_err());
        let mut duplicate = fixture(1, 0, b"{}");
        duplicate.extend([8, 1]);
        assert!(Codec::default().receive(&duplicate, now).is_err());
        let mut too_large = vec![0; MAX_FRAME + 1];
        too_large[0] = 8;
        assert!(Codec::default().receive(&too_large, now).is_err());
        let mut bad_header = fixture(1, 0, b"{}");
        bad_header.extend([42, 2, 10, 0]);
        assert!(Codec::default().receive(&bad_header, now).is_err());
    }
    #[test]
    fn replay_metadata_has_a_byte_bound_not_just_an_entry_bound() {
        let now = Instant::now();
        assert!(
            Codec::default()
                .receive(&fixture_named(&"x".repeat(513), 1, 0, b"{}"), now)
                .is_err(),
            "unbounded IDs defeat replay cache memory limit"
        );
        let mut packet = fixture(1, 0, b"{}");
        put_bytes(58, &vec![b'x'; 513], &mut packet);
        assert!(
            Codec::default().receive(&packet, now).is_err(),
            "unbounded payload type defeats replay cache memory limit"
        );
    }
    #[test]
    fn unknown_fields_are_preserved_and_ack_correlation_is_exact() {
        let unknown = [
            80, 123, 93, 1, 2, 3, 4, 97, 1, 2, 3, 4, 5, 6, 7, 8, 106, 3, 1, 2, 3,
        ];
        let mut packet = fixture(1, 0, b"{}");
        packet.extend(unknown);
        let (value, _) = event(&mut Codec::default(), &packet, Instant::now());
        assert_eq!(value, Some(serde_json::json!({})));
        // Exact bytes use an explicit duration, not a flaky wall-clock value.
        let ack = Frame::decode(&packet).unwrap().ack(17);
        let mut expected = fixture(1, 0, b"");
        expected.truncate(expected.len() - 2);
        expected.extend(unknown);
        // Independent wire bytes: Header {key:biz_rt,value:17}, payload:{code:200}.
        expected.extend_from_slice(&[
            42, 12, 10, 6, b'b', b'i', b'z', b'_', b'r', b't', 18, 2, b'1', b'7', 66, 12,
        ]);
        expected.extend_from_slice(br#"{"code":200}"#);
        assert_eq!(ack, expected);
    }
    #[test]
    fn fragment_count_seq_and_conflicting_duplicates_are_rejected() {
        let now = Instant::now();
        for (sum, seq) in [(0, 0), (1, 1), (MAX_FRAGMENTS + 1, 0), (2, 2)] {
            assert!(
                Codec::default()
                    .receive(&fixture(sum, seq, b"{}"), now)
                    .is_err()
            );
        }
        let mut codec = Codec::default();
        assert!(matches!(
            codec.receive(&fixture(2, 0, b"{"), now),
            Ok(Incoming::Pending)
        ));
        assert!(codec.receive(&fixture(3, 1, b"}"), now).is_err());
        assert!(codec.receive(&fixture(2, 0, b"DIFFERENT"), now).is_err());
        assert!(matches!(
            codec.receive(&fixture(2, 0, b"{"), now),
            Ok(Incoming::Pending)
        ));
        assert_eq!(
            event(&mut codec, &fixture(2, 1, b"}"), now).0,
            Some(serde_json::json!({}))
        );
        assert!(event(&mut codec, &fixture(2, 0, b"{"), now).0.is_none());
    }
    #[test]
    fn identical_incomplete_fragment_refreshes_five_second_expiry() {
        let now = Instant::now();
        let mut codec = Codec::default();
        for at in [now, now + Duration::from_secs(4)] {
            assert!(matches!(
                codec.receive(&fixture(2, 0, b"{"), at),
                Ok(Incoming::Pending)
            ));
        }
        let completed = codec
            .receive(&fixture(2, 1, b"}"), now + Duration::from_secs(6))
            .unwrap();
        assert!(
            matches!(&completed, Incoming::Event { .. }),
            "identical incomplete replay at t4 must preserve the t0 fragment until t6"
        );
        if let Incoming::Event { value, ack } = completed {
            assert_eq!(value, Some(serde_json::json!({})));
            assert!(ack.starts_with(&[8, 41, 16, 42, 24, 7, 32, 1]));
            assert!(ack.windows(12).any(|w| w == br#"{"code":200}"#));
        }
    }
    #[test]
    fn incomplete_fragments_expire_after_five_seconds() {
        let now = Instant::now();
        let mut codec = Codec::default();
        assert!(matches!(
            codec.receive(&fixture(2, 0, b"{"), now),
            Ok(Incoming::Pending)
        ));
        assert!(
            matches!(
                codec.receive(&fixture(2, 1, b"}"), now + FRAGMENT_TTL),
                Ok(Incoming::Pending)
            ),
            "expired first fragment must not complete stale data"
        );
        assert_eq!(
            event(&mut codec, &fixture(2, 0, b"{"), now + FRAGMENT_TTL).0,
            Some(serde_json::json!({}))
        );
    }
    #[test]
    fn fragment_memory_and_completed_cache_are_bounded() {
        let now = Instant::now();
        let mut codec = Codec::default();
        for i in 0..MAX_PENDING {
            assert!(matches!(
                codec.receive(&fixture_named(&format!("p{i}"), 2, 0, b"{"), now),
                Ok(Incoming::Pending)
            ));
        }
        assert!(
            codec
                .receive(&fixture_named("overflow", 2, 0, b"{"), now)
                .is_err()
        );
        assert!(matches!(
            codec.receive(
                &fixture_named("after-expiry", 2, 0, b"{"),
                now + FRAGMENT_TTL
            ),
            Ok(Incoming::Pending)
        ));
        let huge = vec![b' '; MAX_MESSAGE];
        let mut codec = Codec::default();
        for i in 0..4 {
            assert!(matches!(
                codec.receive(&fixture_named(&format!("b{i}"), 2, 0, &huge), now),
                Ok(Incoming::Pending)
            ));
        }
        assert!(
            codec
                .receive(&fixture_named("extra", 2, 0, b"{"), now)
                .is_err()
        );
        assert!(
            codec
                .receive(&fixture_named("b0", 2, 1, b"}"), now)
                .is_err()
        );
        assert!(!codec.pending.contains_key("b0"));
        assert!(
            Codec::default()
                .receive(&fixture(1, 0, &vec![b' '; MAX_MESSAGE + 1]), now)
                .is_err()
        );
        for i in 0..MAX_COMPLETED + 10 {
            event(
                &mut codec,
                &fixture_named(&format!("done{i}"), 1, 0, b"{}"),
                now,
            );
        }
        assert_eq!(codec.completed.len(), MAX_COMPLETED);
        event(
            &mut codec,
            &fixture_named("after-expiry", 1, 0, b"{}"),
            now + REPLAY_TTL,
        );
        assert_eq!(codec.completed.len(), 1);
    }
    #[test]
    fn compression_is_not_invented_and_bad_json_is_not_acked() {
        let now = Instant::now();
        let mut compressed = fixture(1, 0, b"{}");
        compressed.extend([50, 4, b'g', b'z', b'i', b'p']);
        assert!(matches!(
            Codec::default().receive(&compressed, now),
            Err(BotError::Unsupported(_))
        ));
        let mut codec = Codec::default();
        assert!(codec.receive(&fixture(1, 0, b"not-json"), now).is_err());
        assert!(codec.completed.is_empty());
        assert!(event(&mut codec, &fixture(1, 0, b"{}"), now).0.is_some());
    }
    #[test]
    fn protocol_ping_and_pong_use_service_id_and_seconds() {
        assert_eq!(
            ping(7),
            vec![
                8, 0, 16, 0, 24, 7, 32, 0, 42, 12, 10, 4, b't', b'y', b'p', b'e', 18, 4, b'p',
                b'i', b'n', b'g'
            ]
        );
        let mut pong = vec![
            8, 0, 16, 0, 24, 7, 32, 0, 42, 12, 10, 4, b't', b'y', b'p', b'e', 18, 4, b'p', b'o',
            b'n', b'g', 66, 18,
        ];
        pong.extend_from_slice(br#"{"PingInterval":3}"#);
        assert!(
            matches!(Codec::default().receive(&pong,Instant::now()),Ok(Incoming::Control(Some(d))) if d==Duration::from_secs(3))
        );
        for n in [0, 86401] {
            assert!(ping_interval(Some(&serde_json::json!(n))).is_err());
        }
    }
}
