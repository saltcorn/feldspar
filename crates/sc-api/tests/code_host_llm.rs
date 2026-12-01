//! `llm` in a code body: the configured providers, reached through the `db`
//! host as `op: "llm"` requests.
//!
//! Against an OpenAI-compatible stub that answers `/chat/completions` with a
//! streamed reply and `/embeddings` with one vector per text, so no test needs a
//! key: the body's `llm.generate` reaches the default provider's default model
//! with the system prompt and the turns it was given, `llm.embed` reaches its
//! embedding model, and a viewer-only host refuses both before anything is sent.
//! `/audio/transcriptions` answers 90 seconds of "hello there", and
//! `/audio/speech` a few bytes of MP3 (TODO TR1.3).
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own servers, tasks and channels; the replacements are for production paths"
)]

use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;
use sc_api::code_host::TableHost;
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_expr::{CodeCall, CodeHost, CodeRuntime};
use sc_llm::{LlmModelDef, LlmProviderDef, ModelKind};
use sc_test_harness::{Teardown, TestDb, TestServer};
use sc_types::Role;
use serde_json::{Value as Json, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What the stub was asked: each request's path and JSON body (a body that is
/// not JSON, a multipart upload, as a string).
type Seen = Arc<Mutex<Vec<(String, Json)>>>;

/// An OpenAI-compatible stub: `/chat/completions` streams `Hello` and
/// `/embeddings` answers `[len, 0]` per text. Returns its base URL.
async fn stub() -> (String, Seen) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Seen = Arc::default();
    let record = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let record = Arc::clone(&record);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 4096];
                let (head, body) = loop {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    // Measured in bytes: an upload's audio is not UTF-8.
                    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&raw[..end]).to_string();
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if raw.len() - end - 4 >= length {
                        break (head, String::from_utf8_lossy(&raw[end + 4..]).to_string());
                    }
                };
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let request: Json =
                    serde_json::from_str(&body).unwrap_or_else(|_| Json::String(body.clone()));
                record.lock().unwrap().push((path.clone(), request.clone()));
                let (content_type, reply) = if path.ends_with("/audio/transcriptions") {
                    (
                        "application/json",
                        json!({ "text": " hello there ",
                                "usage": { "type": "duration", "seconds": 90 } })
                        .to_string(),
                    )
                } else if path.ends_with("/audio/speech") {
                    ("audio/mpeg", "ID3fake".to_owned())
                } else if path.ends_with("/embeddings") {
                    let data: Vec<Json> = request["input"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .enumerate()
                        .map(|(i, t)| {
                            let len = t.as_str().unwrap_or_default().len();
                            json!({ "object": "embedding", "index": i, "embedding": [len, 0] })
                        })
                        .collect();
                    (
                        "application/json",
                        json!({ "object": "list", "data": data,
                                "usage": { "prompt_tokens": 1000, "total_tokens": 1000 } })
                        .to_string(),
                    )
                } else {
                    let chunk = |content: &str| {
                        json!({
                            "id": "chatcmpl-1", "object": "chat.completion.chunk",
                            "created": 1_700_000_000u64, "model": "stub-chat",
                            "choices": [{ "index": 0, "delta": { "content": content },
                                          "finish_reason": null }],
                        })
                    };
                    // The usage OpenAI sends last, with no choices.
                    let usage = json!({
                        "id": "chatcmpl-1", "object": "chat.completion.chunk",
                        "created": 1_700_000_000u64, "model": "stub-chat", "choices": [],
                        "usage": { "prompt_tokens": 2000, "completion_tokens": 500,
                                   "total_tokens": 2500 },
                    });
                    (
                        "text/event-stream",
                        format!(
                            "data: {}\n\ndata: {}\n\ndata: {usage}\n\ndata: [DONE]\n\n",
                            chunk("Hel"),
                            chunk("lo")
                        ),
                    )
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (format!("http://{addr}/v1"), seen)
}

/// A catalog whose only provider, `stub`, points at the stub, with a default
/// chat model and a default embedding model.
async fn catalog(teardown: &Teardown) -> Result<(Arc<Catalog>, Seen)> {
    let driver = Arc::new(SqliteDriver::open_in_memory()?) as Arc<dyn DatabaseDriver>;
    let catalog = Arc::new(Catalog::init(driver).await?);
    teardown.add(catalog.teardown_hook());
    let seen = with_stub(&catalog, false).await?;
    Ok((catalog, seen))
}

/// The `stub` provider on `catalog`, its default models priced when `priced`:
/// the chat model at 1 and 4 per million tokens, the embedding model at 2, the
/// transcription model at 0.006 a minute and the speech model at 15 per million
/// characters.
async fn with_stub(catalog: &Catalog, priced: bool) -> Result<Seen> {
    sc_llm::bootstrap_llm_providers(catalog).await?;
    sc_llm::bootstrap_llm_models(catalog).await?;
    let (base, seen) = stub().await;
    let provider =
        LlmProviderDef::new("stub", sc_llm::OPENAI_CHAT_BACKEND).with(sc_llm::CFG_BASE_URL, base);
    sc_llm::save_llm_provider(catalog, &provider).await?;
    let mut chat = LlmModelDef::new(provider.id, "stub-chat").default_model();
    let mut embed = LlmModelDef::new(provider.id, "stub-embed")
        .kind(ModelKind::Embedding)
        .default_model();
    let mut whisper = LlmModelDef::new(provider.id, "stub-whisper")
        .kind(ModelKind::Transcription)
        .default_model();
    let mut tts = LlmModelDef::new(provider.id, "stub-tts")
        .kind(ModelKind::Speech)
        .default_model();
    if priced {
        chat = chat
            .with(sc_llm::CFG_PRICE_INPUT, 1.0)
            .with(sc_llm::CFG_PRICE_OUTPUT, 4.0);
        embed = embed.with(sc_llm::CFG_PRICE_INPUT, 2.0);
        whisper = whisper.with(sc_llm::CFG_PRICE_PER_MINUTE, 0.006);
        tts = tts.with(sc_llm::CFG_PRICE_PER_MILLION_CHARACTERS, 15.0);
    }
    sc_llm::save_llm_model(catalog, &chat).await?;
    sc_llm::save_llm_model(catalog, &embed).await?;
    sc_llm::save_llm_model(catalog, &whisper).await?;
    sc_llm::save_llm_model(catalog, &tts).await?;
    Ok(seen)
}

fn body<'a>(code: &str, host: &'a dyn CodeHost) -> CodeCall<'a> {
    CodeCall {
        code: code.to_owned(),
        host: Some(host),
        ..CodeCall::default()
    }
}

#[tokio::test]
async fn a_body_generates_and_embeds_with_the_configured_provider() -> Result<()> {
    let teardown = Teardown::new();
    let (catalog, seen) = catalog(&teardown).await?;
    let host = TableHost::new(&catalog);
    let out = CodeRuntime::new()
        .run(body(
            r#"const full = await llm.generate({
                 system: "Be brief.",
                 messages: [{ role: "user", content: "Hi" },
                            { role: "assistant", content: "Hello?" }],
                 prompt: "Say hello", temperature: 0, detail: true,
               });
               return {
                 text: await llm.generate("Hi"),
                 full: { text: full.text, provider: full.provider, model: full.model },
                 one: await llm.embed("four"),
                 many: await llm.embed(["a", "bb"]),
               };"#,
            &host,
        ))
        .await?;
    assert_eq!(out["text"], json!("Hello"));
    assert_eq!(
        out["full"],
        json!({ "text": "Hello", "provider": "stub", "model": "stub-chat" })
    );
    assert_eq!(out["one"], json!([4, 0]));
    assert_eq!(out["many"], json!([[1, 0], [2, 0]]));

    let seen = seen.lock().unwrap().clone();
    let chats: Vec<&Json> = seen
        .iter()
        .filter(|(path, _)| path.ends_with("/chat/completions"))
        .map(|(_, body)| body)
        .collect();
    assert_eq!(chats.len(), 2, "{seen:?}");
    // The first call is the detailed one: the system prompt, then the turns.
    let messages = chats[0]["messages"].as_array().unwrap();
    assert_eq!(chats[0]["model"], json!("stub-chat"));
    assert_eq!(messages[0]["role"], json!("system"));
    assert!(
        messages[0]["content"].to_string().contains("Be brief."),
        "{messages:?}"
    );
    assert_eq!(messages.len(), 4, "{messages:?}");
    assert!(
        messages[3]["content"].to_string().contains("Say hello"),
        "{messages:?}"
    );
    let embeds: Vec<&Json> = seen
        .iter()
        .filter(|(path, _)| path.ends_with("/embeddings"))
        .map(|(_, body)| body)
        .collect();
    assert_eq!(
        embeds[0],
        &json!({ "model": "stub-embed", "input": ["four"] })
    );
    Ok(())
}

async fn refused(host: &TableHost<'_>, request: Json) -> String {
    host.call(request).await.unwrap_err().to_string()
}

#[tokio::test]
async fn an_llm_request_is_refused_by_name_and_on_a_viewer_only_host() -> Result<()> {
    let teardown = Teardown::new();
    let (catalog, seen) = catalog(&teardown).await?;
    let host = TableHost::new(&catalog);
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "generate", "provider": "nope",
                "messages": [{ "role": "user", "content": "x" }] }),
    )
    .await;
    assert!(err.contains("nope"), "{err}");
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "generate", "model": "gpt-9",
                "messages": [{ "role": "user", "content": "x" }] }),
    )
    .await;
    assert!(err.contains("has no model named `gpt-9`"), "{err}");
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "generate", "messages": [{ "role": "tool", "content": "x" }] }),
    )
    .await;
    assert!(err.contains("not `tool`"), "{err}");
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "generate", "messages": [] }),
    )
    .await;
    assert!(err.contains("needs something to answer"), "{err}");
    let err = refused(&host, json!({ "op": "llm", "what": "chat" })).await;
    assert!(
        err.contains("it has generate, embed, transcribe, speak"),
        "{err}"
    );
    // One call's option sent to another is refused by name.
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "speak", "text": "x", "language": "en" }),
    )
    .await;
    assert!(
        err.contains("`language` is not an option of llm.speak()"),
        "{err}"
    );
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "generate", "input": ["x"],
                "messages": [{ "role": "user", "content": "x" }] }),
    )
    .await;
    assert!(
        err.contains("`input` is not an option of llm.generate()"),
        "{err}"
    );
    // Audio that cannot be sent.
    let err = refused(&host, json!({ "op": "llm", "what": "transcribe" })).await;
    assert!(err.contains("needs audio"), "{err}");
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "transcribe", "audio": { "base64": "AQID" },
                "file": { "store": "s", "path": "a.webm" } }),
    )
    .await;
    assert!(err.contains("not both"), "{err}");
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "transcribe", "audio": { "base64": "!!" } }),
    )
    .await;
    assert!(err.contains("not base64"), "{err}");
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "speak", "text": "x", "format": "ogg" }),
    )
    .await;
    assert!(err.contains("`ogg`"), "{err}");

    // An agent's sandbox, a view's code: the viewer's authority is the ceiling,
    // and a model call is not theirs to make.
    let viewer = TableHost::new(&catalog).viewer_only();
    let err = refused(
        &viewer,
        json!({ "op": "llm", "what": "embed", "input": ["x"] }),
    )
    .await;
    assert!(err.contains("`llm` is not available here"), "{err}");
    assert!(
        seen.lock().unwrap().is_empty(),
        "nothing reached the provider"
    );
    Ok(())
}

/// A charged call is charged to the run's caller at the rates it names, after
/// the call; an admin is not charged; nobody to charge, too little credit and a
/// rate per dollar on an unpriced model are refused before the model is
/// called.
#[tokio::test]
async fn a_charged_call_is_debited_from_the_callers_llm_credits() -> Result<()> {
    let db = TestDb::new().await?;
    let catalog = TestServer::builder().build_on(&db).await?;
    sc_auth::bootstrap(&catalog).await?;
    sc_auth::save_role(&catalog, &sc_auth::RoleDef::new(Role::of(80), "Member")).await?;
    let seen = with_stub(&catalog, true).await?;
    sc_llm::install_usage_log(&catalog).await?;
    let user =
        sc_auth::create_user(&catalog, "ada@example.com", "a-long-password", Role::of(80)).await?;
    sc_auth::grant_credits(
        &catalog,
        sc_auth::NewCreditGrant {
            user_id: user.id(),
            amount: Decimal::from(10),
            source: "test".into(),
            key: "start".into(),
            kind: String::new(),
            expires_at: None,
            note: None,
            rollover: None,
        },
        sc_catalog::Authority::system("test"),
    )
    .await?;
    let as_ada = TableHost::new(&catalog).caused_by(Role::of(80), Some(user.fields_json()));
    let out = CodeRuntime::new()
        .run(body(
            r#"const paid = await llm.generate("Hi", {
                 detail: true, charge: { credits_per_dollar: 1000 },
               });
               await llm.embed(["a"], { charge: { credits_per_dollar: 1000 } });
               const free = await llm.generate("Hi", { detail: true });
               return { text: paid.text, credits: paid.credits, free: free.credits };"#,
            &as_ada,
        ))
        .await?;
    // 2000 in at 1 and 500 out at 4 per million is 0.004; × 1000 = 4 credits.
    assert_eq!(out["text"], json!("Hello"));
    assert_eq!(out["credits"], json!({ "charged": "4", "balance": "6" }));
    assert_eq!(out["free"], Json::Null, "no charge, no debit");
    // The embedding: 1000 tokens at 2 per million is 0.002; × 1000 = 2.
    let balance = sc_auth::credit_balance(&catalog, user.id()).await?;
    assert_eq!(balance.balance, Decimal::from(4));
    let entries = sc_auth::list_credit_entries(&catalog, user.id(), 10).await?;
    let debits: Vec<_> = entries.iter().filter(|e| e.kind == "debit").collect();
    assert_eq!(debits.len(), 2, "{entries:?}");
    assert!(
        debits
            .iter()
            .any(|e| e.model.as_deref() == Some("stub-embed")),
        "{debits:?}"
    );
    assert!(
        debits
            .iter()
            .all(|e| e.note.as_deref() == Some("llm in a code body")),
        "{debits:?}"
    );

    // An admin caller is not charged.
    let admin = TableHost::new(&catalog).caused_by(Role::ADMIN, Some(user.fields_json()));
    let out = CodeRuntime::new()
        .run(body(
            r#"return (await llm.generate("Hi", { detail: true,
                 charge: { credits_per_dollar: 1000 } })).credits;"#,
            &admin,
        ))
        .await?;
    assert_eq!(out, Json::Null);
    assert_eq!(
        sc_auth::credit_balance(&catalog, user.id()).await?.balance,
        Decimal::from(4)
    );

    let calls_before = seen.lock().unwrap().len();
    let charged = |rates: Json| {
        json!({ "op": "llm", "what": "generate", "charge": rates,
                "messages": [{ "role": "user", "content": "x" }] })
    };
    // Nobody to charge: a scheduled trigger's run.
    let nobody = TableHost::new(&catalog).caused_by(Role::PUBLIC, None);
    let err = refused(&nobody, charged(json!({ "credits_per_dollar": 1 }))).await;
    assert!(err.contains("needs a signed-in user"), "{err}");
    // Below the minimum the call names.
    let err = refused(
        &as_ada,
        charged(json!({ "credits_per_dollar": 1, "credits_min_balance": 5 })),
    )
    .await;
    assert!(
        err.contains("the balance is 4 and this call needs 5"),
        "{err}"
    );
    // A rate that is not one, and no rate at all.
    let err = refused(&as_ada, charged(json!({ "credits_per_doller": 1 }))).await;
    assert!(err.contains("`credits_per_doller` is not a rate"), "{err}");
    let err = refused(&as_ada, charged(json!({ "credits_min_balance": 1 }))).await;
    assert!(err.contains("needs a rate above zero"), "{err}");
    // A rate per dollar on a model with no prices cannot be charged.
    let stub = sc_llm::require_llm_provider(&catalog, "stub").await?;
    sc_llm::save_llm_model(&catalog, &LlmModelDef::new(stub.id, "stub-unpriced")).await?;
    let mut plan = charged(json!({ "credits_per_dollar": 1 }));
    plan["model"] = json!("stub-unpriced");
    let err = refused(&as_ada, plan).await;
    assert!(err.contains("has no prices"), "{err}");
    assert_eq!(
        seen.lock().unwrap().len(),
        calls_before,
        "no refused call reached the provider"
    );
    // The usage log (TODO LU1.2): every call that reached the provider, the
    // charged ones with what they were charged, and none of the refused ones.
    sc_llm::flush_usage(&catalog).await;
    let usage = sc_llm::recent_llm_usage(&catalog, 50).await?;
    assert_eq!(usage.len(), 4, "{usage:#?}");
    let charged: Vec<_> = usage
        .iter()
        .filter_map(|u| u.credits_charged.map(|c| (u.model.as_str(), c)))
        .collect();
    assert_eq!(charged.len(), 2, "{usage:#?}");
    assert!(
        charged.contains(&("stub-chat", Decimal::from(4))),
        "{charged:?}"
    );
    assert!(
        charged.contains(&("stub-embed", Decimal::from(2))),
        "{charged:?}"
    );
    assert!(usage.iter().all(|u| u.user_id == Some(user.id())));
    let paid = usage
        .iter()
        .find(|u| u.credits_charged == Some(Decimal::from(4)))
        .unwrap();
    assert_eq!(paid.cost, Some(0.004));
    Ok(())
}

/// The audio a WebM recording starts with: enough for its format to be known
/// from its bytes alone.
const WEBM: [u8; 8] = [0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81];

/// A local file store `uploads` in a fresh directory, holding `files`.
fn uploads(catalog: &Catalog, files: &[(&str, &[u8])]) -> Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("sc-llm-audio-{}", uuid::Uuid::new_v4()));
    for (path, bytes) in files {
        let at = dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }
    catalog.connect_file_store(Arc::new(sc_files::LocalFileStore::new("uploads", &dir)?))?;
    Ok(dir)
}

/// The multipart uploads the stub was sent.
fn uploads_sent(seen: &Seen) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.ends_with("/audio/transcriptions"))
        .map(|(_, body)| body.as_str().unwrap_or_default().to_owned())
        .collect()
}

/// `llm.transcribe` of bytes and of a file handle (read by the host, the file's
/// name naming its format), and `llm.speak`'s bytes and detail.
#[tokio::test]
async fn a_body_transcribes_bytes_and_files_and_speaks() -> Result<()> {
    let teardown = Teardown::new();
    let (catalog, seen) = catalog(&teardown).await?;
    let dir = uploads(&catalog, &[("voice/memo.ogg", b"OggS-not-really")])?;
    let host = TableHost::new(&catalog);
    let files = sc_api::code_host::FileStoreHost::new(&catalog);
    let out = CodeRuntime::new()
        .run(CodeCall {
            code: format!(
                r#"const bytes = new Uint8Array({WEBM:?});
                   const full = await llm.transcribe(bytes, {{ language: "en", detail: true }});
                   const spoken = await llm.speak("Hello", {{ voice: "nova", detail: true }});
                   return {{
                     text: full.text, seconds: full.seconds, model: full.model,
                     cost: full.cost, credits: full.credits,
                     file: await llm.transcribe(fs("uploads").open("voice/memo.ogg"),
                                                {{ prompt: "Feldspar" }}),
                     audio: new TextDecoder().decode(await llm.speak("Hi")),
                     spoken: {{ mime: spoken.mime, format: spoken.format,
                                characters: spoken.characters, model: spoken.model,
                                n: spoken.bytes.length }},
                   }};"#
            ),
            host: Some(&host),
            files: Some(&files),
            ..CodeCall::default()
        })
        .await?;
    assert_eq!(
        out,
        json!({
            "text": "hello there", "seconds": 90, "model": "stub-whisper",
            "cost": null, "credits": null,
            "file": "hello there",
            "audio": "ID3fake",
            "spoken": { "mime": "audio/mpeg", "format": "mp3", "characters": 5,
                        "model": "stub-tts", "n": 7 },
        })
    );
    let sent = uploads_sent(&seen);
    assert_eq!(sent.len(), 2, "{sent:?}");
    // The bytes, named for the format they were sniffed as.
    assert!(sent[0].contains(r#"filename="audio.webm""#), "{}", sent[0]);
    assert!(
        sent[0].contains("name=\"language\"\r\n\r\nen"),
        "{}",
        sent[0]
    );
    // The file, read by the host and named by its extension.
    assert!(sent[1].contains(r#"filename="audio.ogg""#), "{}", sent[1]);
    assert!(sent[1].contains("OggS-not-really"), "{}", sent[1]);
    assert!(
        sent[1].contains("name=\"prompt\"\r\n\r\nFeldspar"),
        "{}",
        sent[1]
    );
    let speech: Vec<Json> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.ends_with("/audio/speech"))
        .map(|(_, body)| body.clone())
        .collect();
    assert_eq!(
        speech[0],
        json!({ "model": "stub-tts", "input": "Hello", "voice": "nova" })
    );

    // A file that is not there is a sentence before anything is sent.
    let err = refused(
        &host,
        json!({ "op": "llm", "what": "transcribe",
                "file": { "store": "uploads", "path": "voice/gone.webm", "authority": "admin" } }),
    )
    .await;
    assert!(err.contains("there is no file"), "{err}");
    assert_eq!(uploads_sent(&seen).len(), 2);
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

/// A file handle is read at its own authority: `asUser()` cannot transcribe a
/// file its caller may not read. A transcription is charged by the minute or by
/// the dollar; a rate per minute charges nothing else, and an unpriced model
/// charged by the dollar is refused before it is called.
#[tokio::test]
async fn a_transcription_is_read_as_its_handle_and_charged_by_the_minute() -> Result<()> {
    let db = TestDb::new().await?;
    let catalog = TestServer::builder().build_on(&db).await?;
    sc_auth::bootstrap(&catalog).await?;
    sc_auth::save_role(&catalog, &sc_auth::RoleDef::new(Role::of(80), "Member")).await?;
    let seen = with_stub(&catalog, true).await?;
    // A store only staff may read.
    let dir = std::env::temp_dir().join(format!("sc-llm-staff-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("voice")).unwrap();
    std::fs::write(dir.join("voice/a.webm"), WEBM).unwrap();
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    sc_catalog::save_file_store(
        &catalog,
        &sc_files::FileStoreDef::local("staff", dir.to_string_lossy().as_ref())
            .min_role(Role::of(40)),
    )
    .await?;
    sc_catalog::connect_all_file_stores(&catalog).await?;
    let user =
        sc_auth::create_user(&catalog, "ada@example.com", "a-long-password", Role::of(80)).await?;
    sc_auth::grant_credits(
        &catalog,
        sc_auth::NewCreditGrant {
            user_id: user.id(),
            amount: Decimal::from(20),
            source: "test".into(),
            key: "start".into(),
            kind: String::new(),
            expires_at: None,
            note: None,
            rollover: None,
        },
        sc_catalog::Authority::system("test"),
    )
    .await?;
    let as_ada = TableHost::new(&catalog).caused_by(Role::of(80), Some(user.fields_json()));
    let files = sc_api::code_host::FileStoreHost::new(&catalog)
        .caused_by(Role::of(80), Some(&user.fields_json()));
    let runtime = CodeRuntime::new();
    let run = |code: &str| {
        runtime.run(CodeCall {
            code: code.to_owned(),
            host: Some(&as_ada),
            files: Some(&files),
            ..CodeCall::default()
        })
    };

    // As the caller, the store's floor refuses; as the admin, it is read.
    let err = run(r#"return await llm.transcribe(fs("staff").asUser().open("voice/a.webm"));"#)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("not permitted"), "{err}");
    assert!(uploads_sent(&seen).is_empty(), "refused before sending");
    let out = run(r#"const file = fs("staff").asAdmin().open("voice/a.webm");
           const by_minute = await llm.transcribe(file, {
             detail: true, charge: { credits_per_minute: 2 },
           });
           const by_dollar = await llm.transcribe(file, {
             detail: true, charge: { credits_per_dollar: 1000 },
           });
           const spoken = await llm.speak("Hello", {
             detail: true, charge: { credits_per_dollar: 100000 },
           });
           return { minute: by_minute.credits, dollar: by_dollar.credits,
                    cost: by_dollar.cost, speech: spoken.credits };"#)
    .await?;
    // 90 seconds at 2 a minute is 3; at 0.006 a minute 0.009 dollars, × 1000
    // is 9; 5 characters at 15 per million is 0.000075 dollars, × 100 000 is 7.5.
    let cost = out["cost"].as_f64().unwrap();
    assert!((cost - 0.009).abs() < 1e-12, "{cost}");
    assert_eq!(
        out,
        json!({
            "minute": { "charged": "3", "balance": "17" },
            "dollar": { "charged": "9", "balance": "8" },
            "cost": cost,
            "speech": { "charged": "7.5", "balance": "0.5" },
        })
    );
    assert_eq!(uploads_sent(&seen).len(), 2);

    let calls_before = seen.lock().unwrap().len();
    // A rate per minute charges a transcription and nothing else.
    let err = refused(
        &as_ada,
        json!({ "op": "llm", "what": "speak", "text": "x",
                "charge": { "credits_per_minute": 1 } }),
    )
    .await;
    assert!(
        err.contains("`credits_per_minute` charges llm.transcribe() only"),
        "{err}"
    );
    // An unpriced transcription model charged by the dollar cannot be priced.
    let stub = sc_llm::require_llm_provider(&catalog, "stub").await?;
    sc_llm::save_llm_model(
        &catalog,
        &LlmModelDef::new(stub.id, "stub-unpriced-whisper").kind(ModelKind::Transcription),
    )
    .await?;
    let err = refused(
        &as_ada,
        json!({ "op": "llm", "what": "transcribe", "model": "stub-unpriced-whisper",
                "audio": { "base64": "GkXfo5+ChoE=" },
                "charge": { "credits_per_dollar": 1 } }),
    )
    .await;
    assert!(err.contains("has no prices"), "{err}");
    assert_eq!(
        seen.lock().unwrap().len(),
        calls_before,
        "no refused call reached the provider"
    );
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

/// Every `llm` call that reaches the provider is in the usage log (TODO
/// LU1.2): free and failed ones too, with the application, the user, the kind
/// and what each made; a triggered body's with its chain as the source.
#[tokio::test]
async fn every_call_a_body_makes_is_in_the_usage_log() -> Result<()> {
    let teardown = Teardown::new();
    let (catalog, _seen) = catalog(&teardown).await?;
    sc_llm::install_usage_log(&catalog).await?;
    // A provider nobody is listening for: its call fails at the provider.
    let dead = LlmProviderDef::new("dead", sc_llm::OPENAI_CHAT_BACKEND)
        .with(sc_llm::CFG_BASE_URL, "http://127.0.0.1:1/v1");
    sc_llm::save_llm_provider(&catalog, &dead).await?;
    sc_llm::save_llm_model(
        &catalog,
        &LlmModelDef::new(dead.id, "dead-chat").default_model(),
    )
    .await?;

    let app = uuid::Uuid::new_v4();
    let user = uuid::Uuid::new_v4();
    let as_ada = TableHost::new(&catalog).caused_by(Role::of(80), Some(json!({ "id": user })));
    let origin = sc_catalog::Origin {
        app: Some(sc_catalog::CallingApp {
            id: app,
            url: "https://paddi.example.com".into(),
            scheme: None,
        }),
        ..sc_catalog::Origin::default()
    };
    let generate = json!({ "op": "llm", "what": "generate", "provider": "stub",
                           "messages": [{ "role": "user", "content": "Hi" }] });
    sc_catalog::with_origin(origin, async {
        as_ada.call(generate.clone()).await?;
        as_ada
            .call(json!({ "op": "llm", "what": "transcribe",
                          "provider": "stub", "audio": { "base64": "GkXfo59ChoE=" } }))
            .await?;
        as_ada
            .call(json!({ "op": "llm", "what": "speak", "provider": "stub", "text": "Hello" }))
            .await?;
        let mut failing = generate.clone();
        failing["provider"] = json!("dead");
        assert!(as_ada.call(failing).await.is_err());
        Ok::<_, sc_error::Error>(())
    })
    .await?;
    // A scheduled trigger's body: nobody, outside any application.
    let nightly = TableHost::new(&catalog).chained(vec!["nightly".into()]);
    nightly
        .call(json!({ "op": "llm", "what": "embed", "provider": "stub", "input": ["a", "bb"] }))
        .await?;
    // Refused before the provider: not a provider call, not recorded.
    let mut unknown = generate.clone();
    unknown["model"] = json!("no-such-model");
    assert!(as_ada.call(unknown).await.is_err());

    sc_llm::flush_usage(&catalog).await;
    let usage = sc_llm::recent_llm_usage(&catalog, 50).await?;
    assert_eq!(usage.len(), 5, "{usage:#?}");
    let by_model = |m: &str| usage.iter().find(|u| u.model == m).unwrap();

    let chat = by_model("stub-chat");
    assert_eq!(chat.kind, ModelKind::Chat);
    assert_eq!(
        (chat.provider.as_str(), chat.source_kind),
        ("stub", sc_llm::SourceKind::Code)
    );
    assert_eq!((chat.application_id, chat.user_id), (Some(app), Some(user)));
    assert_eq!(
        (chat.usage.input_tokens, chat.usage.output_tokens),
        (2000, 500)
    );
    assert_eq!(chat.cost, None, "unpriced: unknown, not 0");
    assert_eq!(chat.credits_charged, None, "not charged");
    assert!(chat.ok());

    let whisper = by_model("stub-whisper");
    assert_eq!(
        (whisper.kind, whisper.units),
        (ModelKind::Transcription, 90)
    );
    let tts = by_model("stub-tts");
    assert_eq!((tts.kind, tts.units), (ModelKind::Speech, 5));

    let failed = by_model("dead-chat");
    assert!(!failed.ok());
    assert_eq!(failed.provider, "dead");
    assert_eq!(failed.application_id, Some(app));
    assert!(failed.error.is_some());

    let embed = by_model("stub-embed");
    assert_eq!((embed.kind, embed.units), (ModelKind::Embedding, 2));
    assert_eq!(embed.source_kind, sc_llm::SourceKind::Trigger);
    assert_eq!(embed.source.as_deref(), Some("nightly"));
    assert_eq!(embed.name.as_deref(), Some("nightly"));
    assert_eq!((embed.application_id, embed.user_id), (None, None));
    Ok(())
}
