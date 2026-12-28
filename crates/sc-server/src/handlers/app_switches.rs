//! The applications, writes and routes switched off (TODO-bus B1.4, SM7.5):
//! listed for the notice above every admin screen, and set or undone from it.
//!
//! A change is stored (`sc_config::set_app_switch`), applied on this server at
//! once, and announced on the bus for the others.

use super::*;

/// Register this domain's admin handlers on `reg`.
pub(super) fn register(reg: &mut HandlerRegistry, state: &HandlerState) {
    let catalog = state.catalog.clone();
    let apps = state.apps.clone();

    reg.handle(sc_api::handler_ids::LIST_APP_SWITCHES, {
        let catalog = catalog.clone();
        move |_ctx| {
            let catalog = catalog.clone();
            async move {
                let switches = sc_config::app_switches(&catalog).await?;
                let known: std::collections::HashMap<String, sc_app::Application> =
                    sc_app::list_applications(&catalog)
                        .await?
                        .into_iter()
                        .map(|app| (app.id.0.to_string(), app))
                        .collect();
                let mut out = Vec::new();
                for (id, state) in &switches.0 {
                    let app = known.get(id);
                    let mut entry = |switch: &str, route: Option<&str>, s: &sc_config::Switch| {
                        out.push(json!({
                            "app": id,
                            "subdomain": app.map(|a| a.subdomain.as_str()),
                            "name": app.map(|a| a.name.as_str()),
                            "switch": switch,
                            "route": route,
                            "reason": s.reason,
                            "at": s.at.to_rfc3339(),
                            "by": s.by,
                        }));
                    };
                    if let Some(s) = &state.disabled {
                        entry("disabled", None, s);
                    }
                    if let Some(s) = &state.read_only {
                        entry("read_only", None, s);
                    }
                    for (route, s) in &state.routes {
                        entry("route", Some(route), s);
                    }
                }
                Ok(HandlerResponse::ok(Json::Array(out)))
            }
        }
    });

    reg.handle(sc_api::handler_ids::SET_APP_SWITCH, {
        let catalog = catalog.clone();
        let apps = apps.clone();
        move |ctx| {
            let catalog = catalog.clone();
            let apps = apps.clone();
            async move {
                let body = &ctx.body;
                let text = |key: &str| body.get(key).and_then(Json::as_str);
                let app: uuid::Uuid = text("app")
                    .and_then(|a| a.parse().ok())
                    .ok_or_else(|| Error::invalid("`app` is an application's id"))?;
                let kind = match (text("switch"), text("route")) {
                    (Some("disabled"), _) => sc_config::SwitchKind::Disabled,
                    (Some("read_only"), _) => sc_config::SwitchKind::ReadOnly,
                    (Some("route"), Some(route)) => {
                        sc_config::SwitchKind::Route(sc_config::normalise_route(route)?)
                    }
                    (Some("route"), None) => {
                        return Err(Error::invalid("a `route` switch needs its `route`"));
                    }
                    _ => {
                        return Err(Error::invalid(
                            "`switch` is `disabled`, `read_only` or `route`",
                        ));
                    }
                };
                let on = body
                    .get("on")
                    .and_then(Json::as_bool)
                    .ok_or_else(|| Error::invalid("`on` is true or false"))?;
                // Switching on needs the application; an undo does not, so a
                // switch left over by a deleted application can be cleared.
                if on
                    && sc_app::load_application(&catalog, sc_app::AppId(app))
                        .await?
                        .is_none()
                {
                    return Err(Error::not_found(format!("there is no application {app}")));
                }
                let by = ctx.user().and_then(sc_auth::user_email).map(str::to_owned);
                let changed = sc_config::set_app_switch(
                    &catalog,
                    &app.to_string(),
                    &kind,
                    on,
                    text("reason"),
                    by.as_deref(),
                )
                .await?;
                // This server at once; the others from the bus.
                apps.set_switches(sc_config::app_switches(&catalog).await?);
                Ok(HandlerResponse::ok(json!({ "changed": changed })))
            }
        }
    });
}
