//! **The inbox** (TODO-web-analytics WA10.3): the briefs that were sent, and their status.
//!
//! A brief is named by its link and the id its sender chose. Sending one again updates it. A change
//! to what the page should be ([`BriefContent`]) is a new **revision**, which goes back to
//! [`Received`](BriefStatus::Received) and is built again. A change to the dates, the ads or the page
//! visitors are sent to afterwards is not.
//!
//! Every later step names the revision it is of ([`advance`]), so a build of an old revision that
//! ends late changes nothing.

use base64::Engine as _;
use chrono::{DateTime, NaiveDate, Utc};
use sc_catalog::{Catalog, DataField};
use sc_db::Row;
use sc_error::{Error, Result};
use sc_query::{
    Assignment, Delete, Expr, Insert, OrderBy, Projection, Select, Source, Statement, Update, Value,
};
use sc_types::{BasicType, TypeRef};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{Columns, links::Link, or_null, rows};

/// The table of briefs.
pub const BRIEFS_TABLE: &str = "_fd_marketing_briefs";

/// The most bytes a brief's images may have together.
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

const MAX_IMAGES: usize = 12;
const MAX_TEXT: usize = 20_000;
const MAX_LINE: usize = 200;
const MAX_ADS: usize = 500;

/// The most briefs one link may have here.
const MAX_BRIEFS: usize = 2_000;

/// Where a brief is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BriefStatus {
    Received,
    Building,
    Ready,
    Published,
    Refused,
    Retired,
}

impl BriefStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            BriefStatus::Received => "received",
            BriefStatus::Building => "building",
            BriefStatus::Ready => "ready",
            BriefStatus::Published => "published",
            BriefStatus::Refused => "refused",
            BriefStatus::Retired => "retired",
        }
    }

    fn parse(name: &str) -> Option<BriefStatus> {
        use BriefStatus::*;
        [Received, Building, Ready, Published, Refused, Retired]
            .into_iter()
            .find(|s| s.as_str() == name)
    }
}

/// An image of a brief.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefImage {
    /// A plain file name: `hero.png`.
    pub name: String,
    pub bytes: Vec<u8>,
}

/// What the page should be. A change to any of it is a new revision.
#[derive(Debug, Clone, PartialEq)]
pub struct BriefContent {
    pub application: Uuid,
    pub title: String,
    pub text: String,
    /// The wanted path: `/landing/spring`.
    pub path: String,
    /// What a visitor should do: `sign_up`.
    pub goal: String,
    pub images: Vec<BriefImage>,
}

/// A brief as it was sent.
#[derive(Debug, Clone, PartialEq)]
pub struct BriefInput {
    pub content: BriefContent,
    /// The ads it is for.
    pub ads: Vec<String>,
    pub starts_on: Option<NaiveDate>,
    /// The last day of it.
    pub ends_on: Option<NaiveDate>,
    /// The path its visitors are sent to afterwards.
    pub after_end: Option<String>,
}

/// A stored brief.
#[derive(Debug, Clone, PartialEq)]
pub struct Brief {
    pub id: Uuid,
    pub link: Uuid,
    /// The id its sender chose.
    pub external_id: String,
    pub input: BriefInput,
    pub revision: i64,
    pub status: BriefStatus,
    /// Why it was refused, or what the last build or publishing failed on.
    pub reason: Option<String>,
    /// What the agent said about the draft.
    pub notes: Option<String>,
    /// The revision there is a draft of.
    pub draft_revision: Option<i64>,
    /// The path of the published page. It stays while a later revision is built.
    pub live_path: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    /// Who approved it. `None` when it was published without approval.
    pub published_by: Option<Uuid>,
    /// The token of the shared preview link, if there is one.
    pub preview_token: Option<String>,
    /// When the shared preview link ends.
    pub preview_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Brief {
    /// Whether the last day has passed on `today`.
    pub fn ended(&self, today: NaiveDate) -> bool {
        self.input.ends_on.is_some_and(|last| today > last)
    }

    /// The shared preview's token, while its link lasts.
    pub fn shared_preview(&self, now: DateTime<Utc>) -> Option<&str> {
        self.preview_until
            .filter(|until| *until > now)
            .and(self.preview_token.as_deref())
    }

    /// Whether there is a draft of it as it is now.
    pub fn has_draft(&self) -> bool {
        self.draft_revision == Some(self.revision)
    }

    /// Where its images are in the project.
    pub fn images_dir(&self) -> String {
        format!("public/brief/{}", self.short_id())
    }

    /// The name of its draft's directory: 12 hexadecimal digits.
    pub fn short_id(&self) -> String {
        self.id.simple().to_string().chars().take(12).collect()
    }
}

fn fields() -> Vec<DataField> {
    let text = || TypeRef::Basic(BasicType::Text);
    let json = || TypeRef::Basic(BasicType::Json);
    let uuid = || TypeRef::Basic(BasicType::Uuid);
    let time = || TypeRef::Basic(BasicType::Timestamp);
    let int = || TypeRef::Basic(BasicType::Int);
    vec![
        DataField::plain("id", uuid()).required().primary_key(),
        // `<link>/<external id>`: what makes a repeat the same brief.
        DataField::plain("key", text()).required().unique(),
        DataField::plain("link", uuid()).required(),
        DataField::plain("external_id", text()).required(),
        DataField::plain("application", uuid()).required(),
        DataField::plain("title", text()).required(),
        DataField::plain("text", text()).required(),
        DataField::plain("path", text()).required(),
        DataField::plain("goal", text()).required(),
        DataField::plain("images", json()).required(),
        DataField::plain("ads", json()).required(),
        DataField::plain("starts_on", text()),
        DataField::plain("ends_on", text()),
        DataField::plain("after_end", text()),
        DataField::plain("revision", int()).required(),
        DataField::plain("status", text()).required(),
        DataField::plain("reason", text()),
        DataField::plain("notes", text()),
        DataField::plain("draft_revision", int()),
        DataField::plain("live_path", text()),
        DataField::plain("published_at", time()),
        DataField::plain("published_by", uuid()),
        DataField::plain("preview_token", text()),
        DataField::plain("preview_until", time()),
        DataField::plain("created_at", time()).required(),
        DataField::plain("updated_at", time()).required(),
    ]
}

pub(super) async fn bootstrap(catalog: &Catalog) -> Result<()> {
    catalog.bootstrap_table(BRIEFS_TABLE, &fields()).await?;
    Ok(())
}

// --- reading what was sent -----------------------------------------------------

/// Whether an id may be a sender's: it is part of an address.
fn checked_external_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 100
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    if !ok {
        return Err(Error::invalid(
            "a brief's id is 1 to 100 letters, digits, `-`, `_`, `.` or `:`",
        ));
    }
    Ok(())
}

/// A path of a page of the same application: never another host's.
fn checked_path(what: &str, path: &str) -> Result<String> {
    let path = path.trim();
    let ok = path.starts_with('/')
        && path.len() <= MAX_LINE
        && !path.contains("//")
        && !path
            .split('/')
            .any(|part| part == ".." || part == "." || part.starts_with("_feldspar"))
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '~'));
    if !ok {
        return Err(Error::invalid(format!(
            "`{what}` is a path of the application, such as `/landing/spring`"
        )));
    }
    // `/a/` and `/a` are one page.
    Ok(match path.trim_end_matches('/') {
        "" => "/".to_owned(),
        path => path.to_owned(),
    })
}

fn line(body: &Json, key: &str, required: bool, max: usize) -> Result<String> {
    let text = match body.get(key) {
        None | Some(Json::Null) => "",
        Some(Json::String(text)) => text.trim(),
        Some(_) => return Err(Error::invalid(format!("`{key}` is text"))),
    };
    if required && text.is_empty() {
        return Err(Error::invalid(format!("a brief needs `{key}`")));
    }
    if text.chars().count() > max {
        return Err(Error::invalid(format!(
            "`{key}` is longer than {max} characters"
        )));
    }
    Ok(text.to_owned())
}

fn date(body: &Json, key: &str) -> Result<Option<NaiveDate>> {
    let text = line(body, key, false, 10)?;
    if text.is_empty() {
        return Ok(None);
    }
    parse_date(&text)
        .map(Some)
        .ok_or_else(|| Error::invalid(format!("`{key}` is a date, such as 2027-01-31")))
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// The ending a picture of these bytes has. An SVG is not a picture here: it can run scripts.
fn image_kind(bytes: &[u8]) -> Option<&'static [&'static str]> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(&["png"])
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(&["jpg", "jpeg"])
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(&["gif"])
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(&["webp"])
    } else {
        None
    }
}

fn images(body: &Json) -> Result<Vec<BriefImage>> {
    let list = match body.get("images") {
        None | Some(Json::Null) => return Ok(Vec::new()),
        Some(Json::Array(list)) => list,
        Some(_) => return Err(Error::invalid("`images` is a list")),
    };
    if list.len() > MAX_IMAGES {
        return Err(Error::invalid(format!(
            "a brief has at most {MAX_IMAGES} images"
        )));
    }
    let mut out: Vec<BriefImage> = Vec::new();
    let mut total = 0;
    for image in list {
        let name = line(image, "name", true, 80)?.to_ascii_lowercase();
        let (stem, ending) = name.rsplit_once('.').unwrap_or_default();
        let plain = !stem.is_empty()
            && stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        if !plain {
            return Err(Error::invalid(format!(
                "`{name}` is not an image's name: letters, digits, `-` and `_`, then its ending"
            )));
        }
        let bytes = image
            .get("data")
            .and_then(Json::as_str)
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok())
            .ok_or_else(|| Error::invalid(format!("the image `{name}` needs `data` in base64")))?;
        if !image_kind(&bytes).is_some_and(|endings| endings.contains(&ending)) {
            return Err(Error::invalid(format!(
                "`{name}` is not a PNG, JPEG, GIF or WebP image, or its name's ending is another's"
            )));
        }
        total += bytes.len();
        if total > MAX_IMAGE_BYTES {
            return Err(Error::invalid(format!(
                "a brief's images have at most {} MB together",
                MAX_IMAGE_BYTES / 1_048_576
            )));
        }
        if out.iter().any(|i| i.name == name) {
            return Err(Error::invalid(format!("two images are named `{name}`")));
        }
        out.push(BriefImage { name, bytes });
    }
    Ok(out)
}

/// Read a brief as it was sent by `link`, which must be allowed to send for its application.
pub fn input_from_json(body: &Json, link: &Link) -> Result<BriefInput> {
    if !body.is_object() {
        return Err(Error::invalid("a brief is a JSON object"));
    }
    let application = line(body, "application", true, 40)?;
    let application = Uuid::parse_str(&application)
        .ok()
        .filter(|id| link.settings.applications.contains(id))
        .ok_or_else(|| {
            Error::invalid("this link may not send briefs for that application: ask for its status")
        })?;
    let ads: Vec<String> = match body.get("ads") {
        None | Some(Json::Null) => Vec::new(),
        Some(Json::Array(list)) if list.len() <= MAX_ADS => list
            .iter()
            .map(|id| match id {
                Json::String(id) if !id.trim().is_empty() && id.len() <= MAX_LINE => {
                    Ok(id.trim().to_owned())
                }
                // A number may have been rounded on the way.
                _ => Err(Error::invalid("`ads` is a list of ad ids, each as text")),
            })
            .collect::<Result<_>>()?,
        Some(_) => {
            return Err(Error::invalid(format!(
                "`ads` is a list of at most {MAX_ADS} ad ids"
            )));
        }
    };
    let (starts_on, ends_on) = (date(body, "starts_on")?, date(body, "ends_on")?);
    if let (Some(first), Some(last)) = (starts_on, ends_on)
        && last < first
    {
        return Err(Error::invalid("`ends_on` is before `starts_on`"));
    }
    let path = checked_path("path", &line(body, "path", true, MAX_LINE)?)?;
    let after_end = match line(body, "after_end", false, MAX_LINE)?.as_str() {
        "" => None,
        to => Some(checked_path("after_end", to)?),
    };
    if after_end.as_ref() == Some(&path) {
        return Err(Error::invalid(
            "`after_end` is the page itself, so its visitors would be sent round in a circle",
        ));
    }
    Ok(BriefInput {
        content: BriefContent {
            application,
            title: line(body, "title", true, MAX_LINE)?,
            text: line(body, "text", true, MAX_TEXT)?,
            path,
            goal: line(body, "goal", false, MAX_LINE)?,
            images: images(body)?,
        },
        ads,
        starts_on,
        ends_on,
        after_end,
    })
}

// --- rows ----------------------------------------------------------------------

fn key(link: Uuid, external_id: &str) -> String {
    format!("{link}/{external_id}")
}

fn images_json(images: &[BriefImage]) -> Json {
    images
        .iter()
        .map(|i| {
            json!({
                "name": i.name,
                "data": base64::engine::general_purpose::STANDARD.encode(&i.bytes),
            })
        })
        .collect()
}

fn input_columns(input: &BriefInput) -> Vec<(&'static str, Value)> {
    let content = &input.content;
    let day = |d: Option<NaiveDate>| or_null(d.map(|d| d.to_string()), Value::Text);
    vec![
        ("application", Value::Uuid(content.application)),
        ("title", Value::Text(content.title.clone())),
        ("text", Value::Text(content.text.clone())),
        ("path", Value::Text(content.path.clone())),
        ("goal", Value::Text(content.goal.clone())),
        ("images", Value::Json(images_json(&content.images))),
        ("ads", Value::Json(json!(input.ads))),
        ("starts_on", day(input.starts_on)),
        ("ends_on", day(input.ends_on)),
        ("after_end", or_null(input.after_end.clone(), Value::Text)),
    ]
}

fn assignments(columns: Vec<(&'static str, Value)>) -> Vec<Assignment> {
    columns
        .into_iter()
        .map(|(name, value)| Assignment::new(name.to_owned(), Expr::Lit(value)))
        .collect()
}

/// `UPDATE … WHERE filter`: whether a row was changed.
async fn update(
    catalog: &Catalog,
    columns: Vec<(&'static str, Value)>,
    filter: Expr,
) -> Result<bool> {
    let mut set = assignments(columns);
    set.push(Assignment::new(
        "updated_at".to_owned(),
        Expr::Lit(Value::Timestamp(Utc::now())),
    ));
    let update = Update {
        returning: vec![Projection::expr(Expr::col("id"))],
        ..Update::new(BRIEFS_TABLE, set).filter(filter)
    };
    Ok(!rows(catalog, Statement::from(update)).await?.is_empty())
}

fn is_revision(id: Uuid, revision: i64) -> Expr {
    Expr::col("id")
        .eq(Expr::lit(id))
        .and(Expr::col("revision").eq(Expr::lit(Value::Int(revision))))
}

/// What storing a brief did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    /// There was none of this id.
    New,
    /// Its content changed: a new revision.
    Revised,
    /// Only its dates, ads or later page changed, or nothing did.
    Same,
}

/// Store a brief that `link` sent under `external_id`.
pub async fn store_brief(
    catalog: &Catalog,
    link: Uuid,
    external_id: &str,
    input: BriefInput,
) -> Result<(Brief, Stored)> {
    checked_external_id(external_id)?;
    let Some(before) = find_brief(catalog, link, external_id).await? else {
        let count = rows(
            catalog,
            Statement::from(
                Select::from(Source::table(BRIEFS_TABLE))
                    .columns(vec![Projection::expr(Expr::col("id"))])
                    .filter(Expr::col("link").eq(Expr::lit(link))),
            ),
        )
        .await?
        .len();
        if count >= MAX_BRIEFS {
            return Err(Error::invalid(format!(
                "this link has {MAX_BRIEFS} briefs here, the most there may be"
            )));
        }
        let now = Utc::now();
        let mut columns = vec![
            ("id", Value::Uuid(Uuid::new_v4())),
            ("key", Value::Text(key(link, external_id))),
            ("link", Value::Uuid(link)),
            ("external_id", Value::Text(external_id.to_owned())),
            ("revision", Value::Int(1)),
            ("status", Value::Text(BriefStatus::Received.as_str().into())),
            ("created_at", Value::Timestamp(now)),
            ("updated_at", Value::Timestamp(now)),
        ];
        columns.extend(input_columns(&input));
        let (names, values): (Vec<_>, Vec<_>) = columns
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Expr::Lit(value)))
            .unzip();
        rows(
            catalog,
            Statement::from(Insert::row(BRIEFS_TABLE, names, values)),
        )
        .await?;
        return Ok((expect(catalog, link, external_id).await?, Stored::New));
    };
    let revised = before.input.content != input.content;
    let mut columns = input_columns(&input);
    if revised {
        columns.extend([
            ("revision", Value::Int(before.revision + 1)),
            ("status", Value::Text(BriefStatus::Received.as_str().into())),
            ("reason", Value::Null),
            ("preview_token", Value::Null),
            ("preview_until", Value::Null),
        ]);
    }
    if !update(catalog, columns, is_revision(before.id, before.revision)).await? {
        return Err(Error::invalid(
            "the brief was being changed at the same time: send it again",
        ));
    }
    let stored = if revised {
        Stored::Revised
    } else {
        Stored::Same
    };
    Ok((expect(catalog, link, external_id).await?, stored))
}

async fn expect(catalog: &Catalog, link: Uuid, external_id: &str) -> Result<Brief> {
    find_brief(catalog, link, external_id)
        .await?
        .ok_or_else(|| Error::invalid("the brief is gone"))
}

/// The brief `link` sent under `external_id`.
pub async fn find_brief(catalog: &Catalog, link: Uuid, external_id: &str) -> Result<Option<Brief>> {
    one(
        catalog,
        Expr::col("key").eq(Expr::lit(key(link, external_id))),
    )
    .await
}

/// The brief `id`.
pub async fn load_brief(catalog: &Catalog, id: Uuid) -> Result<Option<Brief>> {
    one(catalog, Expr::col("id").eq(Expr::lit(id))).await
}

async fn one(catalog: &Catalog, filter: Expr) -> Result<Option<Brief>> {
    let select = Select::from(Source::table(BRIEFS_TABLE))
        .filter(filter)
        .limit(1);
    rows(catalog, Statement::from(select))
        .await?
        .first()
        .map(from_row)
        .transpose()
}

/// Every brief, or one link's, newest first, **without its images**.
pub async fn list_briefs(catalog: &Catalog, link: Option<Uuid>) -> Result<Vec<Brief>> {
    let columns = fields()
        .iter()
        .map(|f| f.base.name.clone())
        .filter(|name| name != "images")
        .map(|name| Projection::expr(Expr::col(name)))
        .collect();
    let mut select = Select::from(Source::table(BRIEFS_TABLE)).columns(columns);
    if let Some(link) = link {
        select = select.filter(Expr::col("link").eq(Expr::lit(link)));
    }
    select.order = vec![OrderBy::desc(Expr::col("created_at"))];
    rows(catalog, Statement::from(select))
        .await?
        .iter()
        .map(from_row)
        .collect()
}

/// What a step changes besides the status.
#[derive(Debug, Clone, Default)]
pub struct Step {
    pub reason: Option<String>,
    pub notes: Option<String>,
    /// There is a draft of this revision now.
    pub drafted: bool,
}

/// Move revision `brief.revision` from one of `from` to `to`. `false` when it is not there any more:
/// somebody else moved it, or the sender changed it.
pub async fn advance(
    catalog: &Catalog,
    brief: &Brief,
    from: &[BriefStatus],
    to: BriefStatus,
    step: Step,
) -> Result<bool> {
    let mut columns = vec![
        ("status", Value::Text(to.as_str().into())),
        ("reason", or_null(step.reason, Value::Text)),
    ];
    if let Some(notes) = step.notes {
        columns.push(("notes", Value::Text(notes)));
    }
    if step.drafted {
        columns.push(("draft_revision", Value::Int(brief.revision)));
    }
    if matches!(
        to,
        BriefStatus::Building | BriefStatus::Refused | BriefStatus::Retired
    ) {
        // A shared link was to the draft there was.
        columns.extend([
            ("preview_token", Value::Null),
            ("preview_until", Value::Null),
        ]);
    }
    let Some(in_from) = from
        .iter()
        .map(|s| Expr::col("status").eq(Expr::lit(s.as_str())))
        .reduce(Expr::or)
    else {
        return Ok(false);
    };
    update(
        catalog,
        columns,
        is_revision(brief.id, brief.revision).and(in_from),
    )
    .await
}

/// Record that `brief`'s page is live at its path, approved by `by`. The files are live by now, so
/// this is kept even when the sender has changed the brief meanwhile.
pub async fn record_live(catalog: &Catalog, brief: &Brief, by: Option<Uuid>) -> Result<()> {
    let columns = vec![
        ("live_path", Value::Text(brief.input.content.path.clone())),
        ("published_at", Value::Timestamp(Utc::now())),
        ("published_by", or_null(by, Value::Uuid)),
    ];
    update(catalog, columns, Expr::col("id").eq(Expr::lit(brief.id))).await?;
    Ok(())
}

/// Builds that a restart cut off go back to received: how many. Run once, as the server starts.
pub async fn reset_building(catalog: &Catalog) -> Result<usize> {
    let mut reset = 0;
    for brief in list_briefs(catalog, None).await? {
        if brief.status == BriefStatus::Building {
            let step = Step {
                reason: Some("The server was restarted while the page was built.".to_owned()),
                ..Step::default()
            };
            let from = [BriefStatus::Building];
            if advance(catalog, &brief, &from, BriefStatus::Received, step).await? {
                reset += 1;
            }
        }
    }
    Ok(reset)
}

/// What a shared preview's token starts with.
pub const PREVIEW_TOKEN_PREFIX: &str = "fspv_";

/// Share the draft's preview until `until`: the token of the link. A new one ends the last.
///
/// The token is stored as it is, because the sender is told it again with the brief's status. It
/// lasts a few days and opens one draft.
pub async fn share_preview(
    catalog: &Catalog,
    brief: &Brief,
    until: DateTime<Utc>,
) -> Result<String> {
    let secret = sc_auth::new_bearer_secret(PREVIEW_TOKEN_PREFIX);
    let columns = vec![
        ("preview_token", Value::Text(secret.clone())),
        ("preview_until", Value::Timestamp(until)),
    ];
    if !update(catalog, columns, is_revision(brief.id, brief.revision)).await? {
        return Err(Error::invalid(
            "the brief was changed: reload and try again",
        ));
    }
    Ok(secret)
}

/// The brief a presented preview token is of, while its link lasts.
pub async fn brief_of_preview(catalog: &Catalog, presented: &str) -> Result<Option<Brief>> {
    if !presented.starts_with(PREVIEW_TOKEN_PREFIX) {
        return Ok(None);
    }
    let found = one(catalog, Expr::col("preview_token").eq(Expr::lit(presented))).await?;
    Ok(found.filter(|b| b.shared_preview(Utc::now()).is_some()))
}

/// Delete a brief's row. Whether there was one.
pub async fn delete_brief(catalog: &Catalog, id: Uuid) -> Result<bool> {
    let delete = Delete {
        returning: vec![Projection::expr(Expr::col("id"))],
        ..Delete::from(BRIEFS_TABLE).filter(Expr::col("id").eq(Expr::lit(id)))
    };
    Ok(!rows(catalog, Statement::from(delete)).await?.is_empty())
}

/// The pages whose briefs have ended, and where their visitors go: `(application, path) → path`.
///
/// A page two briefs are for is left alone until both have ended. A chain is followed to its end,
/// and one that goes round in a circle is left out.
pub fn ended_pages(
    briefs: &[Brief],
    today: NaiveDate,
) -> std::collections::HashMap<(Uuid, String), String> {
    let mut next = std::collections::HashMap::new();
    let mut running = std::collections::HashSet::new();
    // Newest first, so the newest brief of a page says where its visitors go.
    for brief in briefs {
        let Some(path) = &brief.live_path else {
            continue;
        };
        let page = (brief.input.content.application, path.clone());
        if brief.status != BriefStatus::Retired && !brief.ended(today) {
            running.insert(page);
        } else if let Some(to) = &brief.input.after_end {
            next.entry(page).or_insert_with(|| to.clone());
        }
    }
    next.retain(|page, _| !running.contains(page));
    let mut out = std::collections::HashMap::new();
    for (page, first) in &next {
        let mut to = first;
        // More steps than there are pages is a circle.
        for _ in 0..=next.len() {
            match next.get(&(page.0, to.clone())) {
                Some(further) => to = further,
                None => {
                    out.insert(page.clone(), to.clone());
                    break;
                }
            }
        }
    }
    out
}

fn from_row(row: &Row) -> Result<Brief> {
    let c = Columns {
        table: BRIEFS_TABLE,
        row,
    };
    let day = |column: &str| -> Result<Option<NaiveDate>> {
        c.text_or_none(column)?
            .map(|text| parse_date(&text).ok_or_else(|| c.bad(column)))
            .transpose()
    };
    let images = match c.json("images")? {
        Json::Null => Vec::new(),
        Json::Array(list) => list
            .iter()
            .map(|image| {
                let text = |key: &str| image.get(key).and_then(Json::as_str);
                Some(BriefImage {
                    name: text("name")?.to_owned(),
                    bytes: base64::engine::general_purpose::STANDARD
                        .decode(text("data")?)
                        .ok()?,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(|| c.bad("images"))?,
        _ => return Err(c.bad("images")),
    };
    Ok(Brief {
        id: c.uuid("id")?,
        link: c.uuid("link")?,
        external_id: c.text("external_id")?,
        input: BriefInput {
            content: BriefContent {
                application: c.uuid("application")?,
                title: c.text("title")?,
                text: c.text("text")?,
                path: c.text("path")?,
                goal: c.text("goal")?,
                images,
            },
            ads: serde_json::from_value(c.json("ads")?).map_err(|_| c.bad("ads"))?,
            starts_on: day("starts_on")?,
            ends_on: day("ends_on")?,
            after_end: c.text_or_none("after_end")?,
        },
        revision: c.int("revision")?,
        status: BriefStatus::parse(&c.text("status")?).ok_or_else(|| c.bad("status"))?,
        reason: c.text_or_none("reason")?,
        notes: c.text_or_none("notes")?,
        draft_revision: match row.get("draft_revision") {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        },
        live_path: c.text_or_none("live_path")?,
        published_at: c.time("published_at")?,
        published_by: c.uuid_or_none("published_by")?,
        preview_token: c.text_or_none("preview_token")?,
        preview_until: c.time("preview_until")?,
        created_at: c.time("created_at")?.ok_or_else(|| c.bad("created_at"))?,
        updated_at: c.time("updated_at")?.ok_or_else(|| c.bad("updated_at"))?,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn link(application: Uuid) -> Link {
        Link {
            id: Uuid::new_v4(),
            settings: super::super::links::LinkSettings {
                name: "Head office".into(),
                permissions: vec![super::super::links::LinkPermission::Briefs],
                applications: vec![application],
                auto_build: false,
                publish_dir: None,
                min_group: 10,
            },
            created_by: Uuid::new_v4(),
            created_at: Utc::now(),
            expires_at: Utc::now(),
            last_used_at: None,
            revoked_at: None,
        }
    }

    #[test]
    fn a_brief_is_checked_as_it_arrives() {
        let app = Uuid::new_v4();
        let link = link(app);
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nrest");
        let good = json!({
            "application": app, "title": "Spring", "text": "A page.", "path": "/landing/spring/",
            "ads": ["123"], "starts_on": "2027-03-01", "ends_on": "2027-03-31",
            "after_end": "/", "images": [{"name": "Hero.png", "data": png}],
        });
        let input = input_from_json(&good, &link).unwrap();
        assert_eq!(input.content.path, "/landing/spring");
        assert_eq!(input.content.images[0].name, "hero.png");
        for (key, value) in [
            ("application", json!(Uuid::new_v4())),
            ("title", json!("")),
            ("path", json!("//evil.example/x")),
            ("path", json!("/../x")),
            ("path", json!("/_feldspar/x")),
            ("after_end", json!("https://evil.example")),
            ("after_end", json!("/\\evil.example")),
            ("after_end", json!("/landing/spring")),
            ("ends_on", json!("2027-02-01")),
            ("ads", json!([123])),
            ("images", json!([{"name": "../x.png", "data": png}])),
            ("images", json!([{"name": "x.svg", "data": png}])),
            ("images", json!([{"name": "x.png", "data": "PHN2Zz4="}])),
        ] {
            let mut body = good.clone();
            body[key] = value.clone();
            assert!(input_from_json(&body, &link).is_err(), "{key}: {value}");
        }
    }

    fn brief(app: Uuid, path: &str, ends_on: &str, after_end: &str) -> Brief {
        let now = Utc::now();
        Brief {
            id: Uuid::new_v4(),
            link: Uuid::new_v4(),
            external_id: "1".into(),
            input: BriefInput {
                content: BriefContent {
                    application: app,
                    title: "t".into(),
                    text: "t".into(),
                    path: path.into(),
                    goal: String::new(),
                    images: vec![],
                },
                ads: vec![],
                starts_on: None,
                ends_on: parse_date(ends_on),
                after_end: Some(after_end.into()),
            },
            revision: 1,
            status: BriefStatus::Published,
            reason: None,
            notes: None,
            draft_revision: Some(1),
            live_path: Some(path.into()),
            published_at: Some(now),
            published_by: None,
            preview_token: None,
            preview_until: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn ended_pages_send_their_visitors_on() {
        let app = Uuid::new_v4();
        let today = parse_date("2027-04-01").unwrap();
        let to = |briefs: &[Brief], path: &str| {
            ended_pages(briefs, today)
                .get(&(app, path.to_owned()))
                .cloned()
        };
        // The last day is a day of it.
        assert_eq!(to(&[brief(app, "/a", "2027-04-01", "/z")], "/a"), None);
        assert_eq!(
            to(&[brief(app, "/a", "2027-03-31", "/z")], "/a").as_deref(),
            Some("/z")
        );
        let mut retired = brief(app, "/a", "", "/z");
        retired.status = BriefStatus::Retired;
        assert_eq!(to(&[retired], "/a").as_deref(), Some("/z"));
        // Another brief for the page still runs.
        let both = [
            brief(app, "/a", "2027-03-31", "/z"),
            brief(app, "/a", "2027-05-01", "/y"),
        ];
        assert_eq!(to(&both, "/a"), None);
        // A chain is followed, a circle left out.
        let chain = [
            brief(app, "/a", "2027-03-31", "/b"),
            brief(app, "/b", "2027-03-31", "/c"),
        ];
        assert_eq!(to(&chain, "/a").as_deref(), Some("/c"));
        let circle = [
            brief(app, "/a", "2027-03-31", "/b"),
            brief(app, "/b", "2027-03-31", "/a"),
        ];
        assert_eq!(to(&circle, "/a"), None);
    }
}
