//! The admin API's endpoints: the applications, writes and routes an operator
//! switched off (TODO-bus B1.4, SM7.5), listed with their reasons and undone.
//!
//! `sc-server`'s `handlers::app_switches` holds their handlers. The same
//! switches are set by `feldspar app disable|enable|read-only` and `feldspar
//! route disable|enable`; every server against the database applies a change
//! from the message bus.

use super::*;

/// Declare this domain's endpoints on `set`.
pub(super) fn register(set: &mut EndpointSet) {
    // Every switch that is on, one entry each: what the notice above every
    // admin screen lists. `subdomain` and `name` are absent for an
    // application that has since been deleted.
    set.register(
        Endpoint::new(
            ids::LIST_APP_SWITCHES,
            Method::Get,
            api().lit("app-switches"),
        )
        .output(TypeSchema::array(switch_schema())),
    );
    // Switch one on (`on: true`) or undo it. `switch` is `disabled`,
    // `read_only` or `route`, with `route` the path for the last. Idempotent:
    // `changed` is `false` when it was already as asked.
    set.register(
        Endpoint::new(ids::SET_APP_SWITCH, Method::Post, api().lit("app-switches"))
            .input(TypeSchema::struct_of([
                StructField::new("app", TypeSchema::uuid()),
                StructField::new("switch", TypeSchema::text()),
                StructField::new("route", TypeSchema::optional(TypeSchema::text())),
                StructField::new("on", TypeSchema::bool()),
                StructField::new("reason", TypeSchema::optional(TypeSchema::text())),
            ]))
            .output(TypeSchema::struct_of([StructField::new(
                "changed",
                TypeSchema::bool(),
            )])),
    );
}

fn switch_schema() -> TypeSchema {
    TypeSchema::struct_of([
        StructField::new("app", TypeSchema::text()),
        StructField::new("subdomain", TypeSchema::optional(TypeSchema::text())),
        StructField::new("name", TypeSchema::optional(TypeSchema::text())),
        StructField::new("switch", TypeSchema::text()),
        StructField::new("route", TypeSchema::optional(TypeSchema::text())),
        StructField::new("reason", TypeSchema::optional(TypeSchema::text())),
        StructField::new("at", TypeSchema::text()),
        StructField::new("by", TypeSchema::optional(TypeSchema::text())),
    ])
}
