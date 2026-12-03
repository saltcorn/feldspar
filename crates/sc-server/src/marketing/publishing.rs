//! **Publishing** (TODO-web-analytics WA10.5): a draft's files are copied into the live project, and
//! the application is built and mounted.
//!
//! A person does it, from Settings → Visitors. Without a person it happens only for a link whose
//! setting names a directory, and only when everything the draft changes is in it.

use std::sync::Arc;

use sc_app::marketing::briefs::{self, Brief, BriefStatus, Step};
use sc_app::marketing::drafts::{DraftProject, publishes_itself};
use sc_app::marketing::links;
use sc_catalog::Catalog;
use sc_error::{Context, Error, Result};
use uuid::Uuid;

use super::drafting::{application_of, blocking, changes_of, draft_of};
use super::{Marketing, catalog_of, close_previews, creator_is_admin, require_brief};
use crate::apps::AppMounts;

/// Publish the draft of revision `revision` of the brief `id`, approved by `by`. The revision is the
/// one the person looked at.
pub(crate) async fn publish(
    apps: &Arc<AppMounts>,
    id: Uuid,
    revision: i64,
    by: Option<Uuid>,
) -> Result<()> {
    let catalog = catalog_of(apps)?;
    let marketing = Marketing::of(catalog);
    let lock = marketing.draft_lock(id);
    let _draft = lock
        .try_lock()
        .map_err(|_| Error::invalid("the page is being built or published now"))?;
    let brief = require_brief(catalog, id).await?;
    if brief.status != BriefStatus::Ready || !brief.has_draft() || brief.revision != revision {
        return Err(Error::invalid(
            "the brief has changed since you looked at it: reload the page",
        ));
    }
    let app = application_of(catalog, &brief).await?;
    let project = DraftProject::of(catalog, &app)?;
    let draft = draft_of(catalog, &brief)?;
    let changes = changes_of(&draft, &project).await?;
    if changes.is_empty() {
        return Err(Error::invalid("the draft changes nothing: build it again"));
    }
    project.check(&draft, &changes)?;

    let _one = marketing.publishing.lock().await;
    let undo = {
        let (draft, live) = (draft.clone(), project.live.clone());
        blocking(move || draft.apply(&live, &changes)).await?
    };
    if let Err(e) = crate::apps::build_and_mount_with(apps, app.clone(), false).await {
        blocking(move || undo.undo())
            .await
            .context("putting the project's files back after a build that failed")?;
        // The output on disk is of the failed build. What is served is still the last good one.
        if let Err(again) = crate::apps::build_and_mount_with(apps, app, false).await {
            crate::router::log_failure(
                "building the application after taking a draft back",
                &again,
            );
        }
        return Err(e).context("the application did not build with the page, so it was taken back");
    }
    briefs::record_live(catalog, &brief, by).await?;
    briefs::advance(
        catalog,
        &brief,
        &[BriefStatus::Ready],
        BriefStatus::Published,
        Step::default(),
    )
    .await?;
    marketing.changed();
    close_previews(apps, brief.id);
    sc_log::log_info!(
        "marketing: the brief `{}` was published at `{}` of `{}`",
        brief.external_id,
        brief.input.content.path,
        brief.input.content.application
    );
    Ok(())
}

/// Publish a brief that is ready, if its link's setting allows it. If not, or if it fails, it stays
/// ready with the reason.
pub(super) async fn publish_itself(apps: &Arc<AppMounts>, id: Uuid) -> Result<()> {
    let catalog = catalog_of(apps)?;
    let brief = require_brief(catalog, id).await?;
    let Some(link) = links::load_link(catalog, brief.link).await? else {
        return Ok(());
    };
    let Some(dir) = link.settings.publish_dir.clone() else {
        return Ok(());
    };
    let why = match may_publish_itself(catalog, &link, &brief, &dir).await {
        Ok(None) => match publish(apps, id, brief.revision, None).await {
            Ok(()) => return Ok(()),
            Err(e) => e.causes(),
        },
        Ok(Some(why)) => why,
        Err(e) => e.causes(),
    };
    let step = Step {
        reason: Some(format!("It waits for approval: {why}")),
        ..Step::default()
    };
    let ready = BriefStatus::Ready;
    briefs::advance(catalog, &brief, &[ready], ready, step).await?;
    Ok(())
}

/// `None`, or why a person must approve.
async fn may_publish_itself(
    catalog: &Catalog,
    link: &links::Link,
    brief: &Brief,
    dir: &str,
) -> Result<Option<String>> {
    if !link.is_live(chrono::Utc::now()) {
        return Ok(Some("the link has ended.".to_owned()));
    }
    if !link
        .settings
        .applications
        .contains(&brief.input.content.application)
    {
        return Ok(Some(
            "the link is no longer for this application.".to_owned(),
        ));
    }
    if !creator_is_admin(catalog, link).await? {
        return Ok(Some(
            "whoever made the link is not an administrator any more.".to_owned(),
        ));
    }
    let app = application_of(catalog, brief).await?;
    let project = DraftProject::of(catalog, &app)?;
    let changes = changes_of(&draft_of(catalog, brief)?, &project).await?;
    Ok((!publishes_itself(&changes, dir, &brief.images_dir()))
        .then(|| format!("it changes files outside `{dir}`, or deletes one.")))
}
