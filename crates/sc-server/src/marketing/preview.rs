//! **Looking at a draft** (TODO-web-analytics WA10.4, WA10.6).
//!
//! A draft is served on a host of its own, which answers 404 to everybody without its cookie. The
//! link `/_feldspar/page-preview/{token}` gives the cookie. It works on any host of the instance: on
//! one that is not the preview's it leads there first.
//!
//! An admin opens a draft with a pass that ends in an hour. A person who is not a user here gets in
//! only with the shared link, which an admin makes and which ends. A page's server code runs while it
//! is looked at, so nobody outside can start it before an admin has.

use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use chrono::{DateTime, Utc};
use sc_agent::{AppPreviewer, PreviewInfo, RunId};
use sc_app::marketing::briefs::{self, Brief};
use sc_app::marketing::drafts::DraftProject;
use sc_error::{Error, Result};
use uuid::Uuid;

use super::drafting::{application_of, draft_of};
use super::{Marketing, Pass, catalog_of, held};
use crate::apps::AppMounts;
use crate::router::{AppState, json_error, log_failure, request_client_ip};
use crate::security::PREVIEW_COOKIE;

/// The preview link: `/_feldspar/page-preview/{token}`.
pub(crate) const PAGE_PREVIEW_ROUTE: &str = "/_feldspar/page-preview/{token}";

/// How often an address may open a preview link in a minute.
const TRIES: u32 = 60;

/// The run a brief's preview belongs to.
pub(super) fn run_of(brief: Uuid) -> RunId {
    RunId(brief)
}

/// The path of a preview link.
pub(crate) fn link_path(token: &str) -> String {
    PAGE_PREVIEW_ROUTE.replace("{token}", token)
}

/// A pass to `brief`'s draft for an admin, for an hour: its token.
pub(crate) fn own_pass(apps: &AppMounts, brief: &Brief) -> Result<String> {
    if !brief.has_draft() {
        return Err(Error::invalid("there is no draft of this brief yet"));
    }
    let token = sc_auth::new_bearer_secret(briefs::PREVIEW_TOKEN_PREFIX);
    let pass = Pass {
        brief: brief.id,
        revision: brief.revision,
        until: Utc::now() + chrono::Duration::hours(1),
        own: true,
    };
    held(&Marketing::of(catalog_of(apps)?).passes).insert(token.clone(), pass);
    Ok(token)
}

/// Share `brief`'s draft for `days`: the link's token and its end. The last shared link stops working.
pub(crate) async fn share(
    apps: &AppMounts,
    brief: &Brief,
    days: i64,
) -> Result<(String, DateTime<Utc>)> {
    if !(1..=30).contains(&days) {
        return Err(Error::invalid("a preview is shared for 1 to 30 days"));
    }
    if !brief.has_draft() {
        return Err(Error::invalid("there is no draft of this brief yet"));
    }
    let catalog = catalog_of(apps)?;
    let until = Utc::now() + chrono::Duration::days(days);
    let token = briefs::share_preview(catalog, brief, until).await?;
    let marketing = Marketing::of(catalog);
    let mut passes = held(&marketing.passes);
    passes.retain(|old, pass| {
        let keep = pass.brief != brief.id || pass.own;
        if !keep {
            apps.revoke_preview_token(run_of(brief.id), old);
        }
        keep
    });
    drop(passes);
    Ok((token, until))
}

/// Take back the passes that have ended.
pub(super) fn end_passes(apps: &AppMounts, marketing: &Marketing, now: DateTime<Utc>) {
    held(&marketing.passes).retain(|token, pass| {
        let keep = pass.until > now;
        if !keep {
            apps.revoke_preview_token(run_of(pass.brief), token);
        }
        keep
    });
}

/// The brief a token opens, and until when.
async fn opened(apps: &AppMounts, token: &str) -> Result<Option<(Brief, DateTime<Utc>)>> {
    let catalog = catalog_of(apps)?;
    let marketing = Marketing::of(catalog);
    end_passes(apps, &marketing, Utc::now());
    let pass = held(&marketing.passes).get(token).cloned();
    let found = match pass {
        Some(pass) if pass.own => briefs::load_brief(catalog, pass.brief)
            .await?
            .filter(|b| b.revision == pass.revision)
            .map(|b| (b, pass.until)),
        // A shared link is looked up each time: it may have been replaced.
        _ => briefs::brief_of_preview(catalog, token)
            .await?
            .and_then(|b| b.preview_until.map(|until| (b, until))),
    };
    let Some((brief, until)) = found.filter(|(brief, _)| brief.has_draft()) else {
        return Ok(None);
    };
    held(&marketing.passes)
        .entry(token.to_owned())
        .or_insert(Pass {
            brief: brief.id,
            revision: brief.revision,
            until,
            own: false,
        });
    Ok(Some((brief, until)))
}

/// The host `brief`'s draft is served on, mounted now if it is not.
async fn mounted(apps: &AppMounts, brief: &Brief) -> Result<PreviewInfo> {
    let catalog = catalog_of(apps)?;
    let app = application_of(catalog, brief).await?;
    let run = run_of(brief.id);
    if let Some(info) = apps.preview(run, &app.subdomain) {
        return Ok(info);
    }
    let lock = Marketing::of(catalog).draft_lock(brief.id);
    let _draft = lock
        .try_lock()
        .map_err(|_| Error::invalid("the page is being built now: try again in a moment"))?;
    let project = DraftProject::of(catalog, &app)?;
    let output = project.output_of(&draft_of(catalog, brief)?);
    AppPreviewer::mount_preview(apps, run, &app.subdomain, &output).await
}

pub(crate) async fn open(
    State(state): State<AppState>,
    peer: Option<axum::Extension<ConnectInfo<std::net::SocketAddr>>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    let ip = request_client_ip(&state, peer.map(|p| p.0.0), &headers);
    if let Some(ip) = ip
        && sc_ratelimit::global()
            .hit(
                &format!("page-preview:{ip}"),
                sc_ratelimit::Rate::per_minute(TRIES),
            )
            .is_err()
    {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "too many tries from here");
    }
    let apps: &Arc<AppMounts> = &state.apps;
    let (brief, until) = match opened(apps, &token).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return json_error(
                StatusCode::NOT_FOUND,
                "this preview link has ended, or the draft was changed",
            );
        }
        Err(e) => {
            log_failure("opening a page's preview", &e);
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "it could not be opened");
        }
    };
    let info = match mounted(apps, &brief).await {
        Ok(info) => info,
        Err(e) => {
            log_failure("mounting a page's preview", &e);
            return json_error(
                StatusCode::CONFLICT,
                "the draft cannot be shown now: it may be being built again",
            );
        }
    };
    apps.allow_preview_token(run_of(brief.id), &token);
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(crate::admin_host::hostname)
        .unwrap_or_default();
    let answer = if host.eq_ignore_ascii_case(&info.host) {
        let seconds = (until - Utc::now()).num_seconds().max(1);
        // Lax, because the link is followed from a message or another site.
        let cookie = Cookie::build((PREVIEW_COOKIE, token))
            .path("/")
            .same_site(SameSite::Lax)
            .http_only(true)
            .secure(state.secure_cookies)
            .max_age(time::Duration::seconds(seconds))
            .build();
        (jar.add(cookie), Redirect::to(&brief.input.content.path)).into_response()
    } else {
        match crate::router::origin_of(&state, &headers, &info.host) {
            Some(origin) => Redirect::to(&format!("{origin}{}", link_path(&token))).into_response(),
            None => json_error(StatusCode::NOT_FOUND, "the preview has no address"),
        }
    };
    // The token is in the address.
    (
        [
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        answer,
    )
        .into_response()
}
