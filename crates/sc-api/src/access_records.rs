//! Reading access records, with their access rule (§14.13 "Reading",
//! TODO-security-monitoring SM10.5): the one place the admin API, the MCP
//! tool, the code API and an app's REST projection ask.
//!
//! The rules are [`crate::history`]'s:
//!
//! - A table's records are the **admin's** unless `access_records.min_role`
//!   opens them to a wider role. A role below it is refused.
//! - A caller below the admin sees a row's records only while they may read
//!   that row now (§7.3's read rule), and a user's records only for the rows
//!   among them they may read now. A table they may not read the records of is
//!   left out of a user's list, not refused, unless they named it.
//! - Accounts are named: the id and the email of whoever read.
//! - Every read of the records is itself a security event,
//!   `access_records_read`, and an admin's delete is `access_records_deleted`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};
use sc_access::ownership::row_readable_as_in;
use sc_access::rows::Executor;
use sc_auth::User;
use sc_catalog::access_records::{
    self, AccessRecord, Filter, access_records_enabled, access_records_min_role,
};
use sc_catalog::{Catalog, SharedTx, Table};
use sc_error::{Error, Result};
use sc_expr::JsEvaluator;
use sc_query::{Statement, Value};
use sc_types::Role;
use serde_json::{Value as Json, json};
use uuid::Uuid;

use crate::history::same_user;

/// Where a read of the records came from: the `surface` of its
/// `access_records_read` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The admin interface or the admin API.
    Admin,
    /// A code body (`db.<table>.seenBy`).
    Code,
    /// An app's generated client, through the REST projection.
    Rest,
    /// An MCP tool.
    Mcp,
    /// `feldspar report access`.
    Cli,
}

impl Surface {
    /// The surface of an admin endpoint's request: `mcp` when the request came
    /// through the MCP server, the admin's otherwise.
    pub fn of_admin_request() -> Surface {
        match sc_events::request_route() {
            Some(route) if route == "/mcp" || route.starts_with("/mcp/") => Surface::Mcp,
            _ => Surface::Admin,
        }
    }

    /// The name the event carries.
    pub fn as_str(self) -> &'static str {
        match self {
            Surface::Admin => "admin",
            Surface::Code => "code",
            Surface::Rest => "rest",
            Surface::Mcp => "mcp",
            Surface::Cli => "cli",
        }
    }
}

/// Which hours to read, and how many records at most.
#[derive(Debug, Clone, Default)]
pub struct Window {
    /// Only hours that end after this.
    pub since: Option<DateTime<Utc>>,
    /// Only hours that start before this.
    pub until: Option<DateTime<Utc>>,
    /// At most this many (capped at [`access_records::READ_CAP`]).
    pub limit: Option<u64>,
}

impl Window {
    /// A window from the text a query string or a code body gives: an
    /// RFC 3339 time or a `YYYY-MM-DD` date (its midnight, UTC) for each end.
    pub fn parse(since: Option<&str>, until: Option<&str>, limit: Option<u64>) -> Result<Window> {
        Ok(Window {
            since: since.map(|s| parse_time("since", s)).transpose()?,
            until: until.map(|s| parse_time("until", s)).transpose()?,
            limit,
        })
    }
}

/// An RFC 3339 time, or a date's midnight in UTC.
pub fn parse_time(what: &str, text: &str) -> Result<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return Ok(t.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        if let Some(t) = d.and_hms_opt(0, 0, 0) {
            return Ok(t.and_utc());
        }
    }
    Err(Error::invalid(format!(
        "`{what}` must be a time (2026-01-31T09:00:00Z) or a date (2026-01-31), not `{text}`"
    )))
}

/// Who is reading access records: their role and user, and the evaluator a
/// read rule needs. Made as a [`HistoryReader`](crate::history::HistoryReader)
/// is, so the role is never paired with somebody else's user.
#[derive(Clone, Copy)]
pub struct AccessReader<'a> {
    catalog: &'a Catalog,
    role: Role,
    user: Option<&'a User>,
    evaluator: Option<&'a Arc<dyn JsEvaluator>>,
    tx: Option<&'a SharedTx>,
}

impl<'a> AccessReader<'a> {
    /// The reader for `user`, at their own role.
    pub fn new(
        catalog: &'a Catalog,
        user: Option<&'a User>,
        evaluator: Option<&'a Arc<dyn JsEvaluator>>,
    ) -> AccessReader<'a> {
        AccessReader {
            catalog,
            role: sc_auth::role_of(user),
            user,
            evaluator,
            tx: None,
        }
    }

    /// The reader `principal` is, at its role; `user` is its user as loaded.
    pub fn of(
        catalog: &'a Catalog,
        principal: &sc_catalog::Principal,
        user: Option<&'a User>,
        evaluator: Option<&'a Arc<dyn JsEvaluator>>,
    ) -> Result<AccessReader<'a>> {
        same_user(principal, user)?;
        Ok(AccessReader {
            catalog,
            role: principal.role(),
            user,
            evaluator,
            tx: None,
        })
    }

    /// An administrator's reader, from the proof.
    pub fn admin(
        catalog: &'a Catalog,
        admin: &sc_catalog::AdminPrincipal,
        user: Option<&'a User>,
        evaluator: Option<&'a Arc<dyn JsEvaluator>>,
    ) -> Result<AccessReader<'a>> {
        AccessReader::of(catalog, admin.principal(), user, evaluator)
    }

    /// Check rows in `tx`, so what it has written counts.
    #[must_use]
    pub fn in_transaction(mut self, tx: Option<&'a SharedTx>) -> AccessReader<'a> {
        self.tx = tx;
        self
    }

    /// The role this reader reads at.
    pub fn role(&self) -> Role {
        self.role
    }

    fn is_admin(&self) -> bool {
        self.role.is_admin()
    }

    /// `name`, when its records are open to this caller. The admin may read
    /// what a table recorded after its switch went off; nobody else may.
    pub fn table(&self, name: &str) -> Result<Table> {
        let table = self.catalog.require(name)?;
        if !self.is_admin() && !access_records_enabled(&table.attributes) {
            return Err(Error::auth(format!(
                "you may not read the access records of `{name}`"
            )));
        }
        if !self.role.meets(access_records_min_role(&table.attributes)) {
            return Err(Error::auth(format!(
                "you may not read the access records of `{name}`"
            )));
        }
        Ok(table)
    }

    /// Whether this caller may see the records of row `key`: always for the
    /// admin, otherwise while they may read the row now.
    async fn may_see_row(&self, table: &Table, key: &str) -> Result<bool> {
        if self.is_admin() {
            return Ok(true);
        }
        row_readable_as_in(
            self.catalog,
            table,
            key,
            self.role,
            self.user,
            self.evaluator,
            &Executor::of(self.tx.cloned()),
        )
        .await
    }

    /// Who read row `key` of `table`, newest first: a row's "Seen by".
    pub async fn seen_by(
        &self,
        table: &str,
        key: &str,
        window: &Window,
        surface: Surface,
    ) -> Result<Json> {
        let table = self.table(table)?;
        if !self.may_see_row(&table, key).await? {
            return Err(Error::auth(format!(
                "you may not read the access records of this row of `{}`",
                table.name
            )));
        }
        let records = access_records::list(
            self.catalog,
            &Filter {
                table: Some(table.name.clone()),
                row_key: Some(key.to_owned()),
                since: window.since,
                until: window.until,
                limit: window.limit,
                ..Filter::default()
            },
        )
        .await?;
        sc_events::emit_by(
            "access_records_read",
            sc_events::fields! {
                "table" => table.name,
                "row" => key,
                "surface" => surface.as_str(),
                "records" => records.len(),
                "by" => self.by(),
            },
        );
        self.answer(records, window).await
    }

    /// The rows `user_id` read, newest first, in `table` or in every table this
    /// caller may read the records of: a user's "Rows seen".
    pub async fn seen_by_user(
        &self,
        user_id: Uuid,
        table: Option<&str>,
        window: &Window,
        surface: Surface,
    ) -> Result<Json> {
        let named = table.map(|t| self.table(t)).transpose()?;
        let all = access_records::list(
            self.catalog,
            &Filter {
                table: named.as_ref().map(|t| t.name.clone()),
                user_id: Some(user_id),
                since: window.since,
                until: window.until,
                limit: window.limit,
                ..Filter::default()
            },
        )
        .await?;
        let records = if self.is_admin() {
            all
        } else {
            self.readable(all).await?
        };
        sc_events::emit_by(
            "access_records_read",
            sc_events::fields! {
                "table" => named.map(|t| t.name),
                "account" => sc_events::account(&user_id.to_string()),
                "surface" => surface.as_str(),
                "records" => records.len(),
                "by" => self.by(),
            },
        );
        self.answer(records, window).await
    }

    /// The records among `records` this caller may see: of a table whose
    /// records are open to them, of a row they may read now. Each row is asked
    /// about once.
    async fn readable(&self, records: Vec<AccessRecord>) -> Result<Vec<AccessRecord>> {
        let mut tables: BTreeMap<String, Option<Table>> = BTreeMap::new();
        let mut rows: BTreeMap<(String, String), bool> = BTreeMap::new();
        let mut kept = Vec::new();
        for record in records {
            if !tables.contains_key(&record.table) {
                tables.insert(record.table.clone(), self.table(&record.table).ok());
            }
            let Some(Some(table)) = tables.get(&record.table) else {
                continue;
            };
            let key = (record.table.clone(), record.row_key.clone());
            let may = match rows.get(&key) {
                Some(may) => *may,
                None => {
                    let may = self.may_see_row(table, &record.row_key).await?;
                    rows.insert(key, may);
                    may
                }
            };
            if may {
                kept.push(record);
            }
        }
        Ok(kept)
    }

    /// Delete the records of `table`, of `user`, or of `user` in `table`: the
    /// admin's alone. Answers how many went.
    pub async fn delete(&self, table: Option<&str>, user: Option<Uuid>) -> Result<u64> {
        if !self.is_admin() {
            return Err(Error::auth(
                "only an administrator may delete access records",
            ));
        }
        if table.is_none() && user.is_none() {
            return Err(Error::invalid(
                "say whose access records to delete: a table, an account, or both",
            ));
        }
        let table = table.map(|t| self.catalog.require(t)).transpose()?;
        let deleted =
            access_records::delete(self.catalog, table.as_ref().map(|t| t.name.as_str()), user)
                .await?;
        sc_events::emit_by(
            "access_records_deleted",
            sc_events::fields! {
                "table" => table.map(|t| t.name),
                "account" => user.and_then(|u| sc_events::account(&u.to_string())),
                "records" => deleted,
                "by" => self.by(),
            },
        );
        Ok(deleted)
    }

    /// The `by` of an event: the reader's pseudonym, when signed in; else the
    /// request's own actor fills it.
    fn by(&self) -> Option<String> {
        self.user
            .and_then(|u| sc_events::account(&u.id().to_string()))
    }

    /// The answer: the records, with each account's email, and the hours in
    /// the window some records of were lost.
    async fn answer(&self, records: Vec<AccessRecord>, window: &Window) -> Result<Json> {
        let users: BTreeSet<Uuid> = records.iter().map(|r| r.user_id).collect();
        let emails = self.emails(&users).await?;
        let admin = self.is_admin();
        let list: Vec<Json> = records
            .iter()
            .map(|r| {
                let mut entry = json!({
                    "user_id": r.user_id,
                    "user_email": emails.get(&r.user_id),
                    "table": r.table,
                    "row": r.row_key,
                    "way": r.way.as_str(),
                    "hour": r.hour.to_rfc3339(),
                    "first_at": r.first_at.to_rfc3339(),
                    "last_at": r.last_at.to_rfc3339(),
                    "reads": r.reads,
                    "route": r.route,
                    "application_id": r.application_id,
                });
                // The request id ties a record to the server's logs, which
                // are the operator's and the admin's.
                if admin {
                    entry["request_id"] = json!(r.request_id);
                }
                entry
            })
            .collect();
        let incomplete: Vec<Json> = access_records::gaps(self.catalog, window.since, window.until)
            .await?
            .into_iter()
            .map(|g| json!({ "hour": g.hour.to_rfc3339(), "lost": g.lost }))
            .collect();
        Ok(json!({ "records": list, "incomplete": incomplete }))
    }

    /// The email of each of `ids`.
    async fn emails(&self, ids: &BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, String>> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let Some(users) = self.catalog.get(sc_auth::USERS_TABLE)? else {
            return Ok(BTreeMap::new());
        };
        let dialect = self.catalog.primary_dialect();
        let sql = format!(
            "SELECT {id}, {email} FROM {users} WHERE {id_text} IN ({ids})",
            id = dialect.quote_ident(sc_auth::COL_ID),
            id_text = sc_catalog::as_text_sql(&dialect.quote_ident(sc_auth::COL_ID)),
            email = dialect.quote_ident(sc_auth::COL_EMAIL),
            users = dialect.quote_ident(&users.name),
            ids = sc_catalog::json_texts_sql(dialect, "$1"),
        );
        let ids = Json::Array(ids.iter().map(|id| Json::String(id.to_string())).collect());
        let rows = self
            .catalog
            .primary(crate::INTERNAL_TABLES)
            .query(&Statement::raw(
                sc_query::TrustedSql::composed(sql),
                vec![Value::Json(ids)],
            ))
            .await?
            .try_collect()
            .await?;
        Ok(rows
            .iter()
            .filter_map(
                |row| match (row.get(sc_auth::COL_ID), row.get(sc_auth::COL_EMAIL)) {
                    (Some(Value::Uuid(id)), Some(Value::Text(email))) => Some((*id, email.clone())),
                    (Some(Value::Text(id)), Some(Value::Text(email))) => {
                        id.parse().ok().map(|id| (id, email.clone()))
                    }
                    _ => None,
                },
            )
            .collect())
    }
}

/// The type of what [`AccessReader::seen_by`] and
/// [`AccessReader::seen_by_user`] answer, for the endpoints that serve them.
pub(crate) fn answer_schema() -> crate::schema::TypeSchema {
    use crate::schema::{StructField, TypeSchema};
    let text = TypeSchema::text;
    TypeSchema::struct_of([
        StructField::new(
            "records",
            TypeSchema::array(TypeSchema::struct_of([
                StructField::new("user_id", TypeSchema::uuid()),
                StructField::new("user_email", TypeSchema::optional(text())),
                StructField::new("table", text()),
                StructField::new("row", text()),
                // `list`, `graphql`, `view`, `code`, `custom_query`, `live`,
                // `sync`, `export`, `download`, `admin` or `agent`.
                StructField::new("way", text()),
                StructField::new("hour", text()),
                StructField::new("first_at", text()),
                StructField::new("last_at", text()),
                StructField::new("reads", TypeSchema::int()),
                StructField::new("route", TypeSchema::optional(text())),
                StructField::new("application_id", TypeSchema::optional(TypeSchema::uuid())),
                // The admin's alone.
                StructField::new("request_id", TypeSchema::optional(text())),
            ])),
        ),
        // Hours some records of were lost: the answer is incomplete there.
        StructField::new(
            "incomplete",
            TypeSchema::array(TypeSchema::struct_of([
                StructField::new("hour", text()),
                StructField::new("lost", TypeSchema::int()),
            ])),
        ),
    ])
}
