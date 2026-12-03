//! `sc-llm` — the LLM provider seam (design §11.1).
//!
//! Layer 6. This crate knows **providers, messages, tools and streaming, and
//! nothing about Saltcorn**: no agents, no traits, no loop, no rows. Its twin
//! above it, `sc-agent`, knows agents, traits and the loop and nothing about
//! which vendor is on the other end. That separation is the reason there are two
//! crates rather than one, and it is what lets either be replaced without the
//! other noticing.
//!
//! ## What is here
//!
//! - The **vocabulary** ([`message`]): [`LlmRequest`], [`LlmMessage`],
//!   [`ToolSpec`], [`ToolCall`], [`LlmDelta`], [`Usage`]. Ours, not a provider
//!   crate's — nothing `rig-core` exposes appears in a public signature here.
//! - The **seam** ([`provider`]): the object-safe [`LlmProvider`] trait and
//!   [`LlmStream`], with [`LlmStream::collect`] as the single place the
//!   streaming and non-streaming shapes meet.
//! - Three **adapters** ([`openai`], [`anthropic`], [`openai_chat`]) over
//!   `rig-core`, sharing one translation module (`rig_bridge`).
//! - What the loop needs to know about a model: its [`ModelCapabilities`]
//!   ([`capabilities`]), its [`Prices`] ([`pricing`]) and a token estimate
//!   ([`estimate`]).
//! - The **call log** ([`logging`]): every configured provider is wrapped in a
//!   [`LoggedProvider`], so a model call reports itself — a summary line with
//!   its token cost at `info`, and the whole request and response at `trace`
//!   (§16).
//! - The **configured entities** ([`def`], [`model`], [`storage`]):
//!   [`LlmProviderDef`] and its [`LlmModelDef`]s, the backend registry,
//!   `_fd_llm_providers` and `_fd_llm_models`, and [`connect_model`] — a
//!   provider and its models are named records an admin fills in, exactly as a
//!   file store is.
//! - The **non-chat calls** ([`embed`](mod@embed), [`image`], [`speech`],
//!   [`transcribe`](mod@transcribe), sharing `endpoint.rs`): embeddings, image
//!   generation, text to speech and speech to text against a model row of that
//!   [`ModelKind`], each returning a [`ModelCall`] to log and charge
//!   (TODO-agent-skills AS3, TODO TR1).
//! - The **usage log** ([`usage`]): one `_fd_llm_usage` row per provider call,
//!   whoever made it, written in the background and pruned past its retention
//!   (TODO LU1), and read back as totals by [`usage_report`].
//! - The **host's provider** and the **default provider** ([`host`]): one
//!   provider may come from `feldspar.toml` instead of a row — usable, listed,
//!   never editable here — and the admin picks which provider is used when
//!   nothing names one.
//!
//! ## What is deliberately not here
//!
//! rig's `Agent`, its tool registry, its RAG and vector stores. The loop is
//! `sc-agent`'s because it persists to `_fd_runs`, runs every tool as the
//! chatting user, and streams to a browser — none of which a provider crate can
//! know about. Concretely, rig's `CompletionModel` is not object-safe (associated
//! types, `impl Future`, `Clone`), so a `Box<dyn>` chosen from stored
//! configuration needs a seam whatever crate is underneath.
//!
//! Encryption at rest for API keys is out of scope for this milestone, by
//! decision: a key sits in the primary database like every other configuration
//! value. What *is* guaranteed is that it does not leave through the API —
//! see [`sc_types::redact_attrs`] and [`FormField::secret`](sc_types::FormField::secret).

/// This crate's own tables' access to the primary database
/// (TODO-code-quality Q3.5): the one `Unchecked::system` its internal stores
/// make, listed in docs/SECURITY_REVIEW_2026-10.md's system-authority
/// inventory. Crate-private, so nothing outside the crate borrows it.
pub(crate) const INTERNAL_TABLES: sc_catalog::Unchecked<'static> =
    sc_catalog::Unchecked::system("sc-llm: LLM usage and conversation storage");

pub mod anthropic;
pub mod capabilities;
pub mod def;
pub mod embed;
mod endpoint;
pub mod estimate;
pub mod host;
mod http;
pub use http::PROVIDER_READ_TIMEOUT;
pub mod image;
pub mod listing;
pub mod logging;
pub mod message;
pub mod meter;
pub mod model;
pub mod openai;
pub mod openai_chat;
pub mod pricing;
pub mod provider;
pub mod request_options;
mod rig_bridge;
pub mod speech;
pub mod storage;
pub mod transcribe;
pub mod usage;
pub mod usage_report;

pub use capabilities::{
    CFG_CONTEXT_WINDOW, CFG_EDIT_FORMAT, CFG_NATIVE_APPLY_PATCH, CFG_PARALLEL_TOOL_CALLS,
    CFG_PARALLEL_TOOL_CALLS_DEFAULT, CFG_PROMPT_CACHING, CFG_REASONING_REPLAY, CFG_VISION,
    CFG_WORKING_BUDGET, EditFormat, MAX_BUILT_IN_WORKING_BUDGET, ModelCapabilities, PromptCaching,
    UNKNOWN_CONTEXT_WINDOW, UNKNOWN_WORKING_BUDGET,
};
pub use def::{
    ANTHROPIC_BACKEND, CFG_API_KEY, CFG_BASE_URL, LlmProviderDef, LlmProviderDefId,
    OPENAI_CHAT_BACKEND, OPENAI_RESPONSES_BACKEND, anthropic_config_spec, connect_model,
    openai_chat_config_spec, openai_config_spec, provider_config_spec, registered_backends,
    validate_provider_config,
};
pub use embed::{Embeddings, embed, embedding_provider, resolve_model};
pub use endpoint::ModelCall;
pub use estimate::{
    TokenEstimator, estimate_tokens, image_tokens, message_tokens, text_tokens,
};
pub use host::{
    HostLlmProvider, default_llm_provider, host_llm_provider, host_provider_id,
    is_host_llm_provider, set_default_llm_provider, set_host_llm_provider,
};
pub use image::{GeneratedImage, ImageRequest, generate_image};
pub use listing::{fetch_host_models, parse_model_listing};
pub use logging::{LoggedProvider, request_summary, response_summary};
pub use message::{
    AssistantMessage, Attachment, CachePlan, ImagePart, LlmDelta, LlmMessage, LlmRequest,
    MAX_ATTACHMENTS, MAX_IMAGE_ATTACHMENT_BYTES, MAX_TEXT_ATTACHMENT_BYTES, ProviderItem,
    StopReason, ToolCall, ToolSpec, Usage, check_attachments,
};
pub use meter::{
    ATTR_CREDITS_MIN_BALANCE, ATTR_CREDITS_PER_1K_INPUT, ATTR_CREDITS_PER_1K_OUTPUT,
    ATTR_CREDITS_PER_DOLLAR, ATTR_CREDITS_PER_MINUTE, Meter,
};
pub use model::{
    ConnectedModel, LlmModelDef, LlmModelDefId, ModelKind, model_config_spec,
    normalise_model_config, validate_model_config,
};
pub use pricing::{
    CFG_PRICE_CACHE_WRITE, CFG_PRICE_CACHED_INPUT, CFG_PRICE_INPUT, CFG_PRICE_OUTPUT,
    CFG_PRICE_PER_IMAGE, CFG_PRICE_PER_MILLION_CHARACTERS, CFG_PRICE_PER_MINUTE, Prices,
};
pub use provider::{DeltaStream, LlmProvider, LlmStream};
pub use request_options::{
    CFG_EXTRA_PARAMS, CFG_REASONING_EFFORT, ReasoningEffort, RequestDefaults, WithRequestDefaults,
    extra_params_from_setting,
};
pub use speech::{Speech, SpeechRequest, speak};
pub use storage::{
    LLM_MODELS_TABLE, LLM_PROVIDERS_TABLE, bootstrap_llm_models, bootstrap_llm_providers,
    check_model_saveable, check_provider_saveable, delete_llm_model, delete_llm_provider,
    list_llm_models, list_llm_providers, load_llm_model, load_llm_model_by_name, load_llm_provider,
    load_llm_provider_by_name, require_llm_model, require_llm_provider, require_model_of_kind,
    save_llm_model, save_llm_provider,
};
pub use transcribe::{MAX_TRANSCRIPTION_BYTES, Transcript, TranscriptionRequest, transcribe};
pub use usage::{
    LLM_USAGE_TABLE, SourceKind, UsageEntry, UsageLog, bootstrap_llm_usage, flush_usage,
    install_usage_log, prune_llm_usage, recent_llm_usage, usage_retention_days,
};
pub use usage_report::{UsageGroup, UsageGroupBy, UsageQuery, summarize_llm_usage};
