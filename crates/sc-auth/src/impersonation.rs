//! **Impersonation links**: an administrator's single-use link that signs a
//! browser in to one application as another user (design §7.2).
//!
//! A link is bound to the user, the application and the administrator who made
//! it, and lasts [`IMPERSONATION_LINK_MINUTES`]. Only the SHA-256 of its token
//! is stored, as for a session or a password token. Spending one is an
//! `UPDATE … WHERE used_at IS NULL … RETURNING`, so exactly one of two racing
//! requests gets it.
//!
//! Rows are **kept** once spent or lapsed: they are the record of who
//! impersonated whom, on which application and when.
//!
//! Whether the administrator is still one, and the user may still be
//! impersonated, is asked again when a link is read ([`impersonation_link`])
//! and when it is spent. An administrator is never impersonated: what one did
//! would be recorded as another's doing.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use sc_catalog::{Catalog, DataField, Table};
use sc_db::Row;
use sc_error::{Error, Result};
use sc_query::{
    Assignment, BinOp, Expr, Insert, Projection, Select, Source, Statement, UnOp, Update, Value,
};
use sc_types::{BasicType, TypeRef};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::lookup::load_user;
use crate::signin::{FullyAuthenticated, SecondFactorWaiver};
use crate::user::User;

/// Name of the impersonation link table in the primary database.
pub const IMPERSONATION_LINKS_TABLE: &str = "_fd_impersonation_links";

/// How long a link works.
pub const IMPERSONATION_LINK_MINUTES: i64 = 5;

/// How long the session a link starts lasts.
pub const IMPERSONATION_SESSION_MINUTES: i64 = 60;

const COL_TOKEN_HASH: &str = "token_hash";
const COL_USER: &str = "user_id";
const COL_APPLICATION: &str = "application_id";
const COL_ADMIN: &str = "admin_id";
const COL_CREATED_AT: &str = "created_at";
const COL_EXPIRES_AT: &str = "expires_at";
const COL_USED_AT: &str = "used_at";

/// Who a live link signs in, and who made it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImpersonationLink {
    /// The user it signs in.
    pub user: User,
    /// The administrator who made it.
    pub admin: Uuid,
}

impl ImpersonationLink {
    /// The account past the second factor: the administrator signed in with
    /// theirs, and could reset this one's.
    fn into_sign_in(self) -> FullyAuthenticated {
        FullyAuthenticated::waived(
            self.user,
            SecondFactorWaiver::ImpersonationLink { admin: self.admin },
        )
    }
}

/// Ensure the table exists. Idempotent.
pub(crate) async fn bootstrap_impersonation_links(catalog: &Catalog) -> Result<Table> {
    let uuid = || TypeRef::Basic(BasicType::Uuid);
    let timestamp = || TypeRef::Basic(BasicType::Timestamp);
    let fields = vec![
        DataField::plain(COL_TOKEN_HASH, TypeRef::Basic(BasicType::Text))
            .required()
            .primary_key(),
        // Not foreign keys: the record outlives the account it names.
        DataField::plain(COL_USER, uuid()).required(),
        DataField::plain(COL_APPLICATION, uuid()).required(),
        DataField::plain(COL_ADMIN, uuid()).required(),
        DataField::plain(COL_CREATED_AT, timestamp()).required(),
        DataField::plain(COL_EXPIRES_AT, timestamp()).required(),
        DataField::plain(COL_USED_AT, timestamp()),
    ];
    catalog
        .bootstrap_table(IMPERSONATION_LINKS_TABLE, &fields)
        .await
}

/// Make a link for `admin` to sign in to `application` as `user`, returning
/// the one plaintext copy of its token.
pub async fn issue_impersonation_link(
    catalog: &Catalog,
    admin: Uuid,
    user: &User,
    application: Uuid,
) -> Result<String> {
    if user.is_disabled() {
        return Err(Error::invalid(
            "that account is disabled; enable it before impersonating it",
        ));
    }
    if user.is_admin() {
        return Err(Error::invalid("an administrator cannot be impersonated"));
    }
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let now = Utc::now();
    let insert = Insert::row(
        IMPERSONATION_LINKS_TABLE,
        [
            COL_TOKEN_HASH,
            COL_USER,
            COL_APPLICATION,
            COL_ADMIN,
            COL_CREATED_AT,
            COL_EXPIRES_AT,
        ]
        .iter()
        .map(|c| (*c).to_owned())
        .collect(),
        vec![
            Expr::lit(token_hash(&token)),
            Expr::lit(user.id()),
            Expr::lit(application),
            Expr::lit(admin),
            Expr::Lit(Value::Timestamp(now)),
            Expr::Lit(Value::Timestamp(
                now + Duration::minutes(IMPERSONATION_LINK_MINUTES),
            )),
        ],
    );
    rows(catalog, Statement::from(insert)).await?;
    Ok(token)
}

/// The live link `token` names on `application`, **without spending it**: what
/// the confirmation page shows. `None` for every way it can be no good.
pub async fn impersonation_link(
    catalog: &Catalog,
    token: &str,
    application: Uuid,
) -> Result<Option<ImpersonationLink>> {
    let select = Select::from(Source::table(IMPERSONATION_LINKS_TABLE))
        .columns(vec![
            Projection::expr(Expr::col(COL_USER)),
            Projection::expr(Expr::col(COL_ADMIN)),
        ])
        .filter(live(token, application))
        .limit(1);
    let found = rows(catalog, Statement::from(select)).await?;
    link_of(catalog, found.first()).await
}

/// Spend `token` on `application`. Exactly one of two racing callers gets
/// `Some`.
pub async fn redeem_impersonation_link(
    catalog: &Catalog,
    token: &str,
    application: Uuid,
) -> Result<Option<FullyAuthenticated>> {
    let update = Update {
        table: IMPERSONATION_LINKS_TABLE.to_owned(),
        assignments: vec![Assignment::new(
            COL_USED_AT,
            Expr::Lit(Value::Timestamp(Utc::now())),
        )],
        filter: Some(live(token, application)),
        returning: vec![
            Projection::expr(Expr::col(COL_USER)),
            Projection::expr(Expr::col(COL_ADMIN)),
        ],
    };
    let spent = rows(catalog, Statement::from(update)).await?;
    Ok(link_of(catalog, spent.first())
        .await?
        .map(ImpersonationLink::into_sign_in))
}

/// `token`, unspent, unexpired and made for `application`.
fn live(token: &str, application: Uuid) -> Expr {
    Expr::col(COL_TOKEN_HASH)
        .eq(Expr::lit(token_hash(token.trim())))
        .and(Expr::col(COL_APPLICATION).eq(Expr::lit(application)))
        .and(Expr::unary(UnOp::IsNull, Expr::col(COL_USED_AT)))
        .and(Expr::binary(
            BinOp::Gt,
            Expr::col(COL_EXPIRES_AT),
            Expr::Lit(Value::Timestamp(Utc::now())),
        ))
}

/// The link a row holds, if its administrator and its user are still ones that
/// may be in it (module docs).
async fn link_of(catalog: &Catalog, row: Option<&Row>) -> Result<Option<ImpersonationLink>> {
    let Some(row) = row else { return Ok(None) };
    let (Some(Value::Uuid(user)), Some(Value::Uuid(admin))) =
        (row.get(COL_USER), row.get(COL_ADMIN))
    else {
        return Err(Error::invalid("an impersonation link names no user"));
    };
    let Some(by) = load_user(catalog, *admin).await? else {
        return Ok(None);
    };
    let Some(user) = load_user(catalog, *user).await? else {
        return Ok(None);
    };
    if by.is_disabled() || !by.is_admin() || user.is_disabled() || user.is_admin() {
        return Ok(None);
    }
    Ok(Some(ImpersonationLink {
        user,
        admin: *admin,
    }))
}

fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn rows(catalog: &Catalog, statement: Statement) -> Result<Vec<Row>> {
    catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&statement)
        .await?
        .try_collect()
        .await
}
