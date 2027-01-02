//! Outbound HTTP boundary. Uses no runtime-specific client in the host crate; adapters inject
//! their own transport and tests inject fixtures. This keeps egress policy and timeouts centralized.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct HttpPolicy {
    pub timeout: Duration,
    pub max_bytes: usize,
    pub allow_loopback: bool,
}

impl Default for HttpPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            max_bytes: 4 * 1024 * 1024,
            allow_loopback: false,
        }
    }
}

impl HttpPolicy {
    pub fn check_url(&self, url: &str) -> Result<(), String> {
        let lowered = url.to_ascii_lowercase();
        if !(lowered.starts_with("https://") || lowered.starts_with("http://")) {
            return Err("only http(s) URLs are allowed".into());
        }
        if !self.allow_loopback
            && (lowered.contains("://127.0.0.1")
                || lowered.contains("://localhost")
                || lowered.contains("://[::1]"))
        {
            return Err("loopback egress is denied by policy".into());
        }
        Ok(())
    }
}

/// Simple token bucket used by provider adapters.
#[derive(Debug)]
pub struct RateLimiter {
    capacity: f64,
    tokens: f64,
    refill_per_second: f64,
    last: Instant,
}

impl RateLimiter {
    pub fn new(capacity: u32, refill_per_second: f64) -> Self {
        Self {
            capacity: f64::from(capacity),
            tokens: f64::from(capacity),
            refill_per_second,
            last: Instant::now(),
        }
    }

    pub fn try_acquire(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_per_second).min(self.capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixtureResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: String,
}

pub trait HttpClient: Send + Sync {
    /// Return a destination-bound variant when this transport follows redirects.
    /// Non-network transports (such as fixtures) can keep the default. Network
    /// adapters used with credentials must disable redirects in this variant.
    fn without_redirects(&self) -> Option<Arc<dyn HttpClient>> {
        None
    }

    fn send(&self, method: &str, url: &str, body: Option<&str>) -> Result<FixtureResponse, String>;

    /// Sends with explicit request headers (e.g. `Referer` for Sina/Tencent quotes).
    fn send_with_headers(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        let _ = headers;
        self.send(method, url, body)
    }

    /// Opt-in response-preserving request for callers that interpret provider
    /// error bodies and Retry-After themselves. Existing transports and callers
    /// retain their send_with_headers behavior unless they opt into this path.
    fn send_with_response_status(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        self.send_with_headers(method, url, headers, body)
    }

    /// Sends a request and forwards the response body incrementally as UTF-8
    /// text chunks. Fixture transports deliver the whole body in one chunk.
    /// Returns the complete response once the stream ends.
    fn send_streaming(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
        on_chunk: &mut dyn FnMut(&str),
    ) -> Result<FixtureResponse, String> {
        let response = self.send_with_headers(method, url, headers, body)?;
        if (200..400).contains(&response.status) && !response.body.is_empty() {
            on_chunk(&response.body);
        }
        Ok(response)
    }
}

/// Blocking HTTPS transport backed by `ureq` + rustls for server-side provider plugins.
/// The whole request (connect, redirects, body) is bounded by [`HttpPolicy::timeout`].
#[cfg(feature = "live")]
pub struct LiveHttpClient {
    agent: ureq::Agent,
    policy: HttpPolicy,
    // Opt-in requests supply one explicit Content-Type (JSON or form).
    respect_content_type: bool,
    reject_redirects: bool,
}

#[cfg(feature = "live")]
impl LiveHttpClient {
    pub fn new(policy: HttpPolicy) -> Self {
        Self::build(policy, false)
    }

    fn build(policy: HttpPolicy, reject_redirects: bool) -> Self {
        let mut config = ureq::Agent::config_builder().timeout_global(Some(policy.timeout));
        if reject_redirects {
            config = config.max_redirects(0);
        }
        Self {
            agent: config.build().into(),
            policy,
            respect_content_type: false,
            reject_redirects,
        }
    }
}

#[cfg(feature = "live")]
impl HttpClient for LiveHttpClient {
    fn without_redirects(&self) -> Option<Arc<dyn HttpClient>> {
        Some(Arc::new(Self::build(self.policy.clone(), true)))
    }

    fn send(&self, method: &str, url: &str, body: Option<&str>) -> Result<FixtureResponse, String> {
        self.send_with_headers(method, url, &[], body)
    }

    fn send_with_headers(
        &self,
        method: &str,
        url: &str,
        request_headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        self.policy.check_url(url)?;
        let upper = method.to_ascii_uppercase();
        let extra: Vec<(String, String)> = request_headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let response = match upper.as_str() {
            "GET" => {
                let mut request = self.agent.get(url);
                for (name, value) in &extra {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.call()
            }
            "DELETE" => {
                let mut request = self.agent.delete(url);
                for (name, value) in &extra {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.call()
            }
            "PUT" => match body {
                Some(payload) => {
                    let mut request = self.agent.put(url);
                    if !self.respect_content_type
                        || !extra
                            .iter()
                            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                    {
                        request = request.header("content-type", "application/json");
                    }
                    for (name, value) in &extra {
                        request = request.header(name.as_str(), value.as_str());
                    }
                    request.send(payload)
                }
                None => self.agent.put(url).send(""),
            },
            "PATCH" => {
                let mut request = self.agent.patch(url);
                if !self.respect_content_type
                    || !extra
                        .iter()
                        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                {
                    request = request.header("content-type", "application/json");
                }
                for (name, value) in &extra {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.send(body.unwrap_or(""))
            }
            "POST" => match body {
                Some(payload) => {
                    let mut request = self.agent.post(url);
                    if !self.respect_content_type
                        || !extra
                            .iter()
                            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                    {
                        request = request.header("content-type", "application/json");
                    }
                    for (name, value) in &extra {
                        request = request.header(name.as_str(), value.as_str());
                    }
                    request.send(payload)
                }
                None => self.agent.post(url).send(""),
            },
            other => return Err(format!("unsupported method {other}")),
        }
        .map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        if self.reject_redirects && (300..400).contains(&status) {
            return Err("redirects are forbidden for credential-bearing requests".into());
        }
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_owned(), value.to_owned()))
            })
            .collect();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = response
            .into_body()
            .with_config()
            .limit(self.policy.max_bytes as u64)
            .read_to_vec()
            .map_err(|error| error.to_string())?;
        let body = Self::decode_body(&bytes, content_type.as_deref());
        Ok(FixtureResponse {
            status,
            headers,
            body,
        })
    }

    fn send_with_response_status(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        // Do not change the shared agent: other domains still receive status
        // errors as before. Preserve egress/body limits and destination binding.
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(self.policy.timeout))
            .http_status_as_error(false);
        if self.reject_redirects {
            config = config.max_redirects(0);
        }
        let client = Self {
            agent: config.build().into(),
            policy: self.policy.clone(),
            respect_content_type: true,
            reject_redirects: self.reject_redirects,
        };
        client.send_with_headers(method, url, headers, body)
    }

    fn send_streaming(
        &self,
        method: &str,
        url: &str,
        request_headers: &[(&str, &str)],
        body: Option<&str>,
        on_chunk: &mut dyn FnMut(&str),
    ) -> Result<FixtureResponse, String> {
        use std::io::Read;

        self.policy.check_url(url)?;
        let upper = method.to_ascii_uppercase();
        let extra: Vec<(String, String)> = request_headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let response = match upper.as_str() {
            "GET" => {
                let mut request = self.agent.get(url);
                for (name, value) in &extra {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.call()
            }
            "POST" => {
                let payload = body.unwrap_or("");
                let mut request = self
                    .agent
                    .post(url)
                    .header("content-type", "application/json");
                for (name, value) in &extra {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.send(payload)
            }
            other => return Err(format!("unsupported streaming method {other}")),
        }
        .map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        if self.reject_redirects && (300..400).contains(&status) {
            return Err("redirects are forbidden for credential-bearing requests".into());
        }
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_owned(), value.to_owned()))
            })
            .collect();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);

        let mut reader = response.into_body().into_reader();
        let mut collected: Vec<u8> = Vec::new();
        let mut pending: Vec<u8> = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            if collected.len() + read > self.policy.max_bytes {
                return Err("response exceeds configured byte limit".into());
            }
            collected.extend_from_slice(&buffer[..read]);
            pending.extend_from_slice(&buffer[..read]);
            let text = match std::str::from_utf8(&pending) {
                Ok(valid) => {
                    let owned = valid.to_owned();
                    pending.clear();
                    owned
                }
                Err(error) if error.error_len().is_none() => {
                    let valid_up_to = error.valid_up_to();
                    let text = String::from_utf8_lossy(&pending[..valid_up_to]).into_owned();
                    pending.drain(..valid_up_to);
                    text
                }
                Err(_) => {
                    let text = String::from_utf8_lossy(&pending).into_owned();
                    pending.clear();
                    text
                }
            };
            if !text.is_empty() && (200..400).contains(&status) {
                on_chunk(&text);
            }
        }
        if !pending.is_empty() && (200..400).contains(&status) {
            on_chunk(&String::from_utf8_lossy(&pending));
        }
        let body = Self::decode_body(&collected, content_type.as_deref());
        Ok(FixtureResponse {
            status,
            headers,
            body,
        })
    }
}

#[cfg(feature = "live")]
impl LiveHttpClient {
    /// Some A-share endpoints return GBK text without declaring a charset.
    /// Decoding falls back to GBK when the payload is not valid UTF-8.
    pub fn decode_body(bytes: &[u8], content_type: Option<&str>) -> String {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_owned();
        }
        let declared = content_type
            .and_then(|value| value.split("charset=").nth(1))
            .map(|value| {
                value
                    .trim_matches(|c| c == '"' || c == ' ')
                    .to_ascii_lowercase()
            });
        if matches!(declared.as_deref(), Some("gbk" | "gb2312" | "gb18030")) {
            let (text, _, _) = encoding_rs::GBK.decode(bytes);
            return text.into_owned();
        }
        let (text, _, had_errors) = encoding_rs::GBK.decode(bytes);
        if had_errors {
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            text.into_owned()
        }
    }
}

/// Deterministic fixture transport used by provider golden tests.
#[derive(Default)]
pub struct FixtureTransport {
    responses: Mutex<HashMap<String, VecDeque<FixtureResponse>>>,
}

impl FixtureTransport {
    pub fn add(&self, key: impl Into<String>, response: FixtureResponse) {
        self.responses
            .lock()
            .unwrap()
            .entry(key.into())
            .or_default()
            .push_back(response);
    }
}

impl HttpClient for FixtureTransport {
    fn send(
        &self,
        method: &str,
        url: &str,
        _body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        let key = format!("{method} {url}");
        self.responses
            .lock()
            .unwrap()
            .get_mut(&key)
            .and_then(VecDeque::pop_front)
            .ok_or_else(|| format!("no fixture for {key}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "live")]
    #[test]
    fn live_patch_reaches_http_server_with_headers_body_and_response() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                if Instant::now() >= deadline {
                    return String::new();
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                let n = stream.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buffer[..n]);
                if bytes.ends_with(b"{\"content\":\"updated\"}") {
                    break;
                }
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nX-Reply: yes\r\nConnection: close\r\n\r\nupdated").unwrap();
            String::from_utf8(bytes).unwrap()
        });
        let client = LiveHttpClient::new(HttpPolicy {
            allow_loopback: true,
            timeout: Duration::from_secs(1),
            ..Default::default()
        });
        let result = client.send_with_headers(
            "PATCH",
            &format!("http://{address}/original"),
            &[("X-Test", "patch"), ("Content-Type", "application/json")],
            Some(r#"{"content":"updated"}"#),
        );
        let request = server.join().unwrap();
        let response = result.expect("production HTTP transport must support PATCH");
        assert!(request.starts_with("PATCH /original HTTP/1.1\r\n"));
        assert!(request.to_ascii_lowercase().contains("x-test: patch\r\n"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("content-type: application/json\r\n")
        );
        assert!(request.ends_with(r#"{"content":"updated"}"#));
        assert_eq!(response.status, 200);
        assert_eq!(
            response.headers.get("x-reply").map(String::as_str),
            Some("yes")
        );
        assert_eq!(response.body, "updated");
        assert!(
            LiveHttpClient::new(HttpPolicy::default())
                .send("PATCH", &format!("http://{address}/denied"), Some("{}"))
                .is_err()
        );
    }

    #[cfg(feature = "live")]
    #[test]
    fn live_patch_opt_in_preserves_error_response_and_one_explicit_content_type() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(
                    Instant::now() < deadline,
                    "PATCH never reached local server"
                );
                std::thread::sleep(Duration::from_millis(2));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                let n = stream.read(&mut buffer).unwrap();
                assert_ne!(n, 0, "incomplete PATCH request");
                bytes.extend_from_slice(&buffer[..n]);
                if bytes.ends_with(b"content=updated") {
                    break;
                }
            }
            stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 7\r\nRetry-After: 2\r\nConnection: close\r\n\r\nlimited").unwrap();
            String::from_utf8(bytes).unwrap()
        });
        let client = LiveHttpClient::new(HttpPolicy {
            allow_loopback: true,
            timeout: Duration::from_secs(1),
            ..Default::default()
        })
        .without_redirects()
        .unwrap();
        let result = client.send_with_response_status(
            "PATCH",
            &format!("http://{address}/original"),
            &[("cOnTeNt-TyPe", "application/x-www-form-urlencoded")],
            Some("content=updated"),
        );
        let request = server.join().unwrap();
        let response = result.expect("opt-in PATCH must retain error responses");
        assert!(request.starts_with("PATCH /original HTTP/1.1\r\n"));
        let content_types: Vec<_> = request
            .lines()
            .filter(|line| line.to_ascii_lowercase().starts_with("content-type:"))
            .map(str::to_ascii_lowercase)
            .collect();
        assert_eq!(
            content_types,
            ["content-type: application/x-www-form-urlencoded"]
        );
        assert!(request.ends_with("content=updated"));
        assert_eq!(response.status, 429);
        assert_eq!(
            response.headers.get("retry-after").map(String::as_str),
            Some("2")
        );
        assert_eq!(response.body, "limited");
    }

    #[test]
    fn rate_limiter_is_bounded() {
        let mut limiter = RateLimiter::new(2, 0.0);
        assert!(limiter.try_acquire());
        assert!(limiter.try_acquire());
        assert!(!limiter.try_acquire());
    }

    #[test]
    fn policy_blocks_loopback_by_default() {
        let policy = HttpPolicy::default();
        assert!(policy.check_url("http://127.0.0.1:8080/x").is_err());
        assert!(policy.check_url("https://api.tushare.pro/").is_ok());
    }

    #[test]
    fn fixture_transport_returns_exact_response() {
        let transport = FixtureTransport::default();
        transport.add(
            "GET https://example.test/quote",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "{}".into(),
            },
        );
        assert_eq!(
            transport
                .send("GET", "https://example.test/quote", None)
                .unwrap()
                .status,
            200
        );
    }
}
