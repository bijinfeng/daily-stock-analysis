//! Loopback-only HTTP regression tests: no credentials or external notifications.
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::Utc;
use dsa_service_http::{HttpClient, HttpPolicy, LiveHttpClient};
use notify_core::channels::{HttpChannel, HttpChannelConfig, WireFormat};
use notify_core::service::{NotifyService, RetryPolicy, SendOptions};
use notify_core::{ChannelRegistry, NotificationChannel, NotificationMessage, ReceiptStatus};
use serde_json::{Value, json};

#[derive(Clone)]
struct Reply {
    status: u16,
    headers: &'static str,
    body: &'static str,
}

impl Reply {
    fn json(body: &'static str) -> Self {
        Self {
            status: 200,
            headers: "",
            body,
        }
    }
}

#[derive(Clone)]
struct Request {
    body: Value,
    raw: String,
    headers: String,
    at: Instant,
}

struct Stub {
    url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Stub {
    fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/sendMessage", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::spawn(move || {
            let mut replies: VecDeque<_> = replies.into();
            while !stopping.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("stub accept: {error}"),
                };
                // Darwin can inherit the listener's nonblocking flag on accept.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let read = stream.read(&mut buffer).unwrap();
                    assert!(read > 0, "request ended before headers");
                    bytes.extend_from_slice(&buffer[..read]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                while bytes.len() < header_end + length {
                    let read = stream.read(&mut buffer).unwrap();
                    assert!(read > 0, "request ended before body");
                    bytes.extend_from_slice(&buffer[..read]);
                }
                let raw =
                    String::from_utf8(bytes[header_end..header_end + length].to_vec()).unwrap();
                let body = if raw.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(&raw).unwrap_or_else(|_| form_body(&raw))
                };
                captured.lock().unwrap().push(Request {
                    body,
                    raw,
                    headers,
                    at: Instant::now(),
                });
                let reply = replies
                    .pop_front()
                    .unwrap_or_else(|| Reply::json(r#"{"ok":true}"#));
                let response = format!(
                    "HTTP/1.1 {} Stub\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                    reply.status,
                    reply.body.len(),
                    reply.headers,
                    reply.body
                );
                // A client may close early after an HTTP error.
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            url,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn channel(&self, format: WireFormat) -> HttpChannel {
        HttpChannel::new(
            "local",
            "Local stub",
            format,
            HttpChannelConfig::new(&self.url)
                .with_chat_id("test-chat")
                .with_token("test-token"),
            Arc::new(LiveHttpClient::new(HttpPolicy {
                allow_loopback: true,
                timeout: Duration::from_secs(3),
                ..Default::default()
            })),
        )
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
    }
}

#[test]
fn destination_bound_client_never_follows_redirects_on_any_request_path() {
    for path in ["legacy", "streaming", "response_status"] {
        let stub = Stub::new(vec![Reply {
            status: 302,
            headers: "Location: /redirected\r\n",
            body: "redirect",
        }]);
        let client = LiveHttpClient::new(HttpPolicy {
            allow_loopback: true,
            timeout: Duration::from_secs(3),
            ..Default::default()
        })
        .without_redirects()
        .unwrap();
        let mut chunks = String::new();
        let result = match path {
            "legacy" => client.send_with_headers("POST", &stub.url, &[], Some("{}")),
            "streaming" => {
                client.send_streaming("POST", &stub.url, &[], Some("{}"), &mut |chunk| {
                    chunks.push_str(chunk)
                })
            }
            _ => client.send_with_response_status("POST", &stub.url, &[], Some("{}")),
        };
        assert!(result.is_err(), "{path} followed a forbidden redirect");
        assert_eq!(
            stub.requests().len(),
            1,
            "{path} contacted redirect destination"
        );
        assert!(chunks.is_empty(), "{path} emitted redirected content");
    }
}

#[test]
fn destination_bound_opt_in_preserves_error_response_and_form_content_type() {
    let stub = Stub::new(vec![Reply {
        status: 429,
        headers: "Retry-After: 7\r\n",
        body: r#"{"ok":false}"#,
    }]);
    let client = LiveHttpClient::new(HttpPolicy {
        allow_loopback: true,
        timeout: Duration::from_secs(3),
        ..Default::default()
    })
    .without_redirects()
    .unwrap();
    let response = client
        .send_with_response_status(
            "POST",
            &stub.url,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            Some("message=test%26value"),
        )
        .unwrap();
    assert_eq!(response.status, 429);
    assert_eq!(response.body, r#"{"ok":false}"#);
    assert_eq!(
        response.headers.get("retry-after").map(String::as_str),
        Some("7")
    );
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].body["message"], "test&value");
    let types: Vec<_> = requests[0]
        .headers
        .lines()
        .filter(|line| line.to_ascii_lowercase().starts_with("content-type:"))
        .collect();
    assert_eq!(types.len(), 1);
    assert!(types[0].contains("application/x-www-form-urlencoded"));
}

#[tokio::test]
async fn each_business_protocol_requires_its_own_success_fields() {
    let cases = [
        (WireFormat::Wechat, r#"{"code":0}"#, false),
        (WireFormat::DingtalkMarkdown, r#"{"code":0}"#, false),
        (WireFormat::Serverchan, r#"{"code":0,"errno":0}"#, true),
        (WireFormat::Serverchan, r#"{"code":0,"errno":5}"#, false),
        (WireFormat::FeishuInteractive, r#"{"code":19001}"#, false),
        (
            WireFormat::FeishuInteractive,
            r#"{"StatusCode":19001}"#,
            false,
        ),
        (WireFormat::FeishuText, "{}", false),
        (WireFormat::FeishuText, "not json", false),
        (WireFormat::FeishuText, r#"{"code":"0"}"#, false),
        (WireFormat::FeishuInteractive, r#"{"code":0}"#, true),
        (WireFormat::FeishuText, r#"{"StatusCode":0}"#, true),
        (WireFormat::Slack, "invalid_payload", false),
        (WireFormat::Slack, r#"{"ok":true}"#, false),
        (WireFormat::Slack, "ok", true),
    ];
    let mut wrong = Vec::new();
    for (format, body, success) in cases {
        let stub = Stub::new(vec![Reply::json(body)]);
        let outcome = stub
            .channel(format)
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        if outcome.success != success {
            wrong.push(format!(
                "{format:?} body={body} wanted={success} actual={}",
                outcome.success
            ));
        }
        assert_eq!(stub.requests().len(), 1);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Rewrite only the network destination, so URL protocol detection is exercised
// without ever connecting to a real provider or reading any credentials.
struct LoopbackDestination {
    endpoint: String,
    client: LiveHttpClient,
}
impl HttpClient for LoopbackDestination {
    fn send(
        &self,
        method: &str,
        _: &str,
        body: Option<&str>,
    ) -> Result<dsa_service_http::FixtureResponse, String> {
        self.client
            .send_with_response_status(method, &self.endpoint, &[], body)
    }
}

#[tokio::test]
async fn custom_dingtalk_webhook_splits_actual_serialized_payload() {
    let stub = Stub::new(vec![Reply::json(r#"{"errcode":0}"#); 32]);
    let channel = HttpChannel::new(
        "custom",
        "Custom",
        WireFormat::CustomWebhook,
        HttpChannelConfig::new("https://oapi.dingtalk.com/robot/send"),
        Arc::new(LoopbackDestination {
            endpoint: stub.url.clone(),
            client: LiveHttpClient::new(HttpPolicy {
                allow_loopback: true,
                ..Default::default()
            }),
        }),
    );
    let content = "中文😀\\\"\n".repeat(4000);
    let outcome = channel
        .send(&NotificationMessage::new("标题", &content))
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert!(requests.len() > 1);
    let text: String = requests
        .iter()
        .map(|request| {
            assert!(request.raw.len() <= 20000);
            request.body["content"].as_str().unwrap()
        })
        .collect();
    assert_eq!(text, content);
}

#[tokio::test]
async fn custom_webhook_checks_dingtalk_receipts_only_for_actual_api_hosts() {
    let mut wrong = Vec::new();
    for (url, expected) in [
        ("https://oapi.dingtalk.com/robot/send", false),
        ("https://api.dingtalk.com/robot/send", false),
        ("https://oapi.dingtalk.com.evil.test/robot/send", true),
        ("https://oapi.dingtalk.com@hooks.example.test/send", true),
        ("https://hooks.example.test/send", true),
    ] {
        let stub = Stub::new(vec![Reply::json(
            r#"{"errcode":310000,"errmsg":"rejected"}"#,
        )]);
        let channel = HttpChannel::new(
            "custom",
            "Custom",
            WireFormat::CustomWebhook,
            HttpChannelConfig::new(url),
            Arc::new(LoopbackDestination {
                endpoint: stub.url.clone(),
                client: LiveHttpClient::new(HttpPolicy {
                    allow_loopback: true,
                    ..Default::default()
                }),
            }),
        );
        let outcome = channel
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        if outcome.success != expected {
            wrong.push(url);
        }
        assert_eq!(stub.requests().len(), 1);
    }
    assert!(
        wrong.is_empty(),
        "incorrect configured-host receipt classification: {wrong:?}"
    );
}

#[tokio::test]
async fn discord_fractional_retry_after_enters_service_schedule_without_early_retry() {
    let stub = Stub::new(vec![
        Reply {
            status: 429,
            headers: "",
            body: r#"{"message":"rate limited","retry_after":2.5,"global":false}"#,
        },
        Reply {
            status: 204,
            headers: "",
            body: "",
        },
    ]);
    let registry = ChannelRegistry::default();
    registry.register(Arc::new(stub.channel(WireFormat::Discord)));
    let result = NotifyService::new(registry)
        .dispatch(
            &NotificationMessage::new("标题", "内容"),
            &SendOptions {
                retry: RetryPolicy {
                    max_attempts: 2,
                    backoff_seconds: 0,
                },
                ..Default::default()
            },
            Utc::now().naive_utc(),
        )
        .await;
    assert!(result.delivered);
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].at.duration_since(requests[0].at) >= Duration::from_millis(2500),
        "fractional Discord wait must not be dropped or rounded down"
    );
    assert_eq!(result.attempts[0].attempts, 2);
}

#[tokio::test]
async fn discord_splits_unicode_losslessly() {
    verify_split(
        WireFormat::Discord,
        "",
        "/content",
        "**标题**\n",
        2000,
        false,
    )
    .await;
}

#[tokio::test]
async fn slack_splits_utf8_losslessly() {
    verify_split(WireFormat::Slack, "ok", "/text", "*标题*\n", 39000, true).await;
}

#[tokio::test]
async fn ntfy_splits_utf8_losslessly() {
    verify_split(WireFormat::Ntfy, "{}", "/message", "", 3900, true).await;
}

#[tokio::test]
async fn feishu_interactive_splits_serialized_payload_losslessly() {
    verify_split(
        WireFormat::FeishuInteractive,
        r#"{"code":0}"#,
        "/card/elements/0/content",
        "",
        20000,
        true,
    )
    .await;
}

#[tokio::test]
async fn feishu_text_splits_serialized_payload_losslessly() {
    verify_split(
        WireFormat::FeishuText,
        r#"{"StatusCode":0}"#,
        "/content/text",
        "标题\n\n",
        20000,
        true,
    )
    .await;
}

fn form_body(raw: &str) -> Value {
    fn decode(value: &str) -> String {
        let mut bytes = value.bytes();
        let mut out = Vec::new();
        while let Some(byte) = bytes.next() {
            match byte {
                b'+' => out.push(b' '),
                b'%' => {
                    let digits = [bytes.next().unwrap(), bytes.next().unwrap()];
                    out.push(
                        u8::from_str_radix(std::str::from_utf8(&digits).unwrap(), 16).unwrap(),
                    );
                }
                other => out.push(other),
            }
        }
        String::from_utf8(out).unwrap()
    }
    let values: serde_json::Map<String, Value> = raw
        .split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap();
            (decode(name), Value::String(decode(value)))
        })
        .collect();
    Value::Object(values)
}

#[tokio::test]
async fn telegram_format_fallback_does_not_override_http_throttling_or_server_errors() {
    for status in [429, 503] {
        let stub = Stub::new(vec![Reply {
            status,
            headers: "Retry-After: 7\r\n",
            body: r#"{"ok":false,"error_code":400,"description":"cached: can't parse entities"}"#,
        }]);
        let outcome = stub
            .channel(WireFormat::Telegram)
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        assert!(
            !outcome.success,
            "HTTP throttling/server errors take precedence over a stale body code"
        );
        assert!(outcome.retryable);
        assert_eq!(outcome.attempts, 1);
        assert_eq!(
            stub.requests().len(),
            1,
            "no immediate formatting retry may bypass Retry-After"
        );
    }
}

#[tokio::test]
async fn dingtalk_long_title_is_preserved_in_text_without_exceeding_metadata_budget() {
    let stub = Stub::new(vec![Reply::json(r#"{"errcode":0}"#); 32]);
    let title = "中".repeat(8000);
    let outcome = stub
        .channel(WireFormat::DingtalkMarkdown)
        .send(&NotificationMessage::new(&title, "正文"))
        .await;
    assert!(
        outcome.as_ref().is_ok_and(|result| result.success),
        "a long title must be fragmented rather than rejected as oversized metadata"
    );
    let requests = stub.requests();
    let mut text = String::new();
    for request in &requests {
        assert!(request.raw.len() <= 20000);
        assert!(
            request.body["markdown"]["title"]
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= 103
        );
        text.push_str(request.body["markdown"]["text"].as_str().unwrap());
    }
    assert_eq!(text, format!("### {title}\n\n正文"));
}

#[tokio::test]
async fn long_html_falls_back_to_lossless_plain_chunks_not_broken_entities() {
    let stub = Stub::new(vec![]);
    let channel = configured_channel(&stub, WireFormat::Telegram, json!({"parse_mode":"HTML"}));
    let content = "<>&😀".repeat(1500);
    let outcome = channel
        .send(&NotificationMessage::new("<标题>", &content))
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert!(requests.len() > 1);
    let text: String = requests
        .iter()
        .map(|request| {
            assert!(request.body.get("parse_mode").is_none());
            assert_eq!(request.body["message_thread_id"], 42);
            let text = request.body["text"].as_str().unwrap();
            assert!(text.encode_utf16().count() <= 4096);
            text
        })
        .collect();
    assert_eq!(text, format!("<标题>\n\n{content}"));
}

#[test]
fn opt_in_live_transport_preserves_error_responses_without_changing_legacy_calls() {
    for status in [429, 503] {
        let reply = Reply {
            status,
            headers: "Retry-After: 7\r\n",
            body: r#"{"error":"throttled"}"#,
        };
        let stub = Stub::new(vec![reply.clone(), reply]);
        let client = LiveHttpClient::new(HttpPolicy {
            allow_loopback: true,
            ..Default::default()
        });
        assert!(
            client
                .send_with_headers("POST", &stub.url, &[], Some("{}"))
                .is_err()
        );
        let response = client
            .send_with_response_status("POST", &stub.url, &[], Some("{}"))
            .unwrap();
        assert_eq!(response.status, status);
        assert_eq!(response.body, r#"{"error":"throttled"}"#);
        assert!(
            response
                .headers
                .iter()
                .any(|(name, value)| name.eq_ignore_ascii_case("retry-after") && value == "7")
        );
        assert_eq!(stub.requests().len(), 2);
    }
}

#[test]
fn opt_in_live_transport_preserves_egress_policy() {
    let stub = Stub::new(vec![]);
    let client = LiveHttpClient::new(HttpPolicy::default());
    assert!(
        client
            .send_with_response_status("POST", &stub.url, &[], Some("{}"))
            .is_err()
    );
    assert!(stub.requests().is_empty());
}

async fn verify_split(
    format: WireFormat,
    ok: &'static str,
    pointer: &str,
    prefix: &str,
    limit: usize,
    bytes: bool,
) {
    let stub = Stub::new(vec![Reply::json(ok); 32]);
    let content = "中文😀\\\"\n".repeat(if format == WireFormat::Slack {
        4000
    } else {
        2500
    });
    let outcome = stub
        .channel(format)
        .send(&NotificationMessage::new("标题", &content))
        .await
        .unwrap();
    assert!(outcome.success, "{format:?}");
    let requests = stub.requests();
    assert!(requests.len() > 1, "{format:?} must split");
    let mut text = String::new();
    for request in &requests {
        let chunk = request.body.pointer(pointer).unwrap().as_str().unwrap();
        if matches!(
            format,
            WireFormat::DingtalkMarkdown | WireFormat::FeishuInteractive | WireFormat::FeishuText
        ) {
            assert!(
                request.raw.len() <= limit,
                "DingTalk limit includes serialized payload and title"
            );
        } else if bytes {
            assert!(chunk.len() <= limit, "{format:?}");
        } else {
            assert!(
                chunk.chars().count() <= limit,
                "Pushover uses code points, not UTF-16 units"
            );
        }
        text.push_str(chunk);
    }
    assert_eq!(text, format!("{prefix}{content}"), "{format:?}");
    assert_eq!(outcome.attempts as usize, requests.len());
}

#[tokio::test]
async fn wechat_splits_utf8_losslessly() {
    verify_split(
        WireFormat::Wechat,
        r#"{"errcode":0}"#,
        "/markdown/content",
        "## 标题\n\n",
        4000,
        true,
    )
    .await;
}

#[tokio::test]
async fn dingtalk_splits_by_serialized_wire_size_losslessly() {
    verify_split(
        WireFormat::DingtalkMarkdown,
        r#"{"errcode":0}"#,
        "/markdown/text",
        "### 标题\n\n",
        20000,
        true,
    )
    .await;
}

#[tokio::test]
async fn pushplus_splits_utf8_losslessly() {
    verify_split(
        WireFormat::Pushplus,
        r#"{"code":200}"#,
        "/content",
        "",
        18500,
        true,
    )
    .await;
}

#[tokio::test]
async fn pushover_splits_code_points_losslessly() {
    verify_split(
        WireFormat::Pushover,
        r#"{"status":1}"#,
        "/message",
        "",
        1024,
        false,
    )
    .await;
}

#[tokio::test]
async fn pushover_uses_one_form_content_type_and_round_trips_unicode() {
    let stub = Stub::new(vec![Reply::json(r#"{"status":1}"#)]);
    let outcome = stub
        .channel(WireFormat::Pushover)
        .send(&NotificationMessage::new("标题 &", "中文 + 😀\n内容"))
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    let content_types: Vec<_> = requests[0]
        .headers
        .lines()
        .filter(|line| line.to_ascii_lowercase().starts_with("content-type:"))
        .collect();
    assert_eq!(content_types.len(), 1);
    assert_eq!(
        content_types[0].to_ascii_lowercase(),
        "content-type: application/x-www-form-urlencoded"
    );
    assert_eq!(requests[0].body["message"], "中文 + 😀\n内容");
    assert_eq!(requests[0].body["title"], "标题 &");
    assert!(!requests[0].raw.starts_with('{'));
}

#[tokio::test]
async fn wechat_plain_text_honors_the_smaller_utf8_limit() {
    let stub = Stub::new(vec![Reply::json(r#"{"errcode":0}"#); 32]);
    let mut message = NotificationMessage::new("标题", "中文😀".repeat(1000));
    message.markdown = false;
    let outcome = stub
        .channel(WireFormat::Wechat)
        .send(&message)
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert!(requests.len() > 1);
    let text: String = requests
        .iter()
        .map(|request| {
            assert_eq!(request.body["msgtype"], "text");
            let text = request.body["text"]["content"].as_str().unwrap();
            assert!(text.len() <= 2000);
            text
        })
        .collect();
    assert_eq!(text, format!("标题\n\n{}", message.content));
}

fn configured_channel(stub: &Stub, format: WireFormat, extra: Value) -> HttpChannel {
    let mut config = HttpChannelConfig::new(&stub.url)
        .with_chat_id("test-chat")
        .with_topic("42");
    config.extra = extra;
    HttpChannel::new(
        "local",
        "Local stub",
        format,
        config,
        Arc::new(LiveHttpClient::new(HttpPolicy {
            allow_loopback: true,
            ..Default::default()
        })),
    )
}

#[tokio::test]
async fn telegram_html_parse_rejection_preserves_plain_content_and_thread() {
    let stub = Stub::new(vec![
        Reply {
            status: 400,
            headers: "",
            body: r#"{"ok":false,"error_code":400,"description":"Bad Request: can't parse entities: Unsupported start tag"}"#,
        },
        Reply::json(r#"{"ok":true}"#),
    ]);
    let channel = configured_channel(&stub, WireFormat::Telegram, json!({"parse_mode":"HTML"}));
    let outcome = channel
        .send(&NotificationMessage::new("<股>", "中文 <tag> & literal"))
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body["parse_mode"], "HTML");
    assert!(
        requests[0].body["text"]
            .as_str()
            .unwrap()
            .contains("&lt;tag&gt; &amp; literal")
    );
    assert!(requests[1].body.get("parse_mode").is_none());
    assert_eq!(requests[1].body["text"], "<股>\n\n中文 <tag> & literal");
    assert_eq!(requests[1].body["message_thread_id"], 42);
    assert_eq!(outcome.attempts, 2);
}

#[tokio::test]
async fn telegram_photo_reference_is_sent_after_text_with_thread_and_receipt() {
    let stub = Stub::new(vec![Reply::json(r#"{"ok":true}"#); 2]);
    let channel = configured_channel(
        &stub,
        WireFormat::Telegram,
        json!({"photo":"https://images.example.test/chart.png"}),
    );
    let outcome = channel
        .send(&NotificationMessage::new("标题", "内容"))
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].headers.starts_with("POST /sendPhoto HTTP/1.1"));
    assert_eq!(
        requests[1].body["photo"],
        "https://images.example.test/chart.png"
    );
    assert_eq!(requests[1].body["message_thread_id"], 42);
    assert_eq!(outcome.attempts, 2);
}

#[tokio::test]
async fn wechat_image_payload_preserves_supplied_base64_and_digest() {
    let stub = Stub::new(vec![Reply::json(r#"{"errcode":0}"#); 2]);
    let image = json!({"base64":"aGVsbG8=", "md5":"5d41402abc4b2a76b9719d911017c592"});
    let channel = configured_channel(&stub, WireFormat::Wechat, json!({"image":image}));
    let outcome = channel
        .send(&NotificationMessage::new("标题", "内容"))
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].body, json!({"msgtype":"image", "image":image}));
    assert_eq!(outcome.attempts, 2);
}

#[tokio::test]
async fn oversized_wechat_image_is_rejected_before_any_send() {
    use base64::Engine as _;
    let stub = Stub::new(vec![]);
    let encoded = base64::engine::general_purpose::STANDARD.encode(vec![0u8; 2 * 1024 * 1024 + 1]);
    let channel = configured_channel(
        &stub,
        WireFormat::Wechat,
        json!({"image":{"base64":encoded, "md5":"00000000000000000000000000000000"}}),
    );
    let outcome = channel
        .send(&NotificationMessage::new("标题", "内容"))
        .await;
    assert!(matches!(
        outcome,
        Err(notify_core::NotifyError::Validation(_))
    ));
    assert!(stub.requests().is_empty());
}

#[tokio::test]
async fn failed_media_after_accepted_text_is_not_replayed_by_service() {
    let stub = Stub::new(vec![
        Reply::json(r#"{"ok":true}"#),
        Reply {
            status: 503,
            headers: "Retry-After: 0\r\n",
            body: r#"{"ok":false,"error_code":503}"#,
        },
    ]);
    let registry = ChannelRegistry::default();
    registry.register(Arc::new(configured_channel(
        &stub,
        WireFormat::Telegram,
        json!({"photo":"https://images.example.test/chart.png"}),
    )));
    let result = NotifyService::new(registry)
        .dispatch(
            &NotificationMessage::new("标题", "内容"),
            &SendOptions {
                retry: RetryPolicy {
                    max_attempts: 3,
                    backoff_seconds: 0,
                },
                ..Default::default()
            },
            Utc::now().naive_utc(),
        )
        .await;
    assert!(!result.delivered);
    assert_eq!(stub.requests().len(), 2);
    assert!(
        !result.attempts[0].retryable,
        "do not duplicate acknowledged text when media fails"
    );
    assert_eq!(result.attempts[0].attempts, 2);
}

#[tokio::test]
async fn existing_business_rejections_fail_closed_over_local_http() {
    for (format, body) in [
        (
            WireFormat::Telegram,
            r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#,
        ),
        (
            WireFormat::Wechat,
            r#"{"errcode":40014,"errmsg":"invalid token"}"#,
        ),
        (
            WireFormat::DingtalkMarkdown,
            r#"{"errcode":310000,"errmsg":"keywords missing"}"#,
        ),
        (
            WireFormat::Pushplus,
            r#"{"code":500,"msg":"failed","data":null}"#,
        ),
        (
            WireFormat::Pushover,
            r#"{"status":0,"errors":["invalid user"],"request":"test"}"#,
        ),
    ] {
        let stub = Stub::new(vec![Reply::json(body)]);
        let outcome = stub
            .channel(format)
            .send(&NotificationMessage::new("标题", "内容"))
            .await
            .unwrap();
        assert!(!outcome.success, "{format:?}");
        assert_eq!(outcome.receipt, ReceiptStatus::Failed);
        assert!(!outcome.retryable);
        assert_eq!(stub.requests().len(), 1);
    }
}

#[tokio::test]
async fn telegram_long_chinese_and_emoji_are_sent_completely_in_bounded_chunks() {
    let stub = Stub::new(vec![]);
    let mut message = NotificationMessage::new("标题", "中文😀".repeat(2500));
    message.markdown = false;
    let outcome = stub
        .channel(WireFormat::Telegram)
        .send(&message)
        .await
        .unwrap();
    assert!(outcome.success);
    let requests = stub.requests();
    assert!(requests.len() > 1, "oversized text must be fragmented");
    let mut text = String::new();
    for request in &requests {
        let chunk = request.body["text"].as_str().unwrap();
        assert!(chunk.encode_utf16().count() <= 4096);
        assert!(request.body.get("parse_mode").is_none());
        text.push_str(chunk);
    }
    assert_eq!(text, format!("标题\n\n{}", message.content));
    assert_eq!(outcome.attempts as usize, requests.len());
}

#[tokio::test]
async fn telegram_partial_chunk_failure_is_not_overall_success() {
    let stub = Stub::new(vec![
        Reply::json(r#"{"ok":true}"#),
        Reply::json(r#"{"ok":false,"error_code":403,"description":"Forbidden"}"#),
    ]);
    let outcome = stub
        .channel(WireFormat::Telegram)
        .send(&NotificationMessage::new("标题", "中文".repeat(5000)))
        .await
        .unwrap();
    assert!(
        !outcome.success,
        "acknowledged prefix must not hide later fragment failure"
    );
    assert_eq!(outcome.receipt, ReceiptStatus::Failed);
    assert_eq!(outcome.attempts, 2);
    assert_eq!(stub.requests().len(), 2);
}

#[tokio::test]
async fn telegram_parse_error_falls_back_to_plain_text_and_preserves_numeric_thread() {
    let stub = Stub::new(vec![
        Reply::json(
            r#"{"ok":false,"error_code":400,"description":"Bad Request: can't parse entities"}"#,
        ),
        Reply::json(r#"{"ok":true}"#),
    ]);
    let channel = HttpChannel::new(
        "local",
        "Local stub",
        WireFormat::Telegram,
        HttpChannelConfig::new(&stub.url)
            .with_chat_id("test-chat")
            .with_topic("42"),
        Arc::new(LiveHttpClient::new(HttpPolicy {
            allow_loopback: true,
            ..Default::default()
        })),
    );
    let outcome = channel
        .send(&NotificationMessage::new("标题", "unbalanced _ entity"))
        .await
        .unwrap();
    assert!(
        outcome.success,
        "format rejection should fall back without discarding content"
    );
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(outcome.attempts, 2);
    for request in &requests {
        assert_eq!(request.body["message_thread_id"], json!(42));
    }
    assert_eq!(requests[0].body["parse_mode"], json!("Markdown"));
    assert!(requests[1].body.get("parse_mode").is_none());
    assert!(
        requests[1].body["text"]
            .as_str()
            .unwrap()
            .contains("unbalanced _ entity")
    );
}

async fn dispatch_twice(stub: &Stub) -> notify_core::service::DispatchResult {
    let registry = ChannelRegistry::default();
    registry.register(Arc::new(stub.channel(WireFormat::Telegram)));
    NotifyService::new(registry)
        .dispatch(
            &NotificationMessage::new("标题", "内容"),
            &SendOptions {
                retry: RetryPolicy {
                    max_attempts: 2,
                    backoff_seconds: 0,
                },
                ..Default::default()
            },
            Utc::now().naive_utc(),
        )
        .await
}

#[tokio::test]
async fn telegram_business_retry_after_enters_service_schedule() {
    let stub = Stub::new(vec![
        Reply::json(
            r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":1}}"#,
        ),
        Reply::json(r#"{"ok":true}"#),
    ]);
    let result = dispatch_twice(&stub).await;
    assert!(result.delivered, "provider throttle must be retried");
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].at.duration_since(requests[0].at) >= Duration::from_secs(1));
    assert_eq!(result.attempts[0].attempts, 2);
}

#[tokio::test]
async fn live_http_retry_after_is_respected_by_service() {
    let stub = Stub::new(vec![
        Reply {
            status: 429,
            headers: "Retry-After: 1\r\n",
            body: r#"{"ok":false,"error_code":429,"description":"Too Many Requests"}"#,
        },
        Reply::json(r#"{"ok":true}"#),
    ]);
    let result = dispatch_twice(&stub).await;
    assert!(result.delivered);
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].at.duration_since(requests[0].at) >= Duration::from_secs(1),
        "live transport must preserve the HTTP Retry-After header"
    );
}
