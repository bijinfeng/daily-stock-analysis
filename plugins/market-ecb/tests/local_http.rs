//! Real HTTP decoding/timeout tests routed exclusively to an ephemeral loopback stub.
use dsa_service_http::{FixtureResponse, HttpClient, HttpPolicy, LiveHttpClient};
use market_core::MarketDataProvider;
use market_ecb::EcbProvider;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

const XML: &str = r#"<?xml version='1.0' encoding='UTF-8'?>
<gesmes:Envelope xmlns:gesmes='http://www.gesmes.org/xml/2002-08-01' xmlns='http://www.ecb.int/vocabulary/2002-08-01/eurofxref'>
<gesmes:subject>Reference rates</gesmes:subject><gesmes:Sender><gesmes:name>European Central Bank</gesmes:name></gesmes:Sender>
<Cube><Cube time='2026-12-30'><Cube currency='USD' rate='1.2'/><Cube currency='CNY' rate='7.2'/></Cube></Cube>
</gesmes:Envelope>"#;

struct LoopbackTransport {
    client: LiveHttpClient,
    url: String,
}

impl HttpClient for LoopbackTransport {
    fn send(&self, method: &str, url: &str, body: Option<&str>) -> Result<FixtureResponse, String> {
        assert_eq!(method, "GET");
        assert!(url.starts_with("https://www.ecb.europa.eu/stats/eurofxref/"));
        self.client.send(method, &self.url, body)
    }
}

fn stub(status: u16, delay: Duration) -> (EcbProvider, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0_u8; 4096];
        let n = stream.read(&mut request).unwrap();
        assert!(
            std::str::from_utf8(&request[..n])
                .unwrap()
                .starts_with("GET /fixture ")
        );
        std::thread::sleep(delay);
        let response = format!(
            "HTTP/1.1 {status} Test\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{XML}",
            XML.len()
        );
        // A timeout can close the client before this write; that is intentional.
        let _ = stream.write_all(response.as_bytes());
    });
    let transport = LoopbackTransport {
        client: LiveHttpClient::new(HttpPolicy {
            timeout: Duration::from_millis(100),
            allow_loopback: true,
            ..HttpPolicy::default()
        }),
        url,
    };
    (EcbProvider::new(Arc::new(transport)), thread)
}

#[tokio::test]
async fn local_http_preserves_observation_and_cross_direction() {
    let (provider, server) = stub(200, Duration::ZERO);
    let rate = provider
        .fx_rate("USD", "CNY", "2026-12-30")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rate.from_currency, "USD");
    assert_eq!(rate.to_currency, "CNY");
    assert!((rate.rate - 6.0).abs() < 1e-12);
    assert_eq!(rate.rate_date, "2026-12-30");
    assert_eq!(rate.source, "market.ecb");
    assert!(chrono::DateTime::parse_from_rfc3339(&rate.updated_at).is_ok());
    server.join().unwrap();
}

#[tokio::test]
async fn local_http_429_and_503_cannot_return_rates() {
    for status in [429, 503] {
        let (provider, server) = stub(status, Duration::ZERO);
        assert!(provider.fx_rate("EUR", "USD", "2026-12-30").await.is_err());
        server.join().unwrap();
    }
}

#[tokio::test]
async fn local_http_timeout_cannot_return_a_new_rate() {
    let (provider, server) = stub(200, Duration::from_millis(250));
    assert!(provider.fx_rate("EUR", "USD", "2026-12-30").await.is_err());
    server.join().unwrap();
}
