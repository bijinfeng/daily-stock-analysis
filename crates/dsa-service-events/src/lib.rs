//! Versioned in-process event bus with lightweight topic filtering.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub topic: String,
    pub version: u16,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<Event>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(256)
    }
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity.max(1));
        Self { sender }
    }

    pub fn publish(&self, event: Event) {
        let _ = self.sender.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.sender.subscribe()
    }
}

pub fn topic_matches(pattern: &str, topic: &str) -> bool {
    if pattern == "*" || pattern == topic {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return topic.starts_with(prefix);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn publishes_versioned_events() {
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        bus.publish(Event {
            topic: "job.finished".into(),
            version: 1,
            payload: serde_json::json!({"id": "1"}),
        });
        let event = rx.recv().await.unwrap();
        assert_eq!(event.topic, "job.finished");
        assert_eq!(event.version, 1);
    }

    #[test]
    fn wildcard_matching() {
        assert!(topic_matches("market.*", "market.tick"));
        assert!(topic_matches("*", "anything"));
        assert!(!topic_matches("job.*", "market.tick"));
    }
}

