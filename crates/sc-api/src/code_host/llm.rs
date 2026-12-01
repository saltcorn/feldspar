//! `llm` — the configured LLM providers, used from a code body.
//!
//! A code body reaches a provider through the `db` host, as `op: "llm"`
//! requests, rather than as a surface of its own — `models`' reason: what it
//! reads is system tables (`_fd_llm_providers`, `_fd_llm_models`), it is
//! bounded by the same call budget, and it is the same seam in both languages,
//! the JavaScript and Python `llm` objects being prelude over it.
//!
//! ```json
//! { "op": "llm", "what": "generate", "provider": "OpenAI", "model": "gpt-5-mini",
//!   "system": "Answer briefly.", "messages": [{ "role": "user", "content": "Hi" }],
//!   "temperature": 0.2, "max_tokens": 400 }
//! { "op": "llm", "what": "embed", "input": ["a text", "another"] }
//! { "op": "llm", "what": "transcribe", "audio": { "base64": "GkXfo…" },
//!   "language": "en" }
//! { "op": "llm", "what": "transcribe",
//!   "file": { "store": "uploads", "path": "voice/a.webm", "authority": "user" } }
//! { "op": "llm", "what": "speak", "text": "Hello", "voice": "nova", "format": "mp3" }
//! ```
//!
//! A blank `provider` is the installation's default provider, and a blank
//! `model` that provider's default model of the kind asked for — the rule an
//! agent and an `embed_from` field follow, so a body and an agent configured
//! the same way call the same model.
//!
//! `generate` answers `{ text, provider, model, usage, cost, credits }`,
//! `embed` one vector per input, `transcribe` (TODO TR1.3)
//! `{ text, seconds, provider, model, usage, cost, credits }` and `speak`
//! `{ base64, mime, format, characters, provider, model, cost, credits }`. The
//! call goes through the provider's call log like every other model call.
//!
//! A `transcribe` of a **file** is read here, through the file host's access
//! check at the handle's own authority — so a handle from `fs(s).asUser()`
//! cannot transcribe a file its caller may not read — and the audio never
//! crosses into the isolate: the bound is the provider's
//! ([`sc_llm::MAX_TRANSCRIPTION_BYTES`]), not a code body's read limit.
//!
//! ## Charging LLM credits
//!
//! By default a call is the installation's and is charged to nobody: a code
//! body is admin-authored configuration, as an `embed_from` field is. A call
//! with a `charge` is charged to the **run's caller** — the person whose
//! request or write the body is answering — at the rates it names, which are an
//! agent's metering attributes under the same names and with the same meaning
//! ([`sc_llm::Meter`]):
//!
//! ```json
//! { "op": "llm", "what": "generate", "messages": […],
//!   "charge": { "credits_per_dollar": 100, "credits_min_balance": 1 } }
//! ```
//!
//! A `charge` also takes `credits_per_minute`, credits per minute of audio,
//! which charges `transcribe` only (a call of another kind charged by the minute
//! alone is refused). A transcription whose host reports no duration is then
//! charged by the dollar or the token when the `charge` has those rates too,
//! and refused otherwise.
//!
//! On a metered agent's terms, so a code body is no way round the meter:
//!
//! - an **admin** caller is not charged (the admin pays the provider), and the
//!   answer's `credits` is `null`;
//! - a call with **nobody** to charge — an anonymous request, a scheduled
//!   trigger — is refused before the model is called;
//! - so is one whose caller's balance is at or below zero, or below
//!   `credits_min_balance`, and one that could not be priced (a rate per dollar
//!   only, and a model with no prices);
//! - the debit is made **after** the call, whatever the balance by then — the
//!   call has happened — and outside the run's transaction, so a workflow step
//!   or a `run_code` rolled back still leaves it charged.
//!
//! ## The usage log
//!
//! Every call is recorded in `_fd_llm_usage` (TODO LU1.2) — charged or not,
//! and a call the provider failed with `ok = false` and its error — with the
//! application the request came through, the caller's user, and the trigger
//! chain as its `source` (`source_kind` `trigger` when there is one, `code`
//! when the body answers a request). A call refused before the provider was
//! reached is not a provider call and is not recorded.
//!
//! Refused on a [`viewer_only`](super::TableHost::viewer_only) host: the body
//! there is not the admin's to vouch for — an agent's sandbox runs code the
//! model wrote, and a provider reached from it would be a model call outside
//! the agent's own budget and its user's credits.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rust_decimal::Decimal;
use sc_catalog::Authority;
use sc_error::{Error, Result};
use sc_expr::FileHost;
use sc_llm::{
    LlmMessage, LlmRequest, MAX_TRANSCRIPTION_BYTES, Meter, ModelKind, Prices, SourceKind,
    SpeechRequest, TranscriptionRequest, Usage, UsageEntry,
};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{FileStoreHost, TableHost};

/// The most texts one `llm.embed` call takes.
pub const CODE_MAX_EMBED_INPUTS: usize = 2048;

/// One message of a `generate` request, as the guest spells it.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    /// `system`, `user` or `assistant`.
    role: String,
    /// The text.
    content: String,
}

/// One `llm` request.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LlmPlan {
    /// Always `llm`; read before the plan is.
    #[allow(dead_code)]
    op: String,
    /// `generate`, `embed`, `transcribe` or `speak`.
    what: String,
    /// The provider's name; blank is the default provider.
    #[serde(default)]
    provider: Option<String>,
    /// The model's name; blank is the provider's default of the kind asked for.
    #[serde(default)]
    model: Option<String>,
    /// `generate`: the system prompt.
    #[serde(default)]
    system: Option<String>,
    /// `generate`: the conversation, oldest first.
    #[serde(default)]
    messages: Option<Vec<Message>>,
    #[serde(default)]
    temperature: Option<f64>,
    #[serde(default)]
    max_tokens: Option<u32>,
    /// `embed`: the texts.
    #[serde(default)]
    input: Option<Vec<String>>,
    /// `transcribe`: the audio, as bytes.
    #[serde(default)]
    audio: Option<Audio>,
    /// `transcribe`: the audio, as a file handle's `{ store, path, authority }`.
    #[serde(default)]
    file: Option<Json>,
    /// `transcribe`: the spoken language, as ISO-639-1 (`en`).
    #[serde(default)]
    language: Option<String>,
    /// `transcribe`: text to guide the model — spellings, the previous segment.
    #[serde(default)]
    prompt: Option<String>,
    /// `transcribe`: the audio's media type, when its name does not say.
    #[serde(default)]
    mime: Option<String>,
    /// `transcribe`: the audio's file name, whose extension names its format.
    #[serde(default)]
    filename: Option<String>,
    /// `speak`: what is said.
    #[serde(default)]
    text: Option<String>,
    /// `speak`: the voice.
    #[serde(default)]
    voice: Option<String>,
    /// `speak`: the audio format (`mp3`, `opus`, `aac`, `flac`, `wav`, `pcm`).
    #[serde(default)]
    format: Option<String>,
    /// `speak`: from 0.25 to 4.0.
    #[serde(default)]
    speed: Option<f64>,
    /// `speak`: how to say it.
    #[serde(default)]
    instructions: Option<String>,
    /// Charge the call to the run's caller, at these rates.
    #[serde(default)]
    charge: Option<Json>,
}

/// Audio sent with the request.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Audio {
    base64: String,
}

/// What each request takes besides `op`, `what`, `provider`, `model` and
/// `charge`, so an option of one call sent to another is refused by name
/// rather than ignored.
const WHATS: [(&str, &[&str]); 4] = [
    (
        "generate",
        &["system", "messages", "temperature", "max_tokens"],
    ),
    ("embed", &["input"]),
    (
        "transcribe",
        &["audio", "file", "language", "prompt", "mime", "filename"],
    ),
    (
        "speak",
        &["text", "voice", "format", "speed", "instructions"],
    ),
];

/// The keys a `charge` takes: an agent's metering attributes, and the rate per
/// minute of audio.
const CHARGE_KEYS: [&str; 5] = [
    sc_llm::ATTR_CREDITS_PER_DOLLAR,
    sc_llm::ATTR_CREDITS_PER_1K_INPUT,
    sc_llm::ATTR_CREDITS_PER_1K_OUTPUT,
    sc_llm::ATTR_CREDITS_PER_MINUTE,
    sc_llm::ATTR_CREDITS_MIN_BALANCE,
];

/// Who a charged call is charged to, at what rates.
struct Payer {
    user: Uuid,
    meter: Meter,
}

/// The meter a `charge` option sets for an `llm.{what}()` call, or `None` for
/// a call that is not charged. A rate per minute charges a transcription only,
/// so it alone is refused for anything else.
fn meter_of(charge: Option<&Json>, what: &str) -> Result<Option<Meter>> {
    let Some(charge) = charge.filter(|c| !c.is_null()) else {
        return Ok(None);
    };
    let Json::Object(rates) = charge else {
        return Err(Error::invalid(format!(
            "an llm call's `charge` is its rates, as in {{ {}: 100 }}",
            sc_llm::ATTR_CREDITS_PER_DOLLAR
        )));
    };
    if let Some(key) = rates.keys().find(|k| !CHARGE_KEYS.contains(&k.as_str())) {
        return Err(Error::invalid(format!(
            "`{key}` is not a rate of an llm call's `charge`; they are: {}",
            CHARGE_KEYS.join(", ")
        )));
    }
    let meter = Meter::of_charge(rates).ok_or_else(|| {
        Error::invalid(format!(
            "an llm call's `charge` needs a rate above zero: {}, {}, {} or {}",
            sc_llm::ATTR_CREDITS_PER_DOLLAR,
            sc_llm::ATTR_CREDITS_PER_1K_INPUT,
            sc_llm::ATTR_CREDITS_PER_1K_OUTPUT,
            sc_llm::ATTR_CREDITS_PER_MINUTE
        ))
    })?;
    if what != "transcribe" && !meter.charges_other_than_minutes() {
        return Err(Error::invalid(format!(
            "`{}` charges llm.transcribe() only; charge llm.{what}() with {}, {} or {}",
            sc_llm::ATTR_CREDITS_PER_MINUTE,
            sc_llm::ATTR_CREDITS_PER_DOLLAR,
            sc_llm::ATTR_CREDITS_PER_1K_INPUT,
            sc_llm::ATTR_CREDITS_PER_1K_OUTPUT
        )));
    }
    Ok(Some(meter))
}

/// Who `meter` charges in `host`'s run, checked before the model is called:
/// `None` for an admin caller, refused for nobody, and refused for a balance
/// at or below zero or below the minimum.
async fn payer(host: &TableHost<'_>, meter: Option<Meter>) -> Result<Option<Payer>> {
    let Some(meter) = meter else {
        return Ok(None);
    };
    if host.caller.role().is_admin() {
        return Ok(None);
    }
    let user = host
        .caller
        .user()
        .and_then(|u| u.get("id"))
        .and_then(Json::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| {
            Error::auth(
                "this llm call charges LLM credits, so it needs a signed-in user to charge, \
                 and this code is running for nobody",
            )
        })?;
    let balance = sc_auth::credit_balance(host.catalog, user).await?.balance;
    if balance <= Decimal::ZERO || balance < meter.min_balance {
        return Err(Error::invalid(format!(
            "not enough LLM credits: the balance is {balance}{}",
            if meter.min_balance > Decimal::ZERO {
                format!(" and this call needs {}", meter.min_balance)
            } else {
                String::new()
            }
        )));
    }
    Ok(Some(Payer { user, meter }))
}

/// Refuse, before calling, a charged call whose cost could not be worked out.
fn require_priced(payer: Option<&Payer>, priced: bool, model: &str) -> Result<()> {
    match payer {
        Some(p) if p.meter.needs_prices() && !priced => Err(Error::config(format!(
            "the model `{model}` has no prices, so its call cannot be charged in LLM credits \
             per dollar; set its prices, or charge per 1,000 tokens as well"
        ))),
        _ => Ok(()),
    }
}

/// Debit `amount` from the payer for one call, answering `{ charged, balance }`
/// and the credits charged.
async fn debit(
    host: &TableHost<'_>,
    payer: &Payer,
    amount: Option<Decimal>,
    model: &str,
    usage: Usage,
    cost: Option<f64>,
) -> Result<(Json, Decimal)> {
    // `require_priced` refused the calls that cannot be priced, so this is a
    // model whose prices went between the check and the answer.
    let amount = amount.ok_or_else(|| {
        Error::config(format!(
            "the model `{model}` could not be priced, so its call was not charged"
        ))
    })?;
    let note = match host.caller.chain().last() {
        Some(trigger) => format!("llm in the code of `{trigger}`"),
        None => "llm in a code body".to_owned(),
    };
    let debited = sc_auth::debit_credits(
        host.catalog,
        sc_auth::CreditDebit {
            user_id: payer.user,
            amount,
            key: format!("code:{}", Uuid::new_v4()),
            run: None,
            agent: None,
            model: Some(model.to_owned()),
            input_tokens: Some(usage.input_tokens),
            output_tokens: Some(usage.output_tokens),
            cost: cost
                .and_then(|c| Decimal::try_from(c).ok())
                .map(sc_auth::credits),
            note: Some(note),
        },
        Authority::Caller(&host.caller),
    )
    .await?;
    let charged = sc_auth::credits(amount);
    Ok((
        json!({
            "charged": charged.to_string(),
            "balance": debited.balance.to_string(),
        }),
        charged,
    ))
}

/// Record one call of `host`'s run in the usage log, with who and where: the
/// application, the caller's user, and the trigger chain.
fn record(host: &TableHost<'_>, entry: UsageEntry, charged: Option<Decimal>) {
    let caller = &host.caller;
    let chain = caller.chain();
    let entry = UsageEntry {
        source_kind: if chain.is_empty() {
            entry.source_kind
        } else {
            SourceKind::Trigger
        },
        ..entry
    };
    let app = caller
        .app()
        .map(|a| a.id)
        .or_else(|| sc_catalog::current_origin().app.map(|a| a.id));
    let user = caller
        .user()
        .and_then(|u| u.get("id"))
        .and_then(Json::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    let entry = entry
        .application(app)
        .user(user)
        .source(
            (!chain.is_empty()).then(|| chain.join(" → ")),
            chain.last().cloned(),
        )
        .charged(charged);
    sc_llm::usage::record(host.catalog, entry);
}

/// Make the provider call `call`, timing it, and record it in the usage log
/// when it fails. A call that answers is recorded by its caller, which knows
/// what it cost and what it was charged.
async fn provider_call<T>(
    host: &TableHost<'_>,
    kind: ModelKind,
    provider: &str,
    model: &str,
    call: impl std::future::Future<Output = Result<T>>,
) -> Result<(T, u64)> {
    let began = std::time::Instant::now();
    let result = call.await;
    let elapsed = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    match result {
        Ok(answer) => Ok((answer, elapsed)),
        Err(e) => {
            let entry = UsageEntry::failed(provider, model, kind, elapsed, &e, SourceKind::Code);
            record(host, entry, None);
            Err(e)
        }
    }
}

/// Debit the payer for a call, if there is one, then record the call: what
/// the debit charged, or nothing when it failed — the call happened either way.
async fn charge_and_record(
    host: &TableHost<'_>,
    payer: Option<&Payer>,
    amount: impl FnOnce(&Meter) -> Option<Decimal>,
    entry: UsageEntry,
) -> Result<Json> {
    let Some(payer) = payer else {
        record(host, entry, None);
        return Ok(Json::Null);
    };
    let debited = debit(
        host,
        payer,
        amount(&payer.meter),
        &entry.model,
        entry.usage,
        entry.cost,
    )
    .await;
    record(host, entry, debited.as_ref().ok().map(|(_, c)| *c));
    debited.map(|(credits, _)| credits)
}

/// Refuse a request naming an option its `what` does not take: `audio` sent to
/// `generate`, `input` to `speak`. `null` is absent, as the guests send it.
fn only_its_own_options(request: &Json) -> Result<()> {
    let what = request
        .get("what")
        .and_then(Json::as_str)
        .unwrap_or_default();
    let Some((_, own)) = WHATS.iter().find(|(w, _)| *w == what) else {
        let names: Vec<&str> = WHATS.iter().map(|(w, _)| *w).collect();
        return Err(Error::invalid(format!(
            "`llm` has no `{what}`; it has {}",
            names.join(", ")
        )));
    };
    let common = ["op", "what", "provider", "model", "charge"];
    if let Some(obj) = request.as_object()
        && let Some((key, _)) = obj.iter().find(|(k, v)| {
            !v.is_null() && !common.contains(&k.as_str()) && !own.contains(&k.as_str())
        })
        // A field no call takes is left to the plan's own refusal, which
        // names it as unknown.
        && WHATS.iter().any(|(_, fields)| fields.contains(&key.as_str()))
    {
        return Err(Error::invalid(format!(
            "`{key}` is not an option of llm.{what}(); it takes {}",
            own.join(", ")
        )));
    }
    Ok(())
}

/// Answer one `llm` request of `host`'s run.
pub(super) async fn answer(host: &TableHost<'_>, request: Json) -> Result<Json> {
    only_its_own_options(&request)?;
    let plan: LlmPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this llm request is not one the server understands: {e}"
        ))
    })?;
    if host.viewer_only {
        return Err(Error::invalid(
            "`llm` is not available here: this code runs at its viewer's authority, and \
             a model call is the installation's to make (use it in a trigger, a workflow \
             step or a custom query)",
        ));
    }
    match plan.what.as_str() {
        "generate" => generate(host, plan).await,
        "embed" => embed(host, plan).await,
        "transcribe" => transcribe(host, plan).await,
        "speak" => speak(host, plan).await,
        other => Err(Error::invalid(format!("`llm` has no `{other}`"))),
    }
}

/// The request `plan` describes: a system prompt (the plan's own, then every
/// `system` message, in order) and the user and assistant turns.
fn chat_request(plan: &LlmPlan) -> Result<LlmRequest> {
    let mut system: Vec<String> = plan.system.iter().cloned().collect();
    let mut messages = Vec::new();
    for message in plan.messages.iter().flatten() {
        match message.role.as_str() {
            "system" => system.push(message.content.clone()),
            "user" => messages.push(LlmMessage::user(&message.content)),
            "assistant" => messages.push(LlmMessage::assistant(&message.content)),
            other => {
                return Err(Error::invalid(format!(
                    "an llm message's role is system, user or assistant, not `{other}`"
                )));
            }
        }
    }
    if !messages
        .iter()
        .any(|m| matches!(m, LlmMessage::User { .. }))
    {
        return Err(Error::invalid(
            "llm.generate() needs something to answer: a prompt, or messages with a user turn",
        ));
    }
    let system = system
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    Ok(LlmRequest {
        system: (!system.is_empty()).then(|| system.join("\n\n")),
        messages,
        max_tokens: plan.max_tokens,
        temperature: plan.temperature,
        ..LlmRequest::default()
    })
}

async fn generate(host: &TableHost<'_>, plan: LlmPlan) -> Result<Json> {
    let request = chat_request(&plan)?;
    let meter = meter_of(plan.charge.as_ref(), "generate")?;
    let catalog = host.catalog;
    let provider = sc_llm::embedding_provider(catalog, plan.provider.as_deref()).await?;
    let model = sc_llm::require_llm_model(catalog, &provider, plan.model.as_deref()).await?;
    let connected = sc_llm::connect_model(&provider, &model)?;
    let payer = payer(host, meter).await?;
    require_priced(
        payer.as_ref(),
        priced(&connected.prices),
        connected.provider.model(),
    )?;
    let (answer, elapsed) = provider_call(
        host,
        ModelKind::Chat,
        &provider.name,
        connected.provider.model(),
        async { connected.provider.stream(request).await?.collect().await },
    )
    .await?;
    let usage = answer.usage;
    let entry = UsageEntry::of_chat(
        &provider.name,
        connected.provider.model(),
        usage,
        usage.cost(&connected.prices),
        elapsed,
        SourceKind::Code,
    );
    let credits = charge_and_record(
        host,
        payer.as_ref(),
        |meter| meter.charge(&usage, &connected.prices),
        entry,
    )
    .await?;
    Ok(json!({
        "text": answer.content,
        "provider": provider.name,
        "model": connected.provider.model(),
        "usage": {
            "input_tokens": usage.input_tokens,
            "output_tokens": usage.output_tokens,
        },
        "cost": usage.cost(&connected.prices),
        "credits": credits,
    }))
}

/// Whether a chat call at `prices` can be priced: an input and an output price.
fn priced(prices: &Prices) -> bool {
    prices.input.is_some() && prices.output.is_some()
}

async fn embed(host: &TableHost<'_>, plan: LlmPlan) -> Result<Json> {
    let texts = plan.input.unwrap_or_default();
    if texts.is_empty() {
        return Err(Error::invalid(
            "llm.embed() needs a text, or a list of them",
        ));
    }
    if texts.len() > CODE_MAX_EMBED_INPUTS {
        return Err(Error::invalid(format!(
            "llm.embed() takes at most {CODE_MAX_EMBED_INPUTS} texts in one call, not {}",
            texts.len()
        )));
    }
    let meter = meter_of(plan.charge.as_ref(), "embed")?;
    let (provider, model) = sc_llm::resolve_model(
        host.catalog,
        plan.provider.as_deref(),
        plan.model.as_deref(),
        ModelKind::Embedding,
    )
    .await?;
    let payer = payer(host, meter).await?;
    require_priced(payer.as_ref(), model.prices().input.is_some(), &model.name)?;
    let (embedded, _) = provider_call(
        host,
        ModelKind::Embedding,
        &provider.name,
        &model.name,
        sc_llm::embed(&provider, &model, &texts),
    )
    .await?;
    let call = &embedded.call;
    charge_and_record(
        host,
        payer.as_ref(),
        |meter| meter.charge_call(call),
        UsageEntry::of_call(call, SourceKind::Code),
    )
    .await?;
    serde_json::to_value(embedded.vectors).map_err(|e| Error::msg(format!("embed: {e}")))
}

async fn transcribe(host: &TableHost<'_>, plan: LlmPlan) -> Result<Json> {
    let meter = meter_of(plan.charge.as_ref(), "transcribe")?;
    let (audio, name) = match (plan.audio, plan.file) {
        (Some(audio), None) => {
            let bytes = BASE64.decode(audio.base64.as_bytes()).map_err(|e| {
                Error::invalid(format!("llm.transcribe()'s audio is not base64: {e}"))
            })?;
            (bytes, None)
        }
        (None, Some(file)) => {
            let (bytes, name) = read_audio_file(host, file).await?;
            (bytes, Some(name))
        }
        (Some(_), Some(_)) => {
            return Err(Error::invalid(
                "llm.transcribe() takes audio bytes or a file handle, not both",
            ));
        }
        (None, None) => {
            return Err(Error::invalid(
                "llm.transcribe() needs audio: its bytes, or a file handle",
            ));
        }
    };
    let request = TranscriptionRequest {
        audio,
        filename: plan.filename.or(name),
        mime: plan.mime,
        language: plan.language,
        prompt: plan.prompt,
    };
    // Before anything is resolved or charged: audio that cannot be sent.
    request.check()?;
    let (provider, model) = sc_llm::resolve_model(
        host.catalog,
        plan.provider.as_deref(),
        plan.model.as_deref(),
        ModelKind::Transcription,
    )
    .await?;
    let payer = payer(host, meter).await?;
    let prices = model.prices();
    // A rate per minute can charge an unpriced model, given the seconds.
    if payer.as_ref().is_none_or(|p| p.meter.per_minute.is_none()) {
        require_priced(
            payer.as_ref(),
            prices.per_minute.is_some() || priced(&prices),
            &model.name,
        )?;
    }
    let (transcript, _) = provider_call(
        host,
        ModelKind::Transcription,
        &provider.name,
        &model.name,
        sc_llm::transcribe(&provider, &model, &request),
    )
    .await?;
    let call = &transcript.call;
    let entry = UsageEntry::of_call(call, SourceKind::Code);
    let credits = match &payer {
        Some(payer) => {
            let Some(amount) = payer.meter.charge_transcription(transcript.seconds, call) else {
                // Made, and not charged.
                record(host, entry, None);
                return Err(Error::config(format!(
                    "`{}` reported no duration for this audio, so the transcription could \
                     not be charged per minute; charge it per dollar or per 1,000 tokens \
                     as well",
                    provider.name
                )));
            };
            charge_and_record(host, Some(payer), |_| Some(amount), entry).await?
        }
        None => charge_and_record(host, None, |_| None, entry).await?,
    };
    Ok(json!({
        "text": transcript.text,
        "seconds": transcript.seconds,
        "provider": provider.name,
        "model": model.name,
        "usage": {
            "input_tokens": call.usage.input_tokens,
            "output_tokens": call.usage.output_tokens,
        },
        "cost": call.cost,
        "credits": credits,
    }))
}

/// The bytes of the file a guest's handle names, and its name: read through a
/// file host on this run's caller, so the access check is a `read`'s at the
/// handle's authority. Refused past [`MAX_TRANSCRIPTION_BYTES`], asked before
/// the bytes are read.
async fn read_audio_file(host: &TableHost<'_>, file: Json) -> Result<(Vec<u8>, String)> {
    let Json::Object(handle) = file else {
        return Err(Error::invalid(
            "llm.transcribe()'s `file` is a file handle, as in fs(store).open(path)",
        ));
    };
    if let Some(key) = handle
        .keys()
        .find(|k| !["store", "path", "authority"].contains(&k.as_str()))
    {
        return Err(Error::invalid(format!(
            "`{key}` is not part of a file handle; it is {{ store, path, authority }}"
        )));
    }
    let path = handle
        .get("path")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_owned();
    let files = FileStoreHost::new(host.catalog)
        .for_caller(&host.caller)
        .defaulting_to(host.default_authority.clone())
        .with_limits(
            MAX_TRANSCRIPTION_BYTES as u64,
            MAX_TRANSCRIPTION_BYTES as u64,
        );
    let files = match &host.admin {
        Some(admin) => files.acting_as(admin.clone()),
        None => files,
    };
    let op = |op: &str, extra: Json| {
        let mut request = Json::Object(handle.clone());
        request["op"] = op.into();
        if let (Json::Object(request), Json::Object(extra)) = (&mut request, extra) {
            request.extend(extra);
        }
        request
    };
    let stat = files.files(op("stat", json!({}))).await?;
    let size = stat.get("size").and_then(Json::as_u64);
    match size {
        None if stat.is_null() => {
            return Err(Error::not_found(format!(
                "llm.transcribe(): there is no file {path:?} to transcribe"
            )));
        }
        Some(size) if size > MAX_TRANSCRIPTION_BYTES as u64 => {
            return Err(Error::invalid(format!(
                "{path:?} is {} MB, and a transcription takes at most {} MB",
                size / (1024 * 1024),
                MAX_TRANSCRIPTION_BYTES / (1024 * 1024)
            )));
        }
        _ => {}
    }
    let read = files
        .files(op("read", json!({ "encoding": "base64" })))
        .await?;
    let bytes = read
        .get("base64")
        .and_then(Json::as_str)
        .map(|b| BASE64.decode(b.as_bytes()))
        .transpose()
        .map_err(|e| Error::msg(format!("reading {path:?} to transcribe: {e}")))?
        .unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default().to_owned();
    Ok((bytes, name))
}

async fn speak(host: &TableHost<'_>, plan: LlmPlan) -> Result<Json> {
    let meter = meter_of(plan.charge.as_ref(), "speak")?;
    let request = SpeechRequest {
        text: plan.text.unwrap_or_default(),
        voice: plan.voice,
        speed: plan.speed,
        format: plan.format,
        instructions: plan.instructions,
    };
    request.check()?;
    let (provider, model) = sc_llm::resolve_model(
        host.catalog,
        plan.provider.as_deref(),
        plan.model.as_deref(),
        ModelKind::Speech,
    )
    .await?;
    let payer = payer(host, meter).await?;
    require_priced(
        payer.as_ref(),
        model.prices().per_million_characters.is_some(),
        &model.name,
    )?;
    let (speech, _) = provider_call(
        host,
        ModelKind::Speech,
        &provider.name,
        &model.name,
        sc_llm::speak(&provider, &model, &request),
    )
    .await?;
    let call = &speech.call;
    let credits = charge_and_record(
        host,
        payer.as_ref(),
        |meter| meter.charge_call(call),
        UsageEntry::of_call(call, SourceKind::Code),
    )
    .await?;
    Ok(json!({
        "base64": BASE64.encode(&speech.bytes),
        "mime": speech.mime_type(),
        "format": speech.format,
        "characters": call.units,
        "provider": provider.name,
        "model": model.name,
        "cost": call.cost,
        "credits": credits,
    }))
}
