//! WebSocket transport behind [`crate::BotConnection`].
//!
//! When the `ws` feature is enabled (default) this uses `tokio-tungstenite`
//! with rustls and forwards text JSON frames; binary frames are surfaced as
//! JSON strings when UTF-8 and rejected otherwise so platform crates can add
//! their own binary codecs.

use async_trait::async_trait;
use serde_json::Value;

use crate::{BotConnection, BotError};

#[cfg(feature = "ws")]
pub struct WebSocketConnection {
    stream: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
}

#[cfg(feature = "ws")]
impl WebSocketConnection {
    pub async fn connect(url: &str) -> Result<Self, BotError> {
        let (stream, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|error| BotError::Transport(error.to_string()))?;
        Ok(Self { stream })
    }
}

#[cfg(feature = "ws")]
#[async_trait]
impl BotConnection for WebSocketConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        loop {
            match self.stream.next().await {
                Some(Ok(Message::Text(text))) => {
                    let text = text.to_string();
                    return match serde_json::from_str(&text) {
                        Ok(value) => Ok(Some(value)),
                        Err(_) => Ok(Some(Value::String(text))),
                    };
                }
                Some(Ok(Message::Binary(bytes))) => {
                    let text = String::from_utf8_lossy(&bytes);
                    return match serde_json::from_str(&text) {
                        Ok(value) => Ok(Some(value)),
                        Err(_) => Err(BotError::Unsupported(
                            "binary websocket frame is not UTF-8 JSON".into(),
                        )),
                    };
                }
                Some(Ok(Message::Ping(payload))) => {
                    let _ = self.stream.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Ok(None),
                Some(Err(error)) => return Err(BotError::Transport(error.to_string())),
            }
        }
    }

    async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message;

        let text = serde_json::to_string(payload)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        self.stream
            .send(Message::Text(text.into()))
            .await
            .map_err(|error| BotError::Transport(error.to_string()))
    }
}

#[cfg(not(feature = "ws"))]
pub struct WebSocketConnection;

#[cfg(not(feature = "ws"))]
impl WebSocketConnection {
    pub async fn connect(_url: &str) -> Result<Self, BotError> {
        Err(BotError::Unsupported(
            "websocket transport is not compiled in (enable the `ws` feature)".into(),
        ))
    }
}

#[cfg(not(feature = "ws"))]
#[async_trait]
impl BotConnection for WebSocketConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        Ok(None)
    }
}
