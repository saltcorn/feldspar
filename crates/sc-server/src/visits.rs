//! The visits dashboards of an application (TODO-web-analytics WA6): made when an application with
//! the Visits & conversions page script is saved, or when its page asks for its links.

use std::sync::Arc;

use sc_analytics::visits::{
    PAGE_SCRIPT, PAGEVIEWS_TABLE, VisitsDashboards, ensure_visits, site_filter,
};
use sc_app::Application;
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_stream::{Stream, load_stream_by_name, save_stream};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use crate::AppMounts;

/// The stream of page views' inserts, which the live visitors tile follows.
const LIVE_STREAM: &str = "visits_live";

/// Make the dashboards that are not there; `None` when the module is not installed.
async fn ensure(catalog: &Arc<Catalog>, apps: &AppMounts) -> Result<Option<VisitsDashboards>> {
    if catalog.get(PAGEVIEWS_TABLE)?.is_none() {
        return Ok(None);
    }
    // Only the live tile needs the stream, and the dashboard also refreshes on a timer.
    let stream = match live_stream(catalog, apps).await {
        Ok(id) => id,
        Err(e) => {
            eprintln!("feldspar: making the stream of page views: {}", e.chain());
            None
        }
    };
    ensure_visits(catalog, stream).await
}

/// The stream of page views' inserts, made unless there is one; `None` where streams do not run, or
/// where the name is another stream's.
async fn live_stream(catalog: &Arc<Catalog>, apps: &AppMounts) -> Result<Option<Uuid>> {
    let Some(streams) = apps.streams() else {
        return Ok(None);
    };
    if let Some(stream) = load_stream_by_name(catalog, LIVE_STREAM).await? {
        let ours = stream.provider == "table_changes"
            && stream.configuration.get("table").and_then(Json::as_str) == Some(PAGEVIEWS_TABLE);
        return Ok(ours.then_some(stream.id.0));
    }
    // No role: only an admin may observe it. The key only, so a frame says nothing of the visitor.
    let stream = Stream::new(LIVE_STREAM, "table_changes")
        .description("Page views as they are counted, for the visits dashboard's live tile.")
        .config("table", PAGEVIEWS_TABLE)
        .config("ops", json!(["insert"]))
        .config("payload", "key");
    save_stream(catalog, &streams.registry(), &stream).await?;
    streams.reload(catalog).await?;
    Ok(Some(stream.id.0))
}

/// Make the dashboards when `app` runs the page script. A failure is logged: the application is
/// saved whatever becomes of its reports.
pub(crate) async fn ensure_for_saved(catalog: &Arc<Catalog>, apps: &AppMounts, app: &Application) {
    if app.page_scripts().iter().any(|k| k == PAGE_SCRIPT)
        && let Err(e) = ensure(catalog, apps).await
    {
        eprintln!("feldspar: making the visits dashboards: {}", e.chain());
    }
}

/// The dashboards, and the conditions that filter each to `app`.
pub(crate) async fn links(
    catalog: &Arc<Catalog>,
    apps: &AppMounts,
    app: &Application,
) -> Result<Json> {
    let made = ensure(catalog, apps)
        .await?
        .ok_or_else(|| Error::not_found("the Visits & conversions module is not installed"))?;
    let mut out = Vec::new();
    for (kind, workspace) in [
        ("traffic", Some(&made.traffic)),
        ("conversions", Some(&made.conversions)),
        ("experiments", made.experiments.as_ref()),
    ] {
        let Some(workspace) = workspace else { continue };
        out.push(json!({
            "kind": kind,
            "name": workspace.name,
            "workspace": workspace.id,
            "filter": site_filter(catalog, workspace, &app.name).await?,
        }));
    }
    Ok(json!({ "dashboards": out }))
}
