//! Reading the database errors the drivers build, for the two places that must
//! not pass them on whole: an application's users (TODO-security-monitoring
//! SM2) and the log (SM0.3).
//!
//! `sc-db-postgres` and `sc-db-sqlite` format a failed statement as
//! `<server message> [<SQLSTATE>] (constraint "…") (column "…")`, then the
//! statement on a `sql:` line and the number of bound values. The SQLSTATE is
//! read from that, never from the message, which is in the server's locale.

/// The SQLSTATE in a driver error's text: the five characters in brackets after
/// the server's message.
pub fn sqlstate(text: &str) -> Option<&str> {
    text.match_indices(" [").find_map(|(i, _)| {
        let code = text.get(i + 2..i + 7)?;
        let closed = text.get(i + 7..i + 8) == Some("]");
        (closed && code.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(code)
    })
}

/// The name in ` (<what> "<name>")`, which the drivers append for a
/// constraint or a column.
pub fn appended<'a>(text: &'a str, what: &str) -> Option<&'a str> {
    text.split_once(&format!(" ({what} \""))
        .and_then(|(_, rest)| rest.split_once("\")"))
        .map(|(name, _)| name)
}

/// `text` with every **value** PostgreSQL quotes in its messages replaced by
/// `"…"` (SM0.3).
///
/// PostgreSQL puts a rejected value after a colon — `invalid input syntax for
/// type integer: "4111 1111 1111 1111"` — and an object's name after the word
/// that says what it is — `relation "orders"`, `constraint "orders_pkey"`. So a
/// double-quoted span right after `: ` is a value and goes, and every other one
/// stays: the log still says which column and which constraint.
pub fn redact_values(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(": \"") {
        out.push_str(&rest[..at + 3]);
        let after = &rest[at + 3..];
        // The value ends at the first quote not doubled (PostgreSQL doubles a
        // quote inside a quoted value), or at the end of its line.
        let mut end = None;
        let bytes = after.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'"' if bytes.get(i + 1) == Some(&b'"') => i += 2,
                b'"' => {
                    end = Some(i);
                    break;
                }
                b'\n' => break,
                _ => i += 1,
            }
        }
        match end {
            Some(end) => {
                out.push_str("…\"");
                rest = &after[end + 1..];
            }
            None => {
                // An unterminated quote: drop the rest of the line.
                let line_end = after.find('\n').unwrap_or(after.len());
                out.push('…');
                rest = &after[line_end..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_value_is_left_out_and_names_stay() {
        let text = "query failed: invalid input syntax for type integer: \"4111 1111\" [22P02]\n  \
                    sql: SELECT * FROM \"orders\" WHERE \"id\" = $1\n  (1 bind parameter(s))";
        let redacted = redact_values(text);
        assert!(!redacted.contains("4111"), "{redacted}");
        assert!(redacted.contains("integer: \"…\" [22P02]"), "{redacted}");
        assert!(redacted.contains("FROM \"orders\""), "{redacted}");
        assert_eq!(sqlstate(&redacted), Some("22P02"));
    }

    #[test]
    fn a_doubled_quote_does_not_end_the_value_and_an_open_one_ends_at_the_line() {
        assert_eq!(redact_values(r#"x: "a""b" [22P02]"#), r#"x: "…" [22P02]"#);
        assert_eq!(redact_values("x: \"secret\nnext"), "x: \"…\nnext");
        assert_eq!(
            redact_values("relation \"t\" (constraint \"t_pkey\")"),
            "relation \"t\" (constraint \"t_pkey\")"
        );
    }

    #[test]
    fn the_sqlstate_and_the_appended_names_are_read() {
        let text = "duplicate key value violates unique constraint \"u_key\" [23505] (constraint \"u_key\")";
        assert_eq!(sqlstate(text), Some("23505"));
        assert_eq!(appended(text, "constraint"), Some("u_key"));
        assert_eq!(appended(text, "column"), None);
        assert_eq!(sqlstate("no code here [x]"), None);
    }
}
