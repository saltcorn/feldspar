//! Send test email with every step pushed as it happens (Settings → Email).
//!
//! `POST /api/settings/email/test` answers once, when the server has accepted
//! the message or refused it — and a server that accepts the connection and
//! then says nothing leaves that request, and the admin's button, waiting with
//! no word of where. The button opens this socket instead: the server sends the
//! message on the socket's own connection and pushes each step of the SMTP
//! conversation as it happens ([`sc_email::send_traced`]) — the lookup, the
//! connection, the TLS handshake, every line the server says, the sign-in, the
//! send — so the admin sees the step it stopped at.
//!
//! ## The protocol
//!
//! Nothing comes in. What goes out, as JSON text frames:
//!
//! - `{"type":"step","kind":"info|ok|error|client|server","text":"…"}` — one
//!   per step, in order. Credentials are never in one.
//! - `{"type":"finished","sent_to":"…"}` — once, last, when the server accepted
//!   the message; then the socket closes normally.
//! - `{"type":"failed","error":"…"}` — instead, when it did not (or there was
//!   nothing to send: no transport stored, nobody to send to).
//!
//! The send is its own task: a tab closed halfway stops the frames, not the
//! send. A request that is not an admin's, or from another origin, is refused
//! with a status before the upgrade (`router.rs`).

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use sc_catalog::Catalog;
use sc_email::Step;
use sc_error::Result;
use serde_json::{Value as Json, json};
use tokio::sync::mpsc;

/// The socket twin of `POST /api/settings/email/test`; `?to=` is its `to`.
pub const TEST_EMAIL_LIVE_ROUTE: &str = "/api/settings/email/test/live";

/// Steps queued for a slow watcher. A whole conversation is a few dozen.
const STEP_QUEUE: usize = 1024;

/// Serve one test-message socket. The caller has established that the
/// request is an admin's from this host.
pub(crate) fn test_email_upgrade(
    ws: WebSocketUpgrade,
    catalog: Arc<Catalog>,
    to: Option<String>,
    own: Option<String>,
    session: crate::admin_session::AdminWatch,
) -> axum::response::Response {
    crate::ws::upgrade(ws, crate::ws::LISTEN_ONLY, move |socket| async move {
        let (steps, heard) = mpsc::channel(STEP_QUEUE);
        let send = sc_catalog::spawn_scoped(send(catalog, to, own, steps));
        session.guard(follow(socket, heard, send)).await;
    })
}

/// The send itself, its steps into `steps` until it is done (which drops it).
async fn send(
    catalog: Arc<Catalog>,
    to: Option<String>,
    own: Option<String>,
    steps: mpsc::Sender<Step>,
) -> Result<String> {
    let (settings, email, to) =
        crate::handlers::settings::test_email(&catalog, to.as_deref(), own.as_deref()).await?;
    // Whether or not anyone is still watching: the send goes on.
    let report: sc_email::Reporter = Arc::new(move |step| {
        // A send is a few dozen steps; a watcher so far behind that this
        // fills misses some rather than holding the send up.
        let _ = steps.try_send(step);
    });
    sc_email::send_traced(&catalog, &settings, &email, report).await?;
    Ok(to)
}

/// Send the steps as they come, then the result.
async fn follow(
    mut socket: WebSocket,
    mut heard: mpsc::Receiver<Step>,
    send_task: tokio::task::JoinHandle<Result<String>>,
) {
    loop {
        tokio::select! {
            step = heard.recv() => match step {
                Some(step) => {
                    if frame(&mut socket, &step_frame(&step)).await.is_err() {
                        return;
                    }
                }
                // The send has dropped its end: it is over.
                None => break,
            },
            message = socket.recv() => match message {
                None | Some(Err(_) | Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            },
        }
    }
    let last = match send_task.await {
        Ok(Ok(to)) => json!({ "type": "finished", "sent_to": to }),
        Ok(Err(e)) => json!({ "type": "failed", "error": e.to_string() }),
        Err(e) => json!({ "type": "failed", "error": format!("the send stopped: {e}") }),
    };
    let _ = frame(&mut socket, &last).await;
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: close_code::NORMAL,
            reason: "the test message is done".into(),
        })))
        .await;
}

fn step_frame(step: &Step) -> Json {
    json!({ "type": "step", "kind": step.kind.as_str(), "text": step.text })
}

async fn frame(socket: &mut WebSocket, frame: &Json) -> std::result::Result<(), axum::Error> {
    socket.send(Message::Text(frame.to_string().into())).await
}
