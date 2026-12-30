//! Composition of the notification domain: one compiled-in plugin per channel.
//!
//! Channel endpoints and secrets come from the same environment variables the
//! original Python application used, so operators can migrate their `.env`
//! without renaming anything.

use std::sync::Arc;

use dsa_plugin_host::PluginHost;
use dsa_service_http::HttpClient;
use notify_core::channels::HttpChannelConfig;
use notify_core::service::NotifyService;
use notify_core::{NotificationChannel, NotifyCore};

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn first_env(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| env(name))
}

fn comma_list(name: &str) -> Vec<String> {
    env(name)
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Mirrors `resolve_gotify_message_endpoint`: the base URL becomes `/message`.
fn gotify_endpoint(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.to_ascii_lowercase().ends_with("/message") {
        return String::new();
    }
    format!("{trimmed}/message")
}

/// Mirrors `resolve_ntfy_endpoint`: `https://ntfy.sh/topic` splits into the
/// server root (POST target) and the topic name carried in the JSON body.
fn ntfy_endpoint(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim().trim_end_matches('/');
    let Some((server, topic)) = trimmed.rsplit_once('/') else {
        return (String::new(), None);
    };
    if !(server.starts_with("http://") || server.starts_with("https://")) || topic.is_empty() {
        return (String::new(), None);
    }
    (server.to_owned(), Some(topic.to_owned()))
}

/// Mirrors `build_serverchan_url`: SendKey prefix selects the regional endpoint.
fn serverchan_endpoint(sendkey: &str) -> String {
    let key = sendkey.trim();
    if key.starts_with("scx-") {
        let mut parts = key.splitn(3, '-');
        let _ = parts.next();
        if let (Some(uid), Some(_)) = (parts.next(), parts.next()) {
            return format!("https://{uid}.max.ft07.com/{key}.send");
        }
    }
    if let Some(rest) = key.strip_prefix("sctp") {
        let uid: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !uid.is_empty() {
            return format!("https://{uid}.push.ft07.com/send/{key}.send");
        }
    }
    format!("https://sctapi.ftqq.com/{key}.send")
}

fn register_channel(
    host: &PluginHost,
    registry: &notify_core::ChannelRegistry,
    channel: impl NotificationChannel + dsa_plugin_api::Plugin + Clone + 'static,
) {
    let id = channel.id().to_owned();
    registry.register(Arc::new(channel.clone()));
    // Keep the registry in sync when the host toggles `notify.<channel>`.
    let host_id = format!("notify.{id}");
    let registry_for_host = registry.clone();
    host.on_enabled_change(move |changed, enabled| {
        if changed == host_id {
            registry_for_host.set_enabled(&id, enabled);
        }
    });
    if let Err(error) = host.register(Box::new(channel)) {
        tracing::warn!(%error, "failed to register notification channel plugin");
    }
}

/// Registers `notify-core` plus the 16 compiled-in channel plugins and returns
/// the delivery service attached to `ApiState`.
pub fn register_notify_plugins(host: &PluginHost, transport: Arc<dyn HttpClient>) -> NotifyService {
    let core = NotifyCore::new();
    let registry = core.registry.clone();
    if let Err(error) = host.register(Box::new(core)) {
        tracing::warn!(%error, "failed to register notify-core");
    }

    #[cfg(feature = "notify-wecom")]
    {
        let config = HttpChannelConfig::new(
            first_env(&["WECOM_WEBHOOK_URL", "WECHAT_WEBHOOK_URL"]).unwrap_or_default(),
        );
        register_channel(
            host,
            &registry,
            notify_wecom::WecomChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-wecom-aibot")]
    {
        let mut config = HttpChannelConfig::new(env("WECOM_AIBOT_WEBHOOK_URL").unwrap_or_default());
        if let Some(secret) = env("WECOM_AIBOT_SECRET") {
            config = config.with_secret(secret);
        }
        if let Some(bot_id) = env("WECOM_AIBOT_BOT_ID") {
            config = config.with_token(bot_id);
        }
        register_channel(
            host,
            &registry,
            notify_wecom_aibot::WecomAibotChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-wechat")]
    {
        let config = HttpChannelConfig::new(env("WECHAT_WEBHOOK_URL").unwrap_or_default());
        register_channel(
            host,
            &registry,
            notify_wechat::WechatChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-feishu")]
    {
        let mut config = HttpChannelConfig::new(env("FEISHU_WEBHOOK_URL").unwrap_or_default());
        if let Some(secret) = env("FEISHU_WEBHOOK_SECRET") {
            config = config.with_secret(secret);
        }
        register_channel(
            host,
            &registry,
            notify_feishu::FeishuChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-dingtalk")]
    {
        let mut config = HttpChannelConfig::new(env("DINGTALK_WEBHOOK_URL").unwrap_or_default());
        if let Some(secret) = env("DINGTALK_SECRET") {
            config = config.with_secret(secret);
        }
        register_channel(
            host,
            &registry,
            notify_dingtalk::DingtalkChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-telegram")]
    {
        let token = env("TELEGRAM_BOT_TOKEN").unwrap_or_default();
        let url = if token.is_empty() {
            String::new()
        } else {
            format!("https://api.telegram.org/bot{token}/sendMessage")
        };
        let mut config = HttpChannelConfig::new(url).with_token(token);
        if let Some(chat_id) = env("TELEGRAM_CHAT_ID") {
            config = config.with_chat_id(chat_id);
        }
        if let Some(thread) = env("TELEGRAM_MESSAGE_THREAD_ID") {
            config = config.with_topic(thread);
        }
        register_channel(
            host,
            &registry,
            notify_telegram::TelegramChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-discord")]
    {
        let config = HttpChannelConfig::new(env("DISCORD_WEBHOOK_URL").unwrap_or_default());
        register_channel(
            host,
            &registry,
            notify_discord::DiscordChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-slack")]
    {
        let config = HttpChannelConfig::new(env("SLACK_WEBHOOK_URL").unwrap_or_default());
        register_channel(
            host,
            &registry,
            notify_slack::SlackChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-custom-webhook")]
    {
        let urls = comma_list("CUSTOM_WEBHOOK_URLS");
        let mut config = HttpChannelConfig::new(urls.first().cloned().unwrap_or_default());
        if let Some(token) = env("CUSTOM_WEBHOOK_BEARER_TOKEN") {
            config = config.with_token(token);
        }
        register_channel(
            host,
            &registry,
            notify_custom_webhook::CustomWebhookChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-astrbot")]
    {
        let mut config = HttpChannelConfig::new(env("ASTRBOT_URL").unwrap_or_default());
        if let Some(token) = env("ASTRBOT_TOKEN") {
            config = config.with_secret(token);
        }
        register_channel(
            host,
            &registry,
            notify_astrbot::AstrbotChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-gotify")]
    {
        let mut config = HttpChannelConfig::new(gotify_endpoint(
            &env("GOTIFY_URL").unwrap_or_default(),
        ));
        if let Some(token) = env("GOTIFY_TOKEN") {
            config = config.with_token(token);
        }
        register_channel(
            host,
            &registry,
            notify_gotify::GotifyChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-ntfy")]
    {
        let (server, topic) = ntfy_endpoint(&env("NTFY_URL").unwrap_or_default());
        let mut config = HttpChannelConfig::new(server);
        if let Some(topic) = topic {
            config = config.with_topic(topic);
        }
        if let Some(token) = env("NTFY_TOKEN") {
            config = config.with_token(token);
        }
        register_channel(
            host,
            &registry,
            notify_ntfy::NtfyChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-pushover")]
    {
        let mut config = HttpChannelConfig::new("https://api.pushover.net/1/messages.json");
        if let Some(token) = env("PUSHOVER_API_TOKEN") {
            config = config.with_token(token);
        }
        if let Some(user) = env("PUSHOVER_USER_KEY") {
            config = config.with_chat_id(user);
        }
        register_channel(
            host,
            &registry,
            notify_pushover::PushoverChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-pushplus")]
    {
        let mut config = HttpChannelConfig::new("https://www.pushplus.plus/send");
        if let Some(token) = env("PUSHPLUS_TOKEN") {
            config = config.with_token(token);
        }
        if let Some(topic) = env("PUSHPLUS_TOPIC") {
            config = config.with_topic(topic);
        }
        register_channel(
            host,
            &registry,
            notify_pushplus::PushplusChannel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-serverchan3")]
    {
        let key = env("SERVERCHAN3_SENDKEY").unwrap_or_default();
        let config = HttpChannelConfig::new(serverchan_endpoint(&key)).with_token(key);
        register_channel(
            host,
            &registry,
            notify_serverchan3::Serverchan3Channel::new(transport.clone(), config),
        );
    }

    #[cfg(feature = "notify-email")]
    {
        // Email delivery needs an SMTP client; until the SMTP transport plugin
        // lands this channel only reports its configuration state.
        let mut config = HttpChannelConfig::new(env("EMAIL_HTTP_BRIDGE_URL").unwrap_or_default());
        config.from = env("EMAIL_SENDER");
        config.to = comma_list("EMAIL_RECEIVERS").into_iter().next();
        register_channel(
            host,
            &registry,
            notify_email::EmailChannel::new(transport.clone(), config),
        );
    }

    core_service(&registry)
}

fn core_service(registry: &notify_core::ChannelRegistry) -> NotifyService {
    NotifyService::new(registry.clone())
}
