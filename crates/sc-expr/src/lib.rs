//! JavaScript formula expressions for authorization and calculated fields
//! (technical design §7.3; TODO "Ownership Formulae & RLS" Phase 1).
//!
//! An ownership formula is a single JavaScript expression over a row's fields,
//! the current `user`, the operation flags (`_read`, `_insert`, `_update`,
//! `_delete`, `_write`) and Ⱶ-joinfields (`publisherⱵname` — one *identifier*,
//! because Ⱶ is a letter to JavaScript). This crate owns that language:
//!
//! - [`Formula::parse`] runs swc over the source, requires a single pure
//!   expression, and lowers it into the crate's own [`Ast`] — the one tree both
//!   later evaluators consume, which is what makes their parity provable.
//! - [`Formula::validate`] classifies every free variable against a
//!   [`SchemaShape`] (the caller's projection of its tables — this crate sits
//!   below `sc-catalog` and never sees a `Table`), yielding an [`Analysis`] or
//!   an error naming the identifier an admin has to fix.
//!
//! - [`Template`] is the same language in a **string**: `{{ }}` tokens, each one
//!   a `Formula`, validated against the same shape and evaluated by the same
//!   evaluator. An email's subject, a `fetch` URL and a message body are
//!   interpolated by this and nothing else, so a token means in a template
//!   exactly what it means in a calculated field.
//!
//! - [`translate`] is the **symbolic evaluator**: it turns a formula into a
//!   boolean `sc_query::Expr` for one [`Operation`] (the flags fold to
//!   constants) under one [`UserEnv`] — `Inline` (user values as literals, for
//!   runtime WHERE injection) or `Guc` (`current_setting('sc.user', true)`
//!   JSON extraction, for RLS policies). What has no SQL counterpart with
//!   matching semantics is a [`TranslateError::Untranslatable`] naming the
//!   construct, which the runtime path answers by falling back to the reified
//!   evaluator — Phase 3, on `deno_core`, consuming this same [`Ast`].
//!
//! - [`CodeRuntime`] is the other engine: opaque JavaScript **code bodies**
//!   (`run_js_code`), on their own pool of isolates, with one op reaching one
//!   [`CodeHost`]. A code body may query and write tables; a formula never can,
//!   and the two isolates are separate so that a blocking host call can never sit
//!   in front of an authorization decision. This crate does not learn what a
//!   table is — the host takes JSON plans and answers JSON.

mod agg;
mod analyze;
mod ast;
mod code;
#[cfg(feature = "eval")]
mod code_crypto;
mod code_library;
mod code_reply;
mod code_sql;
mod eval;
mod formula;
mod geo;
pub mod html;
#[cfg(feature = "eval")]
mod normalise;
mod request;
mod rewrite;
mod shape;
mod subquery;
mod template;
mod translate;

pub use agg::{AggUse, INVERSE};
pub use analyze::{
    Ambient, AmbientUse, Analysis, FreeVars, JOIN, JoinPath, ModelCall, ModuleArg, ModuleCall,
    OpFlag, PREDICT, VISITOR, VISITOR_CALL, hoisted_call_key,
};
pub use ast::{Ast, BinaryOp, MAX_FORMULA_DEPTH, MemberProp, UnaryOp};
#[cfg(feature = "eval")]
pub use code::CodeRuntime;
pub use code::{
    CodeAdapter, CodeCall, CodeHost, CodeHosts, ConsoleLine, ConsoleSink, DB_PRELUDE,
    DEFAULT_CODE_TIMEOUT, DEFAULT_CODE_WORKERS, DEFAULT_FETCH_TIMEOUT, DEFAULT_MAX_FETCHES,
    DEFAULT_MAX_FILE_OPS, DEFAULT_MAX_HOST_CALLS, DEFAULT_MAX_INFLIGHT, DEFAULT_MAX_MODULE_CALLS,
    DEFAULT_MAX_TRIGGER_RUNS, DocRequest, FETCH_MARGIN, FetchHost, FileHost, LiveHost, LiveTopics,
    MAX_CODE_TIMEOUT, MAX_CONSOLE_LINES, MAX_LIVE_PUBLISHES, MIN_FETCH_WINDOW,
    MIN_MODULE_FN_WINDOW, MIN_TRIGGER_WINDOW, MODULE_FN_MARGIN, ModuleFnArg, ModuleFnHost,
    ModuleFnHosts, ModuleFunction, PYTHON, RunTrace, SchemaSnapshot, TRIGGER_MARGIN, TraceSink,
    TriggerHost, V1_API_JS, console_sink, document_request, read_trace, set_isolate_prime,
    take_console, trace_sink,
};
pub use code_library::{CodeLibraries, check_code_library, imported_libraries};
pub use code_reply::{
    CodeFailure, CodeResponse, FileReply, RawReply, SERVER_OWNED_HEADERS, StreamReply,
    allowed_header, bytes_binding, bytes_key, code_failure, response_key, take_code_response,
};
pub use code_sql::{SqlBuiltForm, SqlBuiltFromValues, sql_built_from_values};
#[cfg(feature = "eval")]
pub use eval::DenoEvaluator;
pub use eval::{FormulaCall, JsEvaluator};
pub use formula::Formula;
pub use geo::{GEO, GEO_FUNCTIONS, GeoFunction, GeoResult, geo_function};
pub use request::{
    MAX_REQUEST_KEY_BYTES, MAX_REQUEST_KEYS, REQUEST_GUC_PREFIX, RequestUses, RequestValues,
    check_request_uses, is_request_key, request_guc,
};
pub use rewrite::{Replacement, object_literal_entries, rename_relation_table, rewrite_free_refs};
pub use shape::{FieldKind, FieldShape, KeyShape, RowsOf, SchemaShape, TableShape};
pub use subquery::{
    AggFunc, AggregateSpec, aggregate_expr, correlated_aggregate, correlation, correlation_to,
};
pub use template::{Escape, MAX_PASSES, RenderMode, Template, Token};
pub use translate::{
    AmbientValues, CalcFields, Env, NOW_GUC, Operation, SESSION_GUC, TranslateError, USER_GUC,
    UserEnv, join_path_expr, join_path_expr_rooted, session_ambient, translate, translate_rooted,
    translate_update_check, translate_value, translate_value_rooted,
};
