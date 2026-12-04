//! **What a marketing instance calls** (TODO-web-analytics WA10.1): `/_feldspar/marketing/v1/…`.
//!
//! By the link's token in `Authorization: Bearer`, and nothing else: a cookie is ignored. Each route
//! needs one permission of the link. Every call is logged with its answer, and a link and a stranger's
//! address may each call so often.
//!
//! | Route | Permission |
//! |---|---|
//! | `GET status` | any |
//! | `PUT briefs/{id}`, `POST briefs/{id}/retire` | briefs |
//! | `GET briefs`, `GET briefs/{id}` | status |
//! | `GET results?from=&to=[&by=params]` | results |
//!
//! `GET status` says what else this server takes (`api`, `features`: TODO MK1.1), so a marketing
//! instance sends a new kind of brief, or asks for a new breakdown, only where it is understood:
//! `brief:page`, `brief:variant` (MK1.4), `publish_at` (MK1.5), `results:by_conversion` (MK1.2) and
//! `results:params` (MK1.3). A brief's status may be `scheduled`, with `scheduled_for`.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{NaiveDate, Utc};
use sc_app::marketing::briefs::{self, Brief, BriefStatus, Stored};
use sc_app::marketing::links::{self, Link, LinkPermission};
use sc_app::marketing::{briefs::MAX_IMAGE_BYTES, calls};
use sc_catalog::Catalog;
use sc_error::{Error, Repr, Result};
use serde_json::{Value as Json, json};

use super::{Marketing, creator_is_admin, drafting, preview};
use crate::router::{AppState, json_error, log_failure, request_client_ip};

pub(crate) const STATUS_ROUTE: &str = "/_feldspar/marketing/v1/status";
pub(crate) const BRIEFS_ROUTE: &str = "/_feldspar/marketing/v1/briefs";
pub(crate) const BRIEF_ROUTE: &str = "/_feldspar/marketing/v1/briefs/{id}";
pub(crate) const RETIRE_ROUTE: &str = "/_feldspar/marketing/v1/briefs/{id}/retire";
pub(crate) const RESULTS_ROUTE: &str = "/_feldspar/marketing/v1/results";

/// The largest brief: its images, a third larger in base64, and its text.
pub(crate) const MAX_BODY_BYTES: usize = MAX_IMAGE_BYTES / 3 * 4 + 256 * 1024;

/// How often in a minute one link may call, and an address may be refused.
const LINK_RATE: u32 = 120;
const REFUSED_RATE: u32 = 20;

/// How long the modules keep their rows when their settings do not say.
const DEFAULT_KEPT_DAYS: u64 = 400;

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// An authenticated call.
struct Call {
    state: AppState,
    catalog: Arc<Catalog>,
    link: Link,
    headers: HeaderMap,
}

fn limited(wait: sc_ratelimit::Limited) -> Response {
    let mut answer = json_error(StatusCode::TOO_MANY_REQUESTS, "too many calls");
    if let Ok(value) = HeaderValue::from_str(&wait.retry_after_secs().to_string()) {
        answer.headers_mut().insert(header::RETRY_AFTER, value);
    }
    answer
}

/// Authenticate, do `work` if the link may, and log what came of it.
async fn called<F, Fut>(
    state: AppState,
    peer: Peer,
    headers: HeaderMap,
    needs: Option<LinkPermission>,
    what: String,
    work: F,
) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<(StatusCode, Json)>>,
{
    let ip = request_client_ip(&state, peer.map(|p| p.0.0), &headers);
    let Some(catalog) = state.apps.catalog().cloned() else {
        return json_error(StatusCode::NOT_FOUND, "this server has no catalog");
    };
    let (link_rate, refused_rate) = (
        sc_ratelimit::Rate::per_minute(LINK_RATE),
        sc_ratelimit::Rate::per_minute(REFUSED_RATE),
    );
    let refused_key = format!(
        "marketing-refused:{}",
        ip.map(|ip| ip.to_string()).unwrap_or_default()
    );
    if let Err(wait) = sc_ratelimit::global().peek(&refused_key, refused_rate) {
        return limited(wait);
    }
    let presented = crate::security::bearer_token(&headers).unwrap_or_default();
    let link = match links::authenticate_link(&catalog, &presented).await {
        Ok(link) => link,
        Err(e) if matches!(e.repr(), Repr::Auth(_)) => {
            let _ = sc_ratelimit::global().hit(&refused_key, refused_rate);
            sc_log::log_warn!("marketing link: {what} refused from {ip:?}: {e}");
            return json_error(StatusCode::UNAUTHORIZED, e.to_string());
        }
        Err(e) => {
            log_failure("checking a marketing link's token", &e);
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "the call failed");
        }
    };
    if let Err(wait) = sc_ratelimit::global().hit(&format!("marketing:{}", link.id), link_rate) {
        return limited(wait);
    }
    let id = link.id;
    let name = link.settings.name.clone();
    let answer = match needs.filter(|needs| !link.may(*needs)) {
        Some(needs) => json_error(
            StatusCode::FORBIDDEN,
            format!("this link has no `{}` permission", needs.as_str()),
        ),
        None => {
            let call = Call {
                state,
                catalog: Arc::clone(&catalog),
                link,
                headers,
            };
            match work(call).await {
                Ok((status, body)) => (status, axum::Json(body)).into_response(),
                Err(e) => match e.repr() {
                    Repr::Invalid(_) => json_error(StatusCode::BAD_REQUEST, e.to_string()),
                    Repr::NotFound(_) => json_error(StatusCode::NOT_FOUND, e.to_string()),
                    _ => {
                        log_failure(&format!("marketing link: {what}"), &e);
                        json_error(StatusCode::INTERNAL_SERVER_ERROR, "the call failed")
                    }
                },
            }
        }
    };
    let status = answer.status().as_u16();
    sc_log::log_info!("marketing link `{name}`: {what}: {status}");
    let ip = ip.map(|ip| ip.to_string());
    if let Err(e) = calls::record_call(&catalog, id, &what, status, ip).await {
        log_failure("recording a marketing link's call", &e);
    }
    answer
}

pub(crate) async fn status(
    State(state): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
) -> Response {
    called(
        state,
        peer,
        headers,
        None,
        "GET status".into(),
        |call| async move {
            let mut applications = Vec::new();
            for app in sc_app::list_applications(&call.catalog).await? {
                if call.link.settings.applications.contains(&app.id.0) {
                    let origin =
                        crate::router::app_origin(&call.state, &call.headers, &app.subdomain);
                    applications.push(json!({
                        "id": app.id.0, "name": app.name, "address": origin,
                    }));
                }
            }
            let permissions: Vec<&str> = call
                .link
                .settings
                .permissions
                .iter()
                .map(|p| p.as_str())
                .collect();
            Ok((
                StatusCode::OK,
                json!({
                    "api": links::API_VERSION,
                    "name": call.link.settings.name,
                    "permissions": permissions,
                    "features": links::features(&call.link),
                    "applications": applications,
                    "expires_at": call.link.expires_at,
                    "min_group": call.link.settings.min_group,
                    "report_params": call.link.settings.report_params,
                }),
            ))
        },
    )
    .await
}

pub(crate) async fn put_brief(
    State(state): State<AppState>,
    peer: Peer,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let needs = Some(LinkPermission::Briefs);
    let what = format!("PUT briefs/{id}");
    called(state, peer, headers, needs, what, |call| async move {
        let body: Json =
            serde_json::from_slice(&body).map_err(|_| Error::invalid("a brief is sent as JSON"))?;
        let input = briefs::input_from_json(&body, &call.link)?;
        let (brief, stored) = briefs::store_brief(&call.catalog, call.link.id, &id, input).await?;
        Marketing::of(&call.catalog).changed();
        if stored != Stored::Same {
            super::close_previews(&call.state.apps, brief.id);
            if call.link.settings.auto_build {
                build_now(&call, &brief).await?;
            }
        }
        let status = match stored {
            Stored::New => StatusCode::CREATED,
            _ => StatusCode::OK,
        };
        let now = briefs::load_brief(&call.catalog, brief.id)
            .await?
            .unwrap_or(brief);
        Ok((
            status,
            json!({
                "id": now.external_id,
                "revision": now.revision,
                "status": now.status.as_str(),
            }),
        ))
    })
    .await
}

/// Build without a person, if the admin who made the link still is one.
async fn build_now(call: &Call, brief: &Brief) -> Result<()> {
    if creator_is_admin(&call.catalog, &call.link).await? {
        drafting::start(&call.state.apps, brief).await?;
        return Ok(());
    }
    let received = BriefStatus::Received;
    let step = briefs::Step {
        reason: Some(
            "It was not built: whoever made the link is not an administrator any more.".to_owned(),
        ),
        ..briefs::Step::default()
    };
    briefs::advance(&call.catalog, brief, &[received], received, step).await?;
    Ok(())
}

pub(crate) async fn retire_brief(
    State(state): State<AppState>,
    peer: Peer,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let needs = Some(LinkPermission::Briefs);
    let what = format!("POST briefs/{id}/retire");
    called(state, peer, headers, needs, what, |call| async move {
        let brief = own_brief(&call, &id).await?;
        super::close(&call.state.apps, &brief, BriefStatus::Retired, None).await?;
        Ok((StatusCode::OK, json!({ "id": id, "status": "retired" })))
    })
    .await
}

async fn own_brief(call: &Call, id: &str) -> Result<Brief> {
    briefs::find_brief(&call.catalog, call.link.id, id)
        .await?
        .ok_or_else(|| Error::not_found("this link sent no brief of that id"))
}

pub(crate) async fn list_briefs(
    State(state): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
) -> Response {
    let needs = Some(LinkPermission::Status);
    called(
        state,
        peer,
        headers,
        needs,
        "GET briefs".into(),
        |call| async move {
            let mut out = Vec::new();
            for brief in briefs::list_briefs(&call.catalog, Some(call.link.id)).await? {
                out.push(status_json(&call, &brief).await?);
            }
            Ok((StatusCode::OK, json!({ "briefs": out })))
        },
    )
    .await
}

pub(crate) async fn get_brief(
    State(state): State<AppState>,
    peer: Peer,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let needs = Some(LinkPermission::Status);
    let what = format!("GET briefs/{id}");
    called(state, peer, headers, needs, what, |call| async move {
        let brief = own_brief(&call, &id).await?;
        Ok((StatusCode::OK, status_json(&call, &brief).await?))
    })
    .await
}

/// What the sender is told of a brief. The reason is told only for a refusal, where a person wrote it
/// for them: a build's error may quote the project's code.
async fn status_json(call: &Call, brief: &Brief) -> Result<Json> {
    let now = Utc::now();
    let app = sc_app::load_application(
        &call.catalog,
        sc_app::AppId(brief.input.content.application),
    )
    .await?;
    let origin =
        app.and_then(|app| crate::router::app_origin(&call.state, &call.headers, &app.subdomain));
    let address = |path: &str| origin.as_ref().map(|origin| format!("{origin}{path}"));
    Ok(json!({
        "id": brief.external_id,
        "revision": brief.revision,
        "kind": brief.input.content.kind.as_str(),
        "status": brief.status.as_str(),
        "ended": brief.ended(now.date_naive()),
        "reason": (brief.status == BriefStatus::Refused).then_some(brief.reason.as_deref()).flatten(),
        "live_url": brief.live_path.as_deref().and_then(address),
        "preview_url": brief
            .shared_preview(now)
            .and_then(|token| address(&preview::link_path(token))),
        "preview_until": brief.shared_preview(now).and(brief.preview_until),
        "published_at": brief.published_at,
        "publish_at": brief.input.publish_at,
        "scheduled_for": brief.scheduled_for,
        "updated_at": brief.updated_at,
    }))
}

#[derive(serde::Deserialize)]
pub(crate) struct Range {
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    /// `params`: break the totals down by the link's `report_params` too (TODO MK1.3).
    by: Option<String>,
}

pub(crate) async fn results(
    State(state): State<AppState>,
    peer: Peer,
    Query(range): Query<Range>,
    headers: HeaderMap,
) -> Response {
    let needs = Some(LinkPermission::Results);
    let said = |day: Option<NaiveDate>| day.map(|d| d.to_string()).unwrap_or_default();
    let by = range
        .by
        .as_deref()
        .map(|by| format!(" by {by}"))
        .unwrap_or_default();
    let what = format!("GET results {}–{}{by}", said(range.from), said(range.to));
    called(state, peer, headers, needs, what, |call| async move {
        let (Some(from), Some(to)) = (range.from, range.to) else {
            return Err(Error::invalid(
                "ask for results with `from` and `to`, both dates",
            ));
        };
        let params = match range.by.as_deref() {
            None | Some("") => Vec::new(),
            Some("params") if call.link.settings.report_params.is_empty() => {
                return Err(Error::invalid(
                    "this link reports no URL parameters: an administrator of the property names \
                     them on the link",
                ));
            }
            Some("params") => call.link.settings.report_params.clone(),
            Some(other) => {
                return Err(Error::invalid(format!(
                    "results cannot be broken down by `{other}`: by `params`, or not at all"
                )));
            }
        };
        let wanted = sc_analytics::marketing::Wanted {
            from,
            to,
            min_group: usize::try_from(call.link.settings.min_group).unwrap_or(usize::MAX),
            kept_days: kept(&call.catalog, "@feldspar/visits", "retention_days")
                .await?
                .filter(|days| *days > 0)
                .unwrap_or(DEFAULT_KEPT_DAYS),
            tests_kept_days: kept(&call.catalog, "@feldspar/astro", "test_days")
                .await?
                .filter(|days| *days > 0),
            params: &params,
        };
        let body = sc_analytics::marketing::totals(&call.catalog, wanted, Utc::now()).await?;
        Ok((StatusCode::OK, body))
    })
    .await
}

/// A module's setting that is a number of days.
async fn kept(catalog: &Catalog, module: &str, setting: &str) -> Result<Option<u64>> {
    let Some(module) = sc_module::load_module_by_name(catalog, module).await? else {
        return Ok(None);
    };
    Ok(module.configuration.get(setting).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|text| text.trim().parse().ok()))
    }))
}
