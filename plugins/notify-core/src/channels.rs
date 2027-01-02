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

use crate::{
    ChannelOutcome, ChannelResult, NotificationChannel, NotificationMessage, NotifyError,
    ReceiptStatus,
};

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

fn post_json(
    client: &dyn HttpClient,
    url: &str,
    body: &serde_json::Value,
    headers: &[(&str, &str)],
    format: WireFormat,
) -> Result<ChannelOutcome, NotifyError> {
    let payload =
        serde_json::to_string(body).map_err(|error| NotifyError::Validation(error.to_string()))?;
    match client.send_with_headers("POST", url, headers, Some(&payload)) {
        Ok(response) if (200..300).contains(&response.status) => {
            if known_business_failure(format, &response.body) {
                return Ok(ChannelOutcome::failed(
                    "provider_business_failure",
                    false,
                    Some("provider rejected notification".into()),
                ));
            }
            Ok(ChannelOutcome::ok(1))
        }
        Ok(response) => Ok(ChannelOutcome {
            success: false,
            receipt: ReceiptStatus::Failed,
            error_code: Some(format!("http_{}", response.status)),
            retryable: response.status >= 500 || response.status == 429,
            diagnostics: Some(format!("HTTP status {}", response.status)),
            attempts: 1,
        }),
        Err(_error) => Ok(ChannelOutcome {
            success: false,
            receipt: ReceiptStatus::Failed,
            error_code: Some("transport_error".into()),
            retryable: true,
            diagnostics: None,
            attempts: 1,
        }),
    }
}

fn known_business_failure(format: WireFormat, body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return matches!(
            format,
            WireFormat::WecomMarkdown
                | WireFormat::Wechat
                | WireFormat::DingtalkMarkdown
                | WireFormat::Serverchan
                | WireFormat::Telegram
                | WireFormat::Pushover
                | WireFormat::Pushplus
        );
    };
    let success = match format {
        WireFormat::WecomMarkdown
        | WireFormat::Wechat
        | WireFormat::DingtalkMarkdown
        | WireFormat::Serverchan => value
            .get("errcode")
            .or_else(|| value.get("errno"))
            .or_else(|| value.get("code"))
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|code| code == 0),
        WireFormat::Telegram => value
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .is_some_and(|ok| ok),
        WireFormat::Pushover => value
            .get("status")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|status| status == 1),
        WireFormat::Pushplus => value
            .get("code")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|code| code == 200),
        _ => true,
    };
    matches!(
        format,
        WireFormat::WecomMarkdown
            | WireFormat::Wechat
            | WireFormat::DingtalkMarkdown
            | WireFormat::Serverchan
            | WireFormat::Telegram
            | WireFormat::Pushover
            | WireFormat::Pushplus
    ) && !success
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
            WireFormat::WecomMarkdown | WireFormat::Wechat => serde_json::json!({
                "msgtype": "markdown",
                "markdown": { "content": format!("## {title}\n\n{content}") }
            }),
            WireFormat::DingtalkMarkdown => serde_json::json!({
                "msgtype": "markdown",
                "markdown": { "title": title, "text": format!("### {title}\n\n{content}") }
            }),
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
                    "text": format!("*{title}*\n\n{content}"),
                    "parse_mode": "Markdown",
                    "disable_web_page_preview": true
                });
                if let Some(topic) = &self.config.topic {
                    body["message_thread_id"] = serde_json::Value::String(topic.clone());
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

    fn headers(&self, message: &NotificationMessage) -> Vec<(String, String)> {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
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
        post_json(
            self.client.as_ref(),
            &url,
            &body,
            &header_pairs,
            self.format,
        )
    }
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
    use dsa_service_http::FixtureTransport;
    use std::collections::HashMap;
    use std::sync::Mutex;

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
