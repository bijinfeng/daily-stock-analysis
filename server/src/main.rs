use std::sync::{Arc, RwLock};

use dsa_plugin_host::PluginHost;
use dsa_server::{build_router_full, default_ui_registry, register_builtin_plugins};
use dsa_service_api::AuthState;
use dsa_service_security::SessionCodec;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();

    let host = Arc::new(PluginHost::new());
    let feature_set = if cfg!(feature = "full") {
        "full"
    } else if cfg!(feature = "standard") {
        "standard"
    } else {
        "lite"
    };
    let mut builtin = register_builtin_plugins(&host, feature_set)?;
    host.init().await?;
    host.start().await?;
    builtin.bot.start();

    let ui = Arc::new(RwLock::new(default_ui_registry()));
    let state = AuthState {
        enabled: std::env::var("DSA_ADMIN_AUTH_ENABLED")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false),
        credential: None,
        sessions: SessionCodec::random_secret(),
        rate_limit: Default::default(),
    };
    let app = build_router_full(
        host.clone(),
        ui,
        state,
        Some(builtin.market_registry.clone()),
        builtin.backtest.clone(),
        builtin.alerts.clone(),
        builtin.portfolio.clone(),
        builtin.analysis.clone(),
        builtin.decision_signals.clone(),
        builtin.notify.clone(),
        builtin.screening.clone(),
        Some(builtin.llm.clone()),
        builtin.usage.clone(),
        Some(builtin.search.clone()),
    );
    let addr = std::env::var("DSA_LISTEN_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8000".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("dsa-server listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    builtin.bot.shutdown().await;
    let stopped = host.stop_all().await?;
    tracing::info!("stopped {} plugins in reverse order", stopped.len());
    Ok(())
}

