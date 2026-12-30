//! Composition of the bot long-connection domain: `bot-core` plus one
//! compiled-in plugin per platform. Connection loops are spawned only for
//! enabled and configured platforms, from `main` after plugin startup.

use std::sync::Arc;

use async_trait::async_trait;
use bot_core::{BotBackend, BotCore, BotDispatcher, BotError};
pub use bot_core::BotRuntime;
use dsa_plugin_host::PluginHost;
use dsa_service_http::HttpClient;
use dsa_service_storage::Database;
use market_core::MarketRegistry;

/// Bridges `/quote`, `/analyze` and free-text chat to services reachable from
/// the server composition root.
pub struct ServerBotBackend {
    market: Option<Arc<MarketRegistry>>,
    analysis: Option<analysis_core::service::AnalysisService>,
    #[cfg(feature = "agent-core")]
    agent: Option<agent_core::AgentService>,
    platform_count: usize,
}

#[async_trait]
impl BotBackend for ServerBotBackend {
    fn status(&self) -> String {
        let mut parts = Vec::new();
        if let Some(market) = &self.market {
            parts.push(format!("market providers: {}", market.ids().len()));
        } else {
            parts.push("market: unavailable".into());
        }
        #[cfg(feature = "agent-core")]
        let agent_ready = self
            .agent
            .as_ref()
            .is_some_and(|agent| agent.resolve_model().is_ok());
        #[cfg(not(feature = "agent-core"))]
        let agent_ready = false;
        parts.push(format!(
            "agent: {}",
            if agent_ready { "ready" } else { "unavailable" }
        ));
        parts.push(format!("bot platforms: {}", self.platform_count));
        format!("DSA bot online | {}", parts.join(" | "))
    }

    fn chat_available(&self) -> bool {
        #[cfg(feature = "agent-core")]
        {
            return self
                .agent
                .as_ref()
                .is_some_and(|agent| agent.resolve_model().is_ok());
        }
        #[cfg(not(feature = "agent-core"))]
        {
            false
        }
    }

    async fn quote(&self, symbol: &str) -> Result<String, BotError> {
        let market = self
            .market
            .as_ref()
            .ok_or_else(|| BotError::Unavailable("market registry is not attached".into()))?;
        let quote = market
            .lookup_quote(symbol.trim())
            .await
            .map_err(|error| BotError::Unavailable(error.to_string()))?;
        Ok(format!(
            "{} ({}) 最新价 {:.2}，涨跌 {:+.2} ({:+.2}%)，来源 {}，时间 {}",
            quote.name,
            quote.symbol,
            quote.price,
            quote.change,
            quote.change_percent,
            quote.source,
            quote.as_of
        ))
    }

    async fn analyze(&self, symbol: &str) -> Result<String, BotError> {
        let analysis = self
            .analysis
            .as_ref()
            .ok_or_else(|| BotError::Unavailable("analysis service is not attached".into()))?;
        let symbol = symbol.trim();
        let report = analysis
            .detail(symbol)
            .map_err(|error| BotError::Unavailable(error.to_string()))?
            .ok_or_else(|| BotError::Unavailable(format!("未找到 {symbol} 的分析报告")))?;
        let name = report
            .meta
            .stock_name
            .clone()
            .unwrap_or_else(|| report.meta.stock_code.clone());
        let mut lines = vec![format!("{} ({}) 分析报告", name, report.meta.stock_code)];
        if let Some(created_at) = &report.meta.created_at {
            lines.push(format!("时间：{created_at}"));
        }
        if let Some(price) = report.meta.current_price {
            lines.push(format!("价格：{price:.2}"));
        }
        if let Some(trend) = &report.summary.trend_prediction {
            lines.push(format!("趋势：{trend}"));
        }
        if let Some(advice) = &report.summary.operation_advice {
            lines.push(format!("建议：{advice}"));
        }
        if let Some(summary) = &report.summary.analysis_summary {
            lines.push(format!("摘要：{summary}"));
        }
        Ok(lines.join("\n"))
    }

    #[cfg(feature = "agent-core")]
    async fn chat(&self, session_id: &str, text: &str) -> Result<String, BotError> {
        let Some(agent) = &self.agent else {
            return Err(BotError::Unavailable(
                "agent service is not attached".into(),
            ));
        };
        let outcome = agent
            .run(agent_core::StreamRequest::new(session_id, text))
            .await
            .map_err(|error| BotError::Unavailable(error.to_string()))?;
        Ok(outcome.content)
    }
}

/// Registers `bot-core` and every compiled-in platform plugin and returns the
/// runtime handle attached to `BuiltinRuntime`.
pub fn register_bot_plugins(
    host: &PluginHost,
    transport: Arc<dyn HttpClient>,
    database: Arc<Database>,
    market: Option<Arc<MarketRegistry>>,
    analysis: Option<analysis_core::service::AnalysisService>,
    #[cfg(feature = "agent-core")] agent: Option<agent_core::AgentService>,
) -> BotRuntime {
    let core = BotCore::new();
    let registry = core.registry.clone();
    if let Err(error) = host.register(Box::new(core)) {
        tracing::warn!(%error, "failed to register bot-core");
    }

    macro_rules! register_platform {
        ($feature:literal, $bot:path, $config:expr) => {
            #[cfg(feature = $feature)]
            {
                let bot = <$bot>::new($config, transport.clone());
                let shared: Arc<dyn bot_core::BotPlatform> = Arc::new(bot.clone());
                let manifest_id = shared.manifest_id().to_owned();
                let platform_id = shared.id().to_owned();
                registry.register(shared);
                let registry_for_host = registry.clone();
                host.on_enabled_change(move |changed, enabled| {
                    if changed == manifest_id {
                        registry_for_host.set_enabled(&platform_id, enabled);
                    }
                });
                if let Err(error) = host.register(Box::new(bot)) {
                    tracing::warn!(
                        %error,
                        "failed to register {} bot plugin",
                        stringify!($bot)
                    );
                }
            }
        };
    }

    register_platform!(
        "bot-feishu-stream",
        bot_feishu_stream::FeishuStreamBot,
        bot_feishu_stream::FeishuStreamConfig::from_env()
    );
    register_platform!(
        "bot-dingtalk",
        bot_dingtalk::DingtalkBot,
        bot_dingtalk::DingtalkBotConfig::from_env()
    );
    register_platform!(
        "bot-wecom-aibot",
        bot_wecom_aibot::WecomAibotBot,
        bot_wecom_aibot::WecomAibotConfig::from_env()
    );
    register_platform!(
        "bot-discord",
        bot_discord::DiscordBot,
        bot_discord::DiscordBotConfig::from_env()
    );

    let platform_count = registry.descriptors().len();
    let backend = Arc::new(ServerBotBackend {
        market,
        analysis,
        #[cfg(feature = "agent-core")]
        agent,
        platform_count,
    });
    let dispatcher = Arc::new(BotDispatcher::new(database, backend));
    BotRuntime::new(registry, dispatcher)
}
