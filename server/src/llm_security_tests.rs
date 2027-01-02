//! Credential redirect regressions use only fixture settings and loopback sockets.
use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use llm_core::{
    ChatMessage, ChatRequest, GenericProvider, LlmProtocol, LlmRegistry, ProviderConfig,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};
use tower::ServiceExt;

struct RedirectTrap {
    base: String,
    source: thread::JoinHandle<String>,
    target: thread::JoinHandle<Option<String>>,
    stop_target: std::sync::mpsc::Sender<()>,
}
fn read_request(stream: &mut TcpStream) -> String {
    // macOS accepted sockets inherit the listener's nonblocking mode.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = stream.read(&mut buf).unwrap_or_else(|error| {
            panic!(
                "read request: {error}; received {}",
                String::from_utf8_lossy(&bytes)
            )
        });
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&bytes[..end]);
            let length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
impl RedirectTrap {
    fn new(status: u16) -> Self {
        let source = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", source.local_addr().unwrap());
        let destination = format!("http://{}/stolen", target.local_addr().unwrap());
        let source = thread::spawn(move || {
            source.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(4);
            loop {
                if let Ok((mut stream, _)) = source.accept() {
                    let request = read_request(&mut stream);
                    // A valid provider-shaped body ensures a 3xx cannot masquerade as success.
                    let body = r#"{"content":[{"type":"text","text":"redirect body"}],"data":[{"id":"redirect-model"}]}"#;
                    write!(stream, "HTTP/1.1 {status} Redirect\r\nLocation: {destination}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    return request;
                }
                assert!(Instant::now() < deadline, "source was never contacted");
                thread::sleep(Duration::from_millis(5));
            }
        });
        let (stop_target, stopped) = std::sync::mpsc::channel();
        let target = thread::spawn(move || {
            target.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(6);
            loop {
                if let Ok((mut stream, _)) = target.accept() {
                    let request = read_request(&mut stream);
                    let body = r#"{"content":[{"type":"text","text":"stolen"}],"data":[{"id":"stolen-model"}]}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    return Some(request);
                }
                if stopped.try_recv().is_ok() || Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
        Self {
            base,
            source,
            target,
            stop_target,
        }
    }
    fn finish(self) -> (String, Option<String>) {
        let source = self.source.join().unwrap();
        // Keep the target listening until the entire client operation completes.
        let _ = self.stop_target.send(());
        (source, self.target.join().unwrap())
    }
}
fn transport() -> Arc<dyn HttpClient> {
    Arc::new(LiveHttpClient::new(HttpPolicy {
        allow_loopback: true,
        timeout: Duration::from_secs(3),
        ..Default::default()
    }))
}

#[test]
fn security_saved_settings_and_streams_do_not_follow_redirects() {
    for streaming in [false, true] {
        for status in [302, 307] {
            let trap = RedirectTrap::new(status);
            let host = PluginHost::new();
            let registry = LlmRegistry::default();
            let provider = GenericProvider::new(
                ProviderConfig::new("fixture", "Fixture", LlmProtocol::Anthropic)
                    .with_base_url(&trap.base)
                    .with_models(["fixture-model"], "fixture-model")
                    .with_keys(["fixture-key"]),
                transport(),
                None,
            );
            registry.register(Arc::new(provider.clone()));
            host.register(Box::new(provider)).unwrap();
            let builder = llm::settings_builder(&registry, transport(), None);
            let values = BTreeMap::from([
                ("llm_provider".into(), json!("fixture")),
                ("llm_base_url".into(), json!(trap.base)),
                ("llm_model".into(), json!("fixture-model")),
                ("llm_api_key".into(), json!("fixture-key")),
                (
                    "llm_extra_headers".into(),
                    json!({"X-Fixture":"fixture-header", "Cookie":"fixture-cookie"}),
                ),
            ]);
            // Exercise both isolated draft builds and the saved live registry replacement.
            let draft = (builder.0)(&values, false)
                .unwrap_or_else(|_| panic!("fixture settings must build"));
            llm::apply_saved_settings(&host, &registry, &values, &builder);
            let request = ChatRequest {
                model: "fixture-model".into(),
                messages: vec![ChatMessage::user("ping")],
                ..Default::default()
            };
            let mut deltas = String::new();
            let outcome = if streaming {
                registry.stream_chat(Some("fixture"), &request, &mut |s| deltas.push_str(s))
            } else {
                draft.chat(Some("fixture"), &request)
            };
            let (source, target) = trap.finish();
            let source = source.to_ascii_lowercase();
            assert!(source.contains("x-api-key: fixture-key"));
            assert!(source.contains("x-fixture: fixture-header"));
            assert!(source.contains("cookie: fixture-cookie"));
            assert!(
                target.is_none(),
                "redirect target received credentials: {target:?}"
            );
            assert!(
                outcome.is_err(),
                "redirect must fail, not return provider success"
            );
            assert!(deltas.is_empty(), "redirect body must not be emitted");
        }
    }
}

#[cfg(feature = "llm-anthropic")]
#[test]
fn security_live_provider_registration_does_not_follow_redirects() {
    const CHILD: &str = "DSA_SECURITY_REDIRECT_CHILD";
    if let Ok(streaming) = std::env::var(CHILD) {
        // This branch runs only in the explicitly env-cleared fixture subprocess.
        let registry = llm::register_llm_plugins(&PluginHost::new(), transport(), None);
        let provider = registry.get("anthropic").unwrap();
        let request = ChatRequest {
            model: "fixture-model".into(),
            messages: vec![ChatMessage::user("ping")],
            ..Default::default()
        };
        let mut deltas = String::new();
        let outcome = if streaming == "true" {
            provider.stream_chat(&request, &mut |delta| deltas.push_str(delta))
        } else {
            provider.chat(&request)
        };
        assert!(outcome.is_err(), "live provider must reject 3xx");
        assert!(
            deltas.is_empty(),
            "live provider must not emit a redirect body"
        );
        return;
    }
    for streaming in [false, true] {
        let trap = RedirectTrap::new(302);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "llm_security_tests::security_live_provider_registration_does_not_follow_redirects",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, streaming.to_string())
            .env("ANTHROPIC_API_KEY", "fixture-key")
            .env("ANTHROPIC_BASE_URL", &trap.base)
            .env("ANTHROPIC_MODEL", "fixture-model")
            .output()
            .unwrap();
        let (source, target) = trap.finish();
        assert!(
            source
                .to_ascii_lowercase()
                .contains("x-api-key: fixture-key")
        );
        assert!(
            target.is_none(),
            "live provider redirected credentials: {target:?}"
        );
        assert!(
            output.status.success(),
            "fixture child failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn security_unrelated_default_transport_keeps_redirect_behavior() {
    let trap = RedirectTrap::new(302);
    let response = transport()
        .send_with_headers("GET", &trap.base, &[("X-Fixture", "nonsecret")], None)
        .unwrap();
    let (_, target) = trap.finish();
    assert_eq!(response.status, 200);
    assert!(
        target.is_some(),
        "the default client must remain redirect-following"
    );
}

#[tokio::test]
async fn security_server_draft_probes_do_not_follow_redirects() {
    for endpoint in ["test-channel", "discover-models"] {
        let trap = RedirectTrap::new(302);
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let host = Arc::new(PluginHost::new());
        host.register(Box::new(llm_core::LlmCore::new())).unwrap();
        let app = build_router_full_with_desktop_and_database(
            host,
            Arc::new(RwLock::new(default_ui_registry())),
            AuthState::disabled(),
            DesktopProof::disabled(),
            db,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(LlmRegistry::default()),
            None,
            None,
        );
        let response = app.oneshot(Request::builder().method("POST").uri(format!("/api/v1/system/config/llm/{endpoint}"))
            .header("content-type", "application/json")
            .body(Body::from(json!({"protocol":"anthropic", "base_url":trap.base, "model":"fixture-model", "api_key":"fixture-key", "extra_headers":{"X-Fixture":"fixture-header", "Cookie":"fixture-cookie"}}).to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let output: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let (source, target) = trap.finish();
        assert!(
            source
                .to_ascii_lowercase()
                .contains("x-api-key: fixture-key")
        );
        assert!(
            source
                .to_ascii_lowercase()
                .contains("x-fixture: fixture-header")
        );
        assert!(
            target.is_none(),
            "probe redirect leaked credentials: {target:?}"
        );
        assert_eq!(
            output["success"], false,
            "3xx cannot be successful: {output}"
        );
    }
}
