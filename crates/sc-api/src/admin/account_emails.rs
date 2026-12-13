//! The admin API's endpoints for the **account emails** (Settings → Email →
//! Account emails): the wording of the mails sent about a user's account —
//! the initial password, the invitation, the password reset — per locale,
//! instance-wide or for one application (`sc_config::account_emails`).
//!
//! `sc-server`'s `handlers::account_emails` holds their handlers.

use super::*;

/// Declare this domain's endpoints on `set`.
pub(super) fn register(set: &mut EndpointSet) {
    // Everything the screen needs to start: what kinds there are and which
    // placeholders each takes, every stored template and sender, and the
    // locales — the built-in ones and the instance's.
    set.register(
        Endpoint::new(
            ids::GET_ACCOUNT_EMAILS,
            Method::Get,
            api().lit("account-emails"),
        )
        .output(TypeSchema::struct_of([
            StructField::new(
                "kinds",
                TypeSchema::array(TypeSchema::struct_of([
                    StructField::new("kind", TypeSchema::text()),
                    StructField::new("label", TypeSchema::text()),
                    StructField::new("placeholders", TypeSchema::array(TypeSchema::text())),
                    StructField::new("required", TypeSchema::text()),
                ])),
            ),
            StructField::new("templates", TypeSchema::array(stored_template_schema())),
            StructField::new(
                "senders",
                TypeSchema::array(TypeSchema::struct_of([
                    StructField::new("app", TypeSchema::text()),
                    StructField::new("from", TypeSchema::text()),
                ])),
            ),
            StructField::new("builtin_locales", TypeSchema::array(TypeSchema::text())),
            StructField::new("default_locale", TypeSchema::text()),
            StructField::new("enabled_locales", TypeSchema::array(TypeSchema::text())),
        ])),
    );

    // The message a recipient whose language is `locale` gets now, for `app`
    // (or none): whose template it is, and whether one is stored for exactly
    // this scope and locale — what the editor starts from.
    set.register(
        Endpoint::new(
            ids::GET_EFFECTIVE_ACCOUNT_EMAIL,
            Method::Get,
            api().lit("account-emails").lit("effective"),
        )
        .query([
            QueryParam::new("kind", ValueType::Text),
            QueryParam::new("locale", ValueType::Text),
            QueryParam::new("app", ValueType::Text),
        ])
        .output(TypeSchema::struct_of([
            StructField::new("subject", TypeSchema::text()),
            StructField::new("text", TypeSchema::optional(TypeSchema::text())),
            StructField::new("html", TypeSchema::optional(TypeSchema::text())),
            StructField::new("locale", TypeSchema::text()),
            StructField::new("source", TypeSchema::text()),
            StructField::new("stored", TypeSchema::bool()),
        ])),
    );

    // Store a template, replacing the one for the same scope, kind and locale.
    // Checked first: a link message must carry `{{link}}`, the initial
    // password `{{password}}`, and no placeholder the kind does not have.
    set.register(
        Endpoint::new(
            ids::SAVE_ACCOUNT_EMAIL,
            Method::Put,
            api().lit("account-emails"),
        )
        .input(template_input_schema())
        .output(stored_template_schema()),
    );

    // "Reset to default": remove the stored template, so the message falls
    // back to the instance's (for an application) or the built-in text.
    set.register(
        Endpoint::new(
            ids::RESET_ACCOUNT_EMAIL,
            Method::Post,
            api().lit("account-emails").lit("reset"),
        )
        .input(TypeSchema::struct_of([
            StructField::new("app", TypeSchema::optional(TypeSchema::text())),
            StructField::new("kind", TypeSchema::text()),
            StructField::new("locale", TypeSchema::text()),
        ]))
        .output(TypeSchema::struct_of([StructField::new(
            "removed",
            TypeSchema::bool(),
        )])),
    );

    // The sender an application's account emails go out from; empty or absent
    // clears it, and they go out from Settings → Email's From address again.
    set.register(
        Endpoint::new(
            ids::SET_ACCOUNT_EMAIL_SENDER,
            Method::Put,
            api().lit("account-emails").lit("sender"),
        )
        .input(TypeSchema::struct_of([
            StructField::new("app", TypeSchema::text()),
            StructField::new("from", TypeSchema::optional(TypeSchema::text())),
        ]))
        .output(TypeSchema::struct_of([StructField::new(
            "from",
            TypeSchema::optional(TypeSchema::text()),
        )])),
    );

    // The template as typed, filled with example values: the signed-in admin's
    // address, the application's name, an example link and password.
    set.register(
        Endpoint::new(
            ids::PREVIEW_ACCOUNT_EMAIL,
            Method::Post,
            api().lit("account-emails").lit("preview"),
        )
        .input(template_input_schema())
        .output(preview_schema()),
    );

    // The template as typed, filled with the same example values, sent to the
    // signed-in admin's own address through the stored email settings.
    set.register(
        Endpoint::new(
            ids::SEND_TEST_ACCOUNT_EMAIL,
            Method::Post,
            api().lit("account-emails").lit("test"),
        )
        .input(template_input_schema())
        .output(TypeSchema::struct_of([StructField::new(
            "sent_to",
            TypeSchema::text(),
        )])),
    );
}

fn template_input_schema() -> TypeSchema {
    TypeSchema::struct_of([
        StructField::new("app", TypeSchema::optional(TypeSchema::text())),
        StructField::new("kind", TypeSchema::text()),
        StructField::new("locale", TypeSchema::text()),
        StructField::new("subject", TypeSchema::text()),
        StructField::new("text", TypeSchema::optional(TypeSchema::text())),
        StructField::new("html", TypeSchema::optional(TypeSchema::text())),
    ])
}

fn stored_template_schema() -> TypeSchema {
    TypeSchema::struct_of([
        StructField::new("app", TypeSchema::optional(TypeSchema::text())),
        StructField::new("kind", TypeSchema::text()),
        StructField::new("locale", TypeSchema::text()),
        StructField::new("subject", TypeSchema::text()),
        StructField::new("text", TypeSchema::optional(TypeSchema::text())),
        StructField::new("html", TypeSchema::optional(TypeSchema::text())),
    ])
}

fn preview_schema() -> TypeSchema {
    TypeSchema::struct_of([
        StructField::new("from", TypeSchema::text()),
        StructField::new("to", TypeSchema::text()),
        StructField::new("subject", TypeSchema::text()),
        StructField::new("text", TypeSchema::optional(TypeSchema::text())),
        StructField::new("html", TypeSchema::optional(TypeSchema::text())),
    ])
}
