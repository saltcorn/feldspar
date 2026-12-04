//! **Marketing links** (TODO-web-analytics WA10.1): who may call, and what for.
//!
//! The token is of its own kind ([`LINK_TOKEN_PREFIX`]), so nothing else accepts it. It is shown
//! once; only its hash is stored. A link has three permissions, each off unless it is ticked, and
//! always an end. Revoking one keeps its row, so its briefs and calls still say who sent them.

use chrono::{DateTime, Duration, Utc};
use sc_catalog::{Catalog, DataField};
use sc_db::Row;
use sc_error::{Error, Result};
use sc_query::{Assignment, Expr, Insert, Select, Source, Statement, Update, Value};
use sc_types::{BasicType, TypeRef};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{Columns, or_null, rows};

/// The table of links.
pub const LINKS_TABLE: &str = "_fd_marketing_links";

/// What every link token starts with.
pub const LINK_TOKEN_PREFIX: &str = "fsmk_";

/// The longest a link may be made for.
pub const MAX_DAYS: i64 = 730;

/// A group of fewer visitors than this is merged into "other", unless the link says more.
pub const DEFAULT_MIN_GROUP: i64 = 10;

/// The most URL parameters a link may report (TODO MK1.3).
pub const MAX_REPORT_PARAMS: usize = 5;

/// What this server's side of the link speaks (TODO MK1.1). It goes up only for a change an older
/// marketing module would read wrongly; anything new besides is a feature ([`features`]).
pub const API_VERSION: i64 = 1;

/// `last_used_at` is written at most this often.
const LAST_USED_SECONDS: i64 = 60;

/// What a link may be used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkPermission {
    /// Send briefs.
    Briefs,
    /// Read what became of them.
    Status,
    /// Read totals.
    Results,
}

impl LinkPermission {
    /// All three, as the admin UI lists them.
    pub const ALL: [LinkPermission; 3] = [
        LinkPermission::Briefs,
        LinkPermission::Status,
        LinkPermission::Results,
    ];

    /// The name it is stored and sent under.
    pub fn as_str(self) -> &'static str {
        match self {
            LinkPermission::Briefs => "briefs",
            LinkPermission::Status => "status",
            LinkPermission::Results => "results",
        }
    }

    fn parse(name: &str) -> Result<LinkPermission> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str() == name)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "`{name}` is not a permission of a marketing link: `briefs`, `status` or `results`"
                ))
            })
    }
}

/// What an admin chooses about a link.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkSettings {
    /// Who it is for: `Head office`.
    pub name: String,
    /// What it may be used for.
    pub permissions: Vec<LinkPermission>,
    /// The applications it may send briefs for.
    pub applications: Vec<Uuid>,
    /// Whether a brief's page is built as soon as it arrives. If not, a person starts it.
    pub auto_build: bool,
    /// The directory of the project whose pages are published without a person's approval
    /// (`src/pages/landing`). `None`: a person approves every page.
    pub publish_dir: Option<String>,
    /// The smallest group of visitors whose totals it is given.
    pub min_group: i64,
    /// The URL parameters Visits keeps that its totals may be broken down by (`assetgroup`), as
    /// `GET results?by=params` asks. None unless an admin names them: a parameter can carry anything.
    pub report_params: Vec<String>,
}

/// One link, without its token's hash.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub id: Uuid,
    pub settings: LinkSettings,
    /// The admin who made it.
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl Link {
    /// Whether it may be used for `permission`.
    pub fn may(&self, permission: LinkPermission) -> bool {
        self.settings.permissions.contains(&permission)
    }

    /// Whether its token works at `now`.
    pub fn is_live(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.expires_at > now
    }
}

fn fields() -> Vec<DataField> {
    let text = || TypeRef::Basic(BasicType::Text);
    let json = || TypeRef::Basic(BasicType::Json);
    let uuid = || TypeRef::Basic(BasicType::Uuid);
    let time = || TypeRef::Basic(BasicType::Timestamp);
    vec![
        DataField::plain("id", uuid()).required().primary_key(),
        DataField::plain("name", text()).required(),
        DataField::plain("token_hash", text()).required().unique(),
        DataField::plain("permissions", json()).required(),
        DataField::plain("applications", json()).required(),
        DataField::plain("auto_build", TypeRef::Basic(BasicType::Bool)).required(),
        DataField::plain("publish_dir", text()),
        DataField::plain("min_group", TypeRef::Basic(BasicType::Int)).required(),
        // TODO MK1.3: none when null.
        DataField::plain("report_params", json()),
        DataField::plain("created_by", uuid()).required(),
        DataField::plain("created_at", time()).required(),
        DataField::plain("expires_at", time()).required(),
        DataField::plain("last_used_at", time()),
        DataField::plain("revoked_at", time()),
    ]
}

pub(super) async fn bootstrap(catalog: &Catalog) -> Result<()> {
    catalog.bootstrap_table(LINKS_TABLE, &fields()).await?;
    Ok(())
}

/// Check what the admin chose, and tidy it.
fn checked(mut settings: LinkSettings) -> Result<LinkSettings> {
    settings.name = settings.name.trim().to_owned();
    if settings.name.is_empty() {
        return Err(Error::invalid("a marketing link needs a name"));
    }
    if settings.permissions.is_empty() {
        return Err(Error::invalid(
            "a marketing link needs at least one permission",
        ));
    }
    if settings.permissions.contains(&LinkPermission::Briefs) && settings.applications.is_empty() {
        return Err(Error::invalid(
            "a link that may send briefs needs at least one application to send them for",
        ));
    }
    if settings.min_group < 2 {
        return Err(Error::invalid(
            "the smallest group must be at least 2 visitors: a group of one is a person",
        ));
    }
    let mut params: Vec<String> = Vec::new();
    for name in &settings.report_params {
        let name = name.trim();
        // As Visits checks the names it keeps.
        let ok = !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !ok {
            return Err(Error::invalid(format!(
                "`{name}` is not a URL parameter's name: 1 to 64 letters, digits, `_`, `.` or `-`"
            )));
        }
        if !params.iter().any(|p| p == name) {
            params.push(name.to_owned());
        }
    }
    if params.len() > MAX_REPORT_PARAMS {
        return Err(Error::invalid(format!(
            "a link reports at most {MAX_REPORT_PARAMS} URL parameters"
        )));
    }
    settings.report_params = params;
    settings.publish_dir = match settings.publish_dir.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(dir) => Some(super::drafts::checked_publish_dir(dir)?),
    };
    Ok(settings)
}

fn settings_columns(settings: &LinkSettings) -> Vec<(&'static str, Value)> {
    let names: Vec<&str> = settings.permissions.iter().map(|p| p.as_str()).collect();
    vec![
        ("name", Value::Text(settings.name.clone())),
        ("permissions", Value::Json(json!(names))),
        ("applications", Value::Json(json!(settings.applications))),
        ("auto_build", Value::Bool(settings.auto_build)),
        (
            "publish_dir",
            or_null(settings.publish_dir.clone(), Value::Text),
        ),
        ("min_group", Value::Int(settings.min_group)),
        ("report_params", Value::Json(json!(settings.report_params))),
    ]
}

/// What a link may ask of this server beyond what the first version did, as `GET status` lists it
/// (TODO MK1.1). Each is listed only when the link has the permission it needs, so a marketing
/// module sends a new kind of brief, or asks for a new breakdown, only where it would be taken.
pub fn features(link: &Link) -> Vec<&'static str> {
    let mut out = Vec::new();
    if link.may(LinkPermission::Briefs) {
        out.extend(["brief:page", "brief:variant", "publish_at"]);
    }
    if link.may(LinkPermission::Results) {
        out.push("results:by_conversion");
        if !link.settings.report_params.is_empty() {
            out.push("results:params");
        }
    }
    out
}

/// Make a link that ends in `days`, answering it and its token: the one time the token is known
/// here.
pub async fn add_link(
    catalog: &Catalog,
    settings: LinkSettings,
    days: i64,
    created_by: Uuid,
) -> Result<(Link, String)> {
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(Error::invalid(format!(
            "a marketing link lasts from 1 to {MAX_DAYS} days"
        )));
    }
    let now = Utc::now();
    let link = Link {
        id: Uuid::new_v4(),
        settings: checked(settings)?,
        created_by,
        created_at: now,
        expires_at: now + Duration::days(days),
        last_used_at: None,
        revoked_at: None,
    };
    let secret = sc_auth::new_bearer_secret(LINK_TOKEN_PREFIX);
    let mut columns = vec![
        ("id", Value::Uuid(link.id)),
        (
            "token_hash",
            Value::Text(sc_auth::bearer_secret_hash(&secret)),
        ),
        ("created_by", Value::Uuid(created_by)),
        ("created_at", Value::Timestamp(link.created_at)),
        ("expires_at", Value::Timestamp(link.expires_at)),
    ];
    columns.extend(settings_columns(&link.settings));
    let (names, values): (Vec<_>, Vec<_>) = columns
        .into_iter()
        .map(|(name, value)| (name.to_owned(), Expr::Lit(value)))
        .unzip();
    rows(
        catalog,
        Statement::from(Insert::row(LINKS_TABLE, names, values)),
    )
    .await?;
    Ok((link, secret))
}

/// Change what a link may do. Its token and its end stay. `None` when there is no such link.
pub async fn update_link(
    catalog: &Catalog,
    id: Uuid,
    settings: LinkSettings,
) -> Result<Option<Link>> {
    let assignments = settings_columns(&checked(settings)?)
        .into_iter()
        .map(|(name, value)| Assignment::new(name.to_owned(), Expr::Lit(value)))
        .collect();
    let update = Update::new(LINKS_TABLE, assignments).filter(Expr::col("id").eq(Expr::lit(id)));
    rows(catalog, Statement::from(update)).await?;
    load_link(catalog, id).await
}

/// Revoke a link: its token stops working at once. Whether there was one.
pub async fn revoke_link(catalog: &Catalog, id: Uuid) -> Result<bool> {
    let Some(link) = load_link(catalog, id).await? else {
        return Ok(false);
    };
    if link.revoked_at.is_none() {
        let update = Update::new(
            LINKS_TABLE,
            vec![Assignment::new(
                "revoked_at".to_owned(),
                Expr::Lit(Value::Timestamp(Utc::now())),
            )],
        )
        .filter(Expr::col("id").eq(Expr::lit(id)));
        rows(catalog, Statement::from(update)).await?;
    }
    Ok(true)
}

/// Every link, newest first.
pub async fn list_links(catalog: &Catalog) -> Result<Vec<Link>> {
    let mut links: Vec<Link> = rows(
        catalog,
        Statement::from(Select::from(Source::table(LINKS_TABLE))),
    )
    .await?
    .iter()
    .map(link_from_row)
    .collect::<Result<_>>()?;
    links.sort_by_key(|l| std::cmp::Reverse(l.created_at));
    Ok(links)
}

/// The link `id`.
pub async fn load_link(catalog: &Catalog, id: Uuid) -> Result<Option<Link>> {
    let select = Select::from(Source::table(LINKS_TABLE))
        .filter(Expr::col("id").eq(Expr::lit(id)))
        .limit(1);
    rows(catalog, Statement::from(select))
        .await?
        .first()
        .map(link_from_row)
        .transpose()
}

/// The live link a presented token belongs to, or a refusal.
pub async fn authenticate_link(catalog: &Catalog, presented: &str) -> Result<Link> {
    if !presented.starts_with(LINK_TOKEN_PREFIX) {
        return Err(Error::auth(format!(
            "this is not a marketing link's token: one begins with `{LINK_TOKEN_PREFIX}`"
        )));
    }
    let select = Select::from(Source::table(LINKS_TABLE))
        .filter(Expr::col("token_hash").eq(Expr::lit(sc_auth::bearer_secret_hash(presented))))
        .limit(1);
    let link = rows(catalog, Statement::from(select))
        .await?
        .first()
        .map(link_from_row)
        .transpose()?
        .ok_or_else(|| Error::auth("this marketing link's token is not known here"))?;
    let now = Utc::now();
    if link.revoked_at.is_some() {
        return Err(Error::auth("this marketing link was revoked"));
    }
    if link.expires_at <= now {
        return Err(Error::auth("this marketing link has expired"));
    }
    if link
        .last_used_at
        .is_none_or(|at| now - at >= Duration::seconds(LAST_USED_SECONDS))
    {
        let update = Update::new(
            LINKS_TABLE,
            vec![Assignment::new(
                "last_used_at".to_owned(),
                Expr::Lit(Value::Timestamp(now)),
            )],
        )
        .filter(Expr::col("id").eq(Expr::lit(link.id)));
        rows(catalog, Statement::from(update)).await?;
    }
    Ok(link)
}

/// Read what the admin chose from the admin API's JSON.
pub fn settings_from_json(body: &Json) -> Result<LinkSettings> {
    let strings = |key: &str| -> Result<Vec<String>> {
        match body.get(key) {
            None | Some(Json::Null) => Ok(Vec::new()),
            Some(Json::Array(list)) => list
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| Error::invalid(format!("`{key}` is a list of text")))
                })
                .collect(),
            Some(_) => Err(Error::invalid(format!("`{key}` is a list"))),
        }
    };
    Ok(LinkSettings {
        name: body
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned(),
        permissions: strings("permissions")?
            .iter()
            .map(|p| LinkPermission::parse(p))
            .collect::<Result<_>>()?,
        applications: strings("applications")?
            .iter()
            .map(|id| {
                Uuid::parse_str(id)
                    .map_err(|_| Error::invalid(format!("`{id}` is not an application's id")))
            })
            .collect::<Result<_>>()?,
        auto_build: body
            .get("auto_build")
            .and_then(Json::as_bool)
            .unwrap_or(false),
        publish_dir: body
            .get("publish_dir")
            .and_then(Json::as_str)
            .map(str::to_owned),
        min_group: body
            .get("min_group")
            .and_then(Json::as_i64)
            .unwrap_or(DEFAULT_MIN_GROUP),
        report_params: strings("report_params")?,
    })
}

/// A link as the admin API answers it: never the token or its hash.
pub fn link_json(link: &Link) -> Json {
    let names: Vec<&str> = link
        .settings
        .permissions
        .iter()
        .map(|p| p.as_str())
        .collect();
    let state = if link.revoked_at.is_some() {
        "revoked"
    } else if link.is_live(Utc::now()) {
        "live"
    } else {
        "expired"
    };
    json!({
        "id": link.id,
        "name": link.settings.name,
        "permissions": names,
        "applications": link.settings.applications,
        "auto_build": link.settings.auto_build,
        "publish_dir": link.settings.publish_dir,
        "min_group": link.settings.min_group,
        "report_params": link.settings.report_params,
        "state": state,
        "created_at": link.created_at,
        "expires_at": link.expires_at,
        "last_used_at": link.last_used_at,
    })
}

fn link_from_row(row: &Row) -> Result<Link> {
    let c = Columns {
        table: LINKS_TABLE,
        row,
    };
    let strings = |column: &str| -> Result<Vec<String>> {
        serde_json::from_value(c.json(column)?).map_err(|_| c.bad(column))
    };
    Ok(Link {
        id: c.uuid("id")?,
        settings: LinkSettings {
            name: c.text("name")?,
            permissions: strings("permissions")?
                .iter()
                .map(|p| LinkPermission::parse(p))
                .collect::<Result<_>>()?,
            applications: strings("applications")?
                .iter()
                .map(|id| Uuid::parse_str(id).map_err(|_| c.bad("applications")))
                .collect::<Result<_>>()?,
            auto_build: c.flag("auto_build")?,
            publish_dir: c.text_or_none("publish_dir")?,
            min_group: c.int("min_group")?,
            report_params: match c.json("report_params")? {
                Json::Null => Vec::new(),
                list => serde_json::from_value(list).map_err(|_| c.bad("report_params"))?,
            },
        },
        created_by: c.uuid("created_by")?,
        created_at: c.time("created_at")?.ok_or_else(|| c.bad("created_at"))?,
        expires_at: c.time("expires_at")?.ok_or_else(|| c.bad("expires_at"))?,
        last_used_at: c.time("last_used_at")?,
        revoked_at: c.time("revoked_at")?,
    })
}
