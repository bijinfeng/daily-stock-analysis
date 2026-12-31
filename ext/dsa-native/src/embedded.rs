//! Embedded DSA server for the desktop app.
//!
//! On native targets this starts the full `dsa-server` composition in-process
//! on a loopback ephemeral port, storing SQLite data under the app's data
//! directory. On wasm32 (the web build) it is a compile-time stub so the web
//! bundle never links the server.

use nsh_core::prelude::*;

/// In-process DSA server used by the desktop app.
#[module]
pub struct EmbeddedServer;

#[module]
impl EmbeddedServer {
    /// Start the embedded server for `data_dir` and return its base URL
    /// (for example `http://127.0.0.1:54321`). Idempotent: calling it again
    /// while running returns the existing URL. On web builds this rejects.
    pub async fn start(data_dir: String) -> Result<String, String> {
        platform::start(data_dir).await
    }

    /// Stop the embedded server if it is running (best effort).
    pub fn stop() {
        platform::stop();
    }

    /// Base URL of the running embedded server, or an empty string when stopped.
    pub fn running_url() -> String {
        platform::running_url()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use tokio::sync::oneshot;

    struct Running {
        url: String,
        shutdown: Option<oneshot::Sender<()>>,
    }

    static SERVER: OnceLock<Mutex<Option<Running>>> = OnceLock::new();

    fn slot() -> &'static Mutex<Option<Running>> {
        SERVER.get_or_init(|| Mutex::new(None))
    }

    pub async fn start(data_dir: String) -> Result<String, String> {
        let data_dir = data_dir.trim().to_owned();
        if data_dir.is_empty() {
            return Err("数据目录不能为空".to_owned());
        }
        if let Some(url) = existing_url() {
            return Ok(url);
        }

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|error| format!("绑定本地端口失败：{error}"))?;
        let port = listener
            .local_addr()
            .map_err(|error| format!("读取本地端口失败：{error}"))?
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let path = PathBuf::from(&data_dir);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        std::thread::Builder::new()
            .name("dsa-embedded-server".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("embedded dsa-server runtime failed: {error}");
                        return;
                    }
                };
                let result = runtime.block_on(dsa_server::serve_embedded_until(
                    listener,
                    &path,
                    async move {
                        let _ = shutdown_rx.await;
                    },
                ));
                if let Err(error) = result {
                    eprintln!("embedded dsa-server stopped with error: {error}");
                }
            })
            .map_err(|error| format!("启动内嵌服务端线程失败：{error}"))?;

        let mut guard = slot()
            .lock()
            .map_err(|_| "内嵌服务端状态锁不可用".to_owned())?;
        if let Some(existing) = guard.as_ref() {
            let _ = shutdown_tx.send(());
            return Ok(existing.url.clone());
        }
        *guard = Some(Running {
            url: url.clone(),
            shutdown: Some(shutdown_tx),
        });
        drop(guard);

        wait_until_healthy(port, Duration::from_secs(30)).map_err(|message| {
            stop();
            message
        })?;
        Ok(url)
    }

    pub fn stop() {
        let running = slot()
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(mut running) = running {
            if let Some(shutdown) = running.shutdown.take() {
                let _ = shutdown.send(());
            }
        }
    }

    pub fn running_url() -> String {
        existing_url().unwrap_or_default()
    }

    fn existing_url() -> Option<String> {
        slot()
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|running| running.url.clone()))
    }

    fn wait_until_healthy(port: u16, timeout: Duration) -> Result<(), String> {
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        let deadline = Instant::now() + timeout;
        let mut last_error = String::new();
        while Instant::now() < deadline {
            match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
                Ok(mut stream) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    if stream
                        .write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                        .is_ok()
                    {
                        let mut response = String::new();
                        if stream.read_to_string(&mut response).is_ok()
                            && response.starts_with("HTTP/1.1 200")
                        {
                            return Ok(());
                        }
                        last_error = response.lines().next().unwrap_or_default().to_owned();
                    }
                }
                Err(error) => last_error = error.to_string(),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!("内嵌服务端启动超时：{last_error}"))
    }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    pub async fn start(_data_dir: String) -> Result<String, String> {
        Err("当前平台不支持内嵌服务端".to_owned())
    }

    pub fn stop() {}

    pub fn running_url() -> String {
        String::new()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("dsa-embedded-{}-{nanos}", std::process::id()))
    }

    fn get_health(port: u16) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn embedded_server_starts_health_ok_and_is_idempotent() {
        let dir = temp_dir();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let url = runtime
            .block_on(EmbeddedServer::start(dir.to_string_lossy().into_owned()))
            .expect("embedded server should start");
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
        let health = get_health(port);
        assert!(health.starts_with("HTTP/1.1 200"), "{health}");
        assert!(health.contains("\"status\""), "{health}");
        assert!(dir.join("dsa.db").is_file(), "dsa.db should be created");
        assert_eq!(EmbeddedServer::running_url(), url);

        let again = runtime
            .block_on(EmbeddedServer::start(dir.to_string_lossy().into_owned()))
            .unwrap();
        assert_eq!(again, url);

        EmbeddedServer::stop();
        assert_eq!(EmbeddedServer::running_url(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
