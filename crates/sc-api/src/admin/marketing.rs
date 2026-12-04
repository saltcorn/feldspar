//! The marketing link's admin endpoints (TODO-web-analytics WA10): links, the calls they made, and
//! the briefs they sent.

use super::*;

fn optional(schema: TypeSchema) -> TypeSchema {
    TypeSchema::optional(schema)
}

fn texts() -> TypeSchema {
    TypeSchema::array(TypeSchema::text())
}

/// What an admin chooses about a link.
fn link_settings() -> Vec<StructField> {
    vec![
        StructField::new("name", TypeSchema::text()),
        // `briefs`, `status`, `results`.
        StructField::new("permissions", texts()),
        StructField::new("applications", TypeSchema::array(TypeSchema::uuid())),
        StructField::new("auto_build", TypeSchema::bool()),
        StructField::new("publish_dir", optional(TypeSchema::text())),
        StructField::new("min_group", TypeSchema::int()),
        // URL parameters its totals may be broken down by (TODO MK1.3). Missing: none.
        StructField::new("report_params", optional(texts())),
    ]
}

fn link_schema() -> TypeSchema {
    let mut fields = vec![StructField::new("id", TypeSchema::uuid())];
    fields.extend(link_settings());
    fields.extend([
        // `live`, `expired` or `revoked`.
        StructField::new("state", TypeSchema::text()),
        StructField::new("created_at", TypeSchema::timestamp()),
        StructField::new("expires_at", TypeSchema::timestamp()),
        StructField::new("last_used_at", optional(TypeSchema::timestamp())),
    ]);
    TypeSchema::struct_of(fields)
}

fn brief_fields() -> Vec<StructField> {
    let text = TypeSchema::text;
    let time = TypeSchema::timestamp;
    vec![
        StructField::new("id", TypeSchema::uuid()),
        StructField::new("link", TypeSchema::uuid()),
        StructField::new("external_id", text()),
        StructField::new("application", TypeSchema::uuid()),
        StructField::new("title", text()),
        StructField::new("path", text()),
        StructField::new("goal", text()),
        // `page` or `variant` (TODO MK1.4).
        StructField::new("kind", text()),
        // For a variant brief: the test it adds options to.
        StructField::new("experiment", optional(text())),
        StructField::new("ads", texts()),
        StructField::new("starts_on", optional(text())),
        StructField::new("ends_on", optional(text())),
        StructField::new("after_end", optional(text())),
        StructField::new("revision", TypeSchema::int()),
        StructField::new("status", text()),
        StructField::new("ended", TypeSchema::bool()),
        StructField::new("has_draft", TypeSchema::bool()),
        StructField::new("reason", optional(text())),
        StructField::new("live_path", optional(text())),
        StructField::new("published_at", optional(time())),
        StructField::new("preview_until", optional(time())),
        // When the sender would like it published (TODO MK1.5).
        StructField::new("publish_at", optional(time())),
        // While it is `scheduled`: when, and who chose it (none: it publishes itself).
        StructField::new("scheduled_for", optional(time())),
        StructField::new("scheduled_by", optional(TypeSchema::uuid())),
        StructField::new("updated_at", time()),
    ]
}

pub(super) fn register(set: &mut EndpointSet) {
    let links = || api().lit("marketing").lit("links");
    let briefs = || api().lit("marketing").lit("briefs");

    set.register(
        Endpoint::new(ids::LIST_MARKETING_LINKS, Method::Get, links())
            .output(TypeSchema::array(link_schema())),
    );
    let mut input = link_settings();
    input.push(StructField::new("days", TypeSchema::int()));
    set.register(
        Endpoint::new(ids::CREATE_MARKETING_LINK, Method::Post, links())
            .input(TypeSchema::struct_of(input))
            .output(TypeSchema::struct_of([
                StructField::new("link", link_schema()),
                // Shown once: the table keeps only its hash.
                StructField::new("token", TypeSchema::text()),
            ])),
    );
    set.register(
        Endpoint::new(
            ids::UPDATE_MARKETING_LINK,
            Method::Put,
            links().param("id", ValueType::Uuid),
        )
        .input(TypeSchema::struct_of(link_settings()))
        .output(link_schema()),
    );
    set.register(
        Endpoint::new(
            ids::REVOKE_MARKETING_LINK,
            Method::Post,
            links().param("id", ValueType::Uuid).lit("revoke"),
        )
        .output(TypeSchema::struct_of([StructField::new(
            "revoked",
            TypeSchema::bool(),
        )])),
    );
    set.register(
        Endpoint::new(
            ids::LIST_MARKETING_CALLS,
            Method::Get,
            api().lit("marketing").lit("calls"),
        )
        .output(TypeSchema::array(TypeSchema::struct_of([
            StructField::new("link", TypeSchema::uuid()),
            StructField::new("at", TypeSchema::timestamp()),
            StructField::new("call", TypeSchema::text()),
            StructField::new("status", TypeSchema::int()),
            StructField::new("ip", optional(TypeSchema::text())),
        ]))),
    );
    set.register(
        Endpoint::new(ids::LIST_MARKETING_BRIEFS, Method::Get, briefs())
            .output(TypeSchema::array(TypeSchema::struct_of(brief_fields()))),
    );
    let mut detail = brief_fields();
    detail.extend([
        StructField::new("text", TypeSchema::text()),
        StructField::new("images", texts()),
        // For a variant brief: the options it adds.
        StructField::new(
            "variants",
            TypeSchema::array(TypeSchema::struct_of([
                StructField::new("name", TypeSchema::text()),
                StructField::new("text", TypeSchema::text()),
                StructField::new("images", texts()),
            ])),
        ),
        // What the agent said about the draft.
        StructField::new("notes", optional(TypeSchema::text())),
        // What the draft changes: each file, and its difference where it is text.
        StructField::new(
            "changes",
            TypeSchema::array(TypeSchema::struct_of([
                StructField::new("path", TypeSchema::text()),
                StructField::new("kind", TypeSchema::text()),
                StructField::new("diff", optional(TypeSchema::text())),
            ])),
        ),
    ]);
    set.register(
        Endpoint::new(
            ids::GET_MARKETING_BRIEF,
            Method::Get,
            briefs().param("id", ValueType::Uuid),
        )
        .output(TypeSchema::struct_of(detail)),
    );
    set.register(
        Endpoint::new(
            ids::ACT_ON_MARKETING_BRIEF,
            Method::Post,
            briefs().param("id", ValueType::Uuid).lit("act"),
        )
        .input(TypeSchema::struct_of([
            // `build`, `publish`, `unschedule`, `refuse`, `retire`, `preview` or `share`.
            StructField::new("action", TypeSchema::text()),
            // The revision the person looked at.
            StructField::new("revision", TypeSchema::int()),
            // For `refuse`: told to the sender.
            StructField::new("reason", optional(TypeSchema::text())),
            // For `share`.
            StructField::new("days", optional(TypeSchema::int())),
            // For `publish`: when, if not now.
            StructField::new("at", optional(TypeSchema::timestamp())),
        ]))
        .output(TypeSchema::struct_of([
            StructField::new("done", TypeSchema::bool()),
            // For `preview` and `share`: the link, from the host this server is on.
            StructField::new("preview_path", optional(TypeSchema::text())),
            StructField::new("preview_until", optional(TypeSchema::timestamp())),
        ])),
    );
}
