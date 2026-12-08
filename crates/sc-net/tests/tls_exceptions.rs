//! `insecure_tls_hosts` against a **real TLS handshake** (issue #82): a
//! self-signed HTTPS server on loopback stands in for the firewall with an
//! expired certificate, and answers `401` the way it did to `curl -k`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own server and tasks"
)]

use std::sync::Arc;

use reqwest::{Method, Url};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use sc_net::{Outbound, Redirects, TlsExceptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A self-signed HTTPS server on `127.0.0.1` that answers every request with
/// `answer` (a status line and headers); its port.
async fn self_signed_server(answer: String) -> u16 {
    let own = rcgen::generate_simple_self_signed(vec!["fw.test".to_owned()]).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![own.cert.der().clone()],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(own.key_pair.serialize_der())),
    )
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let answer = answer.clone();
            tokio::spawn(async move {
                // A client that refuses the certificate ends it here.
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let mut seen = Vec::new();
                let mut buf = [0u8; 1024];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => seen.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = tls.write_all(answer.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    port
}

fn plain(builder: reqwest::ClientBuilder) -> sc_error::Result<reqwest::Client> {
    builder
        .build()
        .map_err(|e| sc_error::Error::config(e.to_string()))
}

const UNAUTHORIZED: &str =
    "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";

#[tokio::test]
async fn a_listed_host_is_reached_and_an_unlisted_one_is_refused_by_its_certificate() {
    let port = self_signed_server(UNAUTHORIZED.to_owned()).await;
    let url = Url::parse(&format!(
        "https://127.0.0.1:{port}/check_mk/api/1.0/version"
    ))
    .unwrap();

    // On the list: the response, which is the endpoint's own 401.
    let listed = Outbound::with_exceptions(
        plain,
        Redirects::Follow(10),
        TlsExceptions::parse(&["127.0.0.0/8"]).unwrap(),
    )
    .unwrap();
    assert!(listed.skips_verification(&url));
    let response = listed
        .request(Method::GET, url.clone())
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 401);

    // Not on it: refused, and the error says it was the certificate and which
    // setting changes that, rather than only "error sending request".
    let verifying =
        Outbound::with_exceptions(plain, Redirects::Follow(10), TlsExceptions::default()).unwrap();
    let e = verifying
        .request(Method::GET, url.clone())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    let said = sc_net::transport_failure(&url, &e);
    assert!(
        said.contains("TLS certificate of 127.0.0.1 was not accepted"),
        "{said}"
    );
    assert!(said.contains("insecure_tls_hosts"), "{said}");
}

#[tokio::test]
async fn an_unverified_request_is_not_followed_off_the_list() {
    // The listed host redirects to a name that is not on the list: following
    // it would send the request there unverified.
    let port = self_signed_server(String::new()).await;
    let redirecting = self_signed_server(format!(
        "HTTP/1.1 302 Found\r\nlocation: https://localhost:{port}/\r\ncontent-length: 0\r\n\
         connection: close\r\n\r\n"
    ))
    .await;
    let client = Outbound::with_exceptions(
        plain,
        Redirects::Follow(10),
        TlsExceptions::parse(&["127.0.0.1"]).unwrap(),
    )
    .unwrap();
    let url = Url::parse(&format!("https://127.0.0.1:{redirecting}/")).unwrap();
    let e = client
        .request(Method::GET, url)
        .unwrap()
        .send()
        .await
        .unwrap_err();
    let said = sc_error::format_causes(&e);
    assert!(said.contains("not in insecure_tls_hosts"), "{said}");
}

#[test]
fn the_process_list_is_empty_until_the_server_installs_one() {
    // The only test in this binary that touches the process's list.
    let url = Url::parse("https://fw-bca.camdata.de:8081/").unwrap();
    let client = Outbound::new(plain, Redirects::None).unwrap();
    assert!(!client.skips_verification(&url));
    sc_net::set_tls_exceptions(TlsExceptions::parse(&["*.camdata.de"]).unwrap());
    // Read at every request: a client built before the list was installed
    // sees it.
    assert!(client.skips_verification(&url));
    sc_net::set_tls_exceptions(TlsExceptions::default());
}
