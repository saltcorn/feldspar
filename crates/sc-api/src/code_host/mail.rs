//! `mail` — sending an email from a code body.
//!
//! A code body reaches the transport through the `db` host, as `op: "mail"`
//! requests, for `llm`'s reason: it is the same seam in every language, bounded
//! by the same call budget, and a body with no `db` has no `mail`.
//!
//! ```json
//! { "op": "mail", "what": "send", "to": ["Ada <ada@example.com>"], "cc": [], "bcc": [],
//!   "from": null, "subject": "Board papers", "text": "…", "html": "<p>…</p>",
//!   "attachments": [{ "filename": "agenda.txt", "content_type": "text/plain",
//!                     "base64": "…" },
//!                   { "file": { "store": "papers", "path": "2026/12/minutes.pdf",
//!                               "authority": "default" } }] }
//! ```
//!
//! # Values, not templates
//!
//! This is the other half of `send_email`, not a second copy of it. The action
//! is configured with **templates**, written once in a trigger, rendered over
//! the event; a body already has the finished values, and putting them through
//! a template step again is how `{{! payload.html }}` came to be the only way
//! to send markup a body built. Here nothing is interpolated: what arrives is
//! what is sent. The escaping happened in the guest, where the values were
//! put into markup — the `html` tag escapes what it inserts, and the prelude
//! refuses a plain string as `html`, so markup that nothing escaped is
//! `html.raw(…)` written where the body says so. The host cannot tell the two
//! apart and does not try: a code body is admin-authored, and the tag is there
//! to make the safe way the easy one, not to police the author.
//!
//! # The transport
//!
//! The context's own — the one a `send_email` action in the same run would be
//! handed ([`TableHost::with_mailer`]) — so a checklist run's outbox withholds a
//! body's messages as it withholds the action's, and a message goes out through
//! Settings → Email. The from-address is the transport's unless the message
//! names one.
//!
//! An email is **not transactional**: a workflow step that sends and is then
//! rolled back has still sent. That is a property of email, said here so it is
//! said somewhere.
//!
//! # `preview`
//!
//! The same checks and the same message, not sent: what a body would send,
//! bodies included, so a mistake in the markup is visible before anybody
//! receives it. It needs no transport — the from-address is `null` where the
//! message names none and the installation has no sender to ask.
//!
//! Refused on a [`viewer_only`](super::TableHost::viewer_only) host: the code
//! that renders a page runs at its viewer's authority, and sending mail is the
//! installation's to do.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sc_config::{Mailbox, parse_mailbox};
use sc_email::{Attachment, Email, parse_recipients};
use sc_error::{Error, Result};
use serde_json::{Value as Json, json};

use super::TableHost;
use super::files::{HandleRead, read_handle};

/// The largest attachment one message carries — `send_email`'s bound, for its
/// reason: a provider caps a whole message at around 25 MB, and base64 makes a
/// file a third bigger on the way in.
pub const CODE_MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// One `mail` request, as the prelude builds it.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MailPlan {
    /// Always `mail`; read before the plan is.
    #[allow(dead_code)]
    op: String,
    /// `send` or `preview`.
    what: String,
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    bcc: Vec<String>,
    #[serde(default)]
    from: Option<String>,
    subject: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    html: Option<String>,
    #[serde(default)]
    attachments: Vec<AttachmentPlan>,
}

/// One attachment: bytes the body made, or a file handle for the host to read.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachmentPlan {
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    base64: Option<String>,
    #[serde(default)]
    file: Option<Json>,
}

/// Answer one `mail` request of `host`'s run.
pub(super) async fn answer(host: &TableHost<'_>, request: Json) -> Result<Json> {
    let plan: MailPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this mail request is not one the server understands: {e}"
        ))
    })?;
    let call = match plan.what.as_str() {
        "send" => "mail.send()",
        "preview" => "mail.preview()",
        other => {
            return Err(Error::invalid(format!(
                "`mail` has no `{other}`; it has send, preview"
            )));
        }
    };
    if host.viewer_only {
        return Err(Error::invalid(format!(
            "{call} is not available here: this code runs at its viewer's authority, and \
             sending mail is the installation's to do (use it in a trigger, a workflow step \
             or a custom query)"
        )));
    }
    let sending = plan.what == "send";
    // Asked first when sending, as `send_email` asks: an installation with no
    // transport is one error pointing at the screen that fixes it.
    let mailer = match (&host.mailer, sending) {
        (Some(mailer), _) => Some(mailer),
        (None, false) => None,
        (None, true) => {
            return Err(Error::config(
                "mail.send(): there is no mail transport here; set one up in Settings → Email",
            ));
        }
    };
    let from = match plan
        .from
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            Some(parse_mailbox(raw).map_err(|e| Error::invalid(format!("{call}'s from: {e}")))?)
        }
        None => match mailer {
            Some(mailer) => Some(mailer.sender().await?),
            None => None,
        },
    };
    let mut email = Email::new(from.clone().unwrap_or_else(placeholder_sender));
    email.to = recipients(call, "to", &plan.to)?;
    email.cc = recipients(call, "cc", &plan.cc)?;
    email.bcc = recipients(call, "bcc", &plan.bcc)?;
    email.subject = plan.subject;
    email.text = plan.text;
    email.html = plan.html;
    email.attachments = attachments(host, call, plan.attachments).await?;
    email
        .check()
        .map_err(|e| Error::invalid(format!("{call}: {e}")))?;

    let mut out = json!({
        "from": from.as_ref().map(Mailbox::to_header),
        "to": addresses(&email.to),
        "cc": addresses(&email.cc),
        "bcc": addresses(&email.bcc),
        "subject": email.subject,
        "attachments": email
            .attachments
            .iter()
            .map(|a| json!({ "filename": a.filename, "content_type": a.content_type,
                             "bytes": a.bytes.len() }))
            .collect::<Vec<_>>(),
    });
    match mailer {
        Some(mailer) if sending => {
            mailer
                .send(&email)
                .await
                .map_err(|e| Error::invalid(format!("{call}: {e}")))?;
            out["sent"] = json!(true);
        }
        _ => {
            // The whole message, which is what a preview is for.
            out["sent"] = json!(false);
            out["text"] = json!(email.text);
            out["html"] = json!(email.html);
        }
    }
    Ok(out)
}

/// What an unsent preview is built from when there is no address to send as.
/// Never sent: a send has a transport, and a transport has a sender.
fn placeholder_sender() -> Mailbox {
    Mailbox {
        name: None,
        address: "preview@localhost".to_owned(),
    }
}

/// One header's addresses: each item may itself be a comma-separated list.
fn recipients(call: &str, header: &str, raw: &[String]) -> Result<Vec<Mailbox>> {
    let mut out = Vec::new();
    for item in raw {
        out.extend(
            parse_recipients(item)
                .map_err(|e| Error::invalid(format!("{call}'s {header}: {e}")))?,
        );
    }
    Ok(out)
}

fn addresses(mailboxes: &[Mailbox]) -> Vec<String> {
    mailboxes.iter().map(Mailbox::to_header).collect()
}

/// The attachments, bytes decoded and files read, each bounded.
async fn attachments(
    host: &TableHost<'_>,
    call: &str,
    plans: Vec<AttachmentPlan>,
) -> Result<Vec<Attachment>> {
    let mut out = Vec::with_capacity(plans.len());
    for (i, plan) in plans.into_iter().enumerate() {
        let setting = format!("{call}'s attachments[{i}]");
        let (bytes, name) = match (plan.base64, plan.file) {
            (Some(b64), None) => {
                let bytes = BASE64
                    .decode(b64.as_bytes())
                    .map_err(|e| Error::invalid(format!("{setting}: {e}")))?;
                (bytes, None)
            }
            (None, Some(file)) => {
                let (bytes, name) = read_handle(
                    host,
                    file,
                    CODE_MAX_ATTACHMENT_BYTES,
                    HandleRead {
                        setting: &setting,
                        call,
                        verb: "attach",
                        bounded: "an attachment is",
                    },
                )
                .await?;
                (bytes, Some(name))
            }
            _ => {
                return Err(Error::invalid(format!(
                    "{setting} is {{ filename, content, contentType }} or a file handle"
                )));
            }
        };
        if bytes.len() > CODE_MAX_ATTACHMENT_BYTES {
            return Err(Error::invalid(format!(
                "{setting} is {} MB, and an attachment is at most {} MB",
                bytes.len() / (1024 * 1024),
                CODE_MAX_ATTACHMENT_BYTES / (1024 * 1024)
            )));
        }
        let filename = plan
            .filename
            .filter(|f| !f.trim().is_empty())
            .or(name)
            .ok_or_else(|| Error::invalid(format!("{setting} needs a filename")))?;
        let content_type = match plan.content_type.filter(|c| !c.trim().is_empty()) {
            Some(given) => given,
            None => sc_files::mime_for_path(&filename)
                .unwrap_or_else(|| "application/octet-stream".to_owned()),
        };
        out.push(Attachment {
            filename,
            content_type,
            bytes,
        });
    }
    Ok(out)
}
