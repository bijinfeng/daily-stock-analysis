//! Shared HTTP sender used by the compiled-in `notify-*` channel plugins.
//!
//! Each channel describes its wire format (URL, headers, body) and delegates
//! the transport to `HttpClient`, so golden tests can assert exact payloads
//! without any network access.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use dsa_service_http::HttpClient;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::{ChannelOutcome, ChannelResult, NotificationChannel, NotificationMessage, NotifyError};

/// Every HTTP channel is built from a base URL plus auth/format settings.
#[derive(Debug, Clone, Default)]
pub struct HttpChannelConfig {
    pub url: String,
    pub token: Option<String>,
    pub secret: Option<String>,
    pub chat_id: Option<String>,
    pub topic: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Optional HTTP-only capabilities: Telegram `parse_mode` (Markdown/HTML)
    /// and remote `photo` URL; WeChat/WeCom `image: {base64, md5}`. Media is
    /// appended after text, and participates in the same aggregate receipt.
    /// Binary multipart uploads and automatic image digest derivation are not
    /// part of this JSON transport contract; callers supply encoded image data.
    pub extra: serde_json::Value,
}

impl HttpChannelConfig {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            ..Default::default()
        }
    }

    pub fn with_secret(mut self, secret: impl Into<String>) -> Self {
        self.secret = Some(secret.into());
        self
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    pub fn with_chat_id(mut self, chat_id: impl Into<String>) -> Self {
        self.chat_id = Some(chat_id.into());
        self
    }

    pub fn with_topic(mut self, topic: impl Into<String>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    pub fn is_configured(&self) -> bool {
        !self.url.trim().is_empty()
    }
}

/// Wire format for a generic HTTP notification body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireFormat {
    /// `{ "msgtype": "markdown", "markdown": { "title", "text" } }` (WeCom/DingTalk style)
    WecomMarkdown,
    DingtalkMarkdown,
    FeishuInteractive,
    FeishuText,
    Telegram,
    Discord,
    Slack,
    Gotify,
    Ntfy,
    Pushover,
    Pushplus,
    Serverchan,
    Astrbot,
    CustomWebhook,
    Email,
    Wechat,
}

// The existing ChannelOutcome ABI has no scheduling field. Keep HTTP-only
// metadata in a typed, namespaced diagnostics envelope, not in error strings.
// Never persist arbitrary provider descriptions (they can echo message/auth data).
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct HttpReceiptDetails {
    retry_after_seconds: Option<u64>,
    provider_code: Option<i64>,
    formatting_error: bool,
    completed_parts: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct HttpDiagnostics {
    notify_http: HttpReceiptDetails,
}

fn details(outcome: &ChannelOutcome) -> HttpReceiptDetails {
    outcome
        .diagnostics
        .as_deref()
        .and_then(|value| serde_json::from_str::<HttpDiagnostics>(value).ok())
        .map(|value| value.notify_http)
        .unwrap_or_default()
}

fn set_details(outcome: &mut ChannelOutcome, details: HttpReceiptDetails) {
    outcome.diagnostics = serde_json::to_string(&HttpDiagnostics {
        notify_http: details,
    })
    .ok();
}

pub(crate) fn retry_after_seconds(outcome: &ChannelOutcome) -> Option<u64> {
    details(outcome).retry_after_seconds
}

#[derive(serde::Deserialize)]
struct TelegramReceipt {
    ok: bool,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<TelegramParameters>,
}

#[derive(serde::Deserialize)]
struct TelegramParameters {
    retry_after: Option<u64>,
}

#[derive(serde::Deserialize)]
struct ErrcodeReceipt {
    errcode: i64,
}

#[derive(serde::Deserialize)]
struct ServerchanReceipt {
    code: Option<i64>,
    errno: Option<i64>,
}

#[derive(serde::Deserialize)]
struct FeishuReceipt {
    code: Option<i64>,
    #[serde(rename = "StatusCode")]
    status_code: Option<i64>,
}

#[derive(serde::Deserialize)]
struct DiscordRateLimit {
    retry_after: f64,
}

#[derive(serde::Deserialize)]
struct PushplusReceipt {
    code: i64,
}

#[derive(serde::Deserialize)]
struct PushoverReceipt {
    status: i64,
}

#[derive(Default)]
struct ProviderReceipt {
    accepted: bool,
    retryable: bool,
    details: HttpReceiptDetails,
}

fn is_dingtalk_api_url(url: &str) -> bool {
    let Some((scheme, remainder)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = host_port
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches('.');
    host.eq_ignore_ascii_case("oapi.dingtalk.com") || host.eq_ignore_ascii_case("api.dingtalk.com")
}

fn provider_receipt(format: WireFormat, body: &str) -> Option<ProviderReceipt> {
    let parsed = match format {
        WireFormat::Telegram => serde_json::from_str::<TelegramReceipt>(body)
            .ok()
            .map(|value| {
                let code = value.error_code;
                let formatting_error = !value.ok
                    && code == Some(400)
                    && value.description.as_deref().is_some_and(|description| {
                        let description = description.to_ascii_lowercase();
                        description.contains("parse entities")
                            || description.contains("parse message text")
                    });
                ProviderReceipt {
                    accepted: value.ok,
                    retryable: code.is_some_and(|code| code == 429 || (500..600).contains(&code)),
                    details: HttpReceiptDetails {
                        provider_code: code,
                        retry_after_seconds: value
                            .parameters
                            .and_then(|parameters| parameters.retry_after),
                        formatting_error,
                        ..Default::default()
                    },
                }
            }),
        WireFormat::WecomMarkdown | WireFormat::Wechat | WireFormat::DingtalkMarkdown => {
            serde_json::from_str::<ErrcodeReceipt>(body)
                .ok()
                .map(|value| ProviderReceipt {
                    accepted: value.errcode == 0,
                    details: HttpReceiptDetails {
                        provider_code: Some(value.errcode),
                        ..Default::default()
                    },
                    ..Default::default()
                })
        }
        WireFormat::Serverchan => {
            serde_json::from_str::<ServerchanReceipt>(body)
                .ok()
                .map(|value| {
                    // Both fields can coexist; every present status must be zero.
                    let codes = [value.code, value.errno];
                    let code = codes
                        .into_iter()
                        .flatten()
                        .find(|code| *code != 0)
                        .or(value.code)
                        .or(value.errno);
                    ProviderReceipt {
                        accepted: code == Some(0),
                        details: HttpReceiptDetails {
                            provider_code: code,
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                })
        }
        WireFormat::FeishuInteractive | WireFormat::FeishuText => {
            serde_json::from_str::<FeishuReceipt>(body)
                .ok()
                .map(|value| {
                    let code = value.code.or(value.status_code);
                    ProviderReceipt {
                        accepted: code == Some(0),
                        details: HttpReceiptDetails {
                            provider_code: code,
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                })
        }
        WireFormat::Slack => Some(ProviderReceipt {
            accepted: body == "ok",
            ..Default::default()
        }),
        WireFormat::Pushplus => serde_json::from_str::<PushplusReceipt>(body)
            .ok()
            .map(|value| ProviderReceipt {
                accepted: value.code == 200,
                details: HttpReceiptDetails {
                    provider_code: Some(value.code),
                    ..Default::default()
                },
                ..Default::default()
            }),
        WireFormat::Pushover => serde_json::from_str::<PushoverReceipt>(body)
            .ok()
            .map(|value| ProviderReceipt {
                accepted: value.status == 1,
                details: HttpReceiptDetails {
                    provider_code: Some(value.status),
                    ..Default::default()
                },
                ..Default::default()
            }),
        _ => return None,
    };
    // Known protocols fail closed on malformed JSON, missing or wrong-type fields.
    Some(parsed.unwrap_or_default())
}

#[cfg(test)]
fn known_business_failure(format: WireFormat, body: &str) -> bool {
    provider_receipt(format, body).is_some_and(|receipt| !receipt.accepted)
}

fn parse_retry_after(value: &str) -> Option<u64> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse().ok();
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let millis = date
        .signed_duration_since(chrono::Utc::now())
        .num_milliseconds();
    Some(if millis <= 0 {
        0
    } else {
        (millis as u64).saturating_add(999) / 1_000
    })
}

fn post_payload(
    client: &dyn HttpClient,
    url: &str,
    body: &serde_json::Value,
    headers: &[(&str, &str)],
    format: WireFormat,
) -> Result<ChannelOutcome, NotifyError> {
    let payload = if format == WireFormat::Pushover {
        body.as_object()
            .expect("Pushover body is an object")
            .iter()
            .map(|(name, value)| {
                let value = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                format!("{}={}", urlencode(name), urlencode(&value))
            })
            .collect::<Vec<_>>()
            .join("&")
    } else {
        serde_json::to_string(body).map_err(|error| NotifyError::Validation(error.to_string()))?
    };
    let response = match client.send_with_response_status("POST", url, headers, Some(&payload)) {
        Ok(response) => response,
        Err(_) => return Ok(ChannelOutcome::failed("transport_error", true, None)),
    };
    // Ordinary custom webhooks have no generic business schema. Recognize only
    // the configured API host; FixtureResponse does not expose redirect URLs.
    let receipt_format = if format == WireFormat::CustomWebhook && is_dingtalk_api_url(url) {
        WireFormat::DingtalkMarkdown
    } else {
        format
    };
    let receipt = provider_receipt(receipt_format, &response.body);
    let http_success = (200..300).contains(&response.status);
    if http_success && receipt.as_ref().is_none_or(|receipt| receipt.accepted) {
        return Ok(ChannelOutcome::ok(1));
    }
    let retryable = if http_success {
        receipt.as_ref().is_some_and(|receipt| receipt.retryable)
    } else {
        response.status == 429 || (500..600).contains(&response.status)
    };
    let mut details = receipt.map(|receipt| receipt.details).unwrap_or_default();
    // HTTP throttling/auth/server failures outrank stale/inconsistent body
    // codes. Only an HTTP 400 (or 2xx business 400) permits a formatting retry.
    details.formatting_error &= http_success || response.status == 400;
    let header_delay = response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, value)| parse_retry_after(value));
    let discord_delay = if format == WireFormat::Discord && response.status == 429 {
        serde_json::from_str::<DiscordRateLimit>(&response.body)
            .ok()
            .map(|value| value.retry_after)
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            // The existing scheduling envelope is seconds-based. Round up, never
            // below Discord's fractional wait (2.5 seconds becomes 3).
            .map(|seconds| seconds.ceil() as u64)
    } else {
        None
    };
    details.retry_after_seconds = details
        .retry_after_seconds
        .max(header_delay)
        .max(discord_delay);
    let mut outcome = ChannelOutcome::failed(
        if http_success {
            "provider_business_failure".to_owned()
        } else {
            format!("http_{}", response.status)
        },
        retryable,
        None,
    );
    set_details(&mut outcome, details);
    Ok(outcome)
}

fn hmac_sha256_base64(secret: &str, message: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(message.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

fn hmac_sha256_hex(secret: &str, message: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(message.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One configurable HTTP channel; the `format` decides the body shape.
#[derive(Clone)]
pub struct HttpChannel {
    id: String,
    display_name: String,
    format: WireFormat,
    config: HttpChannelConfig,
    client: Arc<dyn HttpClient>,
    /// DingTalk/AstrBot signing key timestamp override (tests inject a fixed value).
    timestamp: Option<i64>,
}

impl HttpChannel {
    pub fn new(
        id: impl Into<String>,
        display_name: impl Into<String>,
        format: WireFormat,
        config: HttpChannelConfig,
        client: Arc<dyn HttpClient>,
    ) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            format,
            config,
            client,
            timestamp: None,
        }
    }

    pub fn with_timestamp(mut self, timestamp: i64) -> Self {
        self.timestamp = Some(timestamp);
        self
    }

    fn signed_url(&self, now_ms: i64) -> String {
        match self.format {
            WireFormat::DingtalkMarkdown => {
                let Some(secret) = self.config.secret.as_deref() else {
                    return self.config.url.clone();
                };
                let timestamp = self.timestamp.unwrap_or(now_ms).to_string();
                let to_sign = format!("{timestamp}\n{secret}");
                let sign = hmac_sha256_base64(secret, &to_sign);
                let encoded = urlencode(&sign);
                let sep = if self.config.url.contains('?') {
                    '&'
                } else {
                    '?'
                };
                format!(
                    "{}{sep}timestamp={timestamp}&sign={encoded}",
                    self.config.url
                )
            }
            _ => self.config.url.clone(),
        }
    }

    fn body(&self, message: &NotificationMessage) -> serde_json::Value {
        let title = &message.title;
        let content = &message.content;
        match self.format {
            WireFormat::WecomMarkdown | WireFormat::Wechat => {
                if message.markdown {
                    serde_json::json!({"msgtype":"markdown", "markdown":{"content":format!("## {title}\n\n{content}")}})
                } else {
                    serde_json::json!({"msgtype":"text", "text":{"content":format!("{title}\n\n{content}")}})
                }
            }
            WireFormat::DingtalkMarkdown => {
                // Match the original sender's bounded metadata title while
                // retaining the complete title in the fragmentable text.
                let mut wire_title: String = title.chars().take(100).collect();
                if title.chars().count() > 100 {
                    wire_title.push_str("...");
                }
                serde_json::json!({
                    "msgtype": "markdown",
                    "markdown": { "title": wire_title, "text": format!("### {title}\n\n{content}") }
                })
            }
            WireFormat::FeishuInteractive => serde_json::json!({
                "msg_type": "interactive",
                "card": {
                    "header": { "title": { "tag": "plain_text", "content": title } },
                    "elements": [{ "tag": "markdown", "content": content }]
                }
            }),
            WireFormat::FeishuText => serde_json::json!({
                "msg_type": "text",
                "content": { "text": format!("{title}\n\n{content}") }
            }),
            WireFormat::Telegram => {
                let mut body = serde_json::json!({
                    "chat_id": self.config.chat_id.clone().unwrap_or_default(),
                    "text": if message.markdown { format!("*{title}*\n\n{content}") } else { format!("{title}\n\n{content}") },
                    "disable_web_page_preview": true
                });
                if message.markdown {
                    if self
                        .config
                        .extra
                        .get("parse_mode")
                        .and_then(serde_json::Value::as_str)
                        == Some("HTML")
                    {
                        let html =
                            format!("<b>{}</b>\n\n{}", html_escape(title), html_escape(content));
                        // Without a semantic HTML chunk renderer, split long
                        // HTML requests as original plain text, never in a tag
                        // or entity (and never lose Unicode content).
                        if html.encode_utf16().count() <= 4096 {
                            body["text"] = serde_json::json!(html);
                            body["parse_mode"] = serde_json::json!("HTML");
                        } else {
                            body["text"] = serde_json::json!(format!("{title}\n\n{content}"));
                        }
                    } else {
                        body["parse_mode"] = serde_json::json!("Markdown");
                    }
                }
                if let Some(topic) = &self.config.topic {
                    body["message_thread_id"] =
                        serde_json::json!(topic.parse::<u64>().unwrap_or_default());
                }
                body
            }
            WireFormat::Discord => serde_json::json!({
                "content": format!("**{title}**\n{content}"),
                "username": "Daily Stock Analysis"
            }),
            WireFormat::Slack => serde_json::json!({
                "text": format!("*{title}*\n{content}")
            }),
            WireFormat::Gotify => serde_json::json!({
                "title": title,
                "message": content,
                "extras": { "client::display": { "contentType": "text/markdown" } }
            }),
            WireFormat::Ntfy => serde_json::json!({
                "topic": self.config.topic.clone().unwrap_or_default(),
                "title": title,
                "message": content,
                "markdown": true
            }),
            WireFormat::Pushover => serde_json::json!({
                "token": self.config.token.clone().unwrap_or_default(),
                "user": self.config.chat_id.clone().unwrap_or_default(),
                "title": title,
                "message": content,
                "priority": 0
            }),
            WireFormat::Pushplus => serde_json::json!({
                "token": self.config.token.clone().unwrap_or_default(),
                "title": title,
                "content": content,
                "template": "markdown"
            }),
            WireFormat::Serverchan => serde_json::json!({
                "title": title,
                "desp": content,
                "options": {}
            }),
            WireFormat::Astrbot => {
                serde_json::json!({ "content": format!("{title}\n\n{content}") })
            }
            WireFormat::CustomWebhook => serde_json::json!({
                "title": title,
                "content": content,
                "markdown": message.markdown,
                "tags": message.tags,
                "idempotency_key": message.idempotency_key
            }),
            WireFormat::Email => serde_json::json!({
                "from": self.config.from.clone().unwrap_or_default(),
                "to": self.config.to.clone().unwrap_or_default(),
                "subject": title,
                "body": content
            }),
        }
    }

    fn media_request(&self) -> Result<Option<(String, serde_json::Value)>, NotifyError> {
        match self.format {
            WireFormat::Telegram => {
                let Some(photo) = self.config.extra.get("photo") else {
                    return Ok(None);
                };
                let photo = photo
                    .as_str()
                    .filter(|value| value.starts_with("https://") || value.starts_with("http://"))
                    .ok_or_else(|| {
                        NotifyError::Validation(
                            "Telegram photo requires a remote HTTP(S) URL".into(),
                        )
                    })?;
                let (path, query) = self
                    .config
                    .url
                    .split_once('?')
                    .map_or((self.config.url.as_str(), None), |(path, query)| {
                        (path, Some(query))
                    });
                let base = path.strip_suffix("/sendMessage").ok_or_else(|| {
                    NotifyError::Validation("Telegram media requires a sendMessage endpoint".into())
                })?;
                let mut url = format!("{base}/sendPhoto");
                if let Some(query) = query {
                    url.push('?');
                    url.push_str(query);
                }
                let mut body = serde_json::json!({"chat_id":self.config.chat_id.clone().unwrap_or_default(), "photo":photo});
                if let Some(topic) = &self.config.topic {
                    body["message_thread_id"] =
                        serde_json::json!(topic.parse::<u64>().unwrap_or_default());
                }
                Ok(Some((url, body)))
            }
            WireFormat::Wechat | WireFormat::WecomMarkdown => {
                let Some(image) = self.config.extra.get("image") else {
                    return Ok(None);
                };
                let encoded = image
                    .get("base64")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        NotifyError::Validation("WeChat image requires base64 data".into())
                    })?;
                // Bound before decoding as well, so an encoded payload cannot
                // allocate arbitrarily beyond the original 2 MiB raw ceiling.
                if encoded.len() > (2 * 1024 * 1024 + 2) / 3 * 4 {
                    return Err(NotifyError::Validation("WeChat image exceeds 2 MiB".into()));
                }
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|_| NotifyError::Validation("invalid WeChat image base64".into()))?;
                if decoded.is_empty() || decoded.len() > 2 * 1024 * 1024 {
                    return Err(NotifyError::Validation(
                        "WeChat image must be 1 byte to 2 MiB".into(),
                    ));
                }
                let md5 = image
                    .get("md5")
                    .and_then(serde_json::Value::as_str)
                    .filter(|value| {
                        value.len() == 32
                            && value
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    })
                    .ok_or_else(|| {
                        NotifyError::Validation(
                            "WeChat image requires caller-supplied lowercase MD5".into(),
                        )
                    })?;
                Ok(Some((
                    self.config.url.clone(),
                    serde_json::json!({"msgtype":"image", "image":{"base64":encoded, "md5":md5}}),
                )))
            }
            _ => Ok(None),
        }
    }

    fn headers(&self, message: &NotificationMessage) -> Vec<(String, String)> {
        let content_type = if self.format == WireFormat::Pushover {
            "application/x-www-form-urlencoded"
        } else {
            "application/json"
        };
        let mut headers = vec![("Content-Type".to_owned(), content_type.to_owned())];
        match self.format {
            WireFormat::Gotify | WireFormat::Ntfy => {
                if let Some(token) = &self.config.token {
                    headers.push(("X-Gotify-Key".to_owned(), token.clone()));
                    headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
                }
            }
            WireFormat::Pushover => {
                if let Some(token) = &self.config.token {
                    headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
                }
            }
            WireFormat::Astrbot => {
                let timestamp = self.timestamp.unwrap_or(0).to_string();
                headers.push(("X-Timestamp".to_owned(), timestamp.clone()));
                if let Some(secret) = &self.config.secret {
                    let body = serde_json::to_string(&self.body(message)).unwrap_or_default();
                    let sign = hmac_sha256_hex(secret, &format!("{timestamp}.{body}"));
                    headers.push(("X-Signature".to_owned(), sign));
                }
            }
            _ => {}
        }
        headers
    }
}

#[async_trait]
impl NotificationChannel for HttpChannel {
    fn id(&self) -> &str {
        &self.id
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn is_configured(&self) -> bool {
        if !self.config.is_configured() {
            return false;
        }
        let nonempty = |value: Option<&String>| value.is_some_and(|v| !v.trim().is_empty());
        match self.format {
            WireFormat::Pushover => {
                nonempty(self.config.token.as_ref()) && nonempty(self.config.chat_id.as_ref())
            }
            WireFormat::Pushplus | WireFormat::Serverchan => nonempty(self.config.token.as_ref()),
            _ => true,
        }
    }

    async fn send(&self, message: &NotificationMessage) -> ChannelResult {
        if message.title.trim().is_empty() && message.content.trim().is_empty() {
            return Err(NotifyError::Validation("empty notification".into()));
        }
        if !self.is_configured() {
            return Err(NotifyError::NotConfigured(self.id.clone()));
        }
        if self.format == WireFormat::Telegram
            && self
                .config
                .topic
                .as_deref()
                .is_some_and(|topic| topic.parse::<u64>().ok().is_none_or(|value| value == 0))
        {
            return Err(NotifyError::Validation(
                "Telegram thread must be a positive integer".into(),
            ));
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let url = self.signed_url(now_ms);
        let body = self.body(message);
        let headers = self.headers(message);
        let header_pairs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let bodies = match self.format {
            WireFormat::Telegram => fragment_body(&body, "/text", 4096, |value| {
                value["text"]
                    .as_str()
                    .unwrap_or_default()
                    .encode_utf16()
                    .count()
            })?,
            WireFormat::Wechat | WireFormat::WecomMarkdown => {
                let (pointer, limit) = if message.markdown {
                    ("/markdown/content", 4000)
                } else {
                    ("/text/content", 2000)
                };
                fragment_body(&body, pointer, limit, |value| {
                    value
                        .pointer(pointer)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .len()
                })?
            }
            WireFormat::DingtalkMarkdown => {
                fragment_body(&body, "/markdown/text", 20_000, |value| {
                    // DingTalk's budget includes JSON escaping and the title, not
                    // merely the Markdown content's bytes.
                    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
                })?
            }
            WireFormat::FeishuInteractive | WireFormat::FeishuText => {
                let pointer = if self.format == WireFormat::FeishuInteractive {
                    "/card/elements/0/content"
                } else {
                    "/content/text"
                };
                fragment_body(&body, pointer, 20_000, |value| {
                    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
                })?
            }
            WireFormat::Discord => fragment_body(&body, "/content", 2000, |value| {
                value["content"]
                    .as_str()
                    .unwrap_or_default()
                    .encode_utf16()
                    .count()
            })?,
            WireFormat::Slack => fragment_body(&body, "/text", 39_000, |value| {
                value["text"].as_str().unwrap_or_default().len()
            })?,
            WireFormat::Ntfy => fragment_body(&body, "/message", 3900, |value| {
                value["message"].as_str().unwrap_or_default().len()
            })?,
            WireFormat::CustomWebhook if is_dingtalk_api_url(&url) => {
                fragment_body(&body, "/content", 20_000, |value| {
                    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
                })?
            }
            WireFormat::Pushplus => fragment_body(&body, "/content", 18_500, |value| {
                value["content"].as_str().unwrap_or_default().len()
            })?,
            WireFormat::Pushover => fragment_body(&body, "/message", 1024, |value| {
                value["message"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .count()
            })?,
            _ => vec![body],
        };
        // Validate all media before sending any text, so malformed media cannot
        // leave a silently successful or avoidably partial notification.
        let media = self.media_request()?;
        let mut requests: Vec<_> = bodies.into_iter().map(|body| (url.clone(), body)).collect();
        if let Some(media) = media {
            requests.push(media);
        }
        let mut wire_attempts = 0u32;
        let mut completed_parts = 0u32;
        for (url, mut body) in requests {
            let mut outcome = post_payload(
                self.client.as_ref(),
                &url,
                &body,
                &header_pairs,
                self.format,
            )?;
            wire_attempts = wire_attempts.saturating_add(outcome.attempts);
            if self.format == WireFormat::Telegram
                && !outcome.success
                && body.get("parse_mode").is_some()
                && details(&outcome).formatting_error
            {
                // Only a provider-confirmed formatting rejection permits a
                // plain retry; never replay on auth errors or throttling.
                if body["parse_mode"] == "HTML" {
                    let plain = body["text"]
                        .as_str()
                        .unwrap_or_default()
                        .replace("<b>", "")
                        .replace("</b>", "")
                        .replace("&lt;", "<")
                        .replace("&gt;", ">")
                        .replace("&amp;", "&");
                    body["text"] = serde_json::json!(plain);
                }
                body.as_object_mut()
                    .expect("channel body is an object")
                    .remove("parse_mode");
                outcome = post_payload(
                    self.client.as_ref(),
                    &url,
                    &body,
                    &header_pairs,
                    self.format,
                )?;
                wire_attempts = wire_attempts.saturating_add(outcome.attempts);
            }
            if !outcome.success {
                outcome.attempts = wire_attempts;
                if completed_parts > 0 {
                    // The dispatcher retries whole messages, not individual
                    // parts. Do not duplicate an acknowledged prefix on retry.
                    outcome.retryable = false;
                    let mut metadata = details(&outcome);
                    metadata.completed_parts = completed_parts;
                    set_details(&mut outcome, metadata);
                }
                return Ok(outcome);
            }
            completed_parts += 1;
        }
        Ok(ChannelOutcome::ok(wire_attempts))
    }
}

/// Split at Unicode scalar boundaries; the caller measures the actual field
/// or serialized payload required by the provider. Prefix/title overhead is
/// included because we split the fully rendered body, never truncate content.
fn fragment_body(
    body: &serde_json::Value,
    pointer: &str,
    limit: usize,
    measure: impl Fn(&serde_json::Value) -> usize,
) -> Result<Vec<serde_json::Value>, NotifyError> {
    if measure(body) <= limit {
        return Ok(vec![body.clone()]);
    }
    let text = body
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| NotifyError::Validation("missing notification text field".into()))?;
    let mut empty = body.clone();
    *empty.pointer_mut(pointer).expect("text pointer exists") = serde_json::json!("");
    if measure(&empty) > limit {
        return Err(NotifyError::Validation(
            "notification metadata exceeds provider limit".into(),
        ));
    }
    let mut boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
    boundaries.push(text.len());
    let mut start = 0;
    let mut parts = Vec::new();
    while start + 1 < boundaries.len() {
        let mut low = start + 1;
        let mut high = boundaries.len() - 1;
        let mut end = start;
        while low <= high {
            let middle = low + (high - low) / 2;
            let mut candidate = body.clone();
            *candidate.pointer_mut(pointer).expect("text pointer exists") =
                serde_json::json!(&text[boundaries[start]..boundaries[middle]]);
            if measure(&candidate) <= limit {
                end = middle;
                low = middle + 1;
            } else {
                high = middle - 1;
            }
        }
        if end == start {
            return Err(NotifyError::Validation(
                "one character exceeds provider limit".into(),
            ));
        }
        let mut part = body.clone();
        *part.pointer_mut(pointer).expect("text pointer exists") =
            serde_json::json!(&text[boundaries[start]..boundaries[end]]);
        parts.push(part);
        start = end;
    }
    Ok(parts)
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReceiptStatus;
    use dsa_service_http::FixtureTransport;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn retry_after_accepts_seconds_and_http_dates_without_accepting_invalid_delays() {
        assert_eq!(parse_retry_after(" 7 "), Some(7));
        assert_eq!(parse_retry_after("0"), Some(0));
        assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT"), Some(0));
        assert_eq!(parse_retry_after("-1"), None);
        assert_eq!(parse_retry_after("later"), None);
        assert_eq!(parse_retry_after("999999999999999999999999"), None);
    }

    fn ok() -> dsa_service_http::FixtureResponse {
        dsa_service_http::FixtureResponse {
            status: 200,
            headers: HashMap::new(),
            body: "{\"errcode\":0}".into(),
        }
    }

    fn message() -> NotificationMessage {
        NotificationMessage::new("每日复盘", "贵州茅台 +1.23%")
    }

    #[tokio::test]
    async fn wecom_markdown_payload_shape() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=k",
            ok(),
        );
        let channel = HttpChannel::new(
            "wecom",
            "企业微信",
            WireFormat::WecomMarkdown,
            HttpChannelConfig::new("https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=k"),
            transport,
        );
        let result = channel.send(&message()).await.unwrap();
        assert!(result.success);
    }

    #[tokio::test]
    async fn dingtalk_signs_url_with_secret() {
        let transport = Arc::new(FixtureTransport::default());
        let channel = HttpChannel::new(
            "dingtalk",
            "钉钉",
            WireFormat::DingtalkMarkdown,
            HttpChannelConfig::new("https://oapi.dingtalk.com/robot/send?access_token=t")
                .with_secret("s"),
            transport.clone(),
        )
        .with_timestamp(1_700_000_000_000);
        // Signing produces an exact URL; assert the signature is deterministic.
        let url = channel.signed_url(0);
        assert!(url.starts_with(
            "https://oapi.dingtalk.com/robot/send?access_token=t&timestamp=1700000000000&sign="
        ));
    }

    #[test]
    fn hmac_matches_reference_vector() {
        // RFC 4231 test case 2
        assert_eq!(
            hmac_sha256_hex("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[tokio::test]
    async fn known_business_failure_is_not_success_on_http_2xx() {
        struct ProviderResponse;
        #[async_trait]
        impl HttpClient for ProviderResponse {
            fn send(
                &self,
                _m: &str,
                _u: &str,
                _b: Option<&str>,
            ) -> Result<dsa_service_http::FixtureResponse, String> {
                Ok(dsa_service_http::FixtureResponse {
                    status: 200,
                    headers: HashMap::new(),
                    body: r#"{"ok":false,"error_code":401}"#.into(),
                })
            }
        }
        let channel = HttpChannel::new(
            "telegram",
            "Telegram",
            WireFormat::Telegram,
            HttpChannelConfig::new("https://example.test/send"),
            Arc::new(ProviderResponse),
        );
        let outcome = channel.send(&message()).await.unwrap();
        assert!(!outcome.success);
        assert_eq!(
            outcome.error_code.as_deref(),
            Some("provider_business_failure")
        );
        assert_eq!(outcome.receipt, ReceiptStatus::Failed);
    }

    #[tokio::test]
    async fn transport_success_is_accepted_but_not_confirmed() {
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://example.test/hook",
            dsa_service_http::FixtureResponse {
                status: 202,
                headers: HashMap::new(),
                body: "queued".into(),
            },
        );
        let channel = HttpChannel::new(
            "webhook",
            "Webhook",
            WireFormat::CustomWebhook,
            HttpChannelConfig::new("https://example.test/hook"),
            transport,
        );
        let outcome = channel.send(&message()).await.unwrap();
        assert!(outcome.success);
        assert_eq!(outcome.receipt, ReceiptStatus::AcceptedUnconfirmed);
    }

    #[test]
    fn known_provider_responses_require_a_typed_success_field() {
        for (format, body) in [
            (WireFormat::WecomMarkdown, "{}"),
            (WireFormat::Wechat, r#"{"errcode":"0"}"#),
            (WireFormat::DingtalkMarkdown, r#"{"errcode":null}"#),
            (WireFormat::Serverchan, r#"{"code":"0"}"#),
            (WireFormat::Telegram, r#"{"ok":"true"}"#),
            (WireFormat::Pushover, r#"{"status":0}"#),
            (WireFormat::Pushplus, r#"{"code":500}"#),
        ] {
            assert!(
                known_business_failure(format, body),
                "format={format:?} body={body}"
            );
        }
    }

    #[tokio::test]
    async fn non_2xx_is_retryable_for_5xx_only() {
        struct Failing {
            status: u16,
        }
        #[async_trait]
        impl HttpClient for Failing {
            fn send(
                &self,
                _m: &str,
                _u: &str,
                _b: Option<&str>,
            ) -> Result<dsa_service_http::FixtureResponse, String> {
                Ok(dsa_service_http::FixtureResponse {
                    status: self.status,
                    headers: HashMap::new(),
                    body: "err".into(),
                })
            }
        }
        let channel = HttpChannel::new(
            "t",
            "T",
            WireFormat::CustomWebhook,
            HttpChannelConfig::new("https://example.test/hook"),
            Arc::new(Failing { status: 503 }),
        );
        let outcome = channel.send(&message()).await.unwrap();
        assert!(!outcome.success);
        assert!(outcome.retryable);
        assert_eq!(outcome.error_code.as_deref(), Some("http_503"));
    }

    #[test]
    fn default_urls_do_not_mark_credential_channels_configured() {
        let transport: Arc<dyn HttpClient> = Arc::new(FixtureTransport::default());
        let pushover = HttpChannel::new(
            "pushover",
            "Pushover",
            WireFormat::Pushover,
            HttpChannelConfig::new("https://api.pushover.net/1/messages.json"),
            transport.clone(),
        );
        assert!(!pushover.is_configured());
        let configured = HttpChannel::new(
            "pushover",
            "Pushover",
            WireFormat::Pushover,
            HttpChannelConfig::new("https://api.pushover.net/1/messages.json")
                .with_token("app-token")
                .with_chat_id("user-key"),
            transport.clone(),
        );
        assert!(configured.is_configured());

        let pushplus = HttpChannel::new(
            "pushplus",
            "PushPlus",
            WireFormat::Pushplus,
            HttpChannelConfig::new("https://www.pushplus.plus/send"),
            transport.clone(),
        );
        assert!(!pushplus.is_configured());
        let pushplus_ok = HttpChannel::new(
            "pushplus",
            "PushPlus",
            WireFormat::Pushplus,
            HttpChannelConfig::new("https://www.pushplus.plus/send").with_token("token"),
            transport.clone(),
        );
        assert!(pushplus_ok.is_configured());

        let serverchan = HttpChannel::new(
            "serverchan3",
            "Server酱",
            WireFormat::Serverchan,
            HttpChannelConfig::new("https://sctapi.ftqq.com/.send").with_token(""),
            transport.clone(),
        );
        assert!(!serverchan.is_configured());
        let serverchan_ok = HttpChannel::new(
            "serverchan3",
            "Server酱",
            WireFormat::Serverchan,
            HttpChannelConfig::new("https://sctapi.ftqq.com/SCTkey.send").with_token("SCTkey"),
            transport,
        );
        assert!(serverchan_ok.is_configured());
    }

    #[allow(dead_code)]
    fn _mutex_send(_: Mutex<()>) {}
}
