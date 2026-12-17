//! The admin's Activity card on Home: what runs and what ran on this server.
//!
//! Two tables say it between them, and [`list`] reads them together, newest
//! first: `_fd_build_jobs` (every target build, on this server or on a build
//! host) and `_fd_checklist_runs`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sc_app::{Application, BuildJob};
use sc_catalog::Catalog;
use sc_error::Result;
use serde_json::{Value as Json, json};
use uuid::Uuid;

/// How many the list answers when not told; the most it answers.
const DEFAULT_LIMIT: u64 = 20;
const MAX_LIMIT: u64 = 100;

/// The `listActivities` answer: the newest `limit`, newest first.
pub(crate) async fn list(catalog: &Catalog, limit: Option<u64>) -> Result<Json> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let apps: HashMap<Uuid, Application> = sc_app::list_applications(catalog)
        .await?
        .into_iter()
        .map(|app| (app.id.0, app))
        .collect();

    let mut items: Vec<(DateTime<Utc>, Json)> = Vec::new();
    for job in sc_app::recent_build_jobs(catalog, limit).await? {
        let app = apps.get(&job.application);
        items.push((job.created_at, job_json(catalog, &job, app)));
    }
    // A process that never bootstrapped the checklists has run none.
    if sc_check::store::bootstrapped(catalog) {
        let mut checklists: HashMap<Uuid, Option<Uuid>> = HashMap::new();
        for run in sc_check::store::recent_runs(catalog, limit).await? {
            let application = match checklists.get(&run.checklist) {
                Some(application) => *application,
                None => {
                    let application = sc_check::store::load_checklist(catalog, run.checklist)
                        .await?
                        .and_then(|c| c.application);
                    checklists.insert(run.checklist, application);
                    application
                }
            };
            let app = application.and_then(|id| apps.get(&id));
            items.push((run.started_at, run_json(&run, application, app)));
        }
    }

    items.sort_by_key(|item| std::cmp::Reverse(item.0));
    let activities: Vec<Json> = items
        .into_iter()
        .take(limit as usize)
        .map(|(_, item)| item)
        .collect();
    Ok(json!({ "activities": activities }))
}

/// The application's id and current name, as the list shows them.
fn app_fields(id: Option<Uuid>, app: Option<&Application>) -> (Json, Json) {
    (
        id.map_or(Json::Null, |id| Json::String(id.to_string())),
        app.map_or(Json::Null, |app| Json::String(app.name.clone())),
    )
}

/// The end of a running build's log, so the screen shows the step it is on.
fn running_tail(catalog: &Catalog, app: Option<&Application>, log_path: Option<&str>) -> Json {
    match (app, log_path) {
        (Some(app), Some(path)) => Json::String(sc_app::target_log_tail(catalog, app, path)),
        _ => Json::Null,
    }
}

fn job_json(catalog: &Catalog, job: &BuildJob, app: Option<&Application>) -> Json {
    let (application_id, application) = app_fields(Some(job.application), app);
    let log = if job.state == sc_app::JobState::Running {
        running_tail(catalog, app, Some(&job.log_path))
    } else {
        Json::Null
    };
    json!({
        "id": job.id.to_string(),
        "kind": "target",
        "application_id": application_id,
        "application": application,
        "target": job.target,
        "checklist_id": Json::Null,
        "label": job.label,
        "status": job.state.as_str(),
        "ok": job.state == sc_app::JobState::Succeeded,
        "started_at": job.created_at.to_rfc3339(),
        "finished_at": job.finished_at.map(|t| t.to_rfc3339()),
        "build_host": job.host_name,
        "store": job.store,
        "log_path": job.log_path,
        "artifact": job.artifact,
        "size": job.size,
        "log": log,
        "error": job.error,
    })
}

fn run_json(
    run: &sc_check::ChecklistRun,
    application: Option<Uuid>,
    app: Option<&Application>,
) -> Json {
    let (application_id, application) = app_fields(application, app);
    json!({
        "id": run.id.to_string(),
        "kind": "checklist",
        "application_id": application_id,
        "application": application,
        "target": Json::Null,
        "checklist_id": run.checklist.to_string(),
        "label": run.checklist_name,
        "status": run.status.as_str(),
        "ok": run.status == sc_check::RunStatus::Passed,
        "started_at": run.started_at.to_rfc3339(),
        // `null` while it runs, as a running build's is.
        "finished_at": run.finished_at(),
        "build_host": Json::Null,
        "store": Json::Null,
        "log_path": Json::Null,
        "artifact": Json::Null,
        "size": Json::Null,
        "log": Json::Null,
        "error": run.message,
    })
}
