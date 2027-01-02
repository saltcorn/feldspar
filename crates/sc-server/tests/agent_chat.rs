//! Phase 4 integration test: the admin **chat socket** (§11.4), driven end to
//! end against a scripted provider.
//!
//! Like the language-server route, this cannot be tested with
//! `tower::ServiceExt::oneshot`: the whole subject is what happens *after* the
//! `101 Switching Protocols`, so these tests bind a real listener and connect a
//! real WebSocket client to it.
//!
//! **No vendor and no token** (decision 7). The provider is
//! `sc_agent::testing::FakeProvider` behind the [`sc_agent::ProviderConnector`] seam, so
//! everything under test — the loop, the tool dispatch, the run rows, the socket
//! — is the production code, and only what answers is scripted.
//!
//! What each test is for:
//!
//! 1. **Who may open it.** Anonymous and non-admin are refused before the
//!    upgrade, with a status, because that is the one refusal a browser can read.
//! 2. **A whole turn.** Text arrives as deltas in order, a tool call arrives with
//!    its arguments and is followed by its result, and `done` carries the run —
//!    which is then in the history, with the transcript in it.
//! 3. **A failure is an event.** A provider that refuses produces an `error` on
//!    an **open** socket, and the run is `failed` with the reason on the row.
//! 4. **A stop leaves a readable run.** Abort ends the turn, the run is
//!    `aborted`, and what the agent had already done is still in its context.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own servers, tasks and channels; the replacements are for production paths"
)]

use crate::support::{Socket, send};
use sc_types::Role;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use futures::StreamExt;
use sc_agent::testing::{FakeProvider, Reply};
use sc_agent::{Agent, EnabledTrait, RunState};
use sc_auth::{SessionStore, User};
use sc_catalog::{Catalog, DataField};
use sc_error::Result;
use sc_llm::{ConnectedModel, LlmProvider};
use sc_server::{
    AGENT_CHAT_ROUTE, AgentServices, AppMounts, SESSION_COOKIE, ServerConfig, admin_handlers,
    build_router_with_apps,
};
use sc_test_harness::{TestDb, TestServer};
use sc_types::{BasicType, TypeRef};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use uuid::Uuid;

/// How long a test waits for an event that should arrive promptly.
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

// --- the scripted provider, behind the production seam -----------------------

/// A [`sc_agent::ProviderConnector`] that hands out one scripted provider, whatever agent
/// asks. The seam decision 7 exists for: the loop, the traits and the socket are
/// the real ones, and only the model is a script.
struct Scripted(Arc<FakeProvider>);

#[async_trait]
impl sc_agent::ProviderConnector for Scripted {
    async fn connect(
        &self,
        _catalog: &Catalog,
        _agent: &Agent,
        _role: sc_agent::ModelRole,
    ) -> Result<ConnectedModel> {
        Ok(ConnectedModel::unconfigured(
            Arc::clone(&self.0) as Arc<dyn LlmProvider>
        ))
    }
}

/// A connector that cannot produce a provider at all — a key that was never
/// configured, an endpoint that is gone. The failure a chat has to render before
/// a single delta exists.
struct Unreachable;

#[async_trait]
impl sc_agent::ProviderConnector for Unreachable {
    async fn connect(
        &self,
        _catalog: &Catalog,
        _agent: &Agent,
        _role: sc_agent::ModelRole,
    ) -> Result<ConnectedModel> {
        Err(sc_error::Error::msg("401 invalid x-api-key"))
    }
}

// --- the server under test ---------------------------------------------------

/// A running server, its address, the sessions to connect with, and the catalog
/// the runs land in.
struct Server {
    addr: std::net::SocketAddr,
    admin: String,
    public: String,
    catalog: Arc<Catalog>,
    sessions: Arc<SessionStore>,
    _db: TestDb,
}

impl Server {
    /// Open the chat socket as the given session.
    async fn connect(&self, session: Option<&str>) -> std::result::Result<Socket, WsError> {
        connect_to(self.addr, session).await
    }
}

/// Open the chat socket at `addr` as the given session.
async fn connect_to(
    addr: std::net::SocketAddr,
    session: Option<&str>,
) -> std::result::Result<Socket, WsError> {
    {
        let mut request = format!("ws://{addr}{AGENT_CHAT_ROUTE}")
            .into_client_request()
            .unwrap();
        // A browser sends its page's origin on every handshake, and the server
        // accepts an upgrade only from its own (TODO.md "Live updates" §3).
        request.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_str(&format!("http://{addr}")).unwrap(),
        );
        if let Some(token) = session {
            request.headers_mut().insert(
                header::COOKIE,
                HeaderValue::from_str(&format!("{SESSION_COOKIE}={token}")).unwrap(),
            );
        }
        tokio_tungstenite::connect_async(request)
            .await
            .map(|(stream, _)| stream)
    }
}

/// A server whose agents connect through `providers`, with `books` in the
/// catalog and `agent` stored.
async fn serve_with(
    agent: Agent,
    providers: Arc<dyn sc_agent::ProviderConnector>,
) -> Result<Server> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    prepare(&db, &catalog).await?;
    let (addr, sessions) = listen(&catalog, providers, Some(&agent)).await?;
    Ok(Server {
        addr,
        admin: sessions
            .login(User::new(Uuid::new_v4(), Role::ADMIN))
            .await
            .unwrap(),
        public: sessions
            .login(User::new(Uuid::new_v4(), Role::PUBLIC))
            .await
            .unwrap(),
        catalog,
        sessions,
        _db: db,
    })
}

/// The provider records and `books`, in `catalog`.
async fn prepare(db: &TestDb, catalog: &Arc<Catalog>) -> Result<()> {
    sc_auth::bootstrap(catalog).await?;
    sc_llm::bootstrap_llm_providers(catalog).await?;
    sc_llm::save_llm_provider(
        catalog,
        &sc_llm::LlmProviderDef::new("house", sc_llm::ANTHROPIC_BACKEND)
            .with(sc_llm::CFG_API_KEY, "sk-ant-test"),
    )
    .await?;
    // The model an agent naming no model calls: the provider's default row.
    let provider = sc_llm::require_llm_provider(catalog, "house").await?;
    sc_llm::save_llm_model(
        catalog,
        &sc_llm::LlmModelDef::new(provider.id, "claude-sonnet-4-5").default_model(),
    )
    .await?;
    catalog
        .create_table(
            "books",
            &[
                DataField::plain("id", TypeRef::Basic(BasicType::Int))
                    .required()
                    .primary_key(),
                DataField::plain("title", TypeRef::Basic(BasicType::Text)),
            ],
        )
        .await?;
    db.client()
        .await?
        .batch_execute("INSERT INTO books (id, title) VALUES (1, 'Dune')")
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    Ok(())
}

/// Serve `catalog`'s chat socket, storing `agent` first when given.
async fn listen(
    catalog: &Arc<Catalog>,
    providers: Arc<dyn sc_agent::ProviderConnector>,
    agent: Option<&Agent>,
) -> Result<(std::net::SocketAddr, Arc<SessionStore>)> {
    let services = sc_server::install_agents(catalog)
        .await?
        .with_providers(providers);
    if let Some(agent) = agent {
        sc_agent::save_agent(catalog, &services.registry(), agent).await?;
    }

    let sessions = Arc::new(SessionStore::default());
    let apps = Arc::new(AppMounts::new(catalog.clone()).with_agents(services));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        sessions.clone(),
        &ServerConfig::default(),
        apps,
    )?;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((addr, sessions))
}

/// An agent with no traits: the shape that only talks.
fn talker() -> Agent {
    Agent::new("librarian", "house").system_prompt("You answer questions about books.")
}

/// The same agent, given one table to read.
fn reader() -> Agent {
    talker().with_trait(EnabledTrait::new("query_table").config("table", "books"))
}

// --- socket helpers ----------------------------------------------------------

/// The next event, or a failed test.
async fn next_event(socket: &mut Socket) -> Value {
    loop {
        let message = tokio::time::timeout(REPLY_TIMEOUT, socket.next())
            .await
            .expect("timed out waiting for an event")
            .expect("the socket closed")
            .expect("a socket error");
        match message {
            Message::Text(text) => {
                return serde_json::from_str(&text).expect("the server sent non-JSON");
            }
            Message::Close(frame) => panic!("the server closed the socket: {frame:?}"),
            _ => {}
        }
    }
}

/// Every event up to and including `done` — one whole turn.
async fn drain_turn(socket: &mut Socket) -> Vec<Value> {
    let mut events = Vec::new();
    loop {
        let event = next_event(socket).await;
        let done = event["type"] == json!("done");
        events.push(event);
        if done {
            return events;
        }
    }
}

/// The `text` deltas of a turn, concatenated — what the person actually read.
fn streamed_text(events: &[Value]) -> String {
    events
        .iter()
        .filter(|e| e["type"] == json!("text"))
        .filter_map(|e| e["delta"].as_str())
        .collect()
}

// --- 1. who may open it ------------------------------------------------------

/// The socket runs tools as whoever holds it, so it is admin-only, and says so
/// before the upgrade — the one refusal an HTTP status is the right answer to.
#[tokio::test]
async fn only_an_admin_may_open_the_chat_socket() -> Result<()> {
    let server = serve_with(talker(), Arc::new(Unreachable)).await?;

    let anonymous = server.connect(None).await;
    assert!(
        matches!(&anonymous, Err(WsError::Http(r)) if r.status() == StatusCode::UNAUTHORIZED),
        "an anonymous socket must be refused, got {:?}",
        anonymous.map(|_| "a socket")
    );

    let public = server.connect(Some(&server.public)).await;
    assert!(
        matches!(&public, Err(WsError::Http(r)) if r.status() == StatusCode::FORBIDDEN),
        "a non-admin socket must be refused, got {:?}",
        public.map(|_| "a socket")
    );
    Ok(())
}

// --- 2. a whole turn ---------------------------------------------------------

/// The turn the milestone is for: text streams in, a tool call expands with its
/// arguments and its result, and the whole exchange is in the run afterwards.
#[tokio::test]
async fn a_turn_streams_text_runs_a_tool_and_leaves_a_readable_run() -> Result<()> {
    let provider = Arc::new(FakeProvider::new([
        Reply::calls("query_books", json!({ "limit": 5 })).with_preamble("Let me look."),
        Reply::says("There is one book: Dune."),
    ]));
    let server = serve_with(reader(), Arc::new(Scripted(Arc::clone(&provider)))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(
        &mut socket,
        json!({"type": "message", "text": "how many books are there?"}),
    )
    .await;

    let events = drain_turn(&mut socket).await;
    let kinds: Vec<&str> = events.iter().filter_map(|e| e["type"].as_str()).collect();

    // The preamble streamed, then the tool, then its result, then the answer.
    assert!(
        kinds.contains(&"text") && kinds.contains(&"tool_call") && kinds.contains(&"tool_result"),
        "{kinds:?}"
    );
    let call_at = kinds.iter().position(|k| *k == "tool_call").unwrap();
    let result_at = kinds.iter().position(|k| *k == "tool_result").unwrap();
    assert!(
        call_at < result_at,
        "a result cannot precede its call: {kinds:?}"
    );

    // A tool call is announced **once**, whole, and paired with its result by id.
    let call = events
        .iter()
        .find(|e| e["type"] == json!("tool_call"))
        .unwrap();
    assert_eq!(call["name"], json!("query_books"));
    assert_eq!(call["arguments"]["limit"], json!(5));
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == json!("tool_call"))
            .count(),
        1,
        "a call announced twice would render twice"
    );
    let result = events
        .iter()
        .find(|e| e["type"] == json!("tool_result"))
        .unwrap();
    assert_eq!(result["id"], call["id"]);
    assert_eq!(result["is_error"], json!(false));
    // The tool really read the table: this is the row layer, not a stub.
    assert!(
        result["content"].as_str().unwrap().contains("Dune"),
        "{result}"
    );

    // The deltas, in order, are the answer.
    assert_eq!(
        streamed_text(&events),
        "Let me look.There is one book: Dune."
    );
    let done = events.last().unwrap();
    assert_eq!(done["state"], json!("done"));
    assert_eq!(done["answer"], json!("There is one book: Dune."));

    // And the run is in the history, with the whole exchange in its context.
    let run_id = done["run"].as_str().unwrap();
    let run = sc_agent::require_run(
        &server.catalog,
        sc_agent::RunId(Uuid::parse_str(run_id).unwrap()),
    )
    .await?;
    assert_eq!(run.subject, "librarian");
    assert_eq!(run.state, RunState::Done);
    assert_eq!(run.description, "how many books are there?");
    let messages = run.agent_loop()?.messages().len();
    assert_eq!(messages, 4, "user, assistant+call, tool result, answer");
    assert_eq!(
        sc_agent::list_runs(&server.catalog, "librarian")
            .await?
            .len(),
        1
    );
    Ok(())
}

/// A second message continues the *same* run: a conversation is one run, which
/// is what makes reloading the page find the conversation rather than a pile of
/// one-turn fragments.
#[tokio::test]
async fn a_second_message_continues_the_same_run() -> Result<()> {
    let provider = Arc::new(FakeProvider::new([
        Reply::says("Hello."),
        Reply::says("Still here."),
    ]));
    let server = serve_with(talker(), Arc::new(Scripted(provider))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(&mut socket, json!({"type": "message", "text": "hello"})).await;
    let first = drain_turn(&mut socket).await;
    send(
        &mut socket,
        json!({"type": "message", "text": "still there?"}),
    )
    .await;
    let second = drain_turn(&mut socket).await;

    let first_run = first.last().unwrap()["run"].as_str().unwrap().to_owned();
    let second_run = second.last().unwrap()["run"].as_str().unwrap().to_owned();
    assert_eq!(first_run, second_run);
    assert_eq!(
        sc_agent::list_runs(&server.catalog, "librarian")
            .await?
            .len(),
        1
    );

    // Both turns are in the one transcript.
    let run = sc_agent::require_run(
        &server.catalog,
        sc_agent::RunId(Uuid::parse_str(&second_run).unwrap()),
    )
    .await?;
    assert_eq!(run.agent_loop()?.messages().len(), 4);
    Ok(())
}

/// A message past the socket's limit (16 MiB, TODO-type-hardening H5.1) ends
/// the connection before the server reads it, and the server goes on serving.
#[tokio::test]
async fn a_message_past_the_limit_ends_the_socket_and_the_server_keeps_serving() -> Result<()> {
    let provider = Arc::new(FakeProvider::new([Reply::says("Hello.")]));
    let server = serve_with(talker(), Arc::new(Scripted(provider))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");
    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;

    let huge = json!({"type": "message", "text": "x".repeat(16 * 1024 * 1024)});
    // The send itself may fail part way: the server hangs up mid-message.
    let _ = futures::SinkExt::send(&mut socket, Message::text(huge.to_string())).await;
    let ended = tokio::time::timeout(REPLY_TIMEOUT, async {
        loop {
            match socket.next().await {
                None | Some(Err(_) | Ok(Message::Close(_))) => return true,
                // A frame the turn would have produced means it was read.
                Some(Ok(Message::Text(text))) if text.contains("\"delta\"") => return false,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .expect("the socket ends");
    assert!(ended, "an oversized message was read as a turn");

    // A new socket, and a turn on it, as before.
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");
    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(&mut socket, json!({"type": "message", "text": "hello"})).await;
    let events = drain_turn(&mut socket).await;
    assert_eq!(streamed_text(&events), "Hello.");
    Ok(())
}

/// A message may carry files and no text: the model is sent them, the run is
/// titled by their names, and the stored transcript — which the admin panel
/// reopens a conversation from — keeps them. A file that cannot be attached is
/// an `error` event, and the socket stays open.
#[tokio::test]
async fn a_message_carries_its_attachments_to_the_model() -> Result<()> {
    use base64::Engine as _;
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let provider = Arc::new(FakeProvider::new([Reply::says("A to-do list.")]));
    let server = serve_with(talker(), Arc::new(Scripted(Arc::clone(&provider)))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");
    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;

    send(
        &mut socket,
        json!({"type": "message", "text": "", "attachments": [
            {"name": "photo.tiff", "media_type": "image/tiff", "data": b64(b"tiff")},
        ]}),
    )
    .await;
    let refused = drain_turn(&mut socket).await;
    assert_eq!(refused[0]["type"], "error", "{refused:?}");
    assert!(
        refused[0]["message"].as_str().unwrap().contains("PNG"),
        "{refused:?}"
    );
    // The `done` that releases the composer, with no run begun.
    assert_eq!(refused.last().unwrap()["run"], Value::Null, "{refused:?}");
    assert!(provider.last_request().is_none());

    send(
        &mut socket,
        json!({"type": "message", "text": "", "attachments": [
            {"name": "todo.txt", "media_type": "text/plain", "data": b64(b"- milk\n- eggs")},
        ]}),
    )
    .await;
    let events = drain_turn(&mut socket).await;
    assert_eq!(streamed_text(&events), "A to-do list.");
    let asked = provider.last_request().unwrap();
    assert!(
        matches!(&asked.messages[0], sc_llm::LlmMessage::User { attachments, .. }
            if attachments.len() == 1 && attachments[0].text() == "- milk\n- eggs"),
        "{:?}",
        asked.messages
    );

    let run_id = events.last().unwrap()["run"].as_str().unwrap().to_owned();
    let run = sc_agent::require_run(
        &server.catalog,
        sc_agent::RunId(Uuid::parse_str(&run_id).unwrap()),
    )
    .await?;
    assert_eq!(run.description, "todo.txt");
    let context = serde_json::to_value(run.agent_loop()?).unwrap();
    assert_eq!(context["messages"][0]["attachments"][0]["name"], "todo.txt");
    Ok(())
}

// --- 3. a failure is an event ------------------------------------------------

/// A provider that refuses arrives as an `error` **on an open socket**, followed
/// by the `done` that releases the composer. A chat window that silently stopped
/// would be unfixable by the person watching it.
#[tokio::test]
async fn a_provider_that_refuses_is_an_error_event_not_a_dropped_connection() -> Result<()> {
    let server = serve_with(talker(), Arc::new(Unreachable)).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(&mut socket, json!({"type": "message", "text": "hello"})).await;

    let events = drain_turn(&mut socket).await;
    let error = events
        .iter()
        .find(|e| e["type"] == json!("error"))
        .expect("the refusal is an event");
    assert!(
        error["message"].as_str().unwrap().contains("401"),
        "the provider's own words: {error}"
    );

    // The socket is still open: another agent, another key, another try.
    send(&mut socket, json!({"type": "message", "text": "again"})).await;
    let again = drain_turn(&mut socket).await;
    assert!(again.iter().any(|e| e["type"] == json!("error")));
    Ok(())
}

/// A provider that fails **mid-stream** — the common shape of a rate limit or a
/// cut connection — leaves the run `failed` with the reason on its row, so the
/// history can show what happened rather than a conversation that stops.
#[tokio::test]
async fn a_stream_that_fails_leaves_the_run_failed_with_its_reason() -> Result<()> {
    let provider = Arc::new(FakeProvider::new([Reply::fails("529 overloaded")]));
    let server = serve_with(talker(), Arc::new(Scripted(provider))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(&mut socket, json!({"type": "message", "text": "hello"})).await;

    let events = drain_turn(&mut socket).await;
    let error = events.iter().find(|e| e["type"] == json!("error")).unwrap();
    assert!(
        error["message"].as_str().unwrap().contains("529"),
        "{error}"
    );
    let done = events.last().unwrap();
    assert_eq!(done["state"], json!("failed"));

    let runs = sc_agent::list_runs(&server.catalog, "librarian").await?;
    assert_eq!(runs[0].state, RunState::Failed);
    assert!(runs[0].error.as_deref().unwrap_or("").contains("529"));
    Ok(())
}

/// An agent that is not usable says why, before a run exists. `start` is where
/// the admin finds out, with the composer still empty.
#[tokio::test]
async fn starting_a_chat_with_an_unknown_agent_is_an_error_event() -> Result<()> {
    let server = serve_with(talker(), Arc::new(Unreachable)).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "nobody"})).await;
    let event = next_event(&mut socket).await;
    assert_eq!(event["type"], json!("error"));
    assert!(
        event["message"].as_str().unwrap().contains("nobody"),
        "{event}"
    );

    // And a message before any successful `start` says so rather than guessing
    // which agent was meant.
    send(&mut socket, json!({"type": "message", "text": "hi"})).await;
    let events = drain_turn(&mut socket).await;
    assert!(
        events[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("start"),
        "{:?}",
        events[0]
    );
    Ok(())
}

// --- 4. a stop leaves a readable run -----------------------------------------

/// Stop ends the turn, and what the agent had already done is still there: every
/// step wrote the row, so an aborted conversation is a readable one.
#[tokio::test]
async fn aborting_ends_the_turn_and_leaves_the_transcript() -> Result<()> {
    // A model that keeps calling the tool, so the turn is still running when the
    // stop arrives.
    let provider = Arc::new(FakeProvider::repeating(
        Reply::calls("query_books", json!({ "limit": 1 })),
        40,
    ));
    let server = serve_with(reader(), Arc::new(Scripted(Arc::clone(&provider)))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(
        &mut socket,
        json!({"type": "message", "text": "keep going"}),
    )
    .await;

    // Wait until the run is demonstrably under way — a stop sent before the
    // first tool ran would prove nothing about stopping one that is.
    let first = next_event(&mut socket).await;
    assert_eq!(first["type"], json!("tool_call"));
    send(&mut socket, json!({"type": "abort"})).await;

    let mut done = None;
    for _ in 0..200 {
        let event = next_event(&mut socket).await;
        if event["type"] == json!("done") {
            done = Some(event);
            break;
        }
    }
    let done = done.expect("the stop ends the turn");
    assert_eq!(done["state"], json!("aborted"));

    let run = sc_agent::require_run(
        &server.catalog,
        sc_agent::RunId(Uuid::parse_str(done["run"].as_str().unwrap()).unwrap()),
    )
    .await?;
    assert_eq!(run.state, RunState::Aborted);
    // The transcript is what it was, not truncated: the question, and whatever
    // the agent got through before the stop.
    let state = run.agent_loop()?;
    assert!(state.messages().len() >= 2, "{:?}", state.messages());
    assert!(state.is_done());
    // And it stopped short of the budget — the stop is what ended it.
    assert!(state.step() < state.max_steps(), "{}", state.step());
    Ok(())
}

/// A client that goes away mid-turn leaves the same ending a stop does. Nothing
/// will advance that run — the drive future went with the connection, and
/// nothing resumes a chat run yet — so a row left saying `running` would say it
/// for ever in the history.
#[tokio::test]
async fn a_client_that_goes_away_mid_turn_does_not_leave_a_run_running_for_ever() -> Result<()> {
    let provider = Arc::new(FakeProvider::repeating(
        Reply::calls("query_books", json!({ "limit": 1 })),
        40,
    ));
    let server = serve_with(reader(), Arc::new(Scripted(provider))).await?;
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");

    send(&mut socket, json!({"type": "start", "agent": "librarian"})).await;
    send(
        &mut socket,
        json!({"type": "message", "text": "keep going"}),
    )
    .await;
    // The turn is demonstrably under way before the connection is dropped.
    assert_eq!(next_event(&mut socket).await["type"], json!("tool_call"));
    drop(socket);

    for _ in 0..200 {
        let runs = sc_agent::list_runs(&server.catalog, "librarian").await?;
        if let Some(run) = runs.first()
            && run.state != RunState::Running
        {
            assert_eq!(run.state, RunState::Aborted);
            // And the transcript is intact, as it is after a stop.
            assert!(!run.agent_loop()?.messages().is_empty());
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the run was still `running` after the client went away");
}

/// The route the admin SPA opens and the route this crate mounts are one
/// contract with two spellings, and nothing else in the build would notice them
/// diverging: a page that connects to the wrong path gets a 404 and a chat that
/// never answers.
#[test]
fn the_route_is_the_path_the_spa_connects_to() {
    assert_eq!(AGENT_CHAT_ROUTE, "/admin/agent-chat");
    // Two clients now, and neither can be checked by the other: the admin SPA's
    // chat window and the IDE's chat panel (§12.1) are separate bundles that
    // speak the same protocol, so each spells the route for itself and a page
    // connecting to the wrong path looks exactly like an agent that never
    // answers.
    for client in [
        "../../ui/admin/src/agentChat.ts",
        "../../ui/ide/src/agentChat.ts",
    ] {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(client);
        let source = std::fs::read_to_string(&path).expect("read agentChat.ts");
        assert!(
            source.contains(AGENT_CHAT_ROUTE),
            "{} must connect to {AGENT_CHAT_ROUTE}",
            path.display()
        );
    }
}

/// A server assembled without agents cannot chat, and says so in the close frame
/// rather than accepting a socket that will never answer.
#[tokio::test]
async fn a_server_without_agents_closes_the_socket_with_the_reason() -> Result<()> {
    let sessions = Arc::new(SessionStore::default());
    let router: Router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        sc_server::HandlerRegistry::new(),
        sessions.clone(),
        &ServerConfig::default(),
        Arc::new(AppMounts::none()),
    )?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let admin = sessions
        .login(User::new(Uuid::new_v4(), Role::ADMIN))
        .await
        .unwrap();

    let mut request = format!("ws://{addr}{AGENT_CHAT_ROUTE}")
        .into_client_request()
        .unwrap();
    // A browser sends its page's origin on every handshake, and the server
    // accepts an upgrade only from its own (TODO.md "Live updates" §3).
    request.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_str(&format!("http://{}", addr)).unwrap(),
    );
    request.headers_mut().insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE}={admin}")).unwrap(),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("the handshake succeeds: the refusal is on the socket");

    let message = tokio::time::timeout(REPLY_TIMEOUT, socket.next())
        .await
        .expect("timed out")
        .expect("the socket ended without a close frame")
        .expect("a socket error");
    let Message::Close(Some(frame)) = message else {
        panic!("expected a close frame, got {message:?}");
    };
    assert!(frame.reason.contains("no agents"), "{:?}", frame.reason);
    Ok(())
}

/// The services a server is built with are the ones the chat validates against —
/// asserted here because a second registry assembled somewhere else is exactly
/// the bug this arrangement exists to prevent.
#[tokio::test]
async fn the_chat_and_the_admin_api_share_one_trait_registry() -> Result<()> {
    let server = serve_with(reader(), Arc::new(Unreachable)).await?;
    let services = AgentServices::new(Arc::new(sc_agent_builtins::builtin_traits()?));
    // The agent saved through the API validates against the built-in set, which
    // is what `install_agents` assembled; nothing else could have saved it.
    let stored = sc_agent::load_agent_by_name(&server.catalog, "librarian")
        .await?
        .expect("stored");
    sc_agent::validate_agent(&server.catalog, &services.registry(), &stored).await?;
    Ok(())
}

// --- the session outlives no socket (security review #42) ---------------------

/// The close frame's reason, once the server closes the socket.
async fn closed_with(socket: &mut Socket) -> String {
    loop {
        let message = tokio::time::timeout(REPLY_TIMEOUT, socket.next())
            .await
            .expect("timed out waiting for the socket to close");
        match message {
            Some(Ok(Message::Close(frame))) => {
                return frame.map(|f| f.reason.to_string()).unwrap_or_default();
            }
            Some(Ok(_)) => {}
            None | Some(Err(_)) => panic!("the socket went away without a close frame"),
        }
    }
}

/// Every turn runs tools as the admin who opened the socket, so the socket does
/// not outlive their session: a sign-out closes it at once, saying why, and so
/// does ending all of the user's sessions — idle or mid-turn alike.
#[tokio::test]
async fn ending_the_session_closes_the_chat_socket() -> Result<()> {
    let provider = Arc::new(FakeProvider::new([Reply::says("Hello.")]));
    let server = serve_with(talker(), Arc::new(Scripted(provider))).await?;

    // Idle, after a turn: signing out closes it.
    let mut socket = server.connect(Some(&server.admin)).await.expect("connect");
    send(
        &mut socket,
        json!({ "type": "start", "agent": "librarian" }),
    )
    .await;
    send(&mut socket, json!({ "type": "message", "text": "Hi" })).await;
    drain_turn(&mut socket).await;
    assert!(server.sessions.logout(&server.admin).await?);
    let reason = closed_with(&mut socket).await;
    assert!(reason.contains("session ended"), "{reason}");
    // And a new socket on that session is refused before the upgrade.
    assert!(server.connect(Some(&server.admin)).await.is_err());

    // A second admin's socket closes when all of their sessions are ended.
    let other = User::new(Uuid::new_v4(), Role::ADMIN);
    let token = server.sessions.login(other.clone()).await?;
    let mut socket = server.connect(Some(&token)).await.expect("connect");
    send(
        &mut socket,
        json!({ "type": "start", "agent": "librarian" }),
    )
    .await;
    server.sessions.end_user_sessions(other.id()).await?;
    let reason = closed_with(&mut socket).await;
    assert!(reason.contains("session ended"), "{reason}");
    Ok(())
}

// --- 5. a turn that outlives its socket (TODO-bus B5.5) ----------------------

/// A model that takes its time: each reply waits, so a turn of many steps is
/// still running when a test reaches it.
struct Slow(Arc<FakeProvider>);

#[async_trait]
impl LlmProvider for Slow {
    fn model(&self) -> &str {
        self.0.model()
    }

    async fn stream(&self, req: sc_llm::LlmRequest) -> Result<sc_llm::LlmStream> {
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.0.stream(req).await
    }
}

struct SlowScripted(Arc<FakeProvider>);

#[async_trait]
impl sc_agent::ProviderConnector for SlowScripted {
    async fn connect(
        &self,
        _catalog: &Catalog,
        _agent: &Agent,
        _role: sc_agent::ModelRole,
    ) -> Result<ConnectedModel> {
        Ok(ConnectedModel::unconfigured(
            Arc::new(Slow(Arc::clone(&self.0))) as Arc<dyn LlmProvider>,
        ))
    }
}

/// A model that keeps calling the tool, slowly: a turn of some seconds.
fn slow_tool_caller() -> Arc<dyn sc_agent::ProviderConnector> {
    // Each call different, so the loop does not stop it as stuck.
    Arc::new(SlowScripted(Arc::new(FakeProvider::new((1..=40).map(
        |limit| Reply::calls("query_books", json!({ "limit": limit })),
    )))))
}

/// Events until one of type `kind`, which is returned with those before it.
async fn until_event(socket: &mut Socket, kind: &str) -> (Vec<Value>, Value) {
    let mut before = Vec::new();
    loop {
        let event = next_event(socket).await;
        if event["type"] == json!(kind) {
            return (before, event);
        }
        before.push(event);
    }
}

async fn the_run(catalog: &Catalog) -> Result<sc_agent::Run> {
    Ok(sc_agent::list_runs(catalog, "librarian")
        .await?
        .into_iter()
        .next()
        .expect("a run"))
}

/// With `keep_running`, closing the socket leaves the turn running; a new
/// socket that starts on the run rejoins it, is handed what the turn has said
/// so far, and can stop it.
#[tokio::test]
async fn a_turn_kept_running_is_rejoined_from_a_new_socket_and_stopped_there() -> Result<()> {
    let server = serve_with(reader(), slow_tool_caller()).await?;
    let mut first = server.connect(Some(&server.admin)).await.expect("connect");
    send(
        &mut first,
        json!({"type": "start", "agent": "librarian", "keep_running": true}),
    )
    .await;
    send(&mut first, json!({"type": "message", "text": "keep going"})).await;
    assert_eq!(next_event(&mut first).await["type"], json!("tool_call"));
    drop(first);

    tokio::time::sleep(Duration::from_millis(400)).await;
    let run = the_run(&server.catalog).await?;
    assert_eq!(
        run.state,
        RunState::Running,
        "the turn goes on without its socket"
    );

    let mut again = server.connect(Some(&server.admin)).await.expect("connect");
    send(
        &mut again,
        json!({"type": "start", "agent": "librarian", "run": run.id.0}),
    )
    .await;
    let rejoined = next_event(&mut again).await;
    assert_eq!(rejoined["type"], json!("rejoined"), "{rejoined}");
    assert_eq!(rejoined["elsewhere"], json!(false));
    // The replay: the turn from its beginning, its first tool call first.
    assert_eq!(next_event(&mut again).await["type"], json!("tool_call"));

    send(&mut again, json!({"type": "abort"})).await;
    let (before, done) = until_event(&mut again, "done").await;
    assert_eq!(done["state"], json!("aborted"), "{before:?} {done}");
    assert_eq!(the_run(&server.catalog).await?.state, RunState::Aborted);

    // And the socket carries on with the conversation it rejoined.
    send(&mut again, json!({"type": "message", "text": "and now?"})).await;
    let (_, done) = until_event(&mut again, "done").await;
    assert_eq!(done["run"], json!(run.id.0.to_string()));
    Ok(())
}

/// Two servers on one database, with the live outbox: a turn running on A is
/// followed from a socket on B, and B's stop ends it on A.
#[tokio::test]
async fn a_turn_on_one_server_is_followed_and_stopped_from_another() -> Result<()> {
    use sc_catalog::sc_bus::{Bus, InProcess, LiveOutbox, OutboxSettings};

    let TestServer { db, catalog: a, .. } = TestServer::builder().build().await?;
    prepare(&db, &a).await?;
    let hints = Arc::new(InProcess::new());
    let fast = OutboxSettings {
        heartbeat: Duration::from_millis(200),
        node_ttl: Duration::from_secs(2),
        poll: Duration::from_millis(100),
        ..OutboxSettings::default()
    };
    let relay = async |catalog: &Arc<Catalog>| -> Result<()> {
        let bus = Arc::new(Bus::new(hints.clone()));
        catalog.set_bus(Some(bus.clone()));
        catalog.ensure_live_outbox_tables().await?;
        let driver = Arc::new(sc_db_postgres::PgDriver::from_pool(db.pool().clone()));
        catalog.set_live_outbox(Some(LiveOutbox::with_settings(driver, bus, fast.clone())));
        Ok(())
    };
    relay(&a).await?;
    let providers = slow_tool_caller();
    let (a_addr, a_sessions) = listen(&a, providers.clone(), Some(&reader())).await?;
    // B reads the catalog A has made, as a second server would.
    let b = Arc::new(
        Catalog::init(Arc::new(sc_db_postgres::PgDriver::from_pool(
            db.pool().clone(),
        )))
        .await?,
    );
    db.on_teardown(b.teardown_hook());
    relay(&b).await?;
    let (b_addr, b_sessions) = listen(&b, providers, None).await?;
    let admin = User::new(Uuid::new_v4(), Role::ADMIN);
    let on_a = a_sessions.login(admin.clone()).await.unwrap();
    let on_b = b_sessions.login(admin).await.unwrap();

    let mut starter = connect_to(a_addr, Some(&on_a)).await.expect("connect to A");
    send(&mut starter, json!({"type": "start", "agent": "librarian"})).await;
    send(
        &mut starter,
        json!({"type": "message", "text": "keep going"}),
    )
    .await;
    assert_eq!(next_event(&mut starter).await["type"], json!("tool_call"));
    let run = the_run(&a).await?;

    // B learns that A runs the turn from A's heartbeat.
    let b_outbox = b.live_outbox().expect("B's outbox");
    for _ in 0..100 {
        if b_outbox.wanted(&format!("chatctl:{}", run.id.0)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut follower = connect_to(b_addr, Some(&on_b)).await.expect("connect to B");
    send(
        &mut follower,
        json!({"type": "start", "agent": "librarian", "run": run.id.0}),
    )
    .await;
    let rejoined = next_event(&mut follower).await;
    assert_eq!(rejoined["type"], json!("rejoined"), "{rejoined}");
    assert_eq!(rejoined["elsewhere"], json!(true));
    // A's turn, as it goes on, arrives on B.
    let (_, call) = until_event(&mut follower, "tool_call").await;
    assert_eq!(call["name"], json!("query_books"));

    send(&mut follower, json!({"type": "abort"})).await;
    let (_, done) = until_event(&mut follower, "done").await;
    assert_eq!(
        done["state"],
        json!("aborted"),
        "B's stop ends the turn on A"
    );
    let (_, done) = until_event(&mut starter, "done").await;
    assert_eq!(done["state"], json!("aborted"));
    assert_eq!(the_run(&a).await?.state, RunState::Aborted);
    Ok(())
}
