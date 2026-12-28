//! The **shape** of an authored SQL statement, for its fingerprint
//! (TODO-security-monitoring SM6.5).
//!
//! Two calls of one custom query or one `db.sql()` statement differ only in
//! their values, and those arrive as binds. A statement whose text changes from
//! call to call is one that carries values in its text: string concatenation,
//! which is what SQL injection needs. So the text is reduced to what does not
//! depend on values, and a monitor learns the few shapes each route has. A new
//! shape on a route that has not been redeployed is worth a look.
//!
//! The reduction is lexical, using the same lexer rules as the admin-SQL guard
//! ([`crate::check_admin_sql`]): comments go, every literal (string, `E''`,
//! dollar-quoted, number) and every placeholder becomes `?`, unquoted words are
//! lower-cased, whitespace is one space, and the two forms whose length depends
//! on the values (`IN (?, ?, …)` and `VALUES (…), (…)`) become one form each.
//! Quoted identifiers stay as they are: they are names, not values.

use crate::guard::{block_comment_end, dollar_tag, find, is_ident_char, is_ident_start, quoted_end};

/// `sql` with every value taken out: see the module documentation. Text the
/// lexer cannot finish (an unterminated literal) keeps what was read up to it
/// and one `…` for the rest, so it still has a stable shape.
pub fn sql_shape(sql: &str) -> String {
    let mut tokens = tokens(sql);
    collapse_lists(&mut tokens);
    collapse_values(&mut tokens);
    tokens.join(" ")
}

const VALUE: &str = "?";

fn tokens(sql: &str) -> Vec<String> {
    let b = sql.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    let unfinished = |out: &mut Vec<String>| out.push("…".to_owned());
    while i < b.len() {
        let c = b[i];
        match c {
            c if c.is_ascii_whitespace() => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i = b[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(b.len(), |p| i + p);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => match block_comment_end(b, i) {
                Some(end) => i = end,
                None => return out,
            },
            b'\'' => match quoted_end(b, i, b'\'', false) {
                Some(end) => {
                    out.push(VALUE.to_owned());
                    i = end;
                }
                None => {
                    unfinished(&mut out);
                    return out;
                }
            },
            b'"' => match quoted_end(b, i, b'"', false) {
                Some(end) => {
                    out.push(sql[i..end].to_owned());
                    i = end;
                }
                None => {
                    unfinished(&mut out);
                    return out;
                }
            },
            b'$' => match dollar_tag(b, i) {
                Some(tag) => match find(b, i + tag.len(), tag.as_bytes()) {
                    Some(end) => {
                        out.push(VALUE.to_owned());
                        i = end + tag.len();
                    }
                    None => {
                        unfinished(&mut out);
                        return out;
                    }
                },
                // `$1`: a placeholder is a value's place.
                None if b.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    out.push(VALUE.to_owned());
                }
                None => {
                    out.push("$".to_owned());
                    i += 1;
                }
            },
            // `?` (SQLite's placeholder) and `:name` (a custom query's) are
            // values' places too. `::` is a cast.
            b'?' => {
                out.push(VALUE.to_owned());
                i += 1;
            }
            b':' if b.get(i + 1).copied().is_some_and(is_ident_start)
                && (i == 0 || b[i - 1] != b':') =>
            {
                i += 1;
                while i < b.len() && is_ident_char(b[i]) {
                    i += 1;
                }
                out.push(VALUE.to_owned());
            }
            c if c.is_ascii_digit()
                || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) =>
            {
                i += 1;
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric()
                        || b[i] == b'.'
                        || ((b[i] == b'+' || b[i] == b'-') && matches!(b[i - 1], b'e' | b'E')))
                {
                    i += 1;
                }
                out.push(VALUE.to_owned());
            }
            c if is_ident_start(c) => {
                let start = i;
                while i < b.len() && is_ident_char(b[i]) {
                    i += 1;
                }
                let word = &sql[start..i];
                // `E'…'` is a literal with backslash escapes.
                if matches!(word, "e" | "E") && b.get(i) == Some(&b'\'') {
                    match quoted_end(b, i, b'\'', true) {
                        Some(end) => {
                            out.push(VALUE.to_owned());
                            i = end;
                        }
                        None => {
                            unfinished(&mut out);
                            return out;
                        }
                    }
                    continue;
                }
                out.push(word.to_lowercase());
            }
            _ => {
                // One character of punctuation or an operator. A multi-byte
                // character outside an identifier is kept whole.
                let len = sql[i..].chars().next().map_or(1, char::len_utf8);
                out.push(sql[i..i + len].to_owned());
                i += len;
            }
        }
    }
    out
}

/// `in ( ? , ? , ? )` → `in ( ?… )`, however many values.
fn collapse_lists(tokens: &mut Vec<String>) {
    let mut i = 0;
    while i + 2 < tokens.len() {
        if tokens[i] == "in" && tokens[i + 1] == "(" {
            let start = i + 2;
            let mut j = start;
            while j < tokens.len() && (tokens[j] == VALUE || tokens[j] == ",") {
                j += 1;
            }
            if j > start && tokens.get(j).is_some_and(|t| t == ")") {
                tokens.splice(start..j, ["?…".to_owned()]);
            }
        }
        i += 1;
    }
}

/// `values ( … ) , ( … ) , …` → `values ( … )`: the first row's shape, which
/// is every row's, however many there are.
fn collapse_values(tokens: &mut Vec<String>) {
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i] == "values" && tokens.get(i + 1).is_some_and(|t| t == "(") {
            let Some(first_end) = group_end(tokens, i + 1) else {
                return;
            };
            let mut end = first_end;
            while tokens.get(end + 1).is_some_and(|t| t == ",")
                && tokens.get(end + 2).is_some_and(|t| t == "(")
            {
                match group_end(tokens, end + 2) {
                    Some(next) => end = next,
                    None => break,
                }
            }
            if end > first_end {
                tokens.drain(first_end + 1..=end);
            }
        }
        i += 1;
    }
}

/// The index of the `)` closing the `(` at `open`.
fn group_end(tokens: &[String], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, t) in tokens.iter().enumerate().skip(open) {
        match t.as_str() {
            "(" => depth += 1,
            ")" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::sql_shape;

    #[test]
    fn values_and_layout_do_not_change_the_shape() {
        let a = sql_shape("SELECT title FROM books WHERE id = $1 AND title <> 'x' -- note\n");
        let b = sql_shape("select   title\nfrom books where id=$2 and title <> 'it''s'");
        assert_eq!(a, b);
        assert_eq!(a, "select title from books where id = ? and title < > ?");
        assert_eq!(
            sql_shape("SELECT 1.5e-3, E'a\\'b', $q$ x $q$, :name, ?, x::text"),
            "select ? , ? , ? , ? , ? , x : : text"
        );
    }

    #[test]
    fn a_concatenated_value_changes_nothing_once_it_is_a_literal() {
        // Concatenation that stays a literal has the parameterised shape…
        assert_eq!(
            sql_shape("SELECT * FROM t WHERE name = 'ann'"),
            sql_shape("SELECT * FROM t WHERE name = $1")
        );
        // …and an injected one does not.
        assert_ne!(
            sql_shape("SELECT * FROM t WHERE name = '' OR 1=1 --'"),
            sql_shape("SELECT * FROM t WHERE name = $1")
        );
    }

    #[test]
    fn lists_and_rows_of_any_length_have_one_shape() {
        assert_eq!(
            sql_shape("SELECT * FROM t WHERE id IN ($1, $2, $3)"),
            sql_shape("SELECT * FROM t WHERE id IN (7)")
        );
        assert_eq!(
            sql_shape("INSERT INTO t (a, b) VALUES ($1, $2), ($3, $4), ($5, $6) RETURNING a"),
            sql_shape("INSERT INTO t (a, b) VALUES (1, 'x') RETURNING a")
        );
        // A subquery in `IN` is a shape of its own, not a list of values.
        assert_ne!(
            sql_shape("SELECT * FROM t WHERE id IN (SELECT id FROM u)"),
            sql_shape("SELECT * FROM t WHERE id IN ($1)")
        );
    }

    #[test]
    fn quoted_names_are_kept_and_unfinished_text_still_has_a_shape() {
        assert_eq!(sql_shape(r#"SELECT "Title" FROM "Books""#), r#"select "Title" from "Books""#);
        assert_eq!(sql_shape("SELECT 'open"), "select …");
    }
}
