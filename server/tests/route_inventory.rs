//! Contract gate: every API route in the frozen upstream baseline must be
//! mounted on the real Axum router.
//!
//! This is the authoritative route check. `xtask audit` only greps `.route(`
//! calls and cannot see routers that are merged or nested; here we build the
//! same router `main` builds, send one request per baseline `(METHOD, PATH)`
//! and inspect the response.
//!
//! How a missing route is recognised: `dsa-service-api` installs a fallback
//! that answers 404 with `{"error":"not_found","message":"API endpoint not
//! found"}`. Any other response (including 400/401/422/500/503, or a handler's
//! own 404 with a different message) proves the route is mounted. A 405 means
//! the path exists but the method does not, which still counts as missing.

use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use dsa_plugin_host::PluginHost;
use dsa_server::{
    BuiltinRuntime, build_router_full, default_ui_registry, register_builtin_plugins_with,
};
use dsa_service_api::AuthState;
use dsa_service_http::FixtureTransport;
use dsa_service_storage::Database;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

const BASELINE: &str = include_str!("../../docs/baseline/api-routes.json");

/// Routes that deliberately live in the Web static bundle rather than the
/// API server: `just verify` builds the bundle separately, so probing them
/// here would test the wrong binary. Every waiver needs a reason and a
/// matching entry in `docs/ACCEPTANCE_WORKFLOW.md`.
const WEB_ONLY: &[(&str, &str, &str)] = &[
    ("GET", "/", "SPA index served by the Web bundle"),
    (
        "GET",
        "/assets/{asset_path:path}",
        "SPA static assets served by the Web bundle",
    ),
    (
        "HEAD",
        "/assets/{asset_path:path}",
        "SPA static assets served by the Web bundle",
    ),
    (
        "GET",
        "/{full_path:path}",
        "SPA history fallback served by the Web bundle",
    ),
];

#[derive(Debug)]
struct RouteRow {
    method: String,
    path: String,
}

fn baseline_routes() -> Vec<RouteRow> {
    let doc: Value = serde_json::from_str(BASELINE).expect("api-routes.json is valid JSON");
    doc["api_routes"]
        .as_array()
        .expect("api_routes array")
        .iter()
        .map(|row| RouteRow {
            method: row["method"].as_str().expect("method").to_owned(),
            path: row["path"].as_str().expect("path").to_owned(),
        })
        .collect()
}

fn waived(method: &str, path: &str) -> Option<&'static str> {
    WEB_ONLY
        .iter()
        .find(|(m, p, _)| *m == method && *p == path)
        .map(|(_, _, reason)| *reason)
}

/// Concrete URL for a FastAPI-style path template. `:path` converters get a
/// multi-segment value so the whole matched path is exercised.
fn concrete_url(template: &str) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let param = &rest[open + 1..open + close];
        let value = sample_value(param);
        out.push_str(&value);
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

fn sample_value(param: &str) -> String {
    if let Some(name) = param.strip_suffix(":path") {
        return match name {
            "asset_path" => "sample.js".to_owned(),
            "topic" => "ai/chips".to_owned(),
            _ => "sample/path".to_owned(),
        };
    }
    match param {
        "stock_code" | "code" | "symbol" => "600519".to_owned(),
        "trade_date" => "2026-01-05".to_owned(),
        "record_id" | "run_id" | "task_id" | "signal_id" | "rule_id" | "session_id"
        | "source_id" | "template_id" | "trade_id" | "entry_id" | "account_id" | "action_id" => {
            "1".to_owned()
        }
        _ => "sample".to_owned(),
    }
}

fn runtime(host: &PluginHost) -> BuiltinRuntime {
    let db = Arc::new(Database::in_memory().expect("in-memory database"));
    db.migrate().expect("migrations apply cleanly");
    register_builtin_plugins_with(host, "test", Arc::new(FixtureTransport::default()), db)
}

fn router(runtime: &BuiltinRuntime, host: Arc<PluginHost>) -> axum::Router {
    let ui = Arc::new(RwLock::new(default_ui_registry()));
    build_router_full(
        host,
        ui,
        AuthState::disabled(),
        Some(runtime.market_registry.clone()),
        runtime.backtest.clone(),
        runtime.alerts.clone(),
        runtime.portfolio.clone(),
        runtime.analysis.clone(),
        runtime.decision_signals.clone(),
        runtime.notify.clone(),
        runtime.screening.clone(),
        Some(runtime.llm.clone()),
        runtime.usage.clone(),
        Some(runtime.search.clone()),
    )
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).expect("valid HTTP method")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_upstream_route_is_mounted() {
    let host = Arc::new(PluginHost::new());
    let runtime = runtime(&host);
    let app = router(&runtime, host);

    let routes = baseline_routes();
    assert!(!routes.is_empty(), "baseline must not be empty");

    let mut missing: Vec<String> = Vec::new();
    let mut waived_count = 0usize;

    for route in &routes {
        if let Some(_reason) = waived(&route.method, &route.path) {
            waived_count += 1;
            continue;
        }
        let url = concrete_url(&route.path);
        assert!(
            url.starts_with('/'),
            "probe URL for {} must be absolute",
            route.path
        );
        let request = Request::builder()
            .method(method(&route.method))
            .uri(&url)
            .header("content-type", "application/json")
            .body(Body::empty())
            .expect("request builds");

        let response = match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            app.clone().oneshot(request),
        )
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => panic!("router failed to answer {url}: {error}"),
            // A handler that streams without producing a head still proves
            // the route exists; it is not the fallback.
            Err(_elapsed) => continue,
        };

        let status = response.status();
        let fallback = if status == StatusCode::NOT_FOUND {
            let bytes = response
                .into_body()
                .collect()
                .await
                .expect("404 body")
                .to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            body["error"].as_str() == Some("not_found")
                && body["message"].as_str() == Some("API endpoint not found")
        } else {
            false
        };

        if fallback || status == StatusCode::METHOD_NOT_ALLOWED {
            missing.push(format!(
                "{} {} -> {}",
                route.method,
                route.path,
                if fallback {
                    "fallback 404"
                } else {
                    "405 method not mounted"
                }
            ));
        }
    }

    assert_eq!(
        waived_count,
        WEB_ONLY.len(),
        "every web-only waiver must match a baseline route"
    );

    assert!(
        missing.is_empty(),
        "{} of {} baseline routes are not mounted:\n{}\n\
         see docs/FEATURE_MATRIX.md for ownership; do not edit the baseline to make this pass",
        missing.len(),
        routes.len(),
        missing.join("\n")
    );
}
