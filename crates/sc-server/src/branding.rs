//! The admin UI's branding (Settings → System): the JSON every screen reads it
//! as, and `GET /_feldspar/branding/icon`, which serves the icon.
//!
//! The icon is a raw route rather than a typed endpoint because its answer is
//! the file, and it is **public** because the sign-in page shows it to somebody
//! not yet signed in. It names nothing an anonymous caller could not see on that
//! page. It is under `/_feldspar/` because raw routes answer on every host, and
//! an application's paths are its own.

use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use sc_catalog::Catalog;
use sc_error::Result;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::router::AppState;

/// Where the icon is served.
pub const BRAND_ICON_ROUTE: &str = "/_feldspar/branding/icon";

/// The policy an icon is served under. An SVG in an `<img>` runs nothing
/// whatever it contains; this is for one opened on its own, in a tab: it may
/// style itself and do nothing else.
const ICON_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// The branding as `authStatus` and the Branding card's calls answer it:
/// `{name, icon_url}`, each `null` for the default. The URL carries the icon's
/// version, so the browser may cache it for good.
pub(crate) async fn branding_json(catalog: &Catalog) -> Result<Json> {
    Ok(json_of(sc_config::branding(catalog).await?))
}

/// [`branding_json`] for `authStatus`, which every screen — the sign-in page
/// first — waits on: branding it cannot read is the default, not a page that
/// will not load.
pub(crate) async fn branding_json_or_default(catalog: &Catalog) -> Json {
    match sc_config::branding(catalog).await {
        Ok(branding) => json_of(branding),
        Err(e) => {
            crate::router::log_failure("could not read the admin UI's branding", &e);
            json_of(sc_config::Branding::default())
        }
    }
}

fn json_of(branding: sc_config::Branding) -> Json {
    json!({
        "name": branding.name,
        "icon_url": branding
            .icon_version
            .map(|version| format!("{BRAND_ICON_ROUTE}?v={version}")),
    })
}

#[derive(Deserialize)]
pub(crate) struct IconQuery {
    v: Option<String>,
}

/// `GET /_feldspar/branding/icon`: the uploaded icon, or `404` when there is
/// none. Asked for by its current version (`?v=`), it may be cached for good;
/// otherwise the browser asks again each time, since the icon may change.
pub(crate) async fn icon(
    State(state): State<AppState>,
    Query(query): Query<IconQuery>,
) -> Response {
    let Some(catalog) = state.apps.catalog() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let icon = match sc_config::brand_icon(catalog).await {
        Ok(Some(icon)) => icon,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => {
            crate::router::log_failure("could not read the admin UI's icon", &e);
            return StatusCode::NOT_FOUND.into_response();
        }
    };
    let cache = if query.v.as_deref() == Some(icon.version.as_str()) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut response = icon.bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(icon.mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(ICON_CSP),
    );
    if let Ok(etag) = HeaderValue::from_str(&format!("\"{}\"", icon.version)) {
        headers.insert(header::ETAG, etag);
    }
    response
}
