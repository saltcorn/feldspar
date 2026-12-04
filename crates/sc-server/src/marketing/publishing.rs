//! **Publishing** (TODO-web-analytics WA10.5): a draft's files are copied into the live project, and
//! the application is built and mounted.
//!
//! A person does it, from Settings → Visitors. Without a person it happens only for a link whose
//! setting names a directory, and only when everything the draft changes is in it.
//!
//! Either may happen later (TODO MK1.5): a person chooses a time, and a page that publishes itself
//! waits for the sender's `publish_at`. [`publish_due`] publishes what is due, once a minute and as
//! the server starts, so a time that passed while it was down is not missed. A draft that does not
//! publish at its time goes back to ready, with the reason.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use sc_app::marketing::briefs::{self, Brief, BriefStatus, Step};
use sc_app::marketing::drafts::{DraftProject, publishes_itself};
use sc_app::marketing::links;
use sc_catalog::Catalog;
use sc_error::{Context, Error, Result};
use uuid::Uuid;

use super::drafting::{application_of, blocking, changes_of, check_kind, draft_of};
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
    let waiting = [BriefStatus::Ready, BriefStatus::Scheduled];
    if !waiting.contains(&brief.status) || !brief.has_draft() || brief.revision != revision {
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
    check_kind(&draft, &changes, &brief).await?;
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
        &waiting,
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

/// Publish the draft of revision `revision` of the brief `id` at `at`, as `by` approved it. A time
/// that has come publishes it now. A scheduled draft is scheduled again.
pub(crate) async fn schedule(
    apps: &Arc<AppMounts>,
    id: Uuid,
    revision: i64,
    at: DateTime<Utc>,
    by: Option<Uuid>,
) -> Result<()> {
    if at <= Utc::now() {
        return publish(apps, id, revision, by).await;
    }
    let catalog = catalog_of(apps)?;
    let marketing = Marketing::of(catalog);
    let lock = marketing.draft_lock(id);
    let _draft = lock
        .try_lock()
        .map_err(|_| Error::invalid("the page is being built or published now"))?;
    let brief = require_brief(catalog, id).await?;
    let waiting = [BriefStatus::Ready, BriefStatus::Scheduled];
    let step = Step {
        schedule: Some((at, by)),
        ..Step::default()
    };
    let current =
        waiting.contains(&brief.status) && brief.has_draft() && brief.revision == revision;
    if !current || !briefs::advance(catalog, &brief, &waiting, BriefStatus::Scheduled, step).await?
    {
        return Err(Error::invalid(
            "the brief has changed since you looked at it: reload the page",
        ));
    }
    marketing.changed();
    marketing.wake_scheduler();
    Ok(())
}

/// Publish what is due, each once: when the next is due after that.
pub(crate) async fn publish_due(apps: &Arc<AppMounts>) -> Result<Option<DateTime<Utc>>> {
    let catalog = catalog_of(apps)?;
    let now = Utc::now();
    let mut next: Option<DateTime<Utc>> = None;
    for brief in briefs::list_briefs(catalog, None).await? {
        if brief.status != BriefStatus::Scheduled {
            continue;
        }
        if !brief.due(now) {
            next = next.min(brief.scheduled_for).or(brief.scheduled_for);
            continue;
        }
        let published = match why_not_now(catalog, &brief).await {
            Ok(None) => publish(apps, brief.id, brief.revision, brief.scheduled_by).await,
            Ok(Some(why)) => Err(Error::invalid(why)),
            Err(e) => Err(e),
        };
        if let Err(e) = published {
            let at = brief
                .scheduled_for
                .unwrap_or(now)
                .format("%Y-%m-%d %H:%M UTC");
            let step = Step {
                reason: Some(format!(
                    "It was to be published at {at}, but was not: {}",
                    e.causes()
                )),
                ..Step::default()
            };
            let (scheduled, ready) = (BriefStatus::Scheduled, BriefStatus::Ready);
            if briefs::advance(catalog, &brief, &[scheduled], ready, step).await? {
                Marketing::of(catalog).changed();
            }
        }
    }
    Ok(next)
}

/// `None`, or why a scheduled draft may not be published now: what allowed it then must still be so.
async fn why_not_now(catalog: &Catalog, brief: &Brief) -> Result<Option<String>> {
    if let Some(by) = brief.scheduled_by {
        let admin = sc_auth::load_user(catalog, by)
            .await?
            .is_some_and(|user| user.is_admin());
        return Ok(
            (!admin).then(|| "whoever scheduled it is not an administrator any more.".into())
        );
    }
    let Some(link) = links::load_link(catalog, brief.link).await? else {
        return Ok(Some("its link is gone.".to_owned()));
    };
    let Some(dir) = link.settings.publish_dir.clone() else {
        return Ok(Some(
            "its link no longer lets pages publish themselves.".to_owned(),
        ));
    };
    may_publish_itself(catalog, &link, brief, &dir).await
}

/// Publish a brief that is ready, if its link's setting allows it: at the sender's `publish_at`, if
/// that is to come. If not, or if it fails, it stays ready with the reason.
pub(super) async fn publish_itself(apps: &Arc<AppMounts>, id: Uuid) -> Result<()> {
    let catalog = catalog_of(apps)?;
    let brief = require_brief(catalog, id).await?;
    let Some(link) = links::load_link(catalog, brief.link).await? else {
        return Ok(());
    };
    let Some(dir) = link.settings.publish_dir.clone() else {
        return Ok(());
    };
    let later = brief.input.publish_at.filter(|at| *at > Utc::now());
    let why = match may_publish_itself(catalog, &link, &brief, &dir).await {
        Ok(None) if let Some(at) = later => {
            let step = Step {
                schedule: Some((at, None)),
                ..Step::default()
            };
            let (ready, scheduled) = (BriefStatus::Ready, BriefStatus::Scheduled);
            if briefs::advance(catalog, &brief, &[ready], scheduled, step).await? {
                let marketing = Marketing::of(catalog);
                marketing.changed();
                marketing.wake_scheduler();
            }
            return Ok(());
        }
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
