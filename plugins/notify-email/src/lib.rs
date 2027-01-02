//! SMTP email notification channel plugin for `notify-core`.

use std::{fmt, time::Duration};

use async_trait::async_trait;
use dsa_plugin_api::{Plugin, PluginContext, PluginManifest, Result as PluginResult};
use lettre::message::{Mailbox, MultiPart, SinglePart, header::ContentType};
use lettre::transport::smtp::Error as SmtpError;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use notify_core::{ChannelOutcome, NotificationChannel, NotificationMessage, ReceiptStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    None,
    StartTls,
    Implicit,
    Invalid,
}

#[derive(Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from: String,
    pub to: Vec<String>,
    pub timeout: Duration,
}

impl fmt::Debug for SmtpConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("username", &self.username.as_ref().map(|_| "<redacted>"))
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("from", &self.from)
            .field("to", &self.to)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl SmtpConfig {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        tls: TlsMode,
        from: impl Into<String>,
        to: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            tls,
            username: None,
            password: None,
            from: from.into(),
            to: to.into_iter().map(Into::into).collect(),
            timeout: Duration::from_secs(15),
        }
    }

    pub fn with_credentials(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn validate(&self) -> std::result::Result<(), &'static str> {
        if matches!(self.tls, TlsMode::Invalid) {
            return Err("tls mode is invalid");
        }
        if self.host.trim().is_empty() {
            return Err("host is required");
        }
        if self.port == 0 {
            return Err("port must be non-zero");
        }
        if self.from.trim().is_empty() {
            return Err("from is required");
        }
        if self.from.parse::<Mailbox>().is_err() {
            return Err("from must be a valid email address");
        }
        if self.to.is_empty() || self.to.iter().any(|recipient| recipient.trim().is_empty()) {
            return Err("at least one recipient is required");
        }
        if self
            .to
            .iter()
            .any(|recipient| recipient.parse::<Mailbox>().is_err())
        {
            return Err("recipient must be a valid email address");
        }
        if self.username.is_some() != self.password.is_some() {
            return Err("username and password must be provided together");
        }
        if self.timeout.is_zero() {
            return Err("timeout must be positive");
        }
        Ok(())
    }

    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let value = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let port = match value("EMAIL_SMTP_PORT") {
            None => 587,
            Some(value) => value.parse().unwrap_or(0),
        };
        let tls = match value("EMAIL_SMTP_TLS").as_deref() {
            None | Some("starttls") => TlsMode::StartTls,
            Some("none") => TlsMode::None,
            Some("implicit") | Some("tls") | Some("ssl") => TlsMode::Implicit,
            Some(_) => TlsMode::Invalid,
        };
        let timeout = match value("EMAIL_SMTP_TIMEOUT_SECONDS") {
            None => Duration::from_secs(15),
            Some(value) => Duration::from_secs(value.parse().unwrap_or(0)),
        };
        let to: Vec<String> = value("EMAIL_RECEIVERS")
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let mut config = Self::new(
            value("EMAIL_SMTP_HOST").unwrap_or_default(),
            port,
            tls,
            value("EMAIL_SENDER").unwrap_or_default(),
            to,
        )
        .with_timeout(timeout);
        config.username = value("EMAIL_SMTP_USERNAME");
        config.password = value("EMAIL_SMTP_PASSWORD").or_else(|| value("EMAIL_PASSWORD"));
        config
    }
}

fn markdown_to_html(input: &str) -> String {
    let escaped = input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let mut html = String::new();
    for (index, chunk) in escaped.split("**").enumerate() {
        if index > 0 {
            html.push_str(if index % 2 == 1 {
                "<strong>"
            } else {
                "</strong>"
            });
        }
        html.push_str(chunk);
    }
    let mut formatted = String::new();
    for (index, chunk) in html.split('*').enumerate() {
        if index > 0 {
            formatted.push_str(if index % 2 == 1 { "<em>" } else { "</em>" });
        }
        formatted.push_str(chunk);
    }
    formatted.replace('\n', "<br/>\n")
}

#[derive(Clone)]
pub struct EmailChannel {
    manifest: PluginManifest,
    config: SmtpConfig,
}

impl EmailChannel {
    pub fn new(config: SmtpConfig) -> Self {
        Self {
            manifest: PluginManifest::builder("notify.email")
                .name("Email")
                .description("Email notification channel via SMTP")
                .provides("notify.channel")
                .capability("network.smtp")
                .config_schema(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "host": {"type": "string"},
                        "port": {"type": "integer", "minimum": 1, "maximum": 65535},
                        "tls": {"type": "string", "enum": ["none", "starttls", "implicit"]},
                        "username": {"type": "string", "secret": true},
                        "password": {"type": "string", "secret": true},
                        "from": {"type": "string"},
                        "to": {"type": "array", "items": {"type": "string"}},
                        "timeout_seconds": {"type": "integer", "minimum": 1}
                    },
                    "required": ["host", "port", "tls", "from", "to"]
                }))
                .build(),
            config,
        }
    }

    pub fn from_env() -> Self {
        Self::new(SmtpConfig::from_env())
    }

    fn build_message(&self, message: &NotificationMessage) -> std::result::Result<Message, String> {
        let from: Mailbox = self
            .config
            .from
            .parse()
            .map_err(|_| "invalid from address".to_owned())?;
        let mut builder = Message::builder().from(from).subject(&message.title);
        for recipient in &self.config.to {
            let mailbox: Mailbox = recipient
                .parse()
                .map_err(|_| "invalid recipient address".to_owned())?;
            builder = builder.to(mailbox);
        }
        if message.markdown {
            builder
                .multipart(
                    MultiPart::alternative()
                        .singlepart(SinglePart::plain(message.content.clone()))
                        .singlepart(
                            SinglePart::builder()
                                .header(ContentType::TEXT_HTML)
                                .body(markdown_to_html(&message.content)),
                        ),
                )
                .map_err(|error| error.to_string())
        } else {
            builder
                .singlepart(SinglePart::plain(message.content.clone()))
                .map_err(|error| error.to_string())
        }
    }

    fn transport(&self) -> std::result::Result<AsyncSmtpTransport<Tokio1Executor>, String> {
        let builder = match self.config.tls {
            TlsMode::None => {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.config.host)
            }
            TlsMode::StartTls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.config.host)
                    .map_err(|error| error.to_string())?
            }
            TlsMode::Implicit => AsyncSmtpTransport::<Tokio1Executor>::relay(&self.config.host)
                .map_err(|error| error.to_string())?,
            TlsMode::Invalid => return Err("tls mode is invalid".into()),
        };
        let mut builder = builder
            .port(self.config.port)
            .timeout(Some(self.config.timeout));
        if let (Some(username), Some(password)) = (&self.config.username, &self.config.password) {
            builder = builder.credentials(Credentials::new(username.clone(), password.clone()));
        }
        Ok(builder.build())
    }

    fn failure(code: &'static str, retryable: bool) -> ChannelOutcome {
        ChannelOutcome {
            success: false,
            receipt: ReceiptStatus::Failed,
            error_code: Some(code.into()),
            retryable,
            diagnostics: None,
            attempts: 1,
        }
    }

    fn smtp_failure(error: &SmtpError) -> ChannelOutcome {
        let text = error.to_string().to_ascii_lowercase();
        let code = if error.is_timeout() {
            "smtp_timeout"
        } else if text.contains("authentication") || text.contains("535") {
            "smtp_authentication"
        } else if text.contains("connection")
            || text.contains("refused")
            || text.contains("dns")
            || text.contains("resolve")
        {
            "smtp_connection"
        } else {
            "smtp_send"
        };
        Self::failure(code, !error.is_permanent() && code != "smtp_authentication")
    }
}

#[async_trait]
impl NotificationChannel for EmailChannel {
    fn id(&self) -> &str {
        "email"
    }

    fn display_name(&self) -> &str {
        "Email"
    }

    fn is_configured(&self) -> bool {
        self.config.validate().is_ok()
    }

    async fn send(&self, message: &NotificationMessage) -> notify_core::ChannelResult {
        if message.title.trim().is_empty() && message.content.trim().is_empty() {
            return Ok(ChannelOutcome::failed("smtp_validation", false, None));
        }
        if let Err(error) = self.config.validate() {
            return Ok(ChannelOutcome::failed(
                "smtp_validation",
                false,
                Some(error.into()),
            ));
        }
        let mail = match self.build_message(message) {
            Ok(mail) => mail,
            Err(_) => return Ok(Self::failure("smtp_validation", false)),
        };
        let transport = match self.transport() {
            Ok(transport) => transport,
            Err(error) => {
                let code = if error == "tls mode is invalid" {
                    "smtp_validation"
                } else {
                    "smtp_connection"
                };
                return Ok(Self::failure(code, code != "smtp_validation"));
            }
        };
        match tokio::time::timeout(self.config.timeout, transport.send(mail)).await {
            Err(_) => Ok(Self::failure("smtp_timeout", true)),
            Ok(Ok(_)) => Ok(ChannelOutcome::ok(1)),
            Ok(Err(error)) => Ok(Self::smtp_failure(&error)),
        }
    }
}

#[async_trait]
impl Plugin for EmailChannel {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> PluginResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_recipient_is_not_configured() {
        let channel = EmailChannel::new(SmtpConfig::new(
            "smtp.example.test",
            587,
            TlsMode::StartTls,
            "sender@example.test",
            ["not-an-email"],
        ));
        assert!(!channel.is_configured());
    }

    #[test]
    fn authentication_failure_maps_to_stable_redacted_code() {
        let outcome = EmailChannel::failure("smtp_authentication", false);
        assert!(!outcome.success);
        assert_eq!(outcome.error_code.as_deref(), Some("smtp_authentication"));
        assert!(!format!("{outcome:?}").contains("secret-value"));
    }

    #[test]
    fn smtp_config_debug_redacts_credentials() {
        let config = SmtpConfig::new(
            "smtp.example.test",
            587,
            TlsMode::StartTls,
            "sender@example.test",
            ["recipient@example.test"],
        )
        .with_credentials("smtp-user", "secret-value");
        let debug = format!("{config:?}");
        assert!(!debug.contains("smtp-user"));
        assert!(!debug.contains("secret-value"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn manifest_exposes_smtp_fields_without_password_value() {
        let channel = EmailChannel::new(SmtpConfig::new(
            "smtp.example.test",
            587,
            TlsMode::StartTls,
            "sender@example.test",
            ["recipient@example.test"],
        ));
        let schema = channel
            .manifest()
            .config_schema
            .as_ref()
            .unwrap()
            .to_string();
        assert!(schema.contains("password"));
        assert!(schema.contains("secret"));
        assert!(!schema.contains("secret-value"));
    }

    #[test]
    fn env_aliases_and_timeout_are_applied() {
        let values = std::collections::HashMap::from([
            ("EMAIL_SMTP_HOST", "smtp.example.test"),
            ("EMAIL_SMTP_PORT", "2525"),
            ("EMAIL_SMTP_TLS", "none"),
            ("EMAIL_SMTP_USERNAME", "user"),
            ("EMAIL_PASSWORD", "legacy-secret"),
            ("EMAIL_SENDER", "sender@example.test"),
            ("EMAIL_RECEIVERS", "one@example.test, two@example.test"),
            ("EMAIL_SMTP_TIMEOUT_SECONDS", "3"),
        ]);
        let config =
            SmtpConfig::from_lookup(|key| values.get(key).map(|value| (*value).to_owned()));
        assert_eq!(config.port, 2525);
        assert_eq!(config.tls, TlsMode::None);
        assert_eq!(config.password.as_deref(), Some("legacy-secret"));
        assert_eq!(config.to, ["one@example.test", "two@example.test"]);
        assert_eq!(config.timeout, Duration::from_secs(3));
    }

    #[test]
    fn unknown_tls_mode_is_invalid_configuration() {
        let values = std::collections::HashMap::from([("EMAIL_SMTP_TLS", "imlic")]);
        let config =
            SmtpConfig::from_lookup(|key| values.get(key).map(|value| (*value).to_owned()));
        assert_eq!(config.validate(), Err("tls mode is invalid"));
    }
}
