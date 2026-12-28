//! `feldspar report access` (TODO-security-monitoring SM10.6, design §14.13): the
//! access records of one account, or of one row, for the operator answering a
//! subject access request or looking into an incident, and for BoxKeeper.
//!
//! ```text
//! feldspar report access --user USER|PSEUDONYM --since TIME [--until TIME] [--table T] [--json]
//! feldspar report access --table T --row ID [--since TIME] [--until TIME] [--json]
//! ```
//!
//! `USER` is an email, an account's id (which still works after the account is
//! deleted: the records keep the id), or an `h:…` pseudonym from a security
//! event. The records are read through [`sc_api::access_records::AccessReader`]
//! as the administrator, so the answer is the admin screens' answer, and the
//! read is itself an `access_records_read` event with surface `cli`.
//!
//! `--json` prints one object whose shape is stable ([`REPORT_FORMAT`]): the
//! question as it was understood, then `records` and `incomplete`, the hours in
//! the window whose reads were not all recorded. A report with incomplete hours
//! says so in text too, so it is never taken for the whole story.

use sc_api::access_records::{AccessReader, Surface, Window, parse_time};
use sc_catalog::{Catalog, ConsoleAdmin};
use sc_error::{Error, Result};
use serde_json::{Value as Json, json};
use uuid::Uuid;

/// The version of the `--json` shape. Raised only when a field changes
/// meaning or goes away; a new field does not raise it.
pub const REPORT_FORMAT: u64 = 1;

const USAGE: &str = "usage: feldspar report access --user USER|PSEUDONYM --since TIME \
                     [--until TIME] [--table T] [--json]\n       \
                     feldspar report access --table T --row ID [--since TIME] [--until TIME] \
                     [--json]";

/// What a report is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// One account's reads: an email, an id or a pseudonym, as typed.
    User(String),
    /// Who read one row.
    Row {
        /// The table.
        table: String,
        /// The row's key, as text.
        row: String,
    },
}

/// `feldspar report access`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportArgs {
    /// Whose reads, or which row's.
    pub subject: Subject,
    /// With `--user`: only this table's rows.
    pub table: Option<String>,
    /// Only hours ending after this.
    pub since: Option<String>,
    /// Only hours starting before this.
    pub until: Option<String>,
    /// At most this many records.
    pub limit: Option<u64>,
    /// Print JSON rather than a table.
    pub json: bool,
}

/// Parse what follows `feldspar report`.
pub fn parse_report(args: &[String]) -> Result<ReportArgs> {
    match args.first().map(String::as_str) {
        Some("access") => {}
        Some(other) => {
            return Err(Error::invalid(format!(
                "unknown report `{other}`; there is `access`\n{USAGE}"
            )));
        }
        None => return Err(Error::invalid(USAGE)),
    }
    let (mut user, mut table, mut row, mut since, mut until, mut limit) =
        (None, None, None, None, None, None);
    let mut json = false;
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        let mut value = |name: &str| {
            rest.next()
                .filter(|v| !v.starts_with("--"))
                .cloned()
                .ok_or_else(|| Error::invalid(format!("`{name}` needs a value\n{USAGE}")))
        };
        match arg.as_str() {
            "--user" => user = Some(value("--user")?),
            "--table" => table = Some(value("--table")?),
            "--row" => row = Some(value("--row")?),
            "--since" => since = Some(value("--since")?),
            "--until" => until = Some(value("--until")?),
            "--limit" => {
                let text = value("--limit")?;
                limit = Some(text.parse::<u64>().map_err(|_| {
                    Error::invalid(format!("`--limit` must be a whole number, not `{text}`"))
                })?);
            }
            "--json" => json = true,
            other => {
                return Err(Error::invalid(format!(
                    "unknown argument `{other}`\n{USAGE}"
                )));
            }
        }
    }
    // Both checked here, so a typo is refused before the database is opened.
    for (what, text) in [("since", &since), ("until", &until)] {
        if let Some(text) = text {
            parse_time(what, text)?;
        }
    }
    let subject = match (user, row) {
        (Some(_), Some(_)) => {
            return Err(Error::invalid(format!(
                "give `--user` or `--row`, not both\n{USAGE}"
            )));
        }
        (Some(user), None) => {
            // An account's reads over all time is rarely what is meant, and on a
            // busy installation is a long answer: the window is asked for.
            if since.is_none() {
                return Err(Error::invalid(format!(
                    "`--user` needs `--since` (a time or a date)\n{USAGE}"
                )));
            }
            Subject::User(user)
        }
        (None, Some(row)) => Subject::Row {
            table: table
                .take()
                .ok_or_else(|| Error::invalid(format!("`--row` needs `--table`\n{USAGE}")))?,
            row,
        },
        (None, None) => {
            return Err(Error::invalid(format!(
                "say whose reads: `--user`, or `--table` with `--row`\n{USAGE}"
            )));
        }
    };
    Ok(ReportArgs {
        subject,
        table,
        since,
        until,
        limit,
        json,
    })
}

/// The account `spec` names: an id, an email or a pseudonym. An id is taken
/// as it is, account or not, because the records outlive the account.
pub async fn resolve_user(catalog: &Catalog, spec: &str) -> Result<(Uuid, Option<String>)> {
    let spec = spec.trim();
    if let Ok(id) = spec.parse::<Uuid>() {
        let email = sc_auth::load_user(catalog, id)
            .await?
            .and_then(|u| sc_auth::user_email(&u).map(str::to_owned));
        return Ok((id, email));
    }
    if spec.starts_with("h:") {
        sc_config::security_events::check_pseudonym(spec)?;
        let key = sc_config::security_events::pseudonym_key(catalog).await?;
        let users: Vec<(String, String)> = sc_auth::all_base_users(catalog)
            .await?
            .iter()
            .map(|u| {
                (
                    u.id().to_string(),
                    sc_auth::user_email(u).unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let found = crate::users::users_named_by(&key, spec, &users);
        let mut ids: Vec<&str> = found.iter().map(|(id, _, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        return match (ids.as_slice(), found.first()) {
            ([_], Some((id, email, _))) => Ok((
                id.parse()
                    .map_err(|_| Error::msg(format!("a user's id `{id}` is not a UUID")))?,
                Some((*email).to_owned()).filter(|e| !e.is_empty()),
            )),
            ([], _) | (_, None) => Err(Error::not_found(format!(
                "no account here is named by {spec}: it may be an email typed at a sign-in, \
                 another installation's, or a deleted account's (give its id instead)"
            ))),
            _ => Err(Error::invalid(format!(
                "{spec} names more than one account (an email typed at a sign-in matches \
                 several); give the account's id or email instead"
            ))),
        };
    }
    let user = sc_auth::load_user_by_email(catalog, spec)
        .await?
        .ok_or_else(|| Error::not_found(format!("no user with the email `{spec}`")))?;
    Ok((user.id(), sc_auth::user_email(&user).map(str::to_owned)))
}

/// The report, as `--json` prints it.
pub async fn access_report(catalog: &Catalog, args: &ReportArgs) -> Result<Json> {
    let window = Window::parse(args.since.as_deref(), args.until.as_deref(), args.limit)?;
    // A database no `serve` of this version has opened yet has no records
    // tables; making them (empty) is what serve would do, and answers "none".
    sc_catalog::access_records::bootstrap_access_records(catalog).await?;
    let console = ConsoleAdmin::system("feldspar report access");
    let reader = AccessReader::admin(catalog, console.principal(), None, None)?;
    let time = |t: Option<chrono::DateTime<chrono::Utc>>| {
        t.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
    };
    let (subject, answer) = match &args.subject {
        Subject::User(spec) => {
            let (id, email) = resolve_user(catalog, spec).await?;
            let answer = reader
                .seen_by_user(id, args.table.as_deref(), &window, Surface::Cli)
                .await?;
            (json!({ "user": { "id": id, "email": email } }), answer)
        }
        Subject::Row { table, row } => {
            let answer = reader.seen_by(table, row, &window, Surface::Cli).await?;
            (json!({ "row": { "table": table, "key": row } }), answer)
        }
    };
    Ok(json!({
        "report": "access",
        "format": REPORT_FORMAT,
        "subject": subject,
        "table": match &args.subject {
            Subject::User(_) => json!(args.table),
            Subject::Row { table, .. } => json!(table),
        },
        "since": time(window.since),
        "until": time(window.until),
        "records": answer["records"],
        "incomplete": answer["incomplete"],
    }))
}

fn text(value: &Json) -> String {
    match value {
        Json::Null => String::new(),
        Json::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The report as a person reads it: what was asked, then one line a record.
pub fn render_text(report: &Json) -> String {
    let mut out = String::new();
    let subject = &report["subject"];
    if let Some(user) = subject.get("user") {
        let who = match user["email"].as_str() {
            Some(email) => format!("{email} ({})", text(&user["id"])),
            None => format!("{} (no account by that id now)", text(&user["id"])),
        };
        out.push_str(&format!("Rows read by {who}"));
        if let Some(table) = report["table"].as_str() {
            out.push_str(&format!(" in `{table}`"));
        }
    } else {
        let row = &subject["row"];
        out.push_str(&format!(
            "Who read row {} of `{}`",
            text(&row["key"]),
            text(&row["table"])
        ));
    }
    match (report["since"].as_str(), report["until"].as_str()) {
        (Some(s), Some(u)) => out.push_str(&format!(", {s} to {u}")),
        (Some(s), None) => out.push_str(&format!(", since {s}")),
        (None, Some(u)) => out.push_str(&format!(", until {u}")),
        (None, None) => {}
    }
    out.push('\n');

    let records = report["records"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if records.is_empty() {
        out.push_str("No records.\n");
    } else {
        let header = ["hour", "account", "table", "row", "way", "reads", "route"];
        let rows: Vec<[String; 7]> = records
            .iter()
            .map(|r| {
                let account = match r["user_email"].as_str() {
                    Some(email) => email.to_owned(),
                    None => text(&r["user_id"]),
                };
                [
                    text(&r["hour"]),
                    account,
                    text(&r["table"]),
                    text(&r["row"]),
                    text(&r["way"]),
                    text(&r["reads"]),
                    text(&r["route"]),
                ]
            })
            .collect();
        let mut widths = header.map(str::len);
        for row in &rows {
            for (w, cell) in widths.iter_mut().zip(row) {
                *w = (*w).max(cell.chars().count());
            }
        }
        let line = |cells: &[String]| {
            let padded: Vec<String> = cells
                .iter()
                .zip(widths)
                .map(|(c, w)| format!("{c:<w$}"))
                .collect();
            padded.join("  ").trim_end().to_owned() + "\n"
        };
        out.push_str(&line(&header.map(str::to_owned)));
        for row in &rows {
            out.push_str(&line(row));
        }
        out.push_str(&format!(
            "{} record{}\n",
            records.len(),
            if records.len() == 1 { "" } else { "s" }
        ));
    }
    let gaps = report["incomplete"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if !gaps.is_empty() {
        let lost: u64 = gaps.iter().filter_map(|g| g["lost"].as_u64()).sum();
        out.push_str(&format!(
            "INCOMPLETE: {lost} read{} in {} hour{} were not recorded (the recorder was full):\n",
            if lost == 1 { "" } else { "s" },
            gaps.len(),
            if gaps.len() == 1 { "" } else { "s" },
        ));
        for gap in gaps {
            out.push_str(&format!(
                "  {}  {} lost\n",
                text(&gap["hour"]),
                text(&gap["lost"])
            ));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn the_two_forms_parse_and_a_half_form_is_refused() {
        let user = parse_report(&args(
            "access --user ann@example.com --since 2026-01-01 --json",
        ))
        .unwrap();
        assert_eq!(user.subject, Subject::User("ann@example.com".into()));
        assert_eq!(user.since.as_deref(), Some("2026-01-01"));
        assert!(user.json);
        let row = parse_report(&args("access --table notes --row 3")).unwrap();
        assert_eq!(
            row.subject,
            Subject::Row {
                table: "notes".into(),
                row: "3".into()
            }
        );
        assert_eq!(row.table, None, "the table is the row's, not a filter");

        for (bad, says) in [
            ("access --user ann@example.com", "needs `--since`"),
            ("access --row 3", "needs `--table`"),
            (
                "access --user a --row 3 --table t --since 2026-01-01",
                "not both",
            ),
            ("access --table notes", "say whose reads"),
            ("access --user a --since yesterday", "must be a time"),
            (
                "access --user a --since 2026-01-01 --limit ten",
                "whole number",
            ),
            ("access --user --since 2026-01-01", "needs a value"),
            ("sessions", "unknown report"),
        ] {
            let err = parse_report(&args(bad)).unwrap_err().to_string();
            assert!(err.contains(says), "{bad}: {err}");
        }
    }

    #[test]
    fn the_text_names_the_question_and_says_when_it_is_incomplete() {
        let report = json!({
            "report": "access", "format": 1,
            "subject": { "user": { "id": "u1", "email": "ann@example.com" } },
            "table": null, "since": "2026-01-01T00:00:00Z", "until": null,
            "records": [{
                "user_id": "u1", "user_email": "ann@example.com", "table": "notes",
                "row": "3", "way": "list", "hour": "2026-01-02T10:00:00Z", "reads": 2,
                "route": "/api/notes",
            }],
            "incomplete": [{ "hour": "2026-01-02T11:00:00Z", "lost": 5 }],
        });
        let text = render_text(&report);
        assert!(
            text.starts_with("Rows read by ann@example.com (u1), since 2026-01-01T00:00:00Z\n"),
            "{text}"
        );
        assert!(
            text.contains("2026-01-02T10:00:00Z  ann@example.com  notes  3"),
            "{text}"
        );
        assert!(text.contains("1 record\n"), "{text}");
        assert!(
            text.contains("INCOMPLETE: 5 reads in 1 hour were not recorded"),
            "{text}"
        );
    }
}
