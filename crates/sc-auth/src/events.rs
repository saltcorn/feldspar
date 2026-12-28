//! The security events an account's administration raises
//! (TODO-security-monitoring SM6.1, `docs/SECURITY_EVENTS.md`): written here,
//! where each change is made, so the admin API, an application's own screens,
//! the MCP server, an agent and the `feldspar` command all raise them alike.
//!
//! Each names the account by its pseudonym and, inside a request, who acted
//! (`by`, [`sc_events::emit_by`]). None carries an email, a secret or a token.

use sc_events::{account, emit_by, fields};
use sc_types::Role;
use uuid::Uuid;

/// An account that has the administrator role: made with it (`how` is
/// `"created"` or `"first_user"`) or given it (`"promoted"`).
pub(crate) fn admin_created(id: Uuid, how: &str) {
    emit_by(
        "admin_created",
        fields! { "account" => account(&id.to_string()), "how" => how },
    );
}

/// An account's role changed, and to an administrator's: both events.
pub(crate) fn role_changed(id: Uuid, from: Role, to: Role) {
    if from == to {
        return;
    }
    emit_by(
        "role_changed",
        fields! {
            "account" => account(&id.to_string()),
            "from" => i64::from(from),
            "to" => i64::from(to),
        },
    );
    if to.is_admin() && !from.is_admin() {
        admin_created(id, "promoted");
    }
}

/// An account disabled, or enabled again.
pub(crate) fn user_disabled(id: Uuid, disabled: bool) {
    emit_by(
        "user_disabled",
        fields! { "account" => account(&id.to_string()), "disabled" => disabled },
    );
}

/// An account's second factor turned on, off, or its recovery codes made anew.
pub(crate) fn second_factor_changed(id: Uuid, change: &str) {
    emit_by(
        "second_factor_changed",
        fields! { "account" => account(&id.to_string()), "change" => change },
    );
}

/// A token minted: `mcp_token_created` for one that reaches the MCP server,
/// `api_token_created` for an application's or a routes-only one.
pub(crate) fn token_created(token: &crate::ApiToken) {
    let common = |kind: &str| {
        fields! {
            "account" => account(&token.user_id.to_string()),
            "token" => token.id.to_string(),
            "kind" => kind,
            "expires" => token.expires_at.map(|at| at.to_rfc3339()),
            "application" => token.application_id.map(|id| id.to_string()),
        }
    };
    match (token.application_id, token.routes_only()) {
        (Some(_), _) => emit_by("api_token_created", common("application")),
        (None, true) => emit_by("api_token_created", common("module_routes")),
        (None, false) => emit_by("mcp_token_created", common("mcp")),
    }
}

/// The `login` event's fields for a session about to start: who, on which
/// host, and how they got past the second factor. A waiver an administrator
/// used names them as `by`.
pub(crate) fn login(
    who: &crate::FullyAuthenticated,
    scope: crate::SessionScope,
) -> serde_json::Map<String, serde_json::Value> {
    use crate::SecondFactorWaiver as W;
    let scope_name = match scope {
        crate::SessionScope::Admin => "admin",
        crate::SessionScope::App(_) | crate::SessionScope::AnyApp => "app",
        crate::SessionScope::Impersonated(_) => "impersonated",
    };
    let (how, by) = match who.waiver() {
        None => (who.method(), None),
        Some(W::BecomeUser { admin }) => ("become_user", Some(*admin)),
        Some(W::ImpersonationLink { admin }) => ("impersonation_link", Some(*admin)),
        Some(W::CheckUserForAgent { admin }) => ("check_user_for_agent", Some(*admin)),
        Some(W::FirstUser) => ("first_user", None),
        Some(W::AdminHandoff) => ("admin_handoff", None),
        Some(W::CallApi) => ("agent_call_api", None),
        Some(W::BrowserDriver) => ("agent_browser", None),
        Some(W::Cli) => ("cli", None),
        #[cfg(any(test, feature = "testing"))]
        Some(W::Test) => ("test", None),
    };
    let mut fields = fields! {
        "account" => account(&who.user().id().to_string()),
        "scope" => scope_name,
        "how" => how,
        "role" => i64::from(who.user().role()),
    };
    if let Some(admin) = by {
        fields.insert("by".into(), account(&admin.to_string()).into());
    }
    fields
}
