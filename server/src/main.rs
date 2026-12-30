use std::sync::{Arc, RwLock};

use dsa_plugin_host::PluginHost;
use dsa_server::{default_ui_registry, register_builtin_plugins};
use dsa_service_api::{AuthState, DesktopProof};
use dsa_service_security::SessionCodec;

const CLI_USAGE: &str = "Usage: dsa-server [--backup-db <dest> | --restore-db <src> | --help]\n\
  --backup-db <dest>   integrity-checked online backup of DSA_DATABASE_PATH to <dest>\n\
  --restore-db <src>   validate and restore <src> into DSA_DATABASE_PATH";

fn database_path() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    std::env::var("DSA_DATABASE_PATH")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "DSA_DATABASE_PATH is required for database backup/restore commands".into())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help" | "-h") => {
            println!("{CLI_USAGE}");
            return Ok(());
        }
        Some("--backup-db") => {
            let dest = args
                .get(1)
                .ok_or_else(|| format!("--backup-db requires <dest>\n{CLI_USAGE}"))?;
            let db_path = database_path()?;
            let written = dsa_server::backup_database_file(&db_path, std::path::Path::new(dest))?;
            println!("backup written to {}", written.display());
            return Ok(());
        }
        Some("--restore-db") => {
            let source = args
                .get(1)
                .ok_or_else(|| format!("--restore-db requires <src>\n{CLI_USAGE}"))?;
            let db_path = database_path()?;
            dsa_server::restore_database_file(&db_path, std::path::Path::new(source))?;
            println!(
                "restored {} from {}",
                db_path.display(),
                std::path::Path::new(source).display()
            );
            return Ok(());
        }
        Some(other) => {
            return Err(format!("unknown argument: {other}\n{CLI_USAGE}").into());
        }
        None => {}
    }

    let _logging = dsa_server::logging::init_logging();
    tracing::debug!(
        target: "dsa_server",
        env = %dsa_server::logging::startup_env_summary(),
        "startup environment"
    );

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
    let initial_credential = std::env::var("DSA_ADMIN_PASSWORD")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .and_then(|value| match dsa_service_security::create_credential(&value) {
            Ok(credential) => Some(credential),
            Err(error) => {
                tracing::warn!(%error, "ignoring invalid DSA_ADMIN_PASSWORD");
                None
            }
        });
    let state = AuthState {
        enabled: std::env::var("DSA_ADMIN_AUTH_ENABLED")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false),
        credential: initial_credential,
        sessions: SessionCodec::random_secret(),
        rate_limit: Default::default(),
    };
    let desktop = DesktopProof::new(std::env::var("DSA_DESKTOP_TOKEN").unwrap_or_default());
    let app = dsa_server::build_router_full_with_desktop(
        host.clone(),
        ui,
        state,
        desktop,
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

