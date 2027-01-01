//! A valid response without a requested observation is unavailable, not a quote.
use dsa_service_http::{FixtureResponse, FixtureTransport};
use market_core::{FxLookup, MarketRegistry};
use market_ecb::EcbProvider;
use std::collections::HashMap;
use std::sync::Arc;

const XML: &str = r#"<gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref"><Cube><Cube time="2026-12-30"><Cube currency="USD" rate="1.2"/></Cube></Cube></gesmes:Envelope>"#;

fn registry() -> MarketRegistry {
    let transport = Arc::new(FixtureTransport::default());
    // Fixture both directions; successful source snapshots may be reused instead.
    for _ in 0..2 {
        transport.add(
            "GET https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml",
            FixtureResponse {
                status: 200,
                headers: HashMap::new(),
                body: XML.into(),
            },
        );
    }
    let registry = MarketRegistry::default();
    registry.register(Arc::new(EcbProvider::new(transport)));
    registry
}

#[tokio::test]
async fn registry_accepts_normalized_currency_inputs() {
    for (from, to) in [("eur", "usd"), (" EUR ", " USD ")] {
        let FxLookup::Rate(rate) = registry().lookup_fx(from, to, "2026-12-30").await else {
            panic!("normalized FX inputs must resolve through the registry");
        };
        assert_eq!(rate.from_currency, "EUR");
        assert_eq!(rate.to_currency, "USD");
        assert_eq!(rate.rate, 1.2);
    }
}

#[tokio::test]
async fn response_missing_supported_currency_is_explicitly_unsupported() {
    assert!(matches!(
        registry().lookup_fx("EUR", "CNY", "2026-12-30").await,
        FxLookup::Unsupported
    ));
}

#[tokio::test]
async fn response_missing_exact_date_is_explicitly_unavailable() {
    assert!(matches!(
        registry().lookup_fx("EUR", "USD", "2026-12-29").await,
        FxLookup::Unsupported
    ));
}
