//! WebSocket transport behind [`crate::BotConnection`].
//!
//! JSON semantics remain the default. Binary protocol adapters can opt in to
//! [`WebSocketConnection::next_frame`] and [`WebSocketConnection::send_frame`]
//! without lossy byte conversion. RFC6455 Ping/Pong handling is shared.

use async_trait::async_trait;
use serde_json::Value;

use crate::{BotConnection, BotError};

/// Application frames only; RFC6455 control frames are handled by the transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebSocketFrame {
    Text(String),
    Binary(Vec<u8>),
}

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

    /// Opt-in byte-preserving receive for platform-specific binary codecs.
    pub async fn next_frame(&mut self) -> Result<Option<WebSocketFrame>, BotError> {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match self.stream.next().await {
                Some(Ok(Message::Text(text))) => {
                    return Ok(Some(WebSocketFrame::Text(text.to_string())));
                }
                Some(Ok(Message::Binary(bytes))) => {
                    return Ok(Some(WebSocketFrame::Binary(bytes.to_vec())));
                }
                Some(Ok(Message::Ping(payload))) => {
                    // Preserve the existing WebSocket heartbeat, independently
                    // of any platform-level (e.g. Feishu protobuf) heartbeat.
                    let _ = self.stream.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Ok(None),
                Some(Err(error)) => return Err(BotError::Transport(error.to_string())),
            }
        }
    }

    pub async fn send_frame(&mut self, payload: WebSocketFrame) -> Result<(), BotError> {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message;
        let message = match payload {
            WebSocketFrame::Text(text) => Message::Text(text.into()),
            WebSocketFrame::Binary(bytes) => Message::Binary(bytes.into()),
        };
        self.stream
            .send(message)
            .await
            .map_err(|error| BotError::Transport(error.to_string()))
    }
}

#[cfg(feature = "ws")]
#[async_trait]
impl BotConnection for WebSocketConnection {
    async fn next_event(&mut self) -> Result<Option<Value>, BotError> {
        match self.next_frame().await? {
            Some(WebSocketFrame::Text(text)) => Ok(Some(
                serde_json::from_str(&text).unwrap_or(Value::String(text)),
            )),
            Some(WebSocketFrame::Binary(bytes)) => {
                // Keep the pre-existing JSON-only contract for other platforms.
                serde_json::from_str(&String::from_utf8_lossy(&bytes))
                    .map(Some)
                    .map_err(|_| {
                        BotError::Unsupported("binary websocket frame is not UTF-8 JSON".into())
                    })
            }
            None => Ok(None),
        }
    }

    async fn send_event(&mut self, payload: &Value) -> Result<(), BotError> {
        let text = serde_json::to_string(payload)
            .map_err(|error| BotError::InvalidEvent(error.to_string()))?;
        self.send_frame(WebSocketFrame::Text(text)).await
    }
}

#[cfg(all(test, feature = "ws"))]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    #[tokio::test]
    async fn default_json_contract_is_unchanged() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            for m in [
                Message::Text("{\"n\":1}".into()),
                Message::Text("plain".into()),
                Message::Binary(b"{\"n\":2}".to_vec().into()),
                Message::Binary(vec![255, 0].into()),
            ] {
                ws.send(m).await.unwrap();
            }
            ws.close(None).await.unwrap();
        });
        let mut client = WebSocketConnection::connect(&url).await.unwrap();
        assert_eq!(
            client.next_event().await.unwrap(),
            Some(serde_json::json!({"n":1}))
        );
        assert_eq!(
            client.next_event().await.unwrap(),
            Some(Value::String("plain".into()))
        );
        assert_eq!(
            client.next_event().await.unwrap(),
            Some(serde_json::json!({"n":2}))
        );
        assert!(matches!(
            client.next_event().await,
            Err(BotError::Unsupported(_))
        ));
        server.await.unwrap();
    }
    #[tokio::test]
    async fn raw_binary_roundtrip_preserves_bytes_and_websocket_ping_pong() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            ws.send(Message::Ping(vec![9].into())).await.unwrap();
            ws.send(Message::Binary(vec![255, 0, 128].into()))
                .await
                .unwrap();
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::Pong(vec![9].into())
            );
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::Binary(vec![255, 0, 128].into())
            );
            ws.close(None).await.unwrap();
        });
        let mut client = WebSocketConnection::connect(&url).await.unwrap();
        let frame = client.next_frame().await.unwrap().unwrap();
        assert_eq!(frame, WebSocketFrame::Binary(vec![255, 0, 128]));
        client.send_frame(frame).await.unwrap();
        assert_eq!(client.next_frame().await.unwrap(), None);
        server.await.unwrap();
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
    pub async fn next_frame(&mut self) -> Result<Option<WebSocketFrame>, BotError> {
        Err(BotError::Unsupported(
            "websocket transport is not compiled in".into(),
        ))
    }
    pub async fn send_frame(&mut self, _payload: WebSocketFrame) -> Result<(), BotError> {
        Err(BotError::Unsupported(
            "websocket transport is not compiled in".into(),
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
