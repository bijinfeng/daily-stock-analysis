//! Production composition tests: HTTP is deterministic, registry/router/SQLite are real.
use super::tests::fixture_runtime_with;
use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use dsa_service_http::{FixtureResponse, FixtureTransport};
use http_body_util::BodyExt;
use portfolio_core::service::{AccountInput, PortfolioService};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

const HISTORY_URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml";
const DATE: &str = "2026-12-30";

fn envelope(observations: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref">
<gesmes:subject>Reference rates</gesmes:subject><gesmes:Sender><gesmes:name>European Central Bank</gesmes:name></gesmes:Sender>
<Cube>{observations}</Cube></gesmes:Envelope>"#
    )
}

fn observation(date: &str, rates: &str) -> String {
    envelope(&format!(r#"<Cube time="{date}">{rates}</Cube>"#))
}

fn history_xml() -> String {
    envelope(
        r#"<Cube time="2026-12-28"><Cube currency="USD" rate="1.1"/><Cube currency="CNY" rate="7.1"/></Cube>
<Cube time="2026-12-30"><Cube currency="USD" rate="1.2"/><Cube currency="CNY" rate="7.2"/></Cube>
<Cube time="2026-12-31"><Cube currency="USD" rate="1.3"/><Cube currency="CNY" rate="7.3"/></Cube>"#,
    )
}

#[derive(Default)]
struct RecordingTransport {
    fixture: FixtureTransport,
    calls: AtomicUsize,
}

impl RecordingTransport {
    fn respond(&self, status: u16, body: impl Into<String>) {
        self.fixture.add(
            format!("GET {HISTORY_URL}"),
            FixtureResponse {
                status,
                headers: HashMap::new(),
                body: body.into(),
            },
        );
    }
}

impl HttpClient for RecordingTransport {
    fn send(&self, method: &str, url: &str, body: Option<&str>) -> Result<FixtureResponse, String> {
        assert_eq!((method, url, body), ("GET", HISTORY_URL, None));
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.fixture.send(method, url, body)
    }
}

fn fixture(
    from: &str,
    to: &str,
) -> (
    Arc<PluginHost>,
    BuiltinRuntime,
    Arc<RecordingTransport>,
    i64,
) {
    let host = Arc::new(PluginHost::new());
    let transport = Arc::new(RecordingTransport::default());
    let runtime = fixture_runtime_with(&host, transport.clone());
    runtime.only_providers(&["market.ecb"]);
    let service = runtime.portfolio.as_ref().unwrap();
    let id = service
        .create_account(&AccountInput {
            name: Some("ECB fixture".into()),
            base_currency: Some(to.into()),
            ..Default::default()
        })
        .unwrap()
        .id;
    add_cash(service, id, from);
    dsa_service_config::save_system_config(
        &runtime.database,
        &BTreeMap::from([("portfolio_fx_refresh_enabled".into(), Value::Bool(true))]),
    )
    .unwrap();
    (host, runtime, transport, id)
}

fn add_cash(service: &PortfolioService, id: i64, currency: &str) {
    service.record_cash(&serde_json::from_value(json!({
        "account_id": id, "event_date": "2026-01-01", "direction": "in", "amount": 100, "currency": currency
    })).unwrap()).unwrap();
}

fn app(host: Arc<PluginHost>, runtime: &BuiltinRuntime) -> Router {
    build_router_full(
        host,
        Arc::new(RwLock::new(default_ui_registry())),
        AuthState::disabled(),
        Some(runtime.market_registry.clone()),
        runtime.backtest.clone(),
        runtime.alerts.clone(),
        runtime.portfolio.clone(),
        runtime.analysis.clone(),
        runtime.decision_signals.clone(),
        runtime.notify.clone(),
        runtime.screening.clone(),
        None,
        None,
        None,
    )
}

async fn call(app: &Router, method: &str, uri: &str) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

async fn refresh(app: &Router, date: &str) -> Value {
    call(
        app,
        "POST",
        &format!("/api/v1/portfolio/fx/refresh?as_of={date}"),
    )
    .await
}

#[derive(Debug, PartialEq)]
struct Row {
    from: String,
    to: String,
    date: String,
    rate: f64,
    source: String,
    stale: i64,
    updated: String,
}

fn rows(db: &Database) -> Vec<Row> {
    let conn = db.connection().unwrap();
    let mut stmt = conn.prepare("SELECT from_currency,to_currency,rate_date,rate,source,is_stale,updated_at FROM portfolio_fx_rates ORDER BY from_currency,to_currency,rate_date").unwrap();
    stmt.query_map([], |r| {
        Ok(Row {
            from: r.get(0)?,
            to: r.get(1)?,
            date: r.get(2)?,
            rate: r.get(3)?,
            source: r.get(4)?,
            stale: r.get(5)?,
            updated: r.get(6)?,
        })
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn seed_old(db: &Database) {
    db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES ('USD','CNY','2026-12-28',7,'old.source',1,'original')", []).unwrap();
}

#[tokio::test]
async fn ecb_real_registry_and_router_persist_direct_inverse_and_cross_observations() {
    for (from, to, expected) in [
        ("EUR", "USD", 1.2),
        ("USD", "EUR", 1.0 / 1.2),
        ("USD", "CNY", 6.0),
    ] {
        let (host, runtime, transport, id) = fixture(from, to);
        assert!(host.report().statuses.iter().any(|s| s.id == "market.ecb"));
        transport.respond(200, history_xml());
        let app = app(host, &runtime);
        let started = chrono::Utc::now() - chrono::Duration::seconds(1);
        let result = refresh(&app, DATE).await;
        let finished = chrono::Utc::now();
        assert_eq!(result["as_of"], DATE);
        assert_eq!(result["pair_count"], 1, "{result}");
        assert_eq!(result["updated_count"], 1, "{result}");
        assert_eq!(result["error_count"], 0);
        assert_eq!(result["stale_count"], 0);
        let pair = &result["pairs"][0];
        assert_eq!(pair["status"], "updated");
        let rate = &pair["rate"];
        assert_eq!(rate["from_currency"], from);
        assert_eq!(rate["to_currency"], to);
        assert!((rate["rate"].as_f64().unwrap() - expected).abs() < 1e-12);
        assert_eq!(rate["rate_date"], DATE);
        assert_eq!(rate["source"], "market.ecb");
        let updated = rate["updated_at"].as_str().unwrap();
        let acquired = chrono::DateTime::parse_from_rfc3339(updated)
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert!(acquired >= started && acquired <= finished);
        assert_eq!(
            rows(&runtime.database),
            vec![Row {
                from: from.into(),
                to: to.into(),
                date: DATE.into(),
                rate: rate["rate"].as_f64().unwrap(),
                source: "market.ecb".into(),
                stale: 0,
                updated: updated.into()
            }]
        );
        let snapshot = call(
            &app,
            "GET",
            &format!("/api/v1/portfolio/snapshot?account_id={id}&as_of={DATE}"),
        )
        .await;
        let fx = &snapshot["accounts"][0]["fx_rates"][0];
        assert_eq!(fx["date"], DATE, "{snapshot}");
        assert_eq!(fx["source"], "market.ecb");
        assert_eq!(fx["updated_at"], updated);
        assert_eq!(fx["stale"], false);
        assert_eq!(
            snapshot["total_equity"],
            (100.0 * expected * 1_000_000.0).round() / 1_000_000.0,
            "{snapshot}"
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn ecb_stock_capabilities_are_false_and_unknown_and_rub_pairs_never_fetch() {
    let (host, runtime, transport, _) = fixture("USD", "CNY");
    let provider = runtime.market_registry.provider("market.ecb").unwrap();
    for symbol in ["AAPL", "EURUSD", "USD/CNY"] {
        assert!(!provider.supports(symbol, market_core::ProviderOperation::Quote));
        assert!(!provider.supports(symbol, market_core::ProviderOperation::History));
    }
    for (from, to) in [
        ("EUR", "RUB"),
        ("RUB", "EUR"),
        ("EUR", "XXX"),
        ("XXX", "USD"),
    ] {
        assert!(matches!(
            runtime.market_registry.lookup_fx(from, to, DATE).await,
            market_core::FxLookup::Unsupported
        ));
    }
    host.set_enabled("market.ecb", false).unwrap();
    let result = refresh(&app(host, &runtime), DATE).await;
    assert_eq!(result["pairs"][0]["status"], "unsupported");
    assert_eq!(result["updated_count"], 0);
    assert!(rows(&runtime.database).is_empty());
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn ecb_real_router_reports_rub_and_unknown_currencies_as_unsupported() {
    for from in ["RUB", "XXX"] {
        let (host, runtime, transport, _) = fixture(from, "CNY");
        let result = refresh(&app(host, &runtime), DATE).await;
        assert_eq!(result["pair_count"], 1, "{result}");
        assert_eq!(result["pairs"][0]["from_currency"], from);
        assert_eq!(result["pairs"][0]["status"], "unsupported");
        assert!(result["pairs"][0]["rate"].is_null());
        assert_eq!(result["updated_count"], 0);
        assert_eq!(result["error_count"], 0);
        assert_eq!(result["stale_count"], 1);
        assert!(rows(&runtime.database).is_empty());
        assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn ecb_one_history_fetch_serves_multiple_pairs_and_preserves_one_acquisition_time() {
    let (host, runtime, transport, id) = fixture("USD", "CNY");
    add_cash(runtime.portfolio.as_ref().unwrap(), id, "EUR");
    transport.respond(200, history_xml());
    let app = app(host, &runtime);
    let first = refresh(&app, DATE).await;
    assert_eq!(first["updated_count"], 2, "{first}");
    let saved = rows(&runtime.database);
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].from, "EUR");
    assert_eq!(saved[0].rate, 7.2);
    assert_eq!(saved[1].from, "USD");
    assert!((saved[1].rate - 6.0).abs() < 1e-12);
    assert_eq!(saved[0].updated, saved[1].updated);
    let second = refresh(&app, DATE).await;
    assert_eq!(second["updated_count"], 2, "{second}");
    assert_eq!(rows(&runtime.database), saved);
    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ecb_disabled_refresh_never_invokes_the_registered_provider() {
    let (host, runtime, transport, _) = fixture("USD", "CNY");
    dsa_service_config::save_system_config(
        &runtime.database,
        &BTreeMap::from([("portfolio_fx_refresh_enabled".into(), Value::Bool(false))]),
    )
    .unwrap();
    let result = refresh(&app(host, &runtime), DATE).await;
    assert_eq!(result["refresh_enabled"], false);
    assert_eq!(result["pairs"][0]["status"], "disabled");
    assert!(rows(&runtime.database).is_empty());
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

async fn assert_failed_unchanged(status: u16, body: String, date: &str) {
    let (host, runtime, transport, _) = fixture("USD", "CNY");
    seed_old(&runtime.database);
    let before = rows(&runtime.database);
    // Registry may try the inverse orientation after failure. Neither may manufacture a row.
    for _ in 0..2 {
        transport.respond(status, body.clone());
    }
    let result = refresh(&app(host, &runtime), date).await;
    assert_eq!(
        result["pairs"][0]["status"], "failed",
        "{result}; body={body}"
    );
    assert!(result["pairs"][0]["rate"].is_null(), "{result}");
    assert_eq!(result["error_count"], 1, "{result}");
    assert_eq!(result["updated_count"], 0);
    assert_eq!(result["stale_count"], 1);
    assert_eq!(rows(&runtime.database), before);
}

#[tokio::test]
async fn ecb_missing_exact_date_keeps_old_stale_cache_without_backfilling() {
    let (host, runtime, transport, id) = fixture("USD", "CNY");
    seed_old(&runtime.database);
    let before = rows(&runtime.database);
    for _ in 0..2 {
        transport.respond(200, history_xml());
    }
    let app = app(host, &runtime);
    let result = refresh(&app, "2026-12-29").await;
    assert_eq!(result["pairs"][0]["status"], "unsupported", "{result}");
    assert_eq!(result["error_count"], 0);
    assert_eq!(result["updated_count"], 0);
    assert_eq!(rows(&runtime.database), before);
    let snapshot = call(
        &app,
        "GET",
        &format!("/api/v1/portfolio/snapshot?account_id={id}&as_of=2026-12-29"),
    )
    .await;
    let fx = &snapshot["accounts"][0]["fx_rates"][0];
    assert_eq!(fx["date"], "2026-12-28", "{snapshot}");
    assert_eq!(fx["source"], "old.source");
    assert_eq!(fx["updated_at"], "original");
    assert_eq!(fx["stale"], true);
    assert_eq!(fx["quoted_rate"], 7.0);
}

#[tokio::test]
async fn ecb_missing_currency_is_unsupported_without_freshening_old_rows() {
    let (host, runtime, transport, _) = fixture("USD", "CNY");
    seed_old(&runtime.database);
    let before = rows(&runtime.database);
    transport.respond(
        200,
        observation(DATE, r#"<Cube currency="USD" rate="1.2"/>"#),
    );
    let result = refresh(&app(host, &runtime), DATE).await;
    assert_eq!(result["pairs"][0]["status"], "unsupported", "{result}");
    assert!(result["pairs"][0]["rate"].is_null());
    assert_eq!(result["error_count"], 0);
    assert_eq!(result["updated_count"], 0);
    assert_eq!(result["stale_count"], 1);
    assert_eq!(rows(&runtime.database), before);
}

#[tokio::test]
async fn ecb_missing_rate_nonpositive_and_invalid_rates_do_not_freshen_old_rows() {
    assert_failed_unchanged(
        200,
        observation(
            DATE,
            r#"<Cube currency="USD" rate="1.2"/><Cube currency="CNY"/>"#,
        ),
        DATE,
    )
    .await;
    for rate in ["0", "-1", "NaN", "inf", "not-a-number"] {
        let rates =
            format!(r#"<Cube currency="USD" rate="1.2"/><Cube currency="CNY" rate="{rate}"/>"#);
        assert_failed_unchanged(200, observation(DATE, &rates), DATE).await;
    }
}

#[tokio::test]
async fn ecb_invalid_and_future_observation_dates_do_not_freshen_old_rows() {
    for date in ["2026-02-30", "not-a-date", "9999-12-31", "2026-2-03"] {
        assert_failed_unchanged(
            200,
            observation(
                date,
                r#"<Cube currency="USD" rate="1.2"/><Cube currency="CNY" rate="7.2"/>"#,
            ),
            DATE,
        )
        .await;
    }
}

#[tokio::test]
async fn ecb_rate_limit_unavailable_malformed_and_transport_errors_do_not_write() {
    for status in [429, 503] {
        assert_failed_unchanged(status, "unavailable".into(), DATE).await;
    }
    assert_failed_unchanged(200, "not XML".into(), DATE).await;
    // No fixture is a deterministic transport error, not a real outbound request.
    let (host, runtime, transport, _) = fixture("USD", "CNY");
    seed_old(&runtime.database);
    let before = rows(&runtime.database);
    let result = refresh(&app(host, &runtime), DATE).await;
    assert_eq!(result["pairs"][0]["status"], "failed", "{result}");
    assert!(result["pairs"][0]["rate"].is_null());
    assert_eq!(rows(&runtime.database), before);
    assert!(transport.calls.load(Ordering::SeqCst) > 0);
}

#[tokio::test]
async fn ecb_rejects_foreign_namespace_and_truncated_xml_before_persisting() {
    let valid = observation(
        DATE,
        r#"<Cube currency="USD" rate="1.2"/><Cube currency="CNY" rate="7.2"/>"#,
    );
    for xml in [
        valid.replace(
            "http://www.ecb.int/vocabulary/2002-08-01/eurofxref",
            "https://example.invalid/foreign",
        ),
        valid.replace("</Cube></gesmes:Envelope>", "</gesmes:Envelope>"),
    ] {
        assert_failed_unchanged(200, xml, DATE).await;
    }
}

struct CooperativeSlowFx {
    calls: Arc<Mutex<Vec<String>>>,
    delay_secs: u64,
}
#[async_trait::async_trait]
impl MarketDataProvider for CooperativeSlowFx {
    fn id(&self) -> &str {
        "test.cooperative.fx"
    }
    fn supports_fx(&self, _: &str, to: &str) -> bool {
        to == "CNY"
    }
    async fn fx_rate(
        &self,
        from: &str,
        to: &str,
        as_of: &str,
    ) -> dsa_plugin_api::Result<Option<market_core::FxRate>> {
        self.calls.lock().unwrap().push(from.into());
        tokio::time::sleep(std::time::Duration::from_secs(self.delay_secs)).await;
        Ok(Some(market_core::FxRate {
            from_currency: from.into(),
            to_currency: to.into(),
            rate: 8.0,
            rate_date: as_of.into(),
            source: self.id().into(),
            updated_at: "2026-12-30T12:34:56Z".into(),
        }))
    }
    async fn quote(&self, _: &str) -> dsa_plugin_api::Result<market_core::Quote> {
        unreachable!()
    }
    async fn history(
        &self,
        _: &str,
        _: usize,
    ) -> dsa_plugin_api::Result<Vec<market_core::DailyBar>> {
        unreachable!()
    }
    fn health(&self) -> market_core::ProviderHealth {
        market_core::ProviderHealth {
            id: self.id().into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }
}

#[tokio::test(start_paused = true)]
async fn ecb_router_registry_applies_single_provider_eight_second_cap_without_writes() {
    let (host, runtime, transport, _) = fixture("USD", "CNY");
    seed_old(&runtime.database);
    let before = rows(&runtime.database);
    runtime.only_providers(&[]);
    let calls = Arc::new(Mutex::new(Vec::new()));
    runtime
        .market_registry
        .register(Arc::new(CooperativeSlowFx {
            calls: calls.clone(),
            delay_secs: 30,
        }));
    let started = tokio::time::Instant::now();
    let result = refresh(&app(host, &runtime), DATE).await;
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(8));
    assert_eq!(result["updated_count"], 0);
    assert_eq!(result["error_count"], 1);
    assert_eq!(result["pairs"][0]["status"], "failed");
    assert!(result["pairs"][0]["rate"].is_null());
    assert!(
        result["pairs"][0]["error"]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
    assert_eq!(*calls.lock().unwrap(), ["USD"]);
    assert_eq!(rows(&runtime.database), before);
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn ecb_router_registry_refresh_has_one_sixteen_second_budget_for_all_pairs() {
    let (host, runtime, transport, id) = fixture("USD", "CNY");
    // Cooperative async fixture verifies the actual registry budget without leaking a
    // timed-out synchronous HTTP/blocking task; this is not a live HTTP timeout test.
    runtime.only_providers(&[]);
    let calls = Arc::new(Mutex::new(Vec::new()));
    runtime
        .market_registry
        .register(Arc::new(CooperativeSlowFx {
            calls: calls.clone(),
            delay_secs: 6,
        }));
    for currency in ["EUR", "GBP", "HKD"] {
        add_cash(runtime.portfolio.as_ref().unwrap(), id, currency);
    }
    let started = tokio::time::Instant::now();
    let result = refresh(&app(host, &runtime), DATE).await;
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(16));
    assert_eq!(result["pair_count"], 4);
    assert_eq!(result["updated_count"], 2, "{result}");
    assert_eq!(result["error_count"], 2);
    assert_eq!(result["stale_count"], 2);
    assert_eq!(*calls.lock().unwrap(), ["EUR", "GBP", "HKD"]);
    for pair in result["pairs"].as_array().unwrap().iter().skip(2) {
        assert_eq!(pair["status"], "failed");
        assert!(pair["rate"].is_null());
        assert!(pair["error"].as_str().unwrap().contains("timed out"));
    }
    assert_eq!(
        rows(&runtime.database)
            .iter()
            .map(|r| r.from.as_str())
            .collect::<Vec<_>>(),
        ["EUR", "GBP"]
    );
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}
