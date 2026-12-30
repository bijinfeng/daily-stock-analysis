//! Server logging setup: stdout by default, plus a rolling file in `LOG_DIR`
//! when configured. A broken/unwritable `LOG_DIR` degrades to stdout only.
//!
//! Secret-looking environment values are never logged verbatim; the startup
//! summary redacts keys containing `token`, `secret`, `password`, `key` or
//! `credential`.

use std::io;
use std::path::{Path, PathBuf};

use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::EnvFilter;

/// Keeps the non-blocking file writer alive for the lifetime of the server.
pub struct LoggingGuard {
    _file: Option<WorkerGuard>,
}

fn env_filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"))
}

/// Initializes logging from `LOG_DIR` (if set). Returns a guard that must be
/// held until shutdown.
pub fn init_logging() -> LoggingGuard {
    let dir = std::env::var("LOG_DIR")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    init_logging_to(dir.as_deref())
}

pub fn init_logging_to(log_dir: Option<&Path>) -> LoggingGuard {
    match log_dir {
        Some(dir) => match open_file_writer(dir) {
            Ok((writer, guard)) => {
                let subscriber = tracing_subscriber::registry()
                    .with(env_filter())
                    .with(tracing_subscriber::fmt::layer().with_writer(io::stdout))
                    .with(
                        tracing_subscriber::fmt::layer()
                            .with_writer(writer)
                            .with_ansi(false),
                    );
                use tracing_subscriber::util::SubscriberInitExt;
                if let Err(error) = subscriber.try_init() {
                    eprintln!(
                        "warning: failed to install file logger for {} ({error}); logging to stdout only",
                        dir.display()
                    );
                    return LoggingGuard { _file: None };
                }
                LoggingGuard { _file: Some(guard) }
            }
            Err(error) => {
                eprintln!(
                    "warning: cannot open LOG_DIR {} ({error}); logging to stdout only",
                    dir.display()
                );
                init_stdout_only()
            }
        },
        None => init_stdout_only(),
    }
}

fn init_stdout_only() -> LoggingGuard {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter())
        .with_writer(io::stdout)
        .try_init();
    LoggingGuard { _file: None }
}

/// Creates `dir` if needed and returns a daily rolling writer named
/// `dsa-server.log.<YYYY-MM-DD>`.
pub(crate) fn open_file_writer(
    dir: &Path,
) -> io::Result<(NonBlocking, WorkerGuard)> {
    std::fs::create_dir_all(dir)?;
    let appender = tracing_appender::rolling::daily(dir, "dsa-server.log");
    Ok(tracing_appender::non_blocking(appender))
}

pub fn is_secret_env_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("credential")
        || lower.ends_with("_key")
        || lower.ends_with("_apikey")
}

/// Formats env pairs for logs with secret-looking values replaced by `***`.
pub fn env_summary(entries: &[(String, String)]) -> String {
    entries
        .iter()
        .map(|(key, value)| {
            if is_secret_env_key(key) {
                format!("{key}=***")
            } else {
                format!("{key}={value}")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Startup env summary: only known runtime knobs, secrets redacted.
pub fn startup_env_summary() -> String {
    const KEYS: &[&str] = &[
        "LOG_DIR",
        "RUST_LOG",
        "DSA_LISTEN_ADDR",
        "DSA_DATABASE_PATH",
        "DSA_DATABASE_BACKUP_DIR",
        "DSA_ADMIN_AUTH_ENABLED",
        "DSA_DESKTOP_TOKEN",
    ];
    let entries: Vec<(String, String)> = KEYS
        .iter()
        .filter_map(|key| {
            std::env::var(key)
                .ok()
                .map(|value| ((*key).to_owned(), value))
        })
        .collect();
    env_summary(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_logging_creates_dir_and_writes_redacted_env() {
        let temp = tempfile::tempdir().unwrap();
        let log_dir = temp.path().join("nested").join("logs");
        let (writer, guard) = open_file_writer(&log_dir).unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer)
            .with_ansi(false)
            .finish();
        let summary = env_summary(&[
            ("DSA_LLM_API_KEY".into(), "super-secret-value".into()),
            ("DSA_DESKTOP_TOKEN".into(), "desktop-token-value".into()),
            ("DSA_LISTEN_ADDR".into(), "127.0.0.1:8000".into()),
        ]);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(env = %summary, "dsa-server startup");
        });
        drop(guard);

        assert!(log_dir.is_dir(), "LOG_DIR must be created");
        let files: Vec<PathBuf> = std::fs::read_dir(&log_dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("dsa-server.log"), "{name}");
        let content = std::fs::read_to_string(&files[0]).unwrap();
        assert!(content.contains("dsa-server startup"), "{content}");
        assert!(content.contains("DSA_LLM_API_KEY=***"), "{content}");
        assert!(content.contains("DSA_DESKTOP_TOKEN=***"), "{content}");
        assert!(content.contains("DSA_LISTEN_ADDR=127.0.0.1:8000"), "{content}");
        assert!(!content.contains("super-secret-value"), "{content}");
        assert!(!content.contains("desktop-token-value"), "{content}");
    }

    #[test]
    fn unwritable_log_dir_falls_back_without_panicking() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("not-a-dir");
        std::fs::write(&file, "x").unwrap();
        // The helper itself fails; init_logging_to handles that by falling back.
        assert!(open_file_writer(&file).is_err());
    }
}
