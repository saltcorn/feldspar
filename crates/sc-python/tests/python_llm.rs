//! `llm` from a Python body: `llm.generate` and `llm.embed` lower to the
//! `op: "llm"` requests on the `db` host that the JavaScript `llm` sends, which
//! is what `sc-api`'s host answers (`code_host_llm.rs` there, end to end).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sc_error::Result;
use sc_expr::{CodeCall, CodeHost, FileHost};
use sc_python::PythonRuntime;
use serde_json::{Value as Json, json};

/// Keeps every request; answers `generate` with `{ text: "hi", … }` and `embed`
/// with `[len]` per text.
#[derive(Default)]
struct Echo {
    requests: Mutex<Vec<Json>>,
}

#[async_trait]
impl CodeHost for Echo {
    async fn call(&self, request: Json) -> Result<Json> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(match request["what"].as_str() {
            Some("generate") => json!({ "text": "hi", "provider": "stub", "model": "m",
                                        "usage": {}, "cost": null }),
            Some("transcribe") => json!({ "text": "heard", "seconds": 2.0 }),
            Some("speak") => json!({ "base64": "SUQz", "mime": "audio/mpeg", "format": "mp3" }),
            _ => Json::Array(
                request["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| json!([t.as_str().unwrap().len()]))
                    .collect(),
            ),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn llm_lowers_to_the_requests_the_javascript_llm_sends() {
    let host = Arc::new(Echo::default());
    let answer = PythonRuntime::new()
        .run(CodeCall {
            code: r#"
one = llm.generate("Hello")
full = llm.generate("c", messages=[{"role": "user", "content": "a"}], system="Be brief.",
                    model="m", temperature=0, detail=True)
try:
    llm.embed(7)
    refused = None
except TypeError as e:
    refused = str(e)
return [one, full["provider"], llm.embed("four", charge={"credits_per_1k_input": 1}),
        llm.embed(["a", "bb"], provider="stub"),
        refused]
"#
            .to_owned(),
            host: Some(host.as_ref() as &dyn CodeHost),
            ..CodeCall::default()
        })
        .await
        .unwrap();
    assert_eq!(
        answer,
        json!([
            "hi",
            "stub",
            [4],
            [[1], [2]],
            "llm.embed() takes text, not int"
        ])
    );
    let requests = host.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 4, "{requests:?}");
    assert_eq!(
        requests[0],
        json!({ "op": "llm", "what": "generate",
                "messages": [{ "role": "user", "content": "Hello" }] })
    );
    assert_eq!(
        requests[1],
        json!({ "op": "llm", "what": "generate", "system": "Be brief.", "model": "m",
                "temperature": 0,
                "messages": [{ "role": "user", "content": "a" },
                             { "role": "user", "content": "c" }] })
    );
    assert_eq!(
        requests[2],
        json!({ "op": "llm", "what": "embed", "input": ["four"],
                "charge": { "credits_per_1k_input": 1 } })
    );
    assert_eq!(
        requests[3],
        json!({ "op": "llm", "what": "embed", "input": ["a", "bb"], "provider": "stub" })
    );
}

/// A file host that is never asked anything: a handle passed to
/// `llm.transcribe` is the server's to read.
#[derive(Default)]
struct NoFiles {
    asked: Mutex<Vec<Json>>,
}

#[async_trait]
impl FileHost for NoFiles {
    async fn files(&self, request: Json) -> Result<Json> {
        self.asked.lock().unwrap().push(request);
        Ok(Json::Null)
    }

    fn store_names(&self) -> Vec<String> {
        vec!["uploads".to_owned()]
    }
}

/// `llm.transcribe` sends bytes as base64 and a file handle as where the file
/// is; `llm.speak` answers bytes (TODO TR1.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transcribe_and_speak_lower_to_the_requests_the_javascript_llm_sends() {
    let host = Arc::new(Echo::default());
    let files = NoFiles::default();
    let answer = PythonRuntime::new()
        .run(CodeCall {
            code: r#"
said = []
for f in (lambda: llm.transcribe("a.webm"), lambda: llm.speak(b"x")):
    try:
        f()
    except TypeError as e:
        said.append(str(e))
full = llm.speak("Hello", voice="nova", detail=True)
return [llm.transcribe(b"\x01\x02\x03", language="en"),
        llm.transcribe(fs("uploads").as_user().open("voice/a.webm"), detail=True,
                       charge={"credits_per_minute": 2})["seconds"],
        list(llm.speak("Hi")), list(full["bytes"]), full["mime"], "base64" in full, said]
"#
            .to_owned(),
            host: Some(host.as_ref() as &dyn CodeHost),
            files: Some(&files),
            ..CodeCall::default()
        })
        .await
        .unwrap();
    assert!(files.asked.lock().unwrap().is_empty());
    assert_eq!(
        answer,
        json!([
            "heard",
            2.0,
            [0x49, 0x44, 0x33],
            [0x49, 0x44, 0x33],
            "audio/mpeg",
            false,
            [
                "llm.transcribe() takes audio: bytes or a file handle, as in fs(store).open(path)",
                "llm.speak() takes text, not bytes"
            ]
        ])
    );
    let requests = host.requests.lock().unwrap().clone();
    assert_eq!(
        requests[0],
        json!({ "op": "llm", "what": "speak", "text": "Hello", "voice": "nova" })
    );
    assert_eq!(
        requests[1],
        json!({ "op": "llm", "what": "transcribe", "language": "en",
                "audio": { "base64": "AQID" } })
    );
    assert_eq!(
        requests[2],
        json!({ "op": "llm", "what": "transcribe", "charge": { "credits_per_minute": 2 },
                "file": { "store": "uploads", "path": "voice/a.webm", "authority": "user" } })
    );
    assert_eq!(requests.len(), 4, "{requests:?}");
}
