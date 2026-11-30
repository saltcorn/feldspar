//! The admin API's endpoints: lLM providers and their models.
//!
//! `sc-server`'s `handlers::llm` holds their handlers.

use super::*;

/// Declare this domain's endpoints on `set`.
#[allow(clippy::too_many_lines)]
pub(super) fn register(set: &mut EndpointSet) {
    // A provider, like a file store, exists only as its stored row (§9, §11.1),
    // and these endpoints are that row's lifecycle. The shape is deliberately
    // the file stores' shape one crate over: id-addressed configuration, a
    // backends endpoint carrying each backend's declared settings so the form is
    // generic. Its models are rows of their own, with their own endpoints below.
    //
    // The one thing that is *not* a copy is what the config carries. A provider's
    // config holds an API key, so every response redacts it
    // (`sc_types::redact_attrs`) and every save merges the sentinel back
    // (`merge_secrets`). That happens where the record is serialised, in the
    // handler, rather than in the screen — see §11.1.

    set.register(
        Endpoint::new(
            ids::LIST_LLM_PROVIDERS,
            Method::Get,
            api().lit("llm-providers"),
        )
        .output(TypeSchema::array(llm_provider_schema()))
        // Read-only, and its keys come back as the secret sentinel: an
        // agent setting up another agent needs the provider and model
        // names `createAgent` takes, and none of the credentials.
        .mcp(
            "List the LLM providers: each one's name and id (what an agent's \
                 `provider` names), backend and settings, with API keys masked. \
                 Read the models of one with `listLlmModels`. Set one up with \
                 `listLlmProviderBackends`, `createLlmProvider`, `createLlmModel` \
                 and `testLlmModel`; code bodies reach them as `llm`.",
        ),
    );

    set.register(
        Endpoint::new(
            ids::CREATE_LLM_PROVIDER,
            Method::Post,
            api().lit("llm-providers"),
        )
        .input(llm_provider_input_schema())
        .output(llm_provider_schema())
        .mcp(
            McpTag::new(
                "Add an LLM provider: a `name` (what an agent's `provider` and a code \
                 body's `llm.generate({ provider })` name), a `backend` from \
                 `listLlmProviderBackends` (`openai_responses`, `anthropic`, or \
                 `openai_chat` for any OpenAI-compatible host such as Ollama or \
                 OpenRouter) and its `config` per that backend's settings, e.g. \
                 `{ \"api_key\": \"…\", \"base_url\": \"…\" }`. The key is never \
                 shown again: every read masks it. A provider serves nothing until it \
                 has models: add them with `createLlmModel`.",
            )
            .needs(Grant::Create),
        ),
    );

    set.register(
        Endpoint::new(
            ids::UPDATE_LLM_PROVIDER,
            Method::Put,
            api().lit("llm-providers").param("id", ValueType::Uuid),
        )
        .input(llm_provider_input_schema())
        .output(llm_provider_schema())
        .mcp(
            McpTag::new(
                "Change an LLM provider, by id: the whole definition, as \
                 `createLlmProvider` takes it. A masked key, as `listLlmProviders` \
                 shows it, keeps the stored key; send a new one to replace it. The \
                 provider the configuration file supplies cannot be changed.",
            )
            .needs(Grant::Edit),
        ),
    );

    set.register(
        Endpoint::new(
            ids::DELETE_LLM_PROVIDER,
            Method::Delete,
            api().lit("llm-providers").param("id", ValueType::Uuid),
        )
        .output(TypeSchema::struct_of([StructField::new(
            "deleted",
            TypeSchema::bool(),
        )]))
        .mcp(
            McpTag::new(
                "Delete an LLM provider and its models, by id. Refused while an agent \
                 uses it, naming the agents.",
            )
            .needs(Grant::Drop),
        ),
    );

    // Make a provider the installation's default: the one used where nothing
    // names a provider (a new application's builder agent, a translation). The
    // provider the configuration file supplies may be made the default like any
    // other — choosing it is using it, not changing it.
    set.register(
        Endpoint::new(
            ids::SET_DEFAULT_LLM_PROVIDER,
            Method::Put,
            api()
                .lit("llm-providers")
                .param("id", ValueType::Uuid)
                .lit("default"),
        )
        .output(llm_provider_schema())
        .mcp(
            McpTag::new(
                "Make an LLM provider the installation's default, by id: the one used \
                 wherever nothing names a provider — a code body's `llm.generate()`, a \
                 new builder agent, a translation.",
            )
            .needs(Grant::Edit),
        ),
    );

    // The registered backends with their settings spec, so the create/edit form
    // renders controls for a backend it knows nothing about — the same move
    // `listFileStoreBackends` and `listFrameworks` make.
    set.register(
        Endpoint::new(
            ids::LIST_LLM_PROVIDER_BACKENDS,
            Method::Get,
            api().lit("llm-provider-backends"),
        )
        .output(TypeSchema::array(llm_backend_info_schema()))
        .mcp(
            "List the LLM provider backends and the settings each takes in a \
             provider's `config` — which are required, and which (the API key) are \
             secret.",
        ),
    );

    // One row per model a provider serves (TODO §3a): the name sent on the wire,
    // whether it is the provider's default, and the model's own settings
    // (prices, context window, capability overrides), declared per backend.
    // Blank settings mean the built-in defaults, so a listed model carries
    // both what is stored and what that resolves to.

    set.register(
        Endpoint::new(
            ids::LIST_LLM_MODELS,
            Method::Get,
            api()
                .lit("llm-providers")
                .param("id", ValueType::Uuid)
                .lit("models"),
        )
        .output(TypeSchema::array(llm_model_schema()))
        .mcp(
            "List a provider's models: each one's name (what an agent's `model` \
             names), kind (chat, embedding, image, speech), whether it is the \
             provider's default, and its settings — prices, context window, \
             reasoning effort.",
        ),
    );

    set.register(
        Endpoint::new(
            ids::CREATE_LLM_MODEL,
            Method::Post,
            api()
                .lit("llm-providers")
                .param("id", ValueType::Uuid)
                .lit("models"),
        )
        .input(llm_model_input_schema())
        .output(llm_model_schema())
        .mcp(
            McpTag::new(
                "Add a model to an LLM provider, by the provider's id: `name` is the \
                 vendor's model id as sent on the wire (`gpt-5-mini`, \
                 `claude-sonnet-5`, `text-embedding-3-small`), `kind` is chat (the \
                 default), embedding, image or speech, and `is_default` makes it the \
                 provider's default of its kind — what an agent or `llm.generate()` / \
                 `llm.embed()` uses when no model is named. `config` holds optional \
                 settings per `listLlmModelSettings` (prices, context window); `{}` \
                 is the built-in defaults.",
            )
            .needs(Grant::Create),
        ),
    );

    set.register(
        Endpoint::new(
            ids::UPDATE_LLM_MODEL,
            Method::Put,
            api().lit("llm-models").param("id", ValueType::Uuid),
        )
        .input(llm_model_input_schema())
        .output(llm_model_schema())
        .mcp(
            McpTag::new(
                "Change a model row, by its id: the whole row, as `createLlmModel` \
                 takes it. Its kind is fixed once saved.",
            )
            .needs(Grant::Edit),
        ),
    );

    // Refused while an agent calls the model — by name, or as its provider's
    // default — and the refusal names the agents.
    set.register(
        Endpoint::new(
            ids::DELETE_LLM_MODEL,
            Method::Delete,
            api().lit("llm-models").param("id", ValueType::Uuid),
        )
        .output(TypeSchema::struct_of([StructField::new(
            "deleted",
            TypeSchema::bool(),
        )]))
        .mcp(
            McpTag::new(
                "Delete a model row, by its id. Refused while an agent calls it, \
                 naming the agents.",
            )
            .needs(Grant::Drop),
        ),
    );

    // The model settings a backend declares for a kind of model (chat when
    // `kind` is left out), so the model form renders controls for a backend
    // it knows nothing about. A kind the backend does not serve is refused.
    set.register(
        Endpoint::new(
            ids::LIST_LLM_MODEL_SETTINGS,
            Method::Get,
            api()
                .lit("llm-provider-backends")
                .param("backend", ValueType::Text)
                .lit("model-settings"),
        )
        .query([QueryParam::new("kind", ValueType::Text)])
        .output(TypeSchema::array(form_field_schema()))
        .mcp(
            "List the settings a backend takes in a model's `config`, for a `kind` of \
             model (chat when left out).",
        ),
    );

    // **Fetch models.** Asks the provider's host which models it serves and
    // answers the names that have no row yet. A host with no listing is an
    // `ok: false` with a message saying to type the name, not an error: it is
    // the answer to the question.
    set.register(
        Endpoint::new(
            ids::FETCH_LLM_MODELS,
            Method::Post,
            api()
                .lit("llm-providers")
                .param("id", ValueType::Uuid)
                .lit("fetch-models"),
        )
        .output(TypeSchema::struct_of([
            StructField::new("ok", TypeSchema::bool()),
            StructField::new("message", TypeSchema::text()),
            StructField::new("names", TypeSchema::array(TypeSchema::text())),
        ]))
        // A question rather than a change, but part of setting a provider up,
        // and a tagged POST declares a grant.
        .mcp(
            McpTag::new(
                "Ask an LLM provider's host which models it serves, by the provider's \
                 id: the names that have no model row yet. `ok: false` with a message \
                 when the host has no listing.",
            )
            .needs(Grant::Create),
        ),
    );

    // **Test.** Sends one trivial prompt to one model through one key, and
    // reports what came back — or the provider's own error text — with the
    // capabilities and prices the model resolved to. It exists because a wrong
    // key or model name is otherwise discovered inside a chat transcript.
    //
    // It takes the provider's config and the model's in the body rather than
    // working from saved rows, so a model can be tested before it is saved. A
    // submitted secret sentinel still resolves against the stored provider when
    // `provider_id` names one, so testing does not require retyping the key.
    set.register(
        Endpoint::new(
            ids::TEST_LLM_MODEL,
            Method::Post,
            api().lit("llm-model-test"),
        )
        .input(TypeSchema::struct_of([
            StructField::new("provider_id", TypeSchema::optional(TypeSchema::uuid())),
            StructField::new("backend", TypeSchema::text()),
            StructField::new("config", TypeSchema::json()),
            StructField::new("name", TypeSchema::text()),
            StructField::new("model_config", TypeSchema::optional(TypeSchema::json())),
            // The model's kind; left out is chat.
            StructField::new("kind", TypeSchema::optional(TypeSchema::text())),
        ]))
        .output(TypeSchema::struct_of([
            StructField::new("ok", TypeSchema::bool()),
            // The model's reply on success, the provider's own words on
            // failure. One field because the admin reads one thing either
            // way: "did this work, and what did it say".
            StructField::new("message", TypeSchema::text()),
            StructField::new("model", TypeSchema::text()),
            StructField::new("capabilities", TypeSchema::json()),
            StructField::new("prices", TypeSchema::json()),
        ]))
        // Sends one short prompt, so it is part of setting up rather than a
        // free read; a tagged POST declares a grant.
        .mcp(
            McpTag::new(
                "Test a model before or after saving it: sends one trivial request \
                 and answers `ok` with the model's reply or the provider's own error. \
                 Pass `provider_id` with a provider's masked `config` (from \
                 `listLlmProviders`) to test with its stored key.",
            )
            .needs(Grant::Create),
        ),
    );

    // **Usage** (TODO LU1.6): the usage log (`_fd_llm_usage`) read back as
    // totals — every provider call, from agents, code bodies, triggers, vector
    // fields, the translator and the tests above. Filtered by the query, grouped
    // by `group_by` (a comma-separated list), one total when it names none.
    set.register(
        Endpoint::new(ids::LIST_LLM_USAGE, Method::Get, api().lit("llm-usage"))
            .query([
                // RFC 3339 instants, or dates (`2026-11-01`, midnight UTC).
                QueryParam::new("from", ValueType::Text),
                QueryParam::new("to", ValueType::Text),
                // An application's id.
                QueryParam::new("application", ValueType::Text),
                // A user's id.
                QueryParam::new("user", ValueType::Text),
                QueryParam::new("model", ValueType::Text),
                QueryParam::new("kind", ValueType::Text),
                QueryParam::new("source_kind", ValueType::Text),
                QueryParam::new("group_by", ValueType::Text),
            ])
            .output(TypeSchema::array(llm_usage_group_schema()))
            .mcp(
                "LLM usage and cost: every call to an LLM provider (agents, code bodies' \
                 `llm.*`, triggers, vector fields, translation, model tests), totalled. \
                 Filter by `from` and `to` (dates or RFC 3339 instants; `to` is \
                 exclusive), `application` and `user` (ids), `model`, `kind` (chat, \
                 embedding, image, speech, transcription) and `source_kind` (agent, \
                 code, trigger, vector, translation, admin); group by a comma-separated \
                 `group_by` of day, model, provider, application, user, kind, \
                 source_kind. Each group has its `key`, `calls`, `failed`, tokens, \
                 `units`, `cost` in the price's currency (null when a call's model has \
                 no price, with `unpriced` counting those) and `credits_charged`.",
            ),
    );
}

/// One group of `listLlmUsage`'s answer.
fn llm_usage_group_schema() -> TypeSchema {
    TypeSchema::struct_of([
        // The group's key: an entry per grouping asked for. An application
        // or user is its id, null for a call made for none.
        StructField::new("key", TypeSchema::json()),
        StructField::new("calls", TypeSchema::int()),
        StructField::new("failed", TypeSchema::int()),
        StructField::new("input_tokens", TypeSchema::int()),
        StructField::new("cached_tokens", TypeSchema::int()),
        StructField::new("output_tokens", TypeSchema::int()),
        StructField::new("units", TypeSchema::int()),
        StructField::new(
            "cost",
            TypeSchema::optional(TypeSchema::Value(ValueType::Float)),
        ),
        StructField::new("unpriced", TypeSchema::int()),
        // A decimal, as a string: credits are exact.
        StructField::new("credits_charged", TypeSchema::Value(ValueType::Decimal)),
    ])
}

/// The fields of an LLM provider's definition that an admin sets.
///
/// Shorter than a file store's by one: there is no `min_role`, because a
/// provider is reached only through an agent and it is the agent that carries
/// who may chat with it (§11.2). A floor here as well would be a second
/// authority over the same question.
fn llm_provider_fields() -> Vec<StructField> {
    vec![
        StructField::new("name", TypeSchema::text()),
        StructField::new("description", TypeSchema::text()),
        StructField::new("backend", TypeSchema::text()),
        // The backend's settings. **On the way out this is redacted**: a
        // `secret` setting reads back as the sentinel, never as the key.
        StructField::new("config", TypeSchema::json()),
    ]
}

/// An LLM provider as reported to the admin UI.
///
/// `id` is not optional here, unlike a file store's: even the provider the
/// configuration file supplies, which has no row, has an id derived from its
/// name. That one is `from_config_file`, and neither it nor its models can be
/// edited or deleted. `is_default` marks the installation's default provider —
/// exactly one in a non-empty listing.
///
/// There is no `connected` either, and its absence is the design: connecting a
/// provider builds an HTTP client and sends nothing, so "connected" would be a
/// word for "the configuration parsed" — which the admin already knows, because
/// the save succeeded. Whether a model *works* is a request, and that is what
/// `testLlmModel` is.
fn llm_provider_schema() -> TypeSchema {
    let mut fields = vec![StructField::new("id", TypeSchema::uuid())];
    fields.extend(llm_provider_fields());
    fields.extend([
        StructField::new("from_config_file", TypeSchema::bool()),
        StructField::new("is_default", TypeSchema::bool()),
    ]);
    TypeSchema::Struct(fields)
}

/// The body accepted when creating or updating a provider: the definition's
/// fields minus the id (server-assigned on create, taken from the path on
/// update).
fn llm_provider_input_schema() -> TypeSchema {
    TypeSchema::Struct(llm_provider_fields())
}

/// The fields of a model row that an admin sets.
fn llm_model_fields() -> Vec<StructField> {
    vec![
        // The vendor's model id, as sent on the wire.
        StructField::new("name", TypeSchema::text()),
        StructField::new("description", TypeSchema::text()),
        // `chat`, `embedding`, `image` or `speech` (TODO-agent-skills AS3.1);
        // left out on create is chat. Fixed once saved.
        StructField::new("kind", TypeSchema::optional(TypeSchema::text())),
        // At most one per provider and kind: saving one as the default clears
        // the rest of its kind.
        StructField::new("is_default", TypeSchema::bool()),
        // The model's settings, per the backend's `listLlmModelSettings`.
        // Blank settings are dropped on save and mean the built-in default.
        StructField::new("config", TypeSchema::json()),
    ]
}

/// A model row as reported to the admin UI: the row, plus what its settings
/// resolve to, so the form can show the built-in default beside a blank.
fn llm_model_schema() -> TypeSchema {
    let mut fields = vec![
        StructField::new("id", TypeSchema::uuid()),
        StructField::new("provider_id", TypeSchema::uuid()),
    ];
    fields.extend(llm_model_fields());
    fields.push(StructField::new("capabilities", TypeSchema::json()));
    fields.push(StructField::new("prices", TypeSchema::json()));
    TypeSchema::Struct(fields)
}

/// The body accepted when creating or updating a model: the row's fields minus
/// its ids (the provider comes from the path on create, and a model never moves
/// to another provider).
fn llm_model_input_schema() -> TypeSchema {
    TypeSchema::Struct(llm_model_fields())
}

/// A registered LLM provider backend and the settings it declares.
///
/// No `operations`: nothing an LLM provider offers is an *act* on its own
/// configuration the way a git store's clone is. Testing the connection is one
/// endpoint rather than a declared operation because it is the same act for
/// every backend — there is no per-backend list for the UI to render.
fn llm_backend_info_schema() -> TypeSchema {
    TypeSchema::struct_of([
        StructField::new("name", TypeSchema::text()),
        StructField::new("config_spec", TypeSchema::array(form_field_schema())),
    ])
}
