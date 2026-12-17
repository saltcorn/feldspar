//! A framework's **warnings about an application's settings**: things that save
//! but will not do what the admin expects, like the Android emulator chosen as
//! the mobile app's server on a server that is not on `localhost`.
//!
//! The module's `check_settings(ctx)` decides; the admin shows what it answers
//! above the settings form. A warning never blocks a save.

use sc_catalog::Catalog;
use serde_json::{Value as Json, json};

use crate::application::Application;
use crate::declared::installed_frameworks;

/// The warnings `app`'s framework has about its saved settings, one sentence
/// each. None when the framework declares no check. A check that fails is
/// reported as a warning too, so a broken module is seen rather than silent.
pub async fn framework_settings_warnings(cat: &Catalog, app: &Application) -> Vec<String> {
    let name = &app.framework.name;
    let subdomain = app.subdomain.trim();
    let context = json!({
        "app": {
            "name": app.name,
            "subdomain": subdomain,
            // `null` on a server that serves no applications.
            "url": cat.public_origin().map(|o| o.url_for(subdomain)),
        },
        "settings": Json::Object(app.framework.config.clone()),
    });
    match installed_frameworks().check_settings(name, context).await {
        Ok(warnings) => warnings,
        Err(e) => vec![format!(
            "The settings check of framework `{name}` failed: {}",
            e.causes()
        )],
    }
}
