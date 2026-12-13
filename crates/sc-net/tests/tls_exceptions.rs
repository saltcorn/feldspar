//! `insecure_tls_hosts` against a **real TLS handshake** (issue #82): a
//! self-signed HTTPS server on loopback stands in for the firewall with an
//! expired certificate, and answers `401` the way it did to `curl -k`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own server and tasks"
)]

use reqwest::{Method, Url};
use sc_net::test_tls::{UNAUTHORIZED, redirect_to, self_signed_server};
use sc_net::{Outbound, Redirects, TlsExceptions, Verify};

fn plain(builder: reqwest::ClientBuilder) -> sc_error::Result<reqwest::Client> {
    builder
        .build()
        .map_err(|e| sc_error::Error::config(e.to_string()))
}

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
    let redirecting = self_signed_server(redirect_to(&format!("https://localhost:{port}/"))).await;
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

#[tokio::test]
async fn a_request_that_skips_verification_reaches_a_host_not_on_the_list() {
    // `rejectUnauthorized: false` from a code body: the list is empty, and the
    // request still gets the endpoint's own 401.
    let port = self_signed_server(UNAUTHORIZED.to_owned()).await;
    let url = Url::parse(&format!(
        "https://127.0.0.1:{port}/check_mk/api/1.0/version"
    ))
    .unwrap();
    let client =
        Outbound::with_exceptions(plain, Redirects::Follow(10), TlsExceptions::default()).unwrap();
    assert!(!client.skips_verification(&url));
    let response = client
        .request_with(Method::GET, url.clone(), Verify::Skip)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 401);

    // The default, on the same client, still verifies.
    let e = client
        .request_with(Method::GET, url.clone(), Verify::Listed)
        .unwrap()
        .send()
        .await
        .unwrap_err();
    let said = sc_net::transport_failure(&url, &e);
    assert!(said.contains("was not accepted"), "{said}");
}

#[tokio::test]
async fn a_request_that_skips_verification_follows_its_whole_redirect_chain() {
    // Unlike the list's client, which refuses a hop off the list: the request
    // was asked for unverified, so every hop is.
    let target = self_signed_server(UNAUTHORIZED.to_owned()).await;
    let redirecting =
        self_signed_server(redirect_to(&format!("https://localhost:{target}/landed"))).await;
    let client = Outbound::with_exceptions(
        plain,
        Redirects::Follow(10),
        TlsExceptions::parse(&["127.0.0.1"]).unwrap(),
    )
    .unwrap();
    let url = Url::parse(&format!("https://127.0.0.1:{redirecting}/")).unwrap();
    let response = client
        .request_with(Method::GET, url, Verify::Skip)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 401);
    assert_eq!(
        response.url().as_str(),
        format!("https://localhost:{target}/landed")
    );
}

#[tokio::test]
async fn a_request_that_skips_verification_keeps_the_redirect_limit() {
    // A relative `location` sends every request back to the same server: a
    // loop, which must end at the limit rather than run forever.
    let looping = self_signed_server(redirect_to("/again")).await;
    let client =
        Outbound::with_exceptions(plain, Redirects::Follow(3), TlsExceptions::default()).unwrap();
    let url = Url::parse(&format!("https://127.0.0.1:{looping}/")).unwrap();
    let e = client
        .request_with(Method::GET, url, Verify::Skip)
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert!(e.is_redirect(), "{}", sc_error::format_causes(&e));
}
