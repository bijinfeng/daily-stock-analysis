//! Independent hand-encoded pbbp2 fixtures over a real localhost WebSocket.
use super::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;

// Fixture encoder is intentionally independent of the production codec. Field
// tags and wire types are copied from the pinned SDK descriptor, not its code.
fn varint(mut n: u64, out: &mut Vec<u8>) {
    while n > 127 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn bytes(tag: u8, value: &[u8], out: &mut Vec<u8>) {
    out.push(tag);
    varint(value.len() as u64, out);
    out.extend(value);
}
pub(super) fn fixture(sum: usize, seq: usize, payload: &[u8]) -> Vec<u8> {
    fixture_named("packet-1", sum, seq, payload)
}
pub(super) fn fixture_named(id: &str, sum: usize, seq: usize, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![8, 41, 16, 42, 24, 7, 32, 1];
    for (k, v) in [
        ("type", "event".to_owned()),
        ("message_id", id.to_owned()),
        ("trace_id", "trace-1".to_owned()),
        ("sum", sum.to_string()),
        ("seq", seq.to_string()),
    ] {
        let mut h = Vec::new();
        bytes(10, k.as_bytes(), &mut h);
        bytes(18, v.as_bytes(), &mut h);
        bytes(42, &h, &mut out);
    }
    bytes(66, payload, &mut out);
    out
}

// SHA-1 is used ONLY for the RFC6455 localhost test handshake, never security.
fn accept_key(key: &str) -> String {
    let mut data = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").into_bytes();
    let bits = data.len() as u64 * 8;
    data.push(128);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend(bits.to_be_bytes());
    let mut h = [
        0x67452301u32,
        0xefcdab89,
        0x98badcfe,
        0x10325476,
        0xc3d2e1f0,
    ];
    for chunk in data.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, c) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes(c.try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let data: Vec<_> = h.into_iter().flat_map(u32::to_be_bytes).collect();
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((c.get(1).copied().unwrap_or(0) as u32) << 8)
            | c.get(2).copied().unwrap_or(0) as u32;
        out.push(alphabet[(n >> 18) as usize] as char);
        out.push(alphabet[((n >> 12) & 63) as usize] as char);
        out.push(if c.len() > 1 {
            alphabet[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            alphabet[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
fn write_frame(s: &mut TcpStream, opcode: u8, body: &[u8]) {
    let mut out = vec![0x80 | opcode];
    if body.len() < 126 {
        out.push(body.len() as u8);
    } else {
        out.push(126);
        out.extend((body.len() as u16).to_be_bytes());
    }
    out.extend(body);
    s.write_all(&out).unwrap();
}
fn read_frame(s: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut h = [0; 2];
    s.read_exact(&mut h)?;
    let mut len = (h[1] & 127) as usize;
    if len == 126 {
        let mut b = [0; 2];
        s.read_exact(&mut b)?;
        len = u16::from_be_bytes(b) as usize;
    }
    assert!(len < 65536);
    let mut mask = [0; 4];
    if h[1] & 128 != 0 {
        s.read_exact(&mut mask)?;
    }
    let mut body = vec![0; len];
    s.read_exact(&mut body)?;
    if h[1] & 128 != 0 {
        for (i, b) in body.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok((h[0] & 15, body))
}
fn handshake(listener: TcpListener) -> TcpStream {
    let (mut s, _) = listener.accept().unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut req = Vec::new();
    while !req.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        s.read_exact(&mut b).unwrap();
        req.push(b[0]);
    }
    let req = String::from_utf8(req).unwrap();
    let key = req
        .lines()
        .find_map(|l| {
            l.split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                .map(|(_, v)| v.trim())
        })
        .unwrap();
    write!(s,"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",accept_key(key)).unwrap();
    s
}
fn server(packets: Vec<Vec<u8>>, ack_count: usize) -> (String, mpsc::Receiver<Vec<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/conn?service_id=7", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = handshake(listener);
        for p in packets {
            write_frame(&mut s, 2, &p);
        }
        let mut acks = Vec::new();
        while acks.len() < ack_count {
            match read_frame(&mut s) {
                Ok((2, p)) if p.windows(12).any(|w| w == b"{\"code\":200}") => acks.push(p),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = tx.send(acks);
        write_frame(&mut s, 8, &[]);
    });
    (url, rx)
}
async fn connection(url: &str) -> FeishuConnection {
    FeishuConnection::new(
        WebSocketConnection::connect(url).await.unwrap(),
        feishu_service_id(url).unwrap(),
        Duration::from_secs(120),
    )
}

#[tokio::test]
async fn bounded_acceptance_queue_does_not_ack_overflow() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/?service_id=7", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = handshake(listener);
        for i in 0..33 {
            write_frame(
                &mut s,
                2,
                &fixture_named(&format!("packet-{i}"), 1, 0, b"{}"),
            );
        }
        let mut count = 0;
        while let Ok((op, p)) = read_frame(&mut s) {
            if op == 2 && p.windows(12).any(|w| w == b"{\"code\":200}") {
                count += 1;
            }
        }
        let _ = tx.send(count);
    });
    let mut c = connection(&url).await;
    let count =
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(4)).unwrap())
            .await
            .unwrap();
    assert_eq!(count, 32, "the unaccepted event must not get a success ACK");
    for _ in 0..32 {
        assert_eq!(c.next_event().await, Ok(Some(json!({}))));
    }
    assert!(matches!(
        c.next_event().await,
        Err(BotError::Unavailable(_))
    ));
    assert_eq!(c.next_event().await, Ok(None));
}

#[tokio::test]
async fn control_send_and_drop_stop_the_owned_transport_task() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/?service_id=7", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = handshake(listener);
        let mut text = None;
        while let Ok((op, p)) = read_frame(&mut s) {
            if op == 1 {
                text = Some(p);
            }
        }
        let _ = tx.send(text);
    });
    let mut c = connection(&url).await;
    c.send_event(&json!({"control":1})).await.unwrap();
    drop(c);
    let text =
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(4)).unwrap())
            .await
            .unwrap();
    assert_eq!(text, Some(br#"{"control":1}"#.to_vec()));
}

#[tokio::test]
async fn protocol_heartbeat_continues_while_dispatcher_is_busy() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/?service_id=7", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = handshake(listener);
        let mut pong = vec![
            8, 0, 16, 0, 24, 7, 32, 0, 42, 12, 10, 4, b't', b'y', b'p', b'e', 18, 4, b'p', b'o',
            b'n', b'g', 66, 18,
        ];
        pong.extend_from_slice(br#"{"PingInterval":1}"#);
        write_frame(&mut s, 2, &pong);
        write_frame(&mut s, 2, &fixture(1, 0, b"{}"));
        let mut pings = Vec::new();
        while pings.len() < 2 {
            match read_frame(&mut s) {
                Ok((2, p)) if p.windows(4).any(|w| w == b"ping") => pings.push(p),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = tx.send(pings);
        write_frame(&mut s, 8, &[]);
    });
    let transport = Arc::new(dsa_service_http::FixtureTransport::default());
    transport.add(
        "POST https://open.feishu.test/callback/ws/endpoint",
        dsa_service_http::FixtureResponse {
            status: 200,
            headers: Default::default(),
            body: json!({"code":0,"data":{"URL":url,"ClientConfig":{"PingInterval":120}}})
                .to_string(),
        },
    );
    let bot = FeishuStreamBot::new(
        FeishuStreamConfig {
            app_id: "fixture-app".into(),
            app_secret: "fixture-not-a-credential".into(),
            domain: "https://open.feishu.test".into(),
            ..Default::default()
        },
        transport,
    );
    let mut c = BotPlatform::connect(&bot).await.unwrap();
    assert_eq!(c.next_event().await, Ok(Some(json!({}))));
    // Deliberately do not call next_event while the business callback is busy.
    let pings =
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(4)).unwrap())
            .await
            .unwrap();
    assert_eq!(
        pings.len(),
        2,
        "protocol heartbeat must not depend on dispatcher calling next_event"
    );
    for p in pings {
        assert_eq!(
            p,
            vec![
                8, 0, 16, 0, 24, 7, 32, 0, 42, 12, 10, 4, b't', b'y', b'p', b'e', 18, 4, b'p',
                b'i', b'n', b'g'
            ]
        );
    }
}

#[test]
fn rfc6455_handshake_fixture() {
    assert_eq!(
        accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
}
#[tokio::test]
async fn production_binary_roundtrip_and_duplicate_ack() {
    let p = fixture(1, 0, br#"{"fixture":true}"#);
    let (url, acks) = server(vec![p.clone(), p], 2);
    let mut c = connection(&url).await;
    let event = c.next_event().await;
    assert_eq!(
        event,
        Ok(Some(json!({"fixture":true}))),
        "production binary fixture must decode"
    );
    assert_eq!(
        c.next_event().await,
        Ok(None),
        "completed replay must not dispatch twice"
    );
    let acks = acks.recv_timeout(Duration::from_secs(4)).unwrap();
    assert_eq!(acks.len(), 2, "each completed replay needs ACK");
    for ack in acks {
        assert!(ack.starts_with(&[8, 41, 16, 42, 24, 7, 32, 1]));
        assert!(ack.windows(6).any(|w| w == b"biz_rt"));
    }
}
#[tokio::test]
async fn production_fragmented_message_reaches_parser_and_session_identity() {
    // Synthetic receive_v1 envelope: transport must preserve the nested JSON
    // content string and sender identity before the platform parser consumes it.
    let payload = br#"{
        "schema":"2.0",
        "header":{
            "event_id":"ev_fixture_1",
            "event_type":"im.message.receive_v1",
            "create_time":"1700000000000",
            "token":"fixture-token",
            "app_id":"cli_fixture",
            "tenant_key":"tenant_fixture"
        },
        "event":{
            "sender":{
                "sender_id":{"union_id":"on_fixture","user_id":"user_fixture","open_id":"ou_fixture"},
                "sender_type":"user",
                "tenant_key":"tenant_fixture"
            },
            "message":{
                "message_id":"om_fixture",
                "create_time":"1700000000000",
                "chat_id":"oc_fixture",
                "chat_type":"group",
                "message_type":"text",
                "content":"{\"text\":\"@_user_1 /quote 600519\"}",
                "mentions":[{
                    "key":"@_user_1",
                    "id":{"union_id":"on_bot","user_id":"user_bot","open_id":"ou_bot"},
                    "name":"Fixture bot",
                    "tenant_key":"tenant_fixture"
                }]
            }
        }
    }"#;
    let split = payload.len() / 2;
    let (url, acks) = server(
        vec![
            fixture(2, 1, &payload[split..]),
            fixture(2, 1, &payload[split..]),
            fixture(2, 0, &payload[..split]),
        ],
        1,
    );
    let transport = Arc::new(dsa_service_http::FixtureTransport::default());
    transport.add(
        "POST https://open.feishu.test/callback/ws/endpoint",
        dsa_service_http::FixtureResponse {
            status: 200,
            headers: Default::default(),
            body: json!({"code":0,"data":{"URL":url,"ClientConfig":{"PingInterval":120}}})
                .to_string(),
        },
    );
    let bot = FeishuStreamBot::new(
        FeishuStreamConfig {
            app_id: "fixture-app".into(),
            app_secret: "fixture-secret".into(),
            domain: "https://open.feishu.test".into(),
            ..Default::default()
        },
        transport,
    );
    let mut c = BotPlatform::connect(&bot).await.unwrap();
    let event = c.next_event().await.unwrap().unwrap();
    let message = BotPlatform::parse_event(&bot, &event).unwrap().unwrap();
    assert_eq!(message.platform, "feishu_stream");
    assert_eq!(message.user_id, "ou_fixture");
    assert_eq!(message.chat_id, "oc_fixture");
    assert_eq!(message.message_id, "om_fixture");
    assert_eq!(message.text, "/quote 600519");
    assert_eq!(message.chat_type, "group");
    assert!(message.mentioned);
    assert_eq!(
        bot_core::bot_session_id(&message.platform, &message.user_id, &message.chat_id),
        r#"bot:v2:["feishu_stream","ou_fixture","oc_fixture"]"#,
        "decoded sender and chat must reach the shared session identity consumer"
    );
    assert_eq!(c.next_event().await, Ok(None));
    assert_eq!(acks.recv_timeout(Duration::from_secs(4)).unwrap().len(), 1);
}

#[tokio::test]
async fn production_out_of_order_fragment_roundtrip() {
    let (url, acks) = server(
        vec![
            fixture(2, 1, b"true}"),
            fixture(2, 1, b"true}"),
            fixture(2, 0, b"{\"fixture\":"),
        ],
        1,
    );
    let mut c = connection(&url).await;
    assert_eq!(
        c.next_event().await,
        Ok(Some(json!({"fixture":true}))),
        "production fragments must reassemble"
    );
    assert_eq!(c.next_event().await, Ok(None));
    assert_eq!(acks.recv_timeout(Duration::from_secs(4)).unwrap().len(), 1);
}
