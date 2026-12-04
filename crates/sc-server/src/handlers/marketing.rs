//! Admin handlers for the marketing link (TODO-web-analytics WA10).

use std::sync::Arc;

use sc_app::marketing::briefs::{self, Brief, BriefStatus};
use sc_app::marketing::drafts::DraftProject;
use sc_app::marketing::{calls, links};
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::*;
use crate::marketing::{self, Marketing, drafting, preview, publishing};

/// How many calls Settings → Visitors shows.
const CALLS_SHOWN: u64 = 200;

fn id_of(text: &str) -> Result<Uuid> {
    Uuid::parse_str(text).map_err(|_| Error::invalid(format!("`{text}` is not an id")))
}

fn brief_json(brief: &Brief) -> Json {
    let now = chrono::Utc::now();
    let input = &brief.input;
    json!({
        "id": brief.id,
        "link": brief.link,
        "external_id": brief.external_id,
        "application": input.content.application,
        "title": input.content.title,
        "path": input.content.path,
        "goal": input.content.goal,
        "kind": input.content.kind.as_str(),
        "experiment": input.content.experiment,
        "ads": input.ads,
        "starts_on": input.starts_on,
        "ends_on": input.ends_on,
        "after_end": input.after_end,
        "revision": brief.revision,
        "status": brief.status.as_str(),
        "ended": brief.ended(now.date_naive()),
        "has_draft": brief.has_draft(),
        "reason": brief.reason,
        "live_path": brief.live_path,
        "published_at": brief.published_at,
        "preview_until": brief.shared_preview(now).and(brief.preview_until),
        "publish_at": input.publish_at,
        "scheduled_for": brief.scheduled_for,
        "scheduled_by": brief.scheduled_by,
        "updated_at": brief.updated_at,
    })
}

/// The files a draft changes, with their differences.
async fn changes_json(catalog: &Catalog, brief: &Brief) -> Result<Vec<Json>> {
    let app = drafting::application_of(catalog, brief).await?;
    let project = DraftProject::of(catalog, &app)?;
    let draft = drafting::draft_of(catalog, brief)?;
    let changes = drafting::changes_of(&draft, &project).await?;
    drafting::blocking(move || {
        changes
            .iter()
            .map(|change| {
                let diff = draft.texts(change)?.map(|(before, after)| {
                    similar::TextDiff::from_lines(&before, &after)
                        .unified_diff()
                        .context_radius(3)
                        .to_string()
                });
                Ok(json!({
                    "path": change.path,
                    "kind": change.kind.as_str(),
                    "diff": diff,
                }))
            })
            .collect()
    })
    .await
}

async fn detail_json(catalog: &Catalog, brief: &Brief) -> Result<Json> {
    let mut out = brief_json(brief);
    let images: Vec<&str> = brief
        .input
        .content
        .images
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    let shows_draft =
        brief.has_draft() && !matches!(brief.status, BriefStatus::Building | BriefStatus::Retired);
    let changes = if shows_draft {
        changes_json(catalog, brief).await?
    } else {
        Vec::new()
    };
    out["text"] = json!(brief.input.content.text);
    out["images"] = json!(images);
    out["variants"] = json!(
        brief
            .input
            .content
            .variants
            .iter()
            .map(|v| json!({ "name": v.name, "text": v.text, "images": v.images }))
            .collect::<Vec<_>>()
    );
    out["notes"] = json!(brief.notes);
    out["changes"] = json!(changes);
    Ok(out)
}

async fn act(
    apps: &Arc<crate::apps::AppMounts>,
    catalog: &Catalog,
    id: Uuid,
    body: &Json,
    by: Option<Uuid>,
) -> Result<Json> {
    let text = |key: &str| body.get(key).and_then(Json::as_str).unwrap_or_default();
    let brief = marketing::require_brief(catalog, id).await?;
    if body.get("revision").and_then(Json::as_i64) != Some(brief.revision) {
        return Err(Error::invalid(
            "the sender has changed the brief since you looked at it: reload the page",
        ));
    }
    let plain = |done: bool| json!({ "done": done, "preview_path": null, "preview_until": null });
    Ok(match text("action") {
        "build" => plain(drafting::start(apps, &brief).await?),
        "publish" => {
            let at = match body.get("at") {
                None | Some(Json::Null) => None,
                Some(at) => Some(
                    serde_json::from_value::<chrono::DateTime<chrono::Utc>>(at.clone())
                        .map_err(|_| Error::invalid("`at` is a time"))?,
                ),
            };
            match at {
                Some(at) => publishing::schedule(apps, id, brief.revision, at, by).await?,
                None => publishing::publish(apps, id, brief.revision, by).await?,
            }
            plain(true)
        }
        "unschedule" => {
            let (scheduled, ready) = (BriefStatus::Scheduled, BriefStatus::Ready);
            plain(briefs::advance(catalog, &brief, &[scheduled], ready, Default::default()).await?)
        }
        "refuse" => {
            let reason = text("reason").trim();
            if reason.is_empty() {
                return Err(Error::invalid("say why: the sender is told"));
            }
            let refused = BriefStatus::Refused;
            plain(marketing::close(apps, &brief, refused, Some(reason.to_owned())).await?)
        }
        "retire" => plain(marketing::close(apps, &brief, BriefStatus::Retired, None).await?),
        "preview" => {
            let token = preview::own_pass(apps, &brief)?;
            json!({ "done": true, "preview_path": preview::link_path(&token), "preview_until": null })
        }
        "share" => {
            let days = body.get("days").and_then(Json::as_i64).unwrap_or(7);
            let (token, until) = preview::share(apps, &brief, days).await?;
            json!({ "done": true, "preview_path": preview::link_path(&token), "preview_until": until })
        }
        other => {
            return Err(Error::invalid(format!(
                "`{other}` is not something to do with a brief"
            )));
        }
    })
}

pub(super) fn register(reg: &mut HandlerRegistry, state: &HandlerState) {
    let catalog = &state.catalog;

    reg.handle(sc_api::handler_ids::LIST_MARKETING_LINKS, {
        let catalog = catalog.clone();
        move |_ctx| {
            let catalog = catalog.clone();
            async move {
                let links = links::list_links(&catalog).await?;
                let out: Vec<Json> = links.iter().map(links::link_json).collect();
                Ok(HandlerResponse::ok(Json::Array(out)))
            }
        }
    });

    reg.handle(sc_api::handler_ids::CREATE_MARKETING_LINK, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let by = ctx
                    .user()
                    .ok_or_else(|| Error::auth("nobody is signed in"))?
                    .id();
                let days = ctx.body.get("days").and_then(Json::as_i64).unwrap_or(0);
                let settings = links::settings_from_json(&ctx.body)?;
                let (link, token) = links::add_link(&catalog, settings, days, by).await?;
                Ok(
                    HandlerResponse::ok(json!({ "link": links::link_json(&link), "token": token }))
                        .with_status(201),
                )
            }
        }
    });

    reg.handle(sc_api::handler_ids::UPDATE_MARKETING_LINK, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let id = id_of(ctx.path_param("id")?)?;
                let settings = links::settings_from_json(&ctx.body)?;
                let link = links::update_link(&catalog, id, settings)
                    .await?
                    .ok_or_else(|| Error::not_found("there is no such marketing link"))?;
                Ok(HandlerResponse::ok(links::link_json(&link)))
            }
        }
    });

    reg.handle(sc_api::handler_ids::REVOKE_MARKETING_LINK, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let id = id_of(ctx.path_param("id")?)?;
                let revoked = links::revoke_link(&catalog, id).await?;
                Ok(HandlerResponse::ok(json!({ "revoked": revoked })))
            }
        }
    });

    reg.handle(sc_api::handler_ids::LIST_MARKETING_CALLS, {
        let catalog = catalog.clone();
        move |_ctx| {
            let catalog = catalog.clone();
            async move {
                let out = calls::list_calls(&catalog, CALLS_SHOWN).await?;
                Ok(HandlerResponse::ok(Json::Array(out)))
            }
        }
    });

    reg.handle(sc_api::handler_ids::LIST_MARKETING_BRIEFS, {
        let catalog = catalog.clone();
        move |_ctx| {
            let catalog = catalog.clone();
            async move {
                let found = briefs::list_briefs(&catalog, None).await?;
                let out: Vec<Json> = found.iter().map(brief_json).collect();
                Ok(HandlerResponse::ok(Json::Array(out)))
            }
        }
    });

    reg.handle(sc_api::handler_ids::GET_MARKETING_BRIEF, {
        let catalog = catalog.clone();
        move |ctx| {
            let catalog = catalog.clone();
            async move {
                let id = id_of(ctx.path_param("id")?)?;
                let brief = marketing::require_brief(&catalog, id).await?;
                Ok(HandlerResponse::ok(detail_json(&catalog, &brief).await?))
            }
        }
    });

    reg.handle(sc_api::handler_ids::ACT_ON_MARKETING_BRIEF, {
        let catalog = catalog.clone();
        let apps = state.apps.clone();
        move |ctx| {
            let (catalog, apps) = (catalog.clone(), apps.clone());
            async move {
                let id = id_of(ctx.path_param("id")?)?;
                let by = ctx.user().map(|user| user.id());
                let out = act(&apps, &catalog, id, &ctx.body, by).await?;
                Marketing::of(&catalog).changed();
                Ok(HandlerResponse::ok(out))
            }
        }
    });
}
