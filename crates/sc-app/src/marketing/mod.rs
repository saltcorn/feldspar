//! **The marketing link** (TODO-web-analytics WA10), the property's side of it: what is stored.
//!
//! A central marketing instance calls this one, with a token made here. It may send **briefs**
//! (a page it would like for an ad), read what became of them, and read totals. It can do nothing
//! else, and this instance never calls it.
//!
//! - [`links`]: who may call, and what for;
//! - [`briefs`]: the inbox, and each brief's status;
//! - [`calls`]: every call that was made;
//! - [`drafts`]: the copy of the project a brief's page is made in, apart from the live one.
//!
//! The routes, the building and the publishing are the server's (`sc_server::marketing`).

pub mod briefs;
pub mod calls;
pub mod drafts;
pub mod links;

use sc_catalog::Catalog;
use sc_db::Row;
use sc_error::{Error, Result};
use sc_query::{Statement, Value};
use serde_json::Value as Json;

/// Ensure the marketing link's tables exist.
pub(crate) async fn bootstrap(catalog: &Catalog) -> Result<()> {
    links::bootstrap(catalog).await?;
    briefs::bootstrap(catalog).await?;
    calls::bootstrap(catalog).await
}

async fn rows(catalog: &Catalog, statement: Statement) -> Result<Vec<Row>> {
    catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&statement)
        .await?
        .try_collect()
        .await
}

fn bad(table: &str, column: &str) -> Error {
    Error::invalid(format!("{table}.{column} is malformed"))
}

/// One row's columns, read strictly.
struct Columns<'a> {
    table: &'static str,
    row: &'a Row,
}

impl Columns<'_> {
    fn bad(&self, column: &str) -> Error {
        bad(self.table, column)
    }

    fn uuid(&self, column: &str) -> Result<uuid::Uuid> {
        self.uuid_or_none(column)?.ok_or_else(|| self.bad(column))
    }

    fn uuid_or_none(&self, column: &str) -> Result<Option<uuid::Uuid>> {
        match self.row.get(column) {
            Some(Value::Uuid(id)) => Ok(Some(*id)),
            Some(Value::Null) | None => Ok(None),
            _ => Err(self.bad(column)),
        }
    }

    fn text(&self, column: &str) -> Result<String> {
        self.text_or_none(column)?.ok_or_else(|| self.bad(column))
    }

    fn text_or_none(&self, column: &str) -> Result<Option<String>> {
        match self.row.get(column) {
            Some(Value::Text(text)) => Ok(Some(text.clone())),
            Some(Value::Null) | None => Ok(None),
            _ => Err(self.bad(column)),
        }
    }

    fn int(&self, column: &str) -> Result<i64> {
        match self.row.get(column) {
            Some(Value::Int(n)) => Ok(*n),
            _ => Err(self.bad(column)),
        }
    }

    fn flag(&self, column: &str) -> Result<bool> {
        match self.row.get(column) {
            Some(Value::Bool(b)) => Ok(*b),
            _ => Err(self.bad(column)),
        }
    }

    fn json(&self, column: &str) -> Result<Json> {
        match self.row.get(column) {
            Some(Value::Json(json)) => Ok(json.clone()),
            Some(Value::Null) | None => Ok(Json::Null),
            _ => Err(self.bad(column)),
        }
    }

    fn time(&self, column: &str) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
        match self.row.get(column) {
            Some(Value::Timestamp(at)) => Ok(Some(*at)),
            Some(Value::Null) | None => Ok(None),
            _ => Err(self.bad(column)),
        }
    }
}

/// `value`, or `NULL`.
fn or_null<T>(value: Option<T>, wrap: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, wrap)
}
