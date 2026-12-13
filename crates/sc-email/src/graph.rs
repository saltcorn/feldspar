//! Microsoft Graph's `sendMail` (`smtp_auth_method = "microsoft_graph"`).
//!
//! For a Microsoft 365 tenant where SMTP AUTH is turned off, which is the
//! default for new tenants: the message is posted as JSON to
//! `https://graph.microsoft.com/v1.0/me/sendMail` with an OAuth 2.0 access
//! token, and sent from the mailbox that authorized it (`/me`). It is chosen by
//! the setting, never by recognising a Microsoft host name.
//!
//! The message is the same [`Email`] SMTP sends: every recipient in its own
//! header, the HTML body when there is one (Graph carries one body, and HTML is
//! what a message with both is read as) and the attachments as file
//! attachments. The `from` is set, so a mailbox that may not send as the
//! configured address is refused by Graph with an error naming it rather than
//! sent from somewhere else.

use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use sc_config::Mailbox;
use sc_error::{Error, Result};
use serde_json::{Value as Json, json};

use crate::{Email, Mailer};

/// Where Graph sends a message from the signed-in mailbox.
pub const GRAPH_SEND_MAIL_URL: &str = "https://graph.microsoft.com/v1.0/me/sendMail";

/// How long Graph has to accept a message.
const GRAPH_TIMEOUT: Duration = Duration::from_secs(60);

/// The most of an error response that is read.
const ERROR_LIMIT: usize = 64 * 1024;

/// A transport that posts to Graph's `sendMail` with one access token.
pub struct GraphMailer {
    endpoint: String,
    access_token: sc_error::Secret<String>,
    from: Mailbox,
}

impl GraphMailer {
    /// Send to [`GRAPH_SEND_MAIL_URL`] with `access_token`, as `from` when a
    /// message names nobody else.
    pub fn new(access_token: String, from: Mailbox) -> GraphMailer {
        GraphMailer::at(GRAPH_SEND_MAIL_URL, access_token, from)
    }

    /// [`new`](GraphMailer::new), sending to `endpoint` instead: a Graph
    /// stand-in under test.
    pub fn at(endpoint: &str, access_token: String, from: Mailbox) -> GraphMailer {
        GraphMailer {
            endpoint: endpoint.to_owned(),
            access_token: access_token.into(),
            from,
        }
    }
}

/// An [`Email`] as the body of Graph's `sendMail`.
///
/// Public, as [`build_message`](crate::build_message) is, so a test asserts
/// the structure that is sent rather than a reimplementation of it.
pub fn graph_message(email: &Email) -> Result<Json> {
    email.check()?;
    let recipients =
        |list: &[Mailbox]| -> Json { list.iter().map(graph_address).collect::<Vec<_>>().into() };
    let (content_type, content) = match (&email.html, &email.text) {
        (Some(html), _) => ("HTML", html.as_str()),
        (None, Some(text)) => ("Text", text.as_str()),
        (None, None) => return Err(Error::invalid("an email needs a body")),
    };
    let mut message = json!({
        "subject": email.subject,
        "body": { "contentType": content_type, "content": content },
        "from": graph_address(&email.from),
        "toRecipients": recipients(&email.to),
        "ccRecipients": recipients(&email.cc),
        "bccRecipients": recipients(&email.bcc),
    });
    if !email.attachments.is_empty() {
        let engine = base64::engine::general_purpose::STANDARD;
        message["attachments"] = email
            .attachments
            .iter()
            .map(|file| {
                json!({
                    "@odata.type": "#microsoft.graph.fileAttachment",
                    "name": file.filename,
                    "contentType": file.content_type,
                    "contentBytes": engine.encode(&file.bytes),
                })
            })
            .collect::<Vec<_>>()
            .into();
    }
    Ok(json!({ "message": message, "saveToSentItems": true }))
}

/// One mailbox as Graph's `recipient`.
fn graph_address(mailbox: &Mailbox) -> Json {
    match &mailbox.name {
        Some(name) => json!({ "emailAddress": { "address": mailbox.address, "name": name } }),
        None => json!({ "emailAddress": { "address": mailbox.address } }),
    }
}

#[async_trait]
impl Mailer for GraphMailer {
    async fn sender(&self) -> Result<Mailbox> {
        Ok(self.from.clone())
    }

    async fn send(&self, email: &Email) -> Result<()> {
        let body = graph_message(email)?;
        let http = sc_net::client_builder()
            .timeout(GRAPH_TIMEOUT)
            .user_agent("Saltcorn Feldspar")
            .build()
            .map_err(|e| Error::msg(format!("could not reach Microsoft Graph: {e}")))?;
        let response = http
            .post(&self.endpoint)
            .bearer_auth(self.access_token.expose())
            .json(&body)
            .send()
            .await
            .map_err(|e| Error::msg(format!("could not reach Microsoft Graph: {e}")))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let bytes = sc_net::read_body(response, sc_net::ByteLimit::bytes(ERROR_LIMIT))
            .await
            .unwrap_or_default();
        let answer: Json = serde_json::from_slice(&bytes).unwrap_or(Json::Null);
        // Graph's own words: `ErrorSendAsDenied` and an expired token are
        // different problems with different fixes.
        let why = match (
            answer.pointer("/error/code").and_then(Json::as_str),
            answer.pointer("/error/message").and_then(Json::as_str),
        ) {
            (Some(code), Some(message)) => format!("{code}: {message}"),
            (Some(code), None) => code.to_owned(),
            (None, Some(message)) => message.to_owned(),
            (None, None) => String::from_utf8_lossy(&bytes).trim().to_owned(),
        };
        Err(Error::msg(format!(
            "Microsoft Graph rejected the message (status {status}): {why}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_config::parse_mailbox;

    #[test]
    fn a_text_only_message_is_sent_as_text_with_no_attachments_key() {
        let mut email = Email::new(parse_mailbox("ada@example.com").unwrap());
        email.cc = vec![parse_mailbox("\"Lovelace, Ada\" <ada2@example.com>").unwrap()];
        email.subject = "Hi".to_owned();
        email.text = Some("Plain.".to_owned());
        let body = graph_message(&email).unwrap();
        assert_eq!(
            body["message"]["body"],
            json!({ "contentType": "Text", "content": "Plain." })
        );
        assert_eq!(
            body["message"]["ccRecipients"],
            json!([{ "emailAddress": { "address": "ada2@example.com", "name": "Lovelace, Ada" } }])
        );
        assert_eq!(body["message"]["toRecipients"], json!([]));
        assert!(body["message"].get("attachments").is_none());
        // No body at all is refused before anything is sent.
        email.text = None;
        assert!(graph_message(&email).is_err());
    }
}
