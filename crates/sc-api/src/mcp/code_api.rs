//! `describe_code_api` — what a JavaScript code body can call.
//!
//! A code body is written by the agent that saves it: a `run_js_code` trigger
//! or workflow step, or a custom API query in `javascript`. Nothing else in the
//! tool surface says what the body's `db` looks like, and a model that is not
//! told writes the API it has seen most — `db.invoices.update(id, values)`,
//! `findOne`, `getRows` — none of which exist here. The failure is silent until
//! the trigger fires, which is the wrong time for an agent to learn it.
//!
//! So the reference is **one page, [`JS_CODE_API`]**, reached two ways:
//! `describe_action` includes it for any action with a JavaScript code setting
//! (the step before `save_trigger`), and this tool answers it for the two paths
//! that never pass through `describe_action` — a custom query, which lives in
//! the applications area, and a workflow step. It is always offered, like the
//! schema tools: a reference grants nothing, and an agent whose areas let it
//! write code in either place must be able to read what the code can call.
//!
//! The page is a transcription of `sc-expr`'s preludes and of what
//! [`crate::code_host`] answers, on the terms `ui/admin/src/codeTypes.ts` is:
//! close to correct rather than provably so. The test below pins the parts an
//! agent most often gets wrong.

use sc_catalog::Catalog;
use sc_error::Result;
use serde_json::{Value as Json, json};

use crate::schema_edit::Grants;

use super::{AdminTool, ToolContext};

/// Reads the reference for a JavaScript code body.
pub const TOOL_DESCRIBE_CODE_API: &str = "describe_code_api";

/// The reference itself, as the model reads it.
pub const JS_CODE_API: &str = include_str!("code_api_js.md");

/// Answer the reference.
pub(super) struct DescribeCodeApi;

#[async_trait::async_trait]
impl AdminTool for DescribeCodeApi {
    fn name(&self) -> &'static str {
        TOOL_DESCRIBE_CODE_API
    }

    fn description(&self, _catalog: &Catalog, _grants: &Grants) -> String {
        "Read the API a JavaScript code body can call — `db` for reading and \
         writing tables, `fetch`, `fs`, `trigger` — and what is in scope \
         (`row`, `user`, `payload`, …). Call it **before writing any** \
         `run_js_code` body, workflow code step or `javascript` API query: the \
         API is this server's own, and a method guessed from another library \
         (`db.t.update(id, values)`, `findOne`) does not exist and fails only \
         when the code runs."
            .to_owned()
    }

    fn parameters(&self) -> Json {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn call(&self, _ctx: &ToolContext<'_>, _grants: &Grants, args: &Json) -> Result<Json> {
        super::arguments(args, &[])?;
        Ok(json!({ "language": "javascript", "reference": JS_CODE_API }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_says_a_statement_is_one_constant_with_bound_values() {
        // TODO-security-monitoring SM6.6: the same advice a save gives.
        assert!(
            JS_CODE_API.contains("**one constant string**"),
            "{JS_CODE_API}"
        );
        assert!(JS_CODE_API.contains("SQL injection"));
        assert!(JS_CODE_API.contains("db.sql(\"… where owner = $1\", [owner])"));
    }

    #[test]
    fn the_reference_teaches_where_then_write_and_names_the_guesses() {
        // The shape an agent is to copy…
        assert!(
            JS_CODE_API.contains("db.invoices.where({ id: row.id }).update({"),
            "{JS_CODE_API}"
        );
        assert!(JS_CODE_API.contains(".where({ id: 7 }).delete()"));
        // …and the ones it guesses, named as absent so a model does not reach
        // for them.
        for guess in [
            "db.t.update(id, values)",
            "db.t.delete(id)",
            "db.t.findOne()",
        ] {
            assert!(JS_CODE_API.contains(guess), "missing `{guess}`");
        }
    }

    #[test]
    fn the_reference_says_what_each_trigger_event_puts_in_scope() {
        // A `none` trigger run through `POST /api/actions/<name>` reads its
        // input from `payload`; naming `row` there is a ReferenceError.
        for taught in [
            "| `none` | — | — | what it was run with: the JSON body of `POST /api/actions/<name>`",
            "| `delete` | the deleted row, as it was |",
            "a `none` trigger reads its input\nfrom `payload`, never `row`",
        ] {
            assert!(JS_CODE_API.contains(taught), "missing `{taught}`");
        }
    }

    #[test]
    fn the_reference_teaches_the_web_globals_status_codes_and_where_logic_goes() {
        // TODO F1.1–F1.5, F1.10.
        for taught in [
            "ownership formula",
            "Never hand-write base64",
            "crypto.subtle.digest(\"SHA-256\"",
            "crypto.password.verify(",
            "crypto.randomUUID()",
            "TextEncoder",
            "throw httpError(401",
            "return response({ status: 201",
            "isDirectory, size, modified",
            "api.myQuery({ anything: 1 })",
            // Issue #82's follow-up: an internal host's bad certificate.
            "{ rejectUnauthorized: false }",
        ] {
            assert!(JS_CODE_API.contains(taught), "missing `{taught}`");
        }
        let tables = JS_CODE_API.find("A table with access rules").unwrap();
        let code = JS_CODE_API.find("A code query or trigger").unwrap();
        assert!(tables < code, "tables come first");
    }

    #[test]
    fn the_reference_teaches_audio_through_llm_and_a_file_handle() {
        // TODO TR1.5: a body that wants a transcript reaches for `fetch` and
        // a key of its own unless the reference shows it `llm` does audio,
        // and reads a whole upload into the sandbox unless it is shown the
        // handle is passed instead.
        for taught in [
            "Do not call a provider's API\nwith `fetch` and a key of your own, for audio either",
            "await llm.transcribe(file, { language: \"en\" })",
            "Pass the handle, not its bytes",
            "await llm.speak(note.body, { voice: \"nova\", format: \"mp3\" })",
            "`credits_per_minute` (of audio transcribed; `transcribe` only)",
        ] {
            assert!(JS_CODE_API.contains(taught), "missing `{taught}`");
        }
    }

    #[test]
    fn the_reference_teaches_the_model_handle_and_not_the_flat_functions() {
        for taught in [
            "const m = await models.get(\"House prices\");",
            "await m.predict(row)",
            "await r.draws(\"alpha\"",
            "await r.writePosterior({",
            "r.asUser().writePosterior(",
        ] {
            assert!(JS_CODE_API.contains(taught), "missing `{taught}`");
        }
        for gone in ["models.draws(", "models.summary(", "models.instance("] {
            assert!(!JS_CODE_API.contains(gone), "still teaches `{gone}`");
        }
    }

    #[test]
    fn the_reference_says_each_handle_and_each_library_has_its_own_authority() {
        // What upgrading apps to caller-authority queries tripped over: a
        // `db.asAdmin()` that was taken to cover `trigger` and `fs`, and a file
        // owner rule that refuses another user's writes.
        for taught in [
            "**Each handle has its own authority.** `db.asAdmin()` covers `db` and nothing else",
            "await trigger(\"notify_admin\").asAdmin().run({ id });",
            "(await models.get(\"churn\")).asAdmin();",
            "The owner grants access; it hides nothing.",
            "**only by\nits owner** or by `asAdmin()` code",
            "records the caller as the owner when the file has none yet",
            "may rebind its own handle at its top level (`db = db.asAdmin();`)",
        ] {
            assert!(JS_CODE_API.contains(taught), "missing `{taught}`");
        }
    }

    #[test]
    fn the_reference_teaches_mail_send_over_the_html_tag_not_a_raw_template() {
        for taught in [
            "await mail.send({",
            "html`<p>Dear ${person.name}</p>",
            "**escapes every value it inserts**",
            "`html.raw(markup)`",
            "mail.preview(",
            "Do **not** run a `send_email` trigger with\n`{{! payload.html }}`",
            "is **not** undone",
        ] {
            assert!(JS_CODE_API.contains(taught), "missing `{taught}`");
        }
    }
}
