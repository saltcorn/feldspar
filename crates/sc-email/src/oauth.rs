//! The access token an OAuth 2.0 transport sends with (`smtp_auth_method`
//! `oauth2` or `microsoft_graph`).
//!
//! The admin's consent is not this module's: Settings → Email's *Authorize*
//! runs the server's consent flow, which stores the tokens it was granted in
//! [`SMTP_OAUTH_TOKENS`](sc_config::SMTP_OAUTH_TOKENS). What is here is what a
//! send needs from them — the access token, renewed with the refresh token at
//! the provider's token endpoint when it lapses within [`REFRESH_MARGIN`], and
//! written back so the next send has it.
//!
//! One renewal at a time: two messages sent together would otherwise each
//! spend the refresh token, and a provider that rotates refresh tokens
//! (Microsoft does) honours only the first.

use std::time::Duration;

use sc_catalog::Catalog;
use sc_config::{OAuthClient, OAuthTokens};
use sc_error::{Error, Result};
use serde_json::Value as Json;

/// Renew an access token that lapses within this long, so it cannot lapse
/// between being read and being used.
pub const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

/// How long the token endpoint has to answer.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(20);

/// The most of a token response that is read.
const RESPONSE_LIMIT: usize = 256 * 1024;

/// What the admin is told to do when there is no usable consent.
const AUTHORIZE_AGAIN: &str = "press Authorize in Settings → Email";

/// Held while a renewal is under way.
static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The access token to send with now: the stored one while it is good, else a
/// renewed one (stored for the next send).
pub async fn access_token(catalog: &Catalog, client: &OAuthClient) -> Result<String> {
    let margin = chrono::Duration::from_std(REFRESH_MARGIN).unwrap_or_default();
    let tokens = authorized(catalog, client).await?;
    if tokens.good_for(margin) {
        return Ok(tokens.access_token.expose().clone());
    }
    let _renewing = RENEWING.lock().await;
    // Another send may have renewed it while this one waited.
    let tokens = authorized(catalog, client).await?;
    if tokens.good_for(margin) {
        return Ok(tokens.access_token.expose().clone());
    }
    let Some(refresh_token) = &tokens.refresh_token else {
        return Err(Error::invalid(format!(
            "the email access token has expired and the provider granted no refresh token to \
             renew it; add `offline_access` to the OAuth scopes and {AUTHORIZE_AGAIN}"
        )));
    };
    let response = renew(client, refresh_token.expose()).await?;
    let renewed = OAuthTokens::from_response(&response, &client.client_id, Some(&tokens))?;
    sc_config::store_oauth_tokens(catalog, &renewed).await?;
    Ok(renewed.access_token.expose().clone())
}

/// The stored tokens, when they were granted to `client`.
async fn authorized(catalog: &Catalog, client: &OAuthClient) -> Result<OAuthTokens> {
    let tokens = sc_config::oauth_tokens(catalog).await?.ok_or_else(|| {
        Error::invalid(format!(
            "sending email is not authorized yet: save the OAuth settings, then \
             {AUTHORIZE_AGAIN}"
        ))
    })?;
    if tokens.client_id != client.client_id {
        return Err(Error::invalid(format!(
            "sending email was authorized for another OAuth client id; {AUTHORIZE_AGAIN}"
        )));
    }
    Ok(tokens)
}

/// One renewal at the token endpoint: the token response, or why not.
async fn renew(client: &OAuthClient, refresh_token: &str) -> Result<Json> {
    let http = sc_net::client_builder()
        .timeout(PROVIDER_TIMEOUT)
        .user_agent("Saltcorn Feldspar")
        .build()
        .map_err(|e| Error::msg(format!("could not reach the OAuth provider: {e}")))?;
    let mut body = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client.client_id.as_str()),
    ];
    if !client.scopes.is_empty() {
        body.push(("scope", client.scopes.as_str()));
    }
    if !client.client_secret.is_empty() {
        body.push(("client_secret", client.client_secret.expose_str()));
    }
    let response = http
        .post(&client.token_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(form(&body))
        .send()
        .await
        .map_err(|e| {
            Error::msg(format!(
                "could not reach the OAuth token endpoint `{}`: {e}",
                client.token_url
            ))
        })?;
    let status = response.status();
    let bytes = sc_net::read_body(response, sc_net::ByteLimit::bytes(RESPONSE_LIMIT))
        .await
        .map_err(|e| Error::msg(format!("reading the OAuth provider's answer: {e}")))?;
    let answer: Json = serde_json::from_slice(&bytes).unwrap_or(Json::Null);
    if answer.get("access_token").and_then(Json::as_str).is_some() {
        return Ok(answer);
    }
    let error = answer.get("error").and_then(Json::as_str);
    let why = answer
        .get("error_description")
        .and_then(Json::as_str)
        .or(error)
        .map_or_else(|| format!("status {status}"), str::to_owned);
    Err(Error::msg(if error == Some("invalid_grant") {
        format!(
            "the OAuth provider refused to renew the email access token (invalid_grant: {why}): \
             the consent was withdrawn or has expired; {AUTHORIZE_AGAIN}"
        )
    } else {
        format!("the OAuth provider did not renew the email access token: {why}")
    }))
}

/// `application/x-www-form-urlencoded`.
fn form(pairs: &[(&str, &str)]) -> String {
    let encode = |value: &str| {
        let mut out = String::new();
        for b in value.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char);
                }
                b' ' => out.push('+'),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_is_percent_encoded() {
        assert_eq!(
            form(&[
                ("scope", "offline_access https://x/Mail.Send"),
                ("a&b", "=")
            ]),
            "scope=offline_access+https%3A%2F%2Fx%2FMail.Send&a%26b=%3D"
        );
    }
}
