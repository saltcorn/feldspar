//! What an application's users are told when the database refuses a request
//! (TODO-security-monitoring SM2, decision D5).
//!
//! The driver's text — PostgreSQL's message with the value it rejected, the
//! SQLSTATE, the statement — tells an attacker probing a custom query what the
//! query is and whether the probe worked. It goes to the log, under the request
//! id; the response keeps its status and its `{ "error": … }` shape, and only
//! its message changes:
//!
//! - an integrity violation (SQLSTATE `23505`, `23503`, `23514`, `23502`) is
//!   said in Feldspar's words, naming the field where the driver said which;
//! - an error a trigger or code body raised on purpose (`RAISE EXCEPTION`,
//!   SQLSTATE `P0001`) is a sentence somebody wrote for the user, and is shown
//!   as it was raised;
//! - anything else is a general sentence with the request id.
//!
//! Writes through the generic row API never get here as database errors: the
//! table layer has already turned a violation into the admin's own sentence
//! (`sc_access::rows`). This is for what that funnel does not see — custom
//! queries, code bodies' `db.sql`, analytics.

use sc_error::database::{appended, sqlstate};

/// The application attribute that restores the database's own text for the
/// application's users, for a release or two (D5; listed in the changelog as
/// going away).
pub const DETAILED_DATABASE_ERRORS: &str = "detailed_database_errors";

/// The message an application's user gets for a database error whose text is
/// `text`, in a request quoted as `request_id`.
pub fn app_message(text: &str, request_id: &str) -> String {
    let column = appended(text, "column");
    match sqlstate(text).or_else(|| sqlite_state(text)) {
        Some("23505") => match appended(text, "key")
            .map(str::to_owned)
            .or_else(|| sqlite_column(text))
        {
            Some(key) => format!("{key}: a row with this value already exists"),
            None => "a row with this value already exists".to_owned(),
        },
        Some("23503") => {
            "the referenced row does not exist, or other rows still refer to this one".to_owned()
        }
        Some("23514") => "the value breaks a rule of this table".to_owned(),
        Some("23502") => match column.map(str::to_owned).or_else(|| sqlite_column(text)) {
            Some(column) => format!("{column}: a value is required"),
            None => "a required field has no value".to_owned(),
        },
        Some("P0001") => raised_message(text),
        _ => format!(
            "The database could not complete this request. If it keeps happening, tell the \
             application's administrator and quote request {request_id}."
        ),
    }
}

/// SQLite's integrity refusals, which carry no SQLSTATE, as the one PostgreSQL
/// would give: `UNIQUE constraint failed: people.email`.
fn sqlite_state(text: &str) -> Option<&'static str> {
    [
        ("UNIQUE constraint failed", "23505"),
        ("FOREIGN KEY constraint failed", "23503"),
        ("CHECK constraint failed", "23514"),
        ("NOT NULL constraint failed", "23502"),
    ]
    .into_iter()
    .find_map(|(phrase, state)| text.contains(phrase).then_some(state))
}

/// The columns SQLite names after `constraint failed: `, without their table:
/// `people.email, people.org` → `email, org`.
fn sqlite_column(text: &str) -> Option<String> {
    let (_, rest) = text.split_once(" constraint failed: ")?;
    let names = rest.split(['\n', '[', '(']).next()?.trim();
    let columns: Vec<&str> = names
        .split(", ")
        .map(|qualified| qualified.rsplit('.').next().unwrap_or(qualified).trim())
        .filter(|c| !c.is_empty())
        .collect();
    (!columns.is_empty()).then(|| columns.join(", "))
}

/// The sentence a `RAISE EXCEPTION` raised: the server's message, which is
/// everything between the last `: ` before the SQLSTATE and the SQLSTATE.
fn raised_message(text: &str) -> String {
    let text = sc_error::without_sql(text);
    let before = match text.find(" [P0001]") {
        Some(end) => &text[..end],
        None => text,
    };
    // `database error: query failed: <message>` — the driver's prefixes are
    // ours, not the raiser's.
    let mut message = before;
    for prefix in ["database error: ", "query failed: "] {
        if let Some(rest) = message.strip_prefix(prefix) {
            message = rest;
        }
    }
    message.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_cast_says_neither_the_value_nor_the_sqlstate() {
        let text = "database error: query failed: invalid input syntax for type integer: \
                    \"4111 1111\" [22P02]\n  sql: SELECT $1::int\n  (1 bind parameter(s))";
        let message = app_message(text, "0123456789abcdef");
        assert!(!message.contains("4111"), "{message}");
        assert!(!message.contains("22P02"), "{message}");
        assert!(!message.contains("SELECT"), "{message}");
        assert!(message.contains("0123456789abcdef"), "{message}");
    }

    #[test]
    fn a_violation_reads_as_one_in_our_words() {
        let unique = "database error: query failed: duplicate key value violates unique \
                      constraint \"people_email_key\" [23505] (constraint \"people_email_key\")";
        assert_eq!(
            app_message(unique, "x"),
            "a row with this value already exists"
        );
        let keyed = format!("{unique} (key \"email\")");
        assert_eq!(
            app_message(&keyed, "x"),
            "email: a row with this value already exists"
        );
        let sqlite = "database error: UNIQUE constraint failed: people.email";
        assert_eq!(
            app_message(sqlite, "x"),
            "email: a row with this value already exists"
        );
        assert_eq!(
            app_message("NOT NULL constraint failed: people.name", "x"),
            "name: a value is required"
        );
        let missing = "database error: query failed: null value in column \"name\" of relation \
                       \"people\" violates not-null constraint [23502] (column \"name\")";
        assert_eq!(app_message(missing, "x"), "name: a value is required");
    }

    #[test]
    fn a_raised_exception_passes_through() {
        let raised = "database error: query failed: Only managers may approve [P0001]\n  sql: \
                      SELECT approve($1)\n  (1 bind parameter(s))";
        assert_eq!(app_message(raised, "x"), "Only managers may approve");
    }
}
