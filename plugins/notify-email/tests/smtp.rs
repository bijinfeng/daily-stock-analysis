use std::time::Duration;

use notify_core::{NotificationChannel, NotificationMessage};
use notify_email::{EmailChannel, SmtpConfig, TlsMode};

#[tokio::test]
async fn smtp_channel_rejects_empty_recipients_without_network() {
    let channel = EmailChannel::new(SmtpConfig::new(
        "127.0.0.1",
        2525,
        TlsMode::None,
        "sender@example.test",
        Vec::<String>::new(),
    ));
    let outcome = channel
        .send(&NotificationMessage::new("title", "body"))
        .await
        .unwrap();
    assert!(!outcome.success);
    assert_eq!(outcome.error_code.as_deref(), Some("smtp_validation"));
    assert!(!format!("{outcome:?}").contains("password"));
}

#[tokio::test]
async fn smtp_authentication_failure_is_not_reported_as_acceptance() {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        socket.write_all(b"220 local.test\r\n").await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        loop {
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            let command = line.to_ascii_uppercase();
            if command.starts_with("EHLO") || command.starts_with("HELO") {
                reader
                    .get_mut()
                    .write_all(b"250-local.test\r\n250 AUTH PLAIN LOGIN\r\n")
                    .await
                    .unwrap();
            } else if command.starts_with("AUTH ") {
                reader
                    .get_mut()
                    .write_all(b"535 authentication failed\r\n")
                    .await
                    .unwrap();
                break;
            } else {
                reader.get_mut().write_all(b"250 ok\r\n").await.unwrap();
            }
        }
    });
    let channel = EmailChannel::new(
        SmtpConfig::new(
            "127.0.0.1",
            port,
            TlsMode::None,
            "sender@example.test",
            ["to@example.test"],
        )
        .with_credentials("user", "secret-value")
        .with_timeout(Duration::from_secs(1)),
    );
    let outcome = channel
        .send(&NotificationMessage::new("title", "body"))
        .await
        .unwrap();
    assert!(!outcome.success);
    assert_eq!(outcome.error_code.as_deref(), Some("smtp_authentication"));
    assert!(!format!("{outcome:?}").contains("secret-value"));
    server.await.unwrap();
}

#[tokio::test]
async fn smtp_connection_failure_is_retryable_and_stable() {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let channel = EmailChannel::new(
        SmtpConfig::new(
            "127.0.0.1",
            port,
            TlsMode::None,
            "sender@example.test",
            ["to@example.test"],
        )
        .with_timeout(Duration::from_millis(200)),
    );
    let outcome = channel
        .send(&NotificationMessage::new("title", "body"))
        .await
        .unwrap();
    assert!(!outcome.success);
    assert!(outcome.retryable);
    assert_eq!(outcome.error_code.as_deref(), Some("smtp_connection"));
}

#[tokio::test]
async fn smtp_permanent_recipient_failure_is_not_retryable() {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        socket.write_all(b"220 local.test\r\n").await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            let response = if line.to_ascii_uppercase().starts_with("RCPT TO:") {
                b"550 recipient rejected\r\n".as_slice()
            } else {
                b"250 ok\r\n".as_slice()
            };
            reader.get_mut().write_all(response).await.unwrap();
            if line.to_ascii_uppercase().starts_with("RCPT TO:") {
                break;
            }
        }
    });
    let channel = EmailChannel::new(SmtpConfig::new(
        "127.0.0.1",
        port,
        TlsMode::None,
        "sender@example.test",
        ["to@example.test"],
    ));
    let outcome = channel
        .send(&NotificationMessage::new("title", "body"))
        .await
        .unwrap();
    assert!(!outcome.success);
    assert!(!outcome.retryable);
    server.await.unwrap();
}

#[tokio::test]
async fn smtp_timeout_is_reported_when_stub_never_greets() {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let _socket = socket;
        tokio::time::sleep(Duration::from_secs(2)).await;
    });
    let channel = EmailChannel::new(
        SmtpConfig::new(
            "127.0.0.1",
            port,
            TlsMode::None,
            "sender@example.test",
            ["to@example.test"],
        )
        .with_timeout(Duration::from_millis(50)),
    );
    let outcome = channel
        .send(&NotificationMessage::new("title", "body"))
        .await
        .unwrap();
    assert!(!outcome.success);
    assert_eq!(outcome.error_code.as_deref(), Some("smtp_timeout"));
    server.abort();
}

#[tokio::test]
async fn smtp_channel_submits_mime_to_local_stub() {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        socket.write_all(b"220 local.test\r\n").await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        let mut data = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            if line.eq_ignore_ascii_case("DATA\r\n") {
                reader.get_mut().write_all(b"354 go\r\n").await.unwrap();
                loop {
                    line.clear();
                    reader.read_line(&mut line).await.unwrap();
                    if line == ".\r\n" {
                        reader
                            .get_mut()
                            .write_all(b"250 accepted\r\n")
                            .await
                            .unwrap();
                        break;
                    }
                    data.push_str(&line);
                }
                break;
            }
            reader.get_mut().write_all(b"250 ok\r\n").await.unwrap();
        }
        data
    });

    let channel = EmailChannel::new(
        SmtpConfig::new(
            "127.0.0.1",
            port,
            TlsMode::None,
            "sender@example.test",
            vec!["one@example.test", "two@example.test"],
        )
        .with_timeout(Duration::from_secs(2)),
    );
    let mut message = NotificationMessage::new("title", "**body**");
    message.markdown = true;
    let outcome = channel.send(&message).await.unwrap();
    assert!(outcome.success);
    assert_eq!(outcome.receipt.to_string(), "accepted_unconfirmed");
    let data = server.await.unwrap();
    assert!(data.contains("From: sender@example.test"));
    assert!(data.contains("To: one@example.test, two@example.test"));
    assert!(data.contains("Subject: title"));
    assert!(data.contains("<strong>body</strong>"));
}
