//! The traced test message (`send_smtp_traced`): what an admin watching Send
//! test email is told, step by step, against a real conversation with
//! [`TestSmtp`] on loopback — and where it says it stopped when it fails.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own servers, tasks and channels; the replacements are for production paths"
)]

use std::sync::{Arc, Mutex};

use sc_config::{EmailSettings, SmtpSecurity, parse_mailbox};
use sc_email::{Email, Reporter, Step, send_smtp_traced};
use sc_test_harness::TestSmtp;
use tokio::net::TcpListener;

fn settings(port: u16, security: SmtpSecurity) -> EmailSettings {
    EmailSettings {
        host: "127.0.0.1".to_owned(),
        port,
        security,
        username: "ada@example.com".to_owned(),
        password: "s3cret-pässword".into(),
        from: parse_mailbox("Saltcorn <saltcorn@example.com>").unwrap(),
        certificate_name: None,
        accept_any_certificate: false,
        auth: sc_config::SmtpAuth::Password,
    }
}

fn email() -> Email {
    let mut email = Email::new(parse_mailbox("saltcorn@example.com").unwrap());
    email.to = vec![parse_mailbox("ada@example.com").unwrap()];
    email.subject = "Trace test".to_owned();
    email.text = Some("Hello.".to_owned());
    email
}

/// A reporter that keeps the steps.
fn recorder() -> (Reporter, Arc<Mutex<Vec<Step>>>) {
    let steps = Arc::new(Mutex::new(Vec::new()));
    let kept = steps.clone();
    (Arc::new(move |s| kept.lock().unwrap().push(s)), steps)
}

fn lines(steps: &Mutex<Vec<Step>>) -> String {
    steps
        .lock()
        .unwrap()
        .iter()
        .map(|s| format!("{}: {}", s.kind.as_str(), s.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every step of a good send is told, in order — every server line, every
/// command — and the password never is.
#[tokio::test]
async fn a_send_is_told_step_by_step_without_the_password() {
    let smtp = TestSmtp::start().await.unwrap();
    let (report, steps) = recorder();
    send_smtp_traced(
        &settings(smtp.port(), SmtpSecurity::None),
        None,
        &email(),
        report,
    )
    .await
    .unwrap();
    let received = smtp.message().await.unwrap();
    assert!(received.authenticated(), "{}", received.transcript());

    let told = lines(&steps);
    let order = [
        "info: Looking up 127.0.0.1",
        "ok: Connected to 127.0.0.1:",
        "server: 220 test.localhost ESMTP",
        "client: EHLO",
        "server: 250-AUTH PLAIN LOGIN XOAUTH2",
        "info: Signing in as `ada@example.com` (PLAIN)",
        "client: AUTH PLAIN ********",
        "ok: Signed in",
        "client: MAIL FROM:<saltcorn@example.com>",
        "client: RCPT TO:<ada@example.com>",
        "client: DATA",
        "server: 354",
        "client: [the message, ",
        "client: .",
        "server: 250 Ok: queued",
        "ok: The server accepted the message",
    ];
    let mut at = 0;
    for expected in order {
        let found = told[at..]
            .find(expected)
            .unwrap_or_else(|| panic!("`{expected}` not after byte {at} in:\n{told}"));
        at += found + expected.len();
    }
    // Neither the password nor its base64 is ever told.
    assert!(!told.contains("pässword"), "{told}");
    assert!(!told.contains("AGFkYUBleGFtcGxlLmNvbQBz"), "{told}");
    // The message body is a size, not its text.
    assert!(!told.contains("Hello."), "{told}");
    assert!(!told.contains("error:"), "{told}");
}

/// Implicit TLS against a server that speaks in the clear — the 465/587
/// mix-up — stops at the handshake and says which setting to change.
#[tokio::test]
async fn tls_against_a_plain_server_stops_at_the_handshake() {
    let smtp = TestSmtp::start().await.unwrap();
    let (report, steps) = recorder();
    let err = send_smtp_traced(
        &settings(smtp.port(), SmtpSecurity::Tls),
        None,
        &email(),
        report,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("starting TLS"), "{err}");
    assert!(err.contains("STARTTLS"), "{err}");
    let told = lines(&steps);
    assert!(told.contains("info: Starting TLS (implicit"), "{told}");
    assert!(told.ends_with(&format!("error: {err}")), "{told}");
}

/// STARTTLS on a server that does not offer it is refused there, after the
/// server's EHLO answer has been shown.
#[tokio::test]
async fn starttls_on_a_server_without_it_is_named() {
    let smtp = TestSmtp::start().await.unwrap();
    let (report, steps) = recorder();
    let err = send_smtp_traced(
        &settings(smtp.port(), SmtpSecurity::StartTls),
        None,
        &email(),
        report,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("does not offer STARTTLS"), "{err}");
    let told = lines(&steps);
    assert!(told.contains("server: 250 SMTPUTF8"), "{told}");
}

/// A server that hangs up before greeting is told as that, with the other
/// kind of TLS suggested.
#[tokio::test]
async fn a_server_that_hangs_up_is_named_at_the_greeting() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = listener.accept().await;
    });
    let (report, steps) = recorder();
    let err = send_smtp_traced(
        &settings(port, SmtpSecurity::StartTls),
        None,
        &email(),
        report,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("greeting"), "{err}");
    assert!(err.contains("implicit TLS"), "{err}");
    assert!(lines(&steps).contains("info: Waiting for the server's greeting"));
}

/// Nothing listening: the connection step fails, naming host and port.
#[tokio::test]
async fn nothing_listening_is_named_at_the_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (report, _steps) = recorder();
    let err = send_smtp_traced(&settings(port, SmtpSecurity::None), None, &email(), report)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("could not connect to the mail server `127.0.0.1`"),
        "{err}"
    );
    assert!(err.contains(&port.to_string()), "{err}");
}
