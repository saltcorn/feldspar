//! The account emails' admin handlers (Settings → Email → Account emails):
//! what `sc_api::admin`'s `account_emails` declares, over
//! `sc_config::account_emails`.

use super::*;

use sc_config::{
    AccountEmailKind, MessageTemplate, Placeholders, ResolvedTemplate, TemplateSource,
};

/// The example password a preview shows.
const EXAMPLE_PASSWORD: &str = "Example-Passw0rd";

/// Register this domain's admin handlers on `reg`.
#[allow(clippy::too_many_lines)]
pub(super) fn register(reg: &mut HandlerRegistry, state: &HandlerState) {
    let catalog = state.catalog.clone();

    reg.handle(sc_api::handler_ids::GET_ACCOUNT_EMAILS, {
        let catalog = catalog.clone();
        move |_ctx| {
            let catalog = catalog.clone();
            async move {
                let emails = sc_config::account_emails(&catalog).await?;
                let locales = sc_config::localisation::localisation_settings(&catalog).await?;
                let kinds: Vec<Json> = AccountEmailKind::ALL
                    .iter()
                    .map(|kind| {
                        json!({
                            "kind": kind.as_str(),
                            "label": kind.label(),
                            "placeholders": sc_config::account_emails::placeholders(*kind),
                            "required": kind.required_placeholder(),
                        })
                    })
                    .collect();
                let templates: Vec<Json> = emails.templates.iter().map(|t| t.api_json()).collect();
                let senders: Vec<Json> = emails
                    .senders
                    .iter()
                    .map(|(app, from)| json!({ "app": app, "from": from }))
                    .collect();
                let enabled: Vec<&str> = locales.enabled().iter().map(Locale::as_str).collect();
                Ok(HandlerResponse::ok(json!({
                    "kinds": kinds,
                    "templates": templates,
                    "senders": senders,
                    "builtin_locales": sc_config::account_emails::BUILTIN_LOCALES,
                    "default_locale": locales.default_locale().as_str(),
                    "enabled_locales": enabled,
                })))
            }
        }
    });

    reg.handle(sc_api::handler_ids::GET_EFFECTIVE_ACCOUNT_EMAIL, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let kind = AccountEmailKind::parse(ctx.query_get("kind").unwrap_or_default())?;
                let locale = Locale::parse(ctx.query_get("locale").unwrap_or_default())?;
                let app = ctx
                    .query_get("app")
                    .map(str::trim)
                    .filter(|a| !a.is_empty());
                let emails = sc_config::account_emails(&catalog).await?;
                let default_locale = sc_config::localisation::localisation_settings(&catalog)
                    .await?
                    .default_locale()
                    .as_str()
                    .to_owned();
                let resolved = emails.resolve(kind, app, Some(locale.as_str()), &default_locale);
                let stored = emails.find(app, kind, locale.as_str()).is_some();
                Ok(HandlerResponse::ok(json!({
                    "subject": resolved.template.subject,
                    "text": resolved.template.text,
                    "html": resolved.template.html,
                    "locale": resolved.locale,
                    "source": resolved.source.as_str(),
                    "stored": stored,
                })))
            }
        }
    });

    reg.handle(sc_api::handler_ids::SAVE_ACCOUNT_EMAIL, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let draft = Draft::of(&ctx.body)?;
                let saved = sc_config::save_account_email(
                    &catalog,
                    draft.app.as_deref(),
                    draft.kind,
                    &draft.locale,
                    draft.template,
                )
                .await?;
                Ok(HandlerResponse::ok(saved.api_json()))
            }
        }
    });

    reg.handle(sc_api::handler_ids::RESET_ACCOUNT_EMAIL, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let obj = require_object(&ctx.body)?;
                let kind = AccountEmailKind::parse(obj.non_empty_str_field("kind")?)?;
                let locale = obj.non_empty_str_field("locale")?;
                let app = optional_text(obj, "app");
                let removed =
                    sc_config::delete_account_email(&catalog, app.as_deref(), kind, locale).await?;
                Ok(HandlerResponse::ok(json!({ "removed": removed })))
            }
        }
    });

    reg.handle(sc_api::handler_ids::SET_ACCOUNT_EMAIL_SENDER, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let obj = require_object(&ctx.body)?;
                let app = obj.non_empty_str_field("app")?.trim().to_owned();
                let from = optional_text(obj, "from");
                sc_config::set_account_email_sender(&catalog, &app, from.as_deref()).await?;
                Ok(HandlerResponse::ok(json!({ "from": from })))
            }
        }
    });

    reg.handle(sc_api::handler_ids::PREVIEW_ACCOUNT_EMAIL, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let draft = Draft::of(&ctx.body)?;
                let to = own_address(ctx.user()).unwrap_or_else(|| "user@example.com".to_owned());
                let example = example(&catalog, &draft, &to).await?;
                let from = match example.sender {
                    Some(sender) => sender.to_header(),
                    None => sc_config::EmailSettings::load(&catalog)
                        .await?
                        .map(|s| s.from.to_header())
                        .unwrap_or_default(),
                };
                Ok(HandlerResponse::ok(json!({
                    "from": from,
                    "to": to,
                    "subject": example.message.subject,
                    "text": example.message.text,
                    "html": example.message.html,
                })))
            }
        }
    });

    // Through the **stored** email settings, to the signed-in admin's own
    // address only, and with the transport's error verbatim — the test
    // message's arrangement (`sendTestEmail`). The draft is checked as a save
    // would check it, so what arrives is something that could be saved.
    reg.handle(sc_api::handler_ids::SEND_TEST_ACCOUNT_EMAIL, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let draft = Draft::of(&ctx.body)?;
                sc_config::account_emails::checked(
                    draft.app.as_deref(),
                    draft.kind,
                    &draft.locale,
                    draft.template.clone(),
                )?;
                let to = own_address(ctx.user()).ok_or_else(|| {
                    Error::invalid(
                        "your own account has no email address to send the test message to",
                    )
                })?;
                let settings = sc_config::EmailSettings::load(&catalog).await?.ok_or_else(|| {
                    Error::invalid(
                        "no SMTP server is configured: set an SMTP host in Settings → Email and \
                         save before sending a test message",
                    )
                })?;
                let example = example(&catalog, &draft, &to).await?;
                let mut email = sc_email::Email::account(
                    example,
                    settings.from.clone(),
                    sc_email::parse_recipients(&to)?,
                );
                email.subject = format!("[Test] {}", email.subject);
                sc_email::configured_mailer(&catalog, &settings)
                    .await?
                    .send(&email)
                    .await?;
                Ok(HandlerResponse::ok(json!({ "sent_to": to })))
            }
        }
    });
}

/// A template as the editor sends it.
struct Draft {
    app: Option<String>,
    kind: AccountEmailKind,
    locale: String,
    template: MessageTemplate,
}

impl Draft {
    fn of(body: &Json) -> Result<Draft> {
        let obj = require_object(body)?;
        let locale = Locale::parse(obj.non_empty_str_field("locale")?)?;
        Ok(Draft {
            app: optional_text(obj, "app"),
            kind: AccountEmailKind::parse(obj.non_empty_str_field("kind")?)?,
            locale: locale.as_str().to_owned(),
            template: MessageTemplate {
                subject: obj.str_field("subject")?.to_owned(),
                text: optional_text(obj, "text"),
                html: optional_text(obj, "html"),
            },
        })
    }
}

/// A string field that is there and not blank.
fn optional_text(obj: &Map<String, Json>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn own_address(user: Option<&User>) -> Option<String> {
    user.and_then(|u| u.get(COL_EMAIL))
        .and_then(Value::as_text)
        .map(str::to_owned)
}

/// `draft` filled with example values, to `to`, with its application's
/// sender where it has one.
async fn example(catalog: &Catalog, draft: &Draft, to: &str) -> Result<sc_config::AccountEmail> {
    let app = match &draft.app {
        None => None,
        Some(id) => {
            let id = uuid::Uuid::parse_str(id)
                .map_err(|_| Error::invalid("`app` must be an application's id"))?;
            Some(
                load_application(catalog, AppId(id))
                    .await?
                    .ok_or_else(|| Error::not_found("no such application"))?,
            )
        }
    };
    let base = app
        .as_ref()
        .and_then(|app| catalog.public_origin()?.base_url_for(&app.subdomain).ok())
        .map_or_else(|| "https://app.example.com".to_owned(), String::from);
    let (link, valid_for, password) = match draft.kind {
        AccountEmailKind::InitialPassword => (base, None, Some(EXAMPLE_PASSWORD.to_owned())),
        AccountEmailKind::Invitation => (
            format!("{base}/set-password#token=EXAMPLE"),
            Some(sc_config::Validity::Days(sc_auth::INVITE_TTL_DAYS)),
            None,
        ),
        AccountEmailKind::PasswordReset => (
            format!("{base}/set-password#token=EXAMPLE"),
            Some(sc_config::Validity::Minutes(sc_auth::RESET_TTL_MINUTES)),
            None,
        ),
    };
    let app_name = match &app {
        Some(app) => app.name.clone(),
        None => super::users::admin_ui_name(catalog).await?,
    };
    let resolved = ResolvedTemplate {
        template: draft.template.clone(),
        locale: draft.locale.clone(),
        source: TemplateSource::Instance,
    };
    let emails = sc_config::account_emails(catalog).await?;
    Ok(sc_config::AccountEmail {
        message: sc_config::account_emails::render(
            &resolved,
            &Placeholders {
                email: to.to_owned(),
                app_name,
                link,
                valid_for,
                password,
            },
        ),
        sender: emails.sender(draft.app.as_deref()),
    })
}
