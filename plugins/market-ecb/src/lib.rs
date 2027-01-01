//! European Central Bank euro reference-rate adapter.
//!
//! The ECB historical XML feed publishes daily observations with EUR as the
//! implicit base currency. It is a reference source for information only, not
//! a transaction-price feed; the observation date is preserved separately from
//! the adapter acquisition timestamp.

use async_trait::async_trait;
use chrono::{NaiveDate, SecondsFormat, Utc};
use dsa_plugin_api::{LifecyclePhase, Plugin, PluginContext, PluginError, PluginManifest, Result};
use dsa_service_http::HttpClient;
use market_core::{DailyBar, FxLookup, FxRate, MarketDataProvider, ProviderHealth, Quote};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GESMES_NS: &str = "http://www.gesmes.org/xml/2002-08-01";
const ECB_NS: &str = "http://www.ecb.int/vocabulary/2002-08-01/eurofxref";
// The parser has a finite ceiling even for injected transports. Production
// downloads only the official 90-day feed under the shared 4 MiB HTTP cap.
const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;
const SNAPSHOT_TTL: Duration = Duration::from_secs(30);
const ERROR_BACKOFF: Duration = Duration::from_secs(5);

type Observations = Vec<(String, BTreeMap<String, f64>)>;

struct Snapshot {
    observations: Observations,
    acquired_at: String,
}

type SnapshotResult = std::result::Result<Arc<Snapshot>, String>;
type PendingSnapshot = tokio::sync::watch::Receiver<Option<SnapshotResult>>;

#[derive(Default)]
struct SnapshotState {
    // Only one bounded history snapshot (or error) and one in-flight fetch.
    cached: Option<(Instant, SnapshotResult)>,
    pending: Option<PendingSnapshot>,
}

const ECB_HISTORY_URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml";
const SOURCE: &str = "market.ecb";

/// Currencies currently listed on the ECB reference-rate page. EUR is the
/// implicit base; RUB is intentionally absent because the ECB suspended it.
const ECB_CURRENCIES: &[&str] = &[
    "USD", "JPY", "CZK", "DKK", "GBP", "HUF", "PLN", "RON", "SEK", "CHF", "ISK", "NOK", "TRY",
    "AUD", "BRL", "CAD", "CNY", "HKD", "IDR", "ILS", "INR", "KRW", "MXN", "MYR", "NZD", "PHP",
    "SGD", "THB", "ZAR",
];

#[derive(Clone)]
pub struct EcbProvider {
    manifest: PluginManifest,
    transport: Arc<dyn HttpClient>,
    snapshot: Arc<Mutex<SnapshotState>>,
}

impl EcbProvider {
    pub fn new(transport: Arc<dyn HttpClient>) -> Self {
        Self {
            manifest: PluginManifest::builder(SOURCE)
                .name("European Central Bank reference rates")
                .description("ECB reference rates; information only, inverse/cross derived via EUR")
                .requires("market-core@^0.1")
                .provides("market.provider")
                .capability("network.http:www.ecb.europa.eu")
                .build(),
            transport,
            snapshot: Arc::new(Mutex::new(SnapshotState::default())),
        }
    }

    fn currency(value: &str) -> Option<String> {
        let normalized = value.trim().to_ascii_uppercase();
        (normalized == "EUR" || ECB_CURRENCIES.contains(&normalized.as_str())).then_some(normalized)
    }

    pub fn supports_pair(from: &str, to: &str) -> bool {
        let Some(from) = Self::currency(from) else {
            return false;
        };
        let Some(to) = Self::currency(to) else {
            return false;
        };
        from != to
    }

    pub fn parse_history(body: &str) -> Result<Observations> {
        // No DTD or entity expansion, including numeric/predefined references.
        // The ECB schema needs neither; reject them rather than interpret data.
        if body.len() > MAX_HISTORY_BYTES || body.contains('&') || body.contains("<!DOCTYPE") {
            return Err(error("ECB XML exceeds limits or contains entities/DTD"));
        }
        let document = roxmltree::Document::parse_with_options(
            body,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 1_000_000,
                ..Default::default()
            },
        )
        .map_err(|_| error("malformed ECB XML"))?;
        let root = document.root_element();
        if !root.has_tag_name((GESMES_NS, "Envelope")) || root.attributes().len() != 0 {
            return Err(error("invalid ECB XML envelope"));
        }
        if has_non_whitespace_text(root) {
            return Err(error("unexpected ECB envelope text"));
        }
        let mut metadata = BTreeSet::new();
        let mut container = None;
        for node in root.children().filter(|node| node.is_element()) {
            if node.has_tag_name((ECB_NS, "Cube")) && container.is_none() {
                container = Some(node);
                continue;
            }
            if node.tag_name().namespace() != Some(GESMES_NS)
                || node.attributes().len() != 0
                || !metadata.insert(node.tag_name().name())
            {
                return Err(error("unexpected ECB envelope element"));
            }
            match node.tag_name().name() {
                "subject" if !node.children().any(|child| child.is_element()) => {}
                "Sender" if !has_non_whitespace_text(node) => {
                    let children: Vec<_> =
                        node.children().filter(|child| child.is_element()).collect();
                    if children.len() != 1
                        || !children[0].has_tag_name((GESMES_NS, "name"))
                        || children[0].attributes().len() != 0
                        || children[0].children().any(|child| child.is_element())
                    {
                        return Err(error("invalid ECB Sender"));
                    }
                }
                _ => return Err(error("unexpected ECB metadata")),
            }
        }
        let container = container.ok_or_else(|| error("missing ECB history Cube"))?;
        validate_cube(container, &[])?;
        let mut observations = Vec::new();
        let mut dates = BTreeSet::new();
        for day in container.children().filter(|node| node.is_element()) {
            validate_cube(day, &["time"])?;
            let raw_date = day
                .attribute("time")
                .ok_or_else(|| error("missing ECB date"))?;
            let date = parse_date(raw_date)?;
            if date > Utc::now().date_naive() || !dates.insert(date) {
                return Err(error("future or duplicate ECB observation date"));
            }
            let mut rates = BTreeMap::new();
            let mut currencies = BTreeSet::new();
            for quote in day.children().filter(|node| node.is_element()) {
                validate_cube(quote, &["currency", "rate"])?;
                if quote.children().any(|node| node.is_element()) {
                    return Err(error("nested ECB currency rate"));
                }
                let currency = quote
                    .attribute("currency")
                    .ok_or_else(|| error("missing ECB currency"))?;
                let raw_rate = quote
                    .attribute("rate")
                    .ok_or_else(|| error("missing ECB rate"))?;
                let rate = raw_rate
                    .parse::<f64>()
                    .map_err(|_| error("ECB rate is not numeric"))?;
                if currency.len() != 3
                    || !currency.bytes().all(|byte| byte.is_ascii_uppercase())
                    || currency == "EUR"
                    || !rate.is_finite()
                    || rate <= 0.0
                    || !currencies.insert(currency)
                {
                    return Err(error("invalid or duplicate ECB currency rate"));
                }
                // Historical obsolete/suspended currencies are validated but not
                // advertised or returned as currently supported currencies.
                if ECB_CURRENCIES.contains(&currency) {
                    rates.insert(currency.to_owned(), rate);
                }
            }
            if currencies.is_empty() {
                return Err(error("ECB observation has no currency rates"));
            }
            observations.push((date.to_string(), rates));
        }
        if observations.is_empty() {
            return Err(error("ECB response contains no dated observations"));
        }
        Ok(observations)
    }

    fn fetch_snapshot(&self) -> Result<Arc<Snapshot>> {
        let response = self
            .transport
            .send("GET", ECB_HISTORY_URL, None)
            .map_err(|message| error(&format!("ECB request failed: {message}")))?;
        if !(200..300).contains(&response.status) {
            return Err(error(&format!(
                "ECB request returned HTTP {}",
                response.status
            )));
        }
        // Acquisition time is recorded once per response, never a publication time.
        let acquired_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        Ok(Arc::new(Snapshot {
            observations: Self::parse_history(&response.body)?,
            acquired_at,
        }))
    }

    async fn shared_snapshot(&self) -> Result<Arc<Snapshot>> {
        let mut pending = {
            let mut state = self
                .snapshot
                .lock()
                .map_err(|_| error("ECB snapshot lock poisoned"))?;
            if let Some((expires, result)) = &state.cached {
                if Instant::now() < *expires {
                    return result.clone().map_err(|message| error(&message));
                }
            }
            if let Some(pending) = &state.pending {
                pending.clone()
            } else {
                let (sender, receiver) = tokio::sync::watch::channel(None);
                state.pending = Some(receiver.clone());
                let provider = self.clone();
                // Detached supervisor owns the blocking operation so dropping a
                // timed-out caller cannot release single-flight prematurely.
                tokio::spawn(async move {
                    let worker = provider.clone();
                    let result = market_core::run_provider(move || worker.fetch_snapshot())
                        .await
                        .map_err(|failure| failure.to_string());
                    let ttl = if result.is_ok() {
                        SNAPSHOT_TTL
                    } else {
                        ERROR_BACKOFF
                    };
                    if let Ok(mut state) = provider.snapshot.lock() {
                        state.cached = Some((Instant::now() + ttl, result.clone()));
                        state.pending = None;
                    }
                    sender.send_replace(Some(result));
                });
                receiver
            }
        };
        loop {
            if let Some(result) = pending.borrow().clone() {
                return result.map_err(|message| error(&message));
            }
            pending
                .changed()
                .await
                .map_err(|_| error("ECB fetch task stopped"))?;
        }
    }
}

fn parse_date(value: &str) -> Result<NaiveDate> {
    let date =
        NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| error("invalid FX date"))?;
    if date.to_string() != value {
        return Err(error("FX date must use YYYY-MM-DD"));
    }
    Ok(date)
}

fn has_non_whitespace_text(node: roxmltree::Node<'_, '_>) -> bool {
    node.children()
        .any(|child| child.is_text() && !child.text().unwrap_or_default().trim().is_empty())
}

fn validate_cube(node: roxmltree::Node<'_, '_>, attributes: &[&str]) -> Result<()> {
    if !node.has_tag_name((ECB_NS, "Cube"))
        || node.attributes().len() != attributes.len()
        || node.attributes().any(|attribute| {
            attribute.namespace().is_some() || !attributes.contains(&attribute.name())
        })
        || node
            .children()
            .any(|child| child.is_text() && !child.text().unwrap_or_default().trim().is_empty())
    {
        return Err(error("invalid ECB Cube structure"));
    }
    Ok(())
}

fn error(message: &str) -> PluginError {
    PluginError::Lifecycle {
        plugin: SOURCE.into(),
        phase: LifecyclePhase::Start,
        message: message.into(),
    }
}

#[async_trait]
impl MarketDataProvider for EcbProvider {
    fn id(&self) -> &str {
        SOURCE
    }

    fn supports_fx(&self, from: &str, to: &str) -> bool {
        Self::supports_pair(from, to)
    }

    async fn fx_rate(&self, from: &str, to: &str, as_of: &str) -> Result<Option<FxRate>> {
        if !Self::supports_pair(from, to) {
            return Ok(None);
        }
        let as_of = parse_date(as_of)?;
        if as_of > Utc::now().date_naive() {
            return Err(error("FX as_of date is in the future"));
        }
        let from = Self::currency(from).expect("validated pair");
        let to = Self::currency(to).expect("validated pair");
        let snapshot = self.shared_snapshot().await?;
        let date = as_of.to_string();
        let Some((_, rates)) = snapshot
            .observations
            .iter()
            .find(|(observed, _)| observed == &date)
        else {
            return Ok(None);
        };
        let value = |currency: &str| {
            if currency == "EUR" {
                Some(1.0)
            } else {
                rates.get(currency).copied()
            }
        };
        let (Some(from_value), Some(to_value)) = (value(&from), value(&to)) else {
            return Ok(None);
        };
        // ECB quotes currency units per EUR. Inverse and cross rates are
        // derived from that same dated observation, not direct ECB pair quotes.
        let rate = to_value / from_value;
        if !rate.is_finite() || rate <= 0.0 {
            return Err(error("ECB calculated an invalid FX rate"));
        }
        Ok(Some(FxRate {
            from_currency: from,
            to_currency: to,
            rate,
            rate_date: date,
            source: SOURCE.into(),
            updated_at: snapshot.acquired_at.clone(),
        }))
    }

    async fn fx_lookup(&self, from: &str, to: &str, as_of: &str) -> Result<FxLookup> {
        // A valid snapshot missing this exact date/currency is unavailable,
        // unlike a failed transport or malformed source response.
        Ok(match self.fx_rate(from, to, as_of).await? {
            Some(rate) => FxLookup::Rate(rate),
            None => FxLookup::Unsupported,
        })
    }

    async fn quote(&self, _symbol: &str) -> Result<Quote> {
        Err(error("ECB provider does not serve security quotes"))
    }

    async fn history(&self, _symbol: &str, _days: usize) -> Result<Vec<DailyBar>> {
        Err(error("ECB provider does not serve security history"))
    }

    fn supports(&self, _symbol: &str, _operation: market_core::ProviderOperation) -> bool {
        false
    }

    fn health(&self) -> ProviderHealth {
        ProviderHealth {
            id: SOURCE.into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }
}

#[async_trait]
impl Plugin for EcbProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    async fn init(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_only_ecb_currency_pairs() {
        assert!(EcbProvider::supports_pair("EUR", "USD"));
        assert!(EcbProvider::supports_pair("usd", "cny"));
        assert!(!EcbProvider::supports_pair("EUR", "RUB"));
        assert!(!EcbProvider::supports_pair("EUR", "XXX"));
        assert!(!EcbProvider::supports_pair("USD", "USD"));
    }

    fn xml(days: &str) -> String {
        format!(
            r#"<gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref"><gesmes:subject>Reference rates</gesmes:subject><Cube>{days}</Cube></gesmes:Envelope>"#
        )
    }

    #[test]
    fn accepts_official_namespaces_whitespace_and_obsolete_history() {
        let body = xml(
            "<Cube time = '2007-01-02'><Cube currency = 'USD' rate = '1.2'/><Cube currency='CYP' rate='0.58'/><Cube currency='LVL' rate='0.7'/><Cube currency='SKK' rate='30'/><Cube currency='RUB' rate='35'/></Cube>",
        );
        let parsed = EcbProvider::parse_history(&body).unwrap();
        assert_eq!(parsed[0].1["USD"], 1.2);
        assert!(!parsed[0].1.contains_key("RUB"));
    }

    #[test]
    fn rejects_structural_xml_corruption() {
        let valid = xml("<Cube time='2026-12-30'><Cube currency='USD' rate='1.2'/></Cube>");
        for body in [
            valid.replace("</gesmes:Envelope>", "<broken></gesmes:Envelope>"),
            valid.replace(
                "http://www.ecb.int/vocabulary/2002-08-01/eurofxref",
                "urn:fake",
            ),
            valid.replace("http://www.gesmes.org/xml/2002-08-01", "urn:fake"),
            valid.replace("currency='USD'", ""),
            valid.replace("time='2026-12-30'", ""),
            valid.replace("time='2026-12-30'", "time='2026-02-30'"),
            valid.replace("rate='1.2'", ""),
            valid.replace("<Cube currency", "<Wrong currency"),
            format!("<!DOCTYPE x [<!ENTITY x 'abc'>]>{valid}"),
            valid.replace("Reference rates", "Reference &amp; rates"),
        ] {
            assert!(
                EcbProvider::parse_history(&body).is_err(),
                "accepted {body}"
            );
        }
    }

    #[test]
    fn rejects_non_schema_envelope_content() {
        let valid = sample();
        for body in [
            valid.replace("<gesmes:subject>", "junk<gesmes:subject>"),
            valid.replace("Reference rates", "<unknown/>"),
            valid.replace("<gesmes:subject>", "<gesmes:subject extra='x'>"),
            valid.replace(
                "</gesmes:subject>",
                "</gesmes:subject><gesmes:subject>duplicate</gesmes:subject>",
            ),
            valid.replace(
                "<Cube>",
                "<gesmes:Sender><name>spoofed</name></gesmes:Sender><Cube>",
            ),
        ] {
            assert!(
                EcbProvider::parse_history(&body).is_err(),
                "accepted {body}"
            );
        }
    }

    #[test]
    fn accepts_bounded_full_history_shape() {
        // A full historical feed is much larger than a daily/90-day feed.
        // Indentation also contributes text nodes to the XML parser limit.
        let mut days = String::new();
        let first = NaiveDate::from_ymd_opt(1999, 1, 4).unwrap();
        for index in 0..7000 {
            let date = first + chrono::Duration::days(index);
            days.push_str(&format!("\n  <Cube time='{date}'>\n"));
            for currency in ECB_CURRENCIES {
                days.push_str(&format!(
                    "    <Cube currency='{currency}' rate='1.23456'/>\n"
                ));
            }
            days.push_str("  </Cube>\n");
        }
        let observations = EcbProvider::parse_history(&xml(&days)).unwrap();
        assert_eq!(observations.len(), 7000);
        assert_eq!(observations[0].1["USD"], 1.23456);
    }

    struct CountingTransport {
        calls: std::sync::atomic::AtomicUsize,
        response: std::result::Result<dsa_service_http::FixtureResponse, String>,
        delay: std::time::Duration,
    }

    impl HttpClient for CountingTransport {
        fn send(
            &self,
            method: &str,
            url: &str,
            body: Option<&str>,
        ) -> std::result::Result<dsa_service_http::FixtureResponse, String> {
            assert_eq!(method, "GET");
            assert_eq!(url, ECB_HISTORY_URL);
            assert!(body.is_none());
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(self.delay);
            self.response.clone()
        }
    }

    fn transport(status: u16, body: String, delay_ms: u64) -> Arc<CountingTransport> {
        Arc::new(CountingTransport {
            calls: std::sync::atomic::AtomicUsize::new(0),
            response: Ok(dsa_service_http::FixtureResponse {
                status,
                headers: Default::default(),
                body,
            }),
            delay: std::time::Duration::from_millis(delay_ms),
        })
    }

    fn sample() -> String {
        xml(
            "<Cube time='2026-12-30'><Cube currency='USD' rate='1.2'/><Cube currency='CNY' rate='7.2'/></Cube>",
        )
    }

    #[tokio::test]
    async fn shares_snapshot_and_acquisition_time_across_pairs() {
        let transport = transport(200, sample(), 20);
        let provider = EcbProvider::new(transport.clone());
        let (direct, inverse, cross) = tokio::join!(
            provider.fx_rate("eur", "usd", "2026-12-30"),
            provider.fx_rate("USD", "EUR", "2026-12-30"),
            provider.fx_rate("USD", "CNY", "2026-12-30")
        );
        let direct = direct.unwrap().unwrap();
        let inverse = inverse.unwrap().unwrap();
        let cross = cross.unwrap().unwrap();
        assert_eq!(direct.from_currency, "EUR");
        assert_eq!(direct.source, "market.ecb");
        assert_eq!(direct.rate_date, "2026-12-30");
        assert_eq!(direct.rate, 1.2);
        assert!((inverse.rate - 0.8333333333333334).abs() < 1e-12);
        assert!((cross.rate - 6.0).abs() < 1e-12);
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let hit = provider
            .fx_rate("EUR", "USD", "2026-12-30")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(direct.updated_at, hit.updated_at);
        assert_eq!(direct.updated_at, inverse.updated_at);
        assert_eq!(direct.updated_at, cross.updated_at);
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn validates_requested_dates_before_fetch_and_never_carries_forward() {
        let transport = transport(200, sample(), 0);
        let provider = EcbProvider::new(transport.clone());
        for date in ["bad", "2026-02-30", "9999-12-31", "2026-1-1"] {
            assert!(
                provider.fx_rate("EUR", "USD", date).await.is_err(),
                "date={date}"
            );
        }
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(
            provider
                .fx_rate("EUR", "RUB", "2026-12-30")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            provider
                .fx_rate("EUR", "USD", "2026-12-31")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            provider
                .fx_rate("EUR", "JPY", "2026-12-30")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn backs_off_http_and_parse_failures_across_reverse_pairs() {
        for (status, body) in [(429, sample()), (503, sample()), (200, "not XML".into())] {
            let transport = transport(status, body, 20);
            let provider = EcbProvider::new(transport.clone());
            let (a, b) = tokio::join!(
                provider.fx_rate("EUR", "USD", "2026-12-30"),
                provider.fx_rate("USD", "EUR", "2026-12-30")
            );
            assert!(a.is_err());
            assert!(b.is_err());
            assert!(provider.fx_rate("USD", "CNY", "2026-12-30").await.is_err());
            assert_eq!(
                transport.calls.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "status={status}"
            );
        }
    }

    #[tokio::test]
    async fn cancelled_waiters_do_not_spawn_duplicate_blocking_transports() {
        let transport = transport(200, sample(), 200);
        let provider = EcbProvider::new(transport.clone());
        for _ in 0..3 {
            assert!(
                tokio::time::timeout(
                    std::time::Duration::from_millis(20),
                    provider.fx_rate("EUR", "USD", "2026-12-30")
                )
                .await
                .is_err()
            );
        }
        assert!(
            provider
                .fx_rate("USD", "EUR", "2026-12-30")
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn rejects_duplicate_dates_invalid_obsolete_values_and_oversized_body() {
        let day = "<Cube time='2026-12-30'><Cube currency='USD' rate='1.2'/></Cube>";
        assert!(EcbProvider::parse_history(&xml(&format!("{day}{day}"))).is_err());
        for day in [
            "<Cube time='9999-12-31'><Cube currency='USD' rate='1.2'/></Cube>",
            "<Cube time='2026-12-30'><Cube currency='RUB' rate='0'/></Cube>",
            "<Cube time='2026-12-30'><Cube currency='RUB' rate='1'/><Cube currency='RUB' rate='2'/></Cube>",
            "<Cube time='2026-12-30'><Cube currency='usd' rate='1.2'/></Cube>",
            "<Cube time='2026-12-30'><Cube currency='USD' rate='1.2' extra='x'/></Cube>",
            "<Cube time='2026-12-30'><Cube currency='USD' rate='1.2'><Cube/></Cube></Cube>",
            "<Cube time='2026-12-30'/>",
            "",
        ] {
            assert!(
                EcbProvider::parse_history(&xml(day)).is_err(),
                "accepted {day}"
            );
        }
        let oversized = format!("{}{}", sample(), " ".repeat(16 * 1024 * 1024));
        assert!(EcbProvider::parse_history(&oversized).is_err());
    }

    #[tokio::test]
    async fn expired_snapshot_refetches_without_growing_per_pair_cache() {
        let transport = transport(200, sample(), 0);
        let provider = EcbProvider::new(transport.clone());
        assert!(
            provider
                .fx_rate("EUR", "USD", "2026-12-30")
                .await
                .unwrap()
                .is_some()
        );
        {
            let mut state = provider.snapshot.lock().unwrap();
            state.cached.as_mut().unwrap().0 = Instant::now() - Duration::from_secs(1);
        }
        assert!(
            provider
                .fx_rate("USD", "EUR", "2026-12-30")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            provider
                .fx_rate("USD", "CNY", "2026-12-30")
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn transport_errors_back_off_and_expiry_permits_one_new_attempt() {
        let transport = Arc::new(CountingTransport {
            calls: std::sync::atomic::AtomicUsize::new(0),
            response: Err("fixture connection failure".into()),
            delay: Duration::ZERO,
        });
        let provider = EcbProvider::new(transport.clone());
        for (from, to) in [("EUR", "USD"), ("USD", "EUR"), ("USD", "CNY")] {
            assert!(provider.fx_rate(from, to, "2026-12-30").await.is_err());
        }
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        {
            let mut state = provider.snapshot.lock().unwrap();
            state.cached.as_mut().unwrap().0 = Instant::now() - Duration::from_secs(1);
        }
        let (a, b) = tokio::join!(
            provider.fx_rate("EUR", "USD", "2026-12-30"),
            provider.fx_rate("USD", "EUR", "2026-12-30")
        );
        assert!(a.is_err());
        assert!(b.is_err());
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn never_serves_securities_or_non_finite_derived_rates() {
        let transport = transport(
            200,
            xml(
                "<Cube time='2026-12-30'><Cube currency='USD' rate='1e-308'/><Cube currency='CNY' rate='1e308'/></Cube>",
            ),
            0,
        );
        let provider = EcbProvider::new(transport.clone());
        assert!(!provider.supports("EURUSD", market_core::ProviderOperation::Quote));
        assert!(provider.quote("EURUSD").await.is_err());
        assert!(provider.history("EURUSD", 1).await.is_err());
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(provider.fx_rate("USD", "CNY", "2026-12-30").await.is_err());
        assert!(provider.fx_rate("CNY", "USD", "2026-12-30").await.is_err());
    }

    #[test]
    fn parses_nested_ecb_observations() {
        let body = xml(r#"<Cube time="2026-12-30"><Cube currency="USD" rate="1.2"/></Cube>"#);
        let observations = EcbProvider::parse_history(&body).unwrap();
        assert_eq!(observations[0].0, "2026-12-30");
        assert_eq!(observations[0].1["USD"], 1.2);
    }

    #[test]
    fn rejects_invalid_ecb_observations() {
        for rate in ["0", "-1", "NaN", "inf", "not-a-number"] {
            let body = xml(&format!(
                "<Cube time=\"2026-12-30\"><Cube currency=\"USD\" rate=\"{rate}\"/></Cube>"
            ));
            assert!(EcbProvider::parse_history(&body).is_err(), "rate={rate}");
        }
        let duplicate = xml(
            r#"<Cube time="2026-12-30"><Cube currency="USD" rate="1.2"/><Cube currency="USD" rate="1.3"/></Cube>"#,
        );
        assert!(EcbProvider::parse_history(&duplicate).is_err());
        assert!(EcbProvider::parse_history("not XML").is_err());
    }
}
