//! Notification API adapter over `notify-core`.
//!
//! Exposes channel discovery and a test-send endpoint. Sending through a
//! real channel happens only when the channel plugin is configured; tests
//! inject a `FixtureTransport` through `ApiState`.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use dsa_service_api::{ApiError, ApiState};
use notify_core::service::{NotifyService, RetryPolicy, SendOptions};
use notify_core::{NotificationMessage, NotifyCore};
use serde::Deserialize;
use serde_json::{Value, json};

fn service(state: &ApiState) -> Result<NotifyService, ApiError> {
    let registered = state
        .host
        .report()
        .statuses
        .iter()
        .any(|status| status.id == "notify-core");
    if !registered || !state.host.is_enabled("notify-core") {
        return Err(ApiError::service_unavailable(
            "notify-core plugin is disabled or not registered",
        ));
    }
    state
        .extension::<NotifyService>()
        .map(|service| (*service).clone())
        .ok_or_else(|| ApiError::service_unavailable("notification service is not attached"))
}

async fn list_channels(State(state): State<Arc<ApiState>>) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    let channels: Vec<Value> = service
        .available_channels()
        .into_iter()
        .map(|id| {
            let channel = service.channel(&id);
            json!({
                "id": id,
                "display_name": channel.as_ref().map(|c| c.display_name().to_owned()),
                "configured": channel.as_ref().map(|c| c.is_configured()).unwrap_or(false),
            })
        })
        .collect();
    Ok(Json(json!({ "channels": channels })))
}

#[derive(Debug, Deserialize)]
struct TestChannelRequest {
    channel: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    max_attempts: Option<u32>,
    #[serde(default)]
    backoff_seconds: Option<u64>,
}

async fn test_channel(
    State(state): State<Arc<ApiState>>,
    Json(request): Json<TestChannelRequest>,
) -> Result<Json<Value>, ApiError> {
    let service = service(&state)?;
    if service.channel(&request.channel).is_none() {
        return Err(ApiError::not_found_code(
            "channel_not_found",
            format!("notification channel not found: {}", request.channel),
        ));
    }
    let message = NotificationMessage::new(
        request.title.unwrap_or_else(|| "通知测试".into()),
        request.content.unwrap_or_else(|| "这是一条来自 Daily Stock Analysis 的测试通知。".into()),
    );
    let options = SendOptions {
        channels: vec![request.channel.clone()],
        retry: RetryPolicy {
            max_attempts: request.max_attempts.unwrap_or(1),
            backoff_seconds: request.backoff_seconds.unwrap_or(0),
        },
        ..Default::default()
    };
    let result = service.dispatch(&message, &options, Utc::now().naive_utc()).await;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

pub fn routes() -> Router<Arc<ApiState>> {
    Router::new()
        .route("/api/v1/notify/channels", get(list_channels))
        .route("/api/v1/notify/test", post(test_channel))
}

#[allow(dead_code)]
fn _attach_marker(_: &NotifyCore) {}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use dsa_plugin_host::PluginHost;
    use dsa_service_api::{AuthState, DesktopProof};
    use dsa_service_http::{FixtureResponse, FixtureTransport};
    use dsa_service_storage::Database;
    use dsa_ui_api::UiRegistry;
    use http_body_util::BodyExt;
    use std::collections::HashMap;
    use std::sync::RwLock;
    use tower::ServiceExt;

    fn state(with_notify: bool) -> Arc<ApiState> {
        let host = Arc::new(PluginHost::new());
        let core = NotifyCore::new();
        let transport = Arc::new(FixtureTransport::default());
        transport.add(
            "POST https://example.test/hook",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: "{\"errcode\":0}".into(),
            },
        );
        core.registry.register(Arc::new(notify_core::channels::HttpChannel::new(
            "wecom",
            "企业微信",
            notify_core::channels::WireFormat::WecomMarkdown,
            notify_core::channels::HttpChannelConfig::new("https://example.test/hook"),
            transport,
        )));
        let service = core.service();
        host.register(Box::new(core)).unwrap();
        if !with_notify {
            host.set_enabled("notify-core", false).unwrap();
        }
        let state = ApiState::new(
            host,
            Arc::new(RwLock::new(UiRegistry::default())),
            Arc::new(AuthState::disabled()),
            Arc::new(DesktopProof::disabled()),
        );
        state.extensions.insert(service);
        Arc::new(state)
    }

    async fn body_json(response: axum::response::Response) -> Value {
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
    }

    #[tokio::test]
    async fn lists_channels_and_sends_test_message() {
        let app = dsa_service_api::router_with(state(true), routes());
        let response = app
            .clone()
            .oneshot(Request::builder().uri("/api/v1/notify/channels").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["channels"][0]["id"], "wecom");
        assert_eq!(body["channels"][0]["configured"], true);

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/notify/test")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"channel":"wecom"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["delivered"], true);
    }

    #[tokio::test]
    async fn disabled_plugin_and_unknown_channel_fail_explicitly() {
        let disabled = dsa_service_api::router_with(state(false), routes());
        let response = disabled
            .oneshot(Request::builder().uri("/api/v1/notify/channels").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let enabled = dsa_service_api::router_with(state(true), routes());
        let response = enabled
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/notify/test")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"channel":"nope"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_json(response).await["error"], "channel_not_found");
    }
}
