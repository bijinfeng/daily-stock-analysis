//! Settings regressions use an in-memory database and a fixture-only transport.
use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use dsa_service_api::{ApiState, router_with};
use dsa_service_http::FixtureResponse;
use http_body_util::BodyExt;
use llm_core::{
    ChatMessage, ChatRequest, GenericProvider, LlmProtocol, LlmRegistry, ProviderConfig,
};
use serde_json::{Value, json};
use std::sync::Mutex;
use tower::ServiceExt;

struct Fixture(Mutex<Vec<(String, String)>>, Mutex<String>);
impl Default for Fixture {
    fn default() -> Self {
        Self(
            Mutex::new(Vec::new()),
            Mutex::new(r#"{"choices":[{"message":{"role":"assistant","content":"fixture reply"},"finish_reason":"stop"}]}"#.into()),
        )
    }
}
impl Fixture {
    fn set_body(&self, body: &str) {
        *self.1.lock().unwrap() = body.into();
    }
}
impl HttpClient for Fixture {
    fn send(&self, _: &str, _: &str, _: Option<&str>) -> Result<FixtureResponse, String> {
        panic!("explicit headers required")
    }
    fn send_with_headers(
        &self,
        _: &str,
        url: &str,
        _: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<FixtureResponse, String> {
        self.0
            .lock()
            .unwrap()
            .push((url.into(), body.unwrap_or("").into()));
        Ok(FixtureResponse { status: 200, headers: Default::default(), body: self.1.lock().unwrap().clone() })
    }
}
fn fixture_state() -> (Arc<ApiState>, LlmRegistry, Arc<Fixture>) {
    fixture_state_with(&[("test", LlmProtocol::OpenAi), ("alternate", LlmProtocol::OpenAi)])
}
fn fixture_state_with(providers: &[(&str, LlmProtocol)]) -> (Arc<ApiState>, LlmRegistry, Arc<Fixture>) {
    let fixture = Arc::new(Fixture::default());
    let host = Arc::new(PluginHost::new());
    let registry = LlmRegistry::default();
    for (id, protocol) in providers.iter().copied() {
        let id = id.to_owned();
        let provider = GenericProvider::new(
            ProviderConfig::new(id.clone(), id.clone(), protocol)
                .with_base_url("http://localhost")
                .with_models(["fixture-model"], "fixture-model"),
            fixture.clone(),
            None,
        );
        registry.register(Arc::new(provider.clone()));
        host.register(Box::new(provider)).unwrap();
        let routing = registry.clone();
        let plugin = format!("llm.{id}");
        host.on_enabled_change(move |changed, enabled| {
            if changed == plugin {
                routing.set_enabled(&id, enabled);
            }
        });
    }
    let state = ApiState::new(
        host,
        Arc::new(RwLock::new(default_ui_registry())),
        Arc::new(AuthState::disabled()),
        Arc::new(DesktopProof::disabled()),
    );
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    state.extensions.insert_arc(db);
    state
        .extensions
        .insert(llm::settings_builder(&registry, fixture.clone(), None));
    state.extensions.insert(registry.clone());
    (Arc::new(state), registry, fixture)
}
fn complete_items() -> Value {
    json!([
        {"key":"llm_provider","value":"test"},
        {"key":"llm_protocol","value":"openai"},
        {"key":"llm_model","value":"fixture-model"},
        {"key":"llm_base_url","value":"http://localhost"},
        {"key":"llm_api_key","value":"fixture-key"},
        {"key":"llm_api_keys","value":[]},
        {"key":"llm_extra_headers","value":{"X-Fixture":"fixture-header"}},
        {"key":"llm_enabled","value":true}
    ])
}
async fn call(state: Arc<ApiState>, method: &str, uri: &str, body: Value) -> Value {
    let response = router_with(state, dsa_service_system_api::routes())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let output: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(status, StatusCode::OK, "{output}");
    output
}
fn chat() -> ChatRequest {
    ChatRequest {
        messages: vec![ChatMessage::user("ping")],
        ..Default::default()
    }
}
async fn assert_disabled_draft(saved_gate: bool) {
    let (state, live, fixture) = fixture_state();
    let mut items = complete_items();
    if saved_gate {
        items
            .as_array_mut()
            .unwrap()
            .push(json!({"key":"plugin_enabled","value":{"llm.test":false}}));
    }
    call(
        state.clone(),
        "PUT",
        "/api/v1/system/config",
        json!({"reload_now":false,"items":items}),
    )
    .await;
    let draft = if saved_gate {
        json!({})
    } else {
        json!({"items":[{"key":"plugin_enabled","value":{"llm.test":false}}]})
    };
    let output = call(
        state.clone(),
        "POST",
        "/api/v1/system/config/generation-backends/smoke-test",
        draft,
    )
    .await;
    assert_eq!(output["success"], false, "{output}");
    assert_eq!(output["error_code"], "not_configured", "{output}");
    assert!(
        fixture.0.lock().unwrap().is_empty(),
        "disabled draft must not send"
    );
    assert!(
        state.host.is_enabled("llm.test"),
        "draft must not mutate host"
    );
    assert!(
        live.is_enabled("test"),
        "draft must not mutate live routing"
    );
}
#[tokio::test]
async fn correctness_disabled_draft_gate_sends_nothing() {
    assert_disabled_draft(false).await;
}
#[tokio::test]
async fn correctness_saved_disabled_gate_is_used_by_draft() {
    assert_disabled_draft(true).await;
}

#[tokio::test]
async fn correctness_rebuild_refreshes_all_consumed_evidence() {
    let (state, live, fixture) = fixture_state();
    let saved = call(
        state.clone(),
        "PUT",
        "/api/v1/system/config",
        json!({"reload_now":false,"items":complete_items()}),
    )
    .await;
    assert_eq!(saved["restart_required"], true);
    let output = call(
        state.clone(),
        "PUT",
        "/api/v1/system/config",
        json!({"items":[{"key":"llm_model","value":"new-model"}]}),
    )
    .await;
    assert_eq!(output["reloaded"], true, "{output}");
    live.chat(Some("test"), &chat()).unwrap();
    assert!(fixture.0.lock().unwrap()[0].1.contains("new-model"));
    let after = call(state, "GET", "/api/v1/system/config", Value::Null).await;
    for field in after["effective"]["fields"].as_array().unwrap() {
        assert_eq!(field["status"], "applied", "stale evidence: {field}");
    }
    assert_eq!(after["effective"]["restart_required"], false, "{after}");
}

#[tokio::test]
async fn correctness_provider_switch_revokes_old_settings_credentials() {
    let (state, live, fixture) = fixture_state();
    call(
        state.clone(),
        "PUT",
        "/api/v1/system/config",
        json!({"items":complete_items()}),
    )
    .await;
    live.chat(Some("test"), &chat()).unwrap();
    assert_eq!(fixture.0.lock().unwrap().len(), 1);
    call(state.clone(), "PUT", "/api/v1/system/config", json!({"items":[
        {"key":"llm_provider","value":"alternate"}, {"key":"llm_api_key","value":""},
        {"key":"llm_api_keys","value":[]}, {"key":"llm_extra_headers","value":{}}, {"key":"llm_enabled","value":false}
    ]})).await;
    assert!(
        live.chat(None, &chat()).is_err(),
        "old settings provider must not remain a fallback"
    );
    // A later host gate must not resurrect the removed credentials either.
    state.host.set_enabled("llm.test", false).unwrap();
    state.host.set_enabled("llm.test", true).unwrap();
    assert!(
        live.get("test").unwrap().chat(&chat()).is_err(),
        "old credentials must be discarded, not just gated"
    );
    assert_eq!(fixture.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn correctness_clearing_current_keys_revokes_runtime_credentials() {
    let (state, live, fixture) = fixture_state();
    call(
        state.clone(),
        "PUT",
        "/api/v1/system/config",
        json!({"items":complete_items()}),
    )
    .await;
    let output = call(
        state,
        "PUT",
        "/api/v1/system/config",
        json!({"items":[{"key":"llm_api_key","value":""},{"key":"llm_api_keys","value":[]}]}),
    )
    .await;
    assert_eq!(
        output["reloaded"], true,
        "cleared configuration must be consumed: {output}"
    );
    assert!(live.chat(None, &chat()).is_err());
    assert!(fixture.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn correctness_persisted_unsupported_options_do_not_poison_supported_reload() {
    for (key, value) in [
        ("llm_surface", json!("responses")),
        ("llm_timeout_seconds", json!(7)),
    ] {
        let (state, live, fixture) = fixture_state();
        let mut items = complete_items();
        items
            .as_array_mut()
            .unwrap()
            .push(json!({"key":key,"value":value}));
        call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            json!({"reload_now":false,"items":items}),
        )
        .await;
        let output = call(
            state.clone(),
            "PUT",
            "/api/v1/system/config",
            json!({"items":[{"key":"llm_model","value":"recovered-model"}]}),
        )
        .await;
        assert_eq!(output["reloaded"], true, "{output}");
        live.chat(None, &chat()).unwrap();
        assert!(fixture.0.lock().unwrap()[0].1.contains("recovered-model"));
        let after = call(state.clone(), "GET", "/api/v1/system/config", Value::Null).await;
        let fields = after["effective"]["fields"].as_array().unwrap();
        let unsupported = fields.iter().find(|f| f["key"] == key).unwrap();
        assert_eq!(unsupported["supported"], false);
        assert_eq!(unsupported["status"], "failed");
        for field in fields.iter().filter(|f| f["key"] != key) {
            assert_eq!(field["status"], "applied", "{field}");
        }
        let count = fixture.0.lock().unwrap().len();
        let smoke = call(
            state,
            "POST",
            "/api/v1/system/config/generation-backends/smoke-test",
            json!({"items":[{"key":key,"value":value}]}),
        )
        .await;
        assert_eq!(smoke["error_code"], "unsupported", "{smoke}");
        assert_eq!(smoke["supported"], false);
        assert_eq!(fixture.0.lock().unwrap().len(), count);
    }
}

#[tokio::test]
async fn correctness_generation_smoke_rejects_unrelated_json_for_anthropic_and_ollama() {
    for (provider, protocol) in [("anthropic-fixture", "anthropic"), ("ollama-fixture", "ollama")] {
        let protocol_enum = if protocol == "anthropic" { LlmProtocol::Anthropic } else { LlmProtocol::Ollama };
        let (state, _, fixture) = fixture_state_with(&[(provider, protocol_enum)]);
        fixture.set_body(r#"{"error":"unrelated JSON"}"#);
        let output = call(
            state,
            "POST",
            "/api/v1/system/config/generation-backends/smoke-test",
            json!({"items":[
                {"key":"llm_provider","value":provider},
                {"key":"llm_protocol","value":protocol},
                {"key":"llm_model","value":"fixture-model"},
                {"key":"llm_base_url","value":"http://localhost"},
                {"key":"llm_api_key","value":"fixture-key"},
                {"key":"llm_enabled","value":true}
            ]}),
        )
        .await;
        assert_eq!(output["success"], false, "{protocol}: {output}");
        assert_eq!(output["error_code"], "invalid_response", "{protocol}: {output}");
        assert_eq!(fixture.0.lock().unwrap().len(), 1, "{protocol}");
    }
}
