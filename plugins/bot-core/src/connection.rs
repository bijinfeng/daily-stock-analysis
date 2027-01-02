//! Long-connection runner and runtime handle.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::{BotConnection, BotDispatcher, BotPlatform, BotRegistry};

/// Drives one open connection until it closes, errors, or shutdown is signalled.
pub async fn run_connection(
    platform: Arc<dyn BotPlatform>,
    mut connection: Box<dyn BotConnection>,
    dispatcher: Arc<BotDispatcher>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            event = connection.next_event() => {
                match event {
                    Ok(Some(event)) => match platform.parse_event(&event) {
                        Ok(Some(message)) => match dispatcher.dispatch(message).await {
                            Ok(Some(reply)) => {
                                if let Err(error) = platform.send_reply(&reply).await {
                                    tracing::warn!(
                                        platform = platform.id(),
                                        %error,
                                        "failed to send bot reply"
                                    );
                                }
                            }
                            Ok(None) => {}
                            Err(error) => tracing::warn!(
                                platform = platform.id(),
                                %error,
                                "failed to dispatch bot message"
                            ),
                        },
                        Ok(None) => {}
                        Err(error) => tracing::warn!(
                            platform = platform.id(),
                            %error,
                            "failed to parse bot event"
                        ),
                    },
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!(
                            platform = platform.id(),
                            %error,
                            "bot connection ended with error"
                        );
                        break;
                    }
                }
            }
        }
    }
}

/// Connects with exponential backoff and reconnects after stream closure.
pub async fn run_platform_loop(
    platform: Arc<dyn BotPlatform>,
    dispatcher: Arc<BotDispatcher>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        if *shutdown.borrow() {
            break;
        }
        match platform.connect().await {
            Ok(connection) => {
                backoff = Duration::from_secs(1);
                run_connection(
                    platform.clone(),
                    connection,
                    dispatcher.clone(),
                    shutdown.clone(),
                )
                .await;
                if *shutdown.borrow() {
                    break;
                }
            }
            Err(error) => {
                tracing::warn!(
                    platform = platform.id(),
                    %error,
                    "failed to connect bot platform"
                );
            }
        }
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// Runtime handle returned by the composition root. Connection loops are only
/// spawned for enabled, configured platforms and never block server startup.
pub struct BotRuntime {
    pub registry: BotRegistry,
    pub dispatcher: Arc<BotDispatcher>,
    shutdown: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl BotRuntime {
    pub fn new(registry: BotRegistry, dispatcher: Arc<BotDispatcher>) -> Self {
        let (shutdown, _) = watch::channel(false);
        Self {
            registry,
            dispatcher,
            shutdown,
            tasks: Vec::new(),
        }
    }

    /// Spawns one background task per active platform. Call from a Tokio
    /// runtime (e.g. `main`); a no-op when no platform is configured.
    pub fn start(&mut self) {
        for platform in self.registry.active_platforms() {
            let dispatcher = self.dispatcher.clone();
            let shutdown = self.shutdown.subscribe();
            let id = platform.id().to_owned();
            let handle = tokio::spawn(async move {
                run_platform_loop(platform, dispatcher, shutdown).await;
            });
            tracing::info!(platform = %id, "started bot long-connection loop");
            self.tasks.push(handle);
        }
    }

    pub fn active_count(&self) -> usize {
        self.registry.active_platforms().len()
    }

    pub fn task_count(&self) -> usize {
        self.tasks.len()
    }

    /// Signals every loop to stop and waits briefly for clean exits.
    pub async fn shutdown(&mut self) {
        let _ = self.shutdown.send(true);
        self.dispatcher.shutdown().await;
        for task in self.tasks.drain(..) {
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BotError, BotMessage, BotPlatformDescriptor, BotReply};
    use async_trait::async_trait;
    use dsa_service_storage::Database;
    use serde_json::{json, Value};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct ScriptedConnection {
        events: VecDeque<Value>,
        sent: Arc<Mutex<Vec<Value>>>,
    }

    #[async_trait]
    impl BotConnection for ScriptedConnection {
        async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
            Ok(self.events.pop_front())
        }

        async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
            self.sent.lock().unwrap().push(payload.clone());
            Ok(())
        }
    }

    struct EchoPlatform {
        sent: Arc<Mutex<Vec<Value>>>,
        events: Arc<Mutex<VecDeque<Value>>>,
    }

    #[async_trait]
    impl BotPlatform for EchoPlatform {
        fn id(&self) -> &str {
            "echo"
        }
        fn manifest_id(&self) -> &str {
            "bot.echo"
        }
        fn display_name(&self) -> &str {
            "Echo"
        }
        fn is_configured(&self) -> bool {
            true
        }
        async fn connect(&self) -> Result<Box<dyn BotConnection>, BotError> {
            Ok(Box::new(ScriptedConnection {
                events: std::mem::take(&mut *self.events.lock().unwrap()),
                sent: self.sent.clone(),
            }))
        }
        fn parse_event(&self, event: &Value) -> Result<Option<BotMessage>, BotError> {
            let text = event.get("text").and_then(Value::as_str).unwrap_or_default();
            Ok(Some(BotMessage::new("echo", "chat-1", text).with_message_id(
                event.get("id").and_then(Value::as_str).unwrap_or_default(),
            )))
        }
        async fn send_reply(&self, reply: &BotReply) -> Result<(), BotError> {
            self.sent.lock().unwrap().push(json!({"reply": reply.text}));
            Ok(())
        }
    }

    struct Backend;

    #[async_trait]
    impl crate::BotBackend for Backend {
        async fn quote(&self, symbol: &str) -> Result<String, BotError> {
            Ok(symbol.to_owned())
        }
        async fn analyze(&self, symbol: &str) -> Result<String, BotError> {
            Ok(symbol.to_owned())
        }
    }

    #[tokio::test]
    async fn runner_dispatches_events_and_sends_replies() {
        let db = Arc::new(Database::in_memory().unwrap());
        db.migrate().unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::new(Mutex::new(VecDeque::from([
            json!({"id": "m1", "text": "/status"}),
        ])));
        let platform: Arc<dyn BotPlatform> = Arc::new(EchoPlatform {
            sent: sent.clone(),
            events,
        });
        let dispatcher = Arc::new(BotDispatcher::new(db, Arc::new(Backend)));
        let connection = platform.connect().await.unwrap();
        let (_tx, rx) = watch::channel(false);
        run_connection(platform, connection, dispatcher, rx).await;
        let sent = sent.lock().unwrap();
        assert!(sent.iter().any(|item| item.get("reply").is_some()));
    }

    #[test]
    fn descriptor_reports_configuration_and_toggle() {
        let platform: Arc<dyn BotPlatform> = Arc::new(EchoPlatform {
            sent: Arc::new(Mutex::new(Vec::new())),
            events: Arc::new(Mutex::new(VecDeque::new())),
        });
        let descriptor = BotPlatformDescriptor {
            id: platform.id().into(),
            plugin_id: platform.manifest_id().into(),
            display_name: platform.display_name().into(),
            configured: platform.is_configured(),
            enabled: true,
        };
        assert!(descriptor.configured);
    }
}
