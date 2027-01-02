//! **The inbox** (TODO-web-analytics WA10.3): the briefs that were sent, and their status.
//!
//! A brief is named by its link and the id its sender chose. Sending one again updates it. A change
//! to what the page should be ([`BriefContent`]) is a new **revision**, which goes back to
//! [`Received`](BriefStatus::Received) and is built again. A change to the dates, the ads or the page
//! visitors are sent to afterwards is not.
//!
//! Every later step names the revision it is of ([`advance`]), so a build of an old revision that
//! ends late changes nothing.
//!
//! A brief has a **kind** (TODO MK1.1): a [`Page`](BriefKind::Page) is a page of its own, and a
//! [`Variant`](BriefKind::Variant) adds options to one A/B test that is there already (MK1.4). A
//! kind this server does not know is refused, never built as a page.
//!
//! A ready draft may be **scheduled** (TODO MK1.5): it is published at a time a person chose, or at
//! the sender's `publish_at` when it publishes itself. Any other step, and a new revision, ends the
//! schedule.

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
const MAX_VARIANTS: usize = 8;
const MAX_NAME: usize = 64;

/// The most briefs one link may have here.
const MAX_BRIEFS: usize = 2_000;

/// Where a brief is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BriefStatus {
    Received,
    Building,
    Ready,
    /// Ready, and to be published at [`Brief::scheduled_for`].
    Scheduled,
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
            BriefStatus::Scheduled => "scheduled",
            BriefStatus::Published => "published",
            BriefStatus::Refused => "refused",
            BriefStatus::Retired => "retired",
        }
    }

    fn parse(name: &str) -> Option<BriefStatus> {
        use BriefStatus::*;
        [
            Received, Building, Ready, Scheduled, Published, Refused, Retired,
        ]
        .into_iter()
        .find(|s| s.as_str() == name)
    }
}

/// What a brief asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BriefKind {
    /// A page of its own. What a brief without a kind is.
    Page,
    /// New options of one A/B test (`<Optimise name>`) that is there already, and nothing else.
    Variant,
}

impl BriefKind {
    /// Every kind this server takes.
    pub const ALL: [BriefKind; 2] = [BriefKind::Page, BriefKind::Variant];

    pub fn as_str(self) -> &'static str {
        match self {
            BriefKind::Page => "page",
            BriefKind::Variant => "variant",
        }
    }

    fn parse(name: &str) -> Option<BriefKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == name)
    }
}

/// One option a variant brief adds to its test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefVariant {
    /// What the test records it as: `speed`.
    pub name: String,
    /// What it says or shows.
    pub text: String,
    /// The names of its images, among the brief's.
    pub images: Vec<String>,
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
    /// Every image of it, its variants' too.
    pub images: Vec<BriefImage>,
    pub kind: BriefKind,
    /// For a variant brief: the test's name, as `<Optimise name>` has it.
    pub experiment: Option<String>,
    /// For a variant brief: the options it adds.
    pub variants: Vec<BriefVariant>,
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
    /// When the sender would like it published. A page that publishes itself waits for it, and a
    /// person is offered it.
    pub publish_at: Option<DateTime<Utc>>,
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
    /// When a scheduled draft is published.
    pub scheduled_for: Option<DateTime<Utc>>,
    /// Who scheduled it. `None` when it publishes itself at the sender's `publish_at`.
    pub scheduled_by: Option<Uuid>,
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

    /// Whether it is a page of its own, and not variants of one.
    pub fn is_page(&self) -> bool {
        self.input.content.kind == BriefKind::Page
    }

    /// Whether it is scheduled, and its time has come by `now`.
    pub fn due(&self, now: DateTime<Utc>) -> bool {
        self.status == BriefStatus::Scheduled && self.scheduled_for.is_none_or(|at| at <= now)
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
        // TODO MK1: `page` when null.
        DataField::plain("kind", text()),
        DataField::plain("experiment", text()),
        DataField::plain("variants", json()),
        // TODO MK1.5.
        DataField::plain("publish_at", time()),
        DataField::plain("scheduled_for", time()),
        DataField::plain("scheduled_by", uuid()),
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

fn time(body: &Json, key: &str) -> Result<Option<DateTime<Utc>>> {
    let text = line(body, key, false, 40)?;
    if text.is_empty() {
        return Ok(None);
    }
    DateTime::parse_from_rfc3339(&text)
        .map(|t| Some(t.with_timezone(&Utc)))
        .map_err(|_| {
            Error::invalid(format!(
                "`{key}` is a time with its offset, such as 2027-01-31T09:00:00Z"
            ))
        })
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

/// A name a test records: `hero-headline`, `speed`.
fn checked_name(what: &str, name: &str) -> Result<String> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok {
        return Err(Error::invalid(format!(
            "`{what}` is 1 to {MAX_NAME} letters, digits, `-`, `_` or `.`"
        )));
    }
    Ok(name.to_owned())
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
    let kind = match line(body, "kind", false, 40)?.as_str() {
        "" => BriefKind::Page,
        name => BriefKind::parse(name).ok_or_else(|| {
            Error::invalid(format!(
                "this property does not take briefs of the kind `{name}`: ask for its status"
            ))
        })?,
    };
    let given = |key: &str| body.get(key).is_some_and(|v| !v.is_null());
    let mut images = images(body)?;
    let (title, text, experiment, variants) = match kind {
        BriefKind::Page => {
            if let Some(key) = ["experiment", "variants"].into_iter().find(|k| given(k)) {
                return Err(Error::invalid(format!(
                    "`{key}` is for a brief of the kind `variant`, not a page"
                )));
            }
            (
                line(body, "title", true, MAX_LINE)?,
                line(body, "text", true, MAX_TEXT)?,
                None,
                Vec::new(),
            )
        }
        BriefKind::Variant => {
            // The page is not the brief's, so where its visitors go is not either.
            if after_end.is_some() {
                return Err(Error::invalid(
                    "a variant brief adds to a page that is not its own, so it has no `after_end`",
                ));
            }
            let experiment =
                checked_name("experiment", &line(body, "experiment", true, MAX_NAME)?)?;
            let variants = variants(body, &mut images)?;
            let title = match line(body, "title", false, MAX_LINE)? {
                title if title.is_empty() => format!("New variants of `{experiment}`"),
                title => title,
            };
            (
                title,
                line(body, "text", false, MAX_TEXT)?,
                Some(experiment),
                variants,
            )
        }
    };
    Ok(BriefInput {
        content: BriefContent {
            application,
            title,
            text,
            path,
            goal: line(body, "goal", false, MAX_LINE)?,
            images,
            kind,
            experiment,
            variants,
        },
        ads,
        starts_on,
        ends_on,
        after_end,
        publish_at: time(body, "publish_at")?,
    })
}

/// A variant brief's options. Their images join the brief's, whose names they must not share.
fn variants(body: &Json, images: &mut Vec<BriefImage>) -> Result<Vec<BriefVariant>> {
    let list = match body.get("variants") {
        Some(Json::Array(list)) if !list.is_empty() && list.len() <= MAX_VARIANTS => list,
        _ => {
            return Err(Error::invalid(format!(
                "a variant brief needs `variants`: a list of 1 to {MAX_VARIANTS} options, each with \
                 a `name` and a `text`"
            )));
        }
    };
    let mut out: Vec<BriefVariant> = Vec::new();
    for variant in list {
        if !variant.is_object() {
            return Err(Error::invalid("each of `variants` is a JSON object"));
        }
        let name = checked_name("name", &line(variant, "name", true, MAX_NAME)?)?;
        if out.iter().any(|v| v.name == name) {
            return Err(Error::invalid(format!("two variants are named `{name}`")));
        }
        let own = self::images(variant)?;
        let mut names = Vec::new();
        for image in own {
            if images.iter().any(|i| i.name == image.name) {
                return Err(Error::invalid(format!(
                    "two images are named `{}`",
                    image.name
                )));
            }
            names.push(image.name.clone());
            images.push(image);
        }
        out.push(BriefVariant {
            name,
            text: line(variant, "text", true, MAX_TEXT)?,
            images: names,
        });
    }
    if images.len() > MAX_IMAGES {
        return Err(Error::invalid(format!(
            "a brief has at most {MAX_IMAGES} images, its variants' too"
        )));
    }
    if images.iter().map(|i| i.bytes.len()).sum::<usize>() > MAX_IMAGE_BYTES {
        return Err(Error::invalid(format!(
            "a brief's images have at most {} MB together, its variants' too",
            MAX_IMAGE_BYTES / 1_048_576
        )));
    }
    Ok(out)
}

fn variants_json(variants: &[BriefVariant]) -> Json {
    variants
        .iter()
        .map(|v| json!({ "name": v.name, "text": v.text, "images": v.images }))
        .collect()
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
        ("kind", Value::Text(content.kind.as_str().into())),
        (
            "experiment",
            or_null(content.experiment.clone(), Value::Text),
        ),
        (
            "variants",
            match content.kind {
                BriefKind::Page => Value::Null,
                BriefKind::Variant => Value::Json(variants_json(&content.variants)),
            },
        ),
        ("ads", Value::Json(json!(input.ads))),
        ("starts_on", day(input.starts_on)),
        ("ends_on", day(input.ends_on)),
        ("after_end", or_null(input.after_end.clone(), Value::Text)),
        ("publish_at", or_null(input.publish_at, Value::Timestamp)),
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
            ("scheduled_for", Value::Null),
            ("scheduled_by", Value::Null),
        ]);
    } else if before.status == BriefStatus::Scheduled
        && before.scheduled_by.is_none()
        && before.input.publish_at != input.publish_at
    {
        // It publishes itself when the sender asks. A person's time is theirs.
        let at = input.publish_at.unwrap_or_else(Utc::now);
        columns.push(("scheduled_for", Value::Timestamp(at)));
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
    /// For [`Scheduled`](BriefStatus::Scheduled): when, and by whom (`None`: by itself).
    pub schedule: Option<(DateTime<Utc>, Option<Uuid>)>,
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
    let (at, by) = match (to, step.schedule) {
        (BriefStatus::Scheduled, Some((at, by))) => {
            (Value::Timestamp(at), or_null(by, Value::Uuid))
        }
        (BriefStatus::Scheduled, None) => {
            return Err(Error::invalid("a brief is scheduled for a time"));
        }
        // Every other step ends a schedule.
        _ => (Value::Null, Value::Null),
    };
    columns.extend([("scheduled_for", at), ("scheduled_by", by)]);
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

/// The lease a node holds while it builds `brief`'s page (TODO-bus B3.4), so that another node
/// starting up does not take the build for one a restart cut off.
pub fn build_lease(brief: Uuid) -> String {
    format!("marketing-build:{brief}")
}

/// How long a build's lease lasts unrenewed; it is renewed every half of it while the build runs.
pub const BUILD_LEASE_TTL: std::time::Duration = std::time::Duration::from_secs(120);

/// Builds that a restart cut off go back to received: how many. Run once, as the server starts.
///
/// With several servers on one database, a build whose lease ([`build_lease`]) another node still
/// holds is that node's and is left building; one whose holder stopped renewing it was cut off.
pub async fn reset_building(catalog: &Catalog) -> Result<usize> {
    let mut reset = 0;
    let leases = catalog.leases();
    for brief in list_briefs(catalog, None).await? {
        if brief.status == BriefStatus::Building {
            if let Some(leases) = &leases
                && leases
                    .holder_of(&build_lease(brief.id))
                    .await?
                    .is_some_and(|held| held.live)
            {
                continue;
            }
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
        // A variant brief's page is another's.
        let Some(path) = brief.live_path.as_ref().filter(|_| brief.is_page()) else {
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
    let kind = match c.text_or_none("kind")? {
        None => BriefKind::Page,
        Some(name) => BriefKind::parse(&name).ok_or_else(|| c.bad("kind"))?,
    };
    let variants = match c.json("variants")? {
        Json::Null => Vec::new(),
        Json::Array(list) => list
            .iter()
            .map(|v| {
                Some(BriefVariant {
                    name: v.get("name")?.as_str()?.to_owned(),
                    text: v.get("text")?.as_str()?.to_owned(),
                    images: serde_json::from_value(v.get("images")?.clone()).ok()?,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(|| c.bad("variants"))?,
        _ => return Err(c.bad("variants")),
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
                kind,
                experiment: c.text_or_none("experiment")?,
                variants,
            },
            ads: serde_json::from_value(c.json("ads")?).map_err(|_| c.bad("ads"))?,
            starts_on: day("starts_on")?,
            ends_on: day("ends_on")?,
            after_end: c.text_or_none("after_end")?,
            publish_at: c.time("publish_at")?,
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
        scheduled_for: c.time("scheduled_for")?,
        scheduled_by: c.uuid_or_none("scheduled_by")?,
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
                report_params: vec![],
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

    #[test]
    fn publish_at_is_a_time_with_its_offset() {
        let app = Uuid::new_v4();
        let link = link(app);
        let page = json!({ "application": app, "title": "T", "text": "A page.", "path": "/a" });
        assert_eq!(input_from_json(&page, &link).unwrap().publish_at, None);
        let mut body = page.clone();
        body["publish_at"] = json!("2027-03-01T09:00:00+01:00");
        let at = input_from_json(&body, &link).unwrap().publish_at.unwrap();
        assert_eq!(at.to_rfc3339(), "2027-03-01T08:00:00+00:00");
        for value in [json!("2027-03-01"), json!("2027-03-01T09:00"), json!(1)] {
            body["publish_at"] = value.clone();
            assert!(input_from_json(&body, &link).is_err(), "{value}");
        }

        let now = Utc::now();
        let mut brief = brief(app, "/a", "2027-03-31", "/");
        brief.status = BriefStatus::Scheduled;
        brief.scheduled_for = Some(now + chrono::Duration::minutes(5));
        assert!(!brief.due(now));
        assert!(brief.due(now + chrono::Duration::minutes(5)));
        brief.status = BriefStatus::Ready;
        assert!(!brief.due(now + chrono::Duration::minutes(5)));
    }

    #[test]
    fn a_brief_has_a_kind_and_an_unknown_one_is_refused() {
        let app = Uuid::new_v4();
        let link = link(app);
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nrest");
        // As a 0.1.7 module sends it: no kind, so a page.
        let page = json!({ "application": app, "title": "T", "text": "A page.", "path": "/a" });
        let input = input_from_json(&page, &link).unwrap();
        assert_eq!(input.content.kind, BriefKind::Page);
        assert!(input.content.variants.is_empty());
        let mut explicit = page.clone();
        explicit["kind"] = json!("page");
        assert_eq!(input_from_json(&explicit, &link).unwrap(), input);
        for (key, value) in [
            ("kind", json!("content")),
            ("kind", json!("email")),
            ("experiment", json!("hero")),
            ("variants", json!([{ "name": "a", "text": "A" }])),
        ] {
            let mut body = page.clone();
            body[key] = value.clone();
            let e = input_from_json(&body, &link).unwrap_err().to_string();
            assert!(e.contains(key) || e.contains("kind"), "{key}: {e}");
        }

        let variant = json!({
            "application": app, "kind": "variant", "path": "/a", "experiment": "hero-headline",
            "variants": [
                { "name": "speed", "text": "Be done in no time!",
                  "images": [{ "name": "fast.png", "data": png }] },
                { "name": "price", "text": "Half the price." },
            ],
        });
        let input = input_from_json(&variant, &link).unwrap();
        let content = &input.content;
        assert_eq!(content.kind, BriefKind::Variant);
        assert_eq!(content.experiment.as_deref(), Some("hero-headline"));
        assert_eq!(content.title, "New variants of `hero-headline`");
        assert_eq!(content.variants[0].images, ["fast.png"]);
        assert_eq!(content.images.len(), 1);
        for (key, value) in [
            ("experiment", json!("")),
            ("experiment", json!("a b")),
            ("variants", json!([])),
            ("variants", json!([{ "name": "a" }])),
            (
                "variants",
                json!([{ "name": "a", "text": "A" }, { "name": "a", "text": "B" }]),
            ),
            ("variants", json!([{ "name": "a\"b", "text": "A" }])),
            ("after_end", json!("/")),
            ("images", json!([{ "name": "fast.png", "data": png }])),
        ] {
            let mut body = variant.clone();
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
                    kind: BriefKind::Page,
                    experiment: None,
                    variants: vec![],
                },
                ads: vec![],
                starts_on: None,
                ends_on: parse_date(ends_on),
                after_end: Some(after_end.into()),
                publish_at: None,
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
            scheduled_for: None,
            scheduled_by: None,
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
