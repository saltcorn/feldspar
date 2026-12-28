//! `db.sql()` statements built from values (TODO-security-monitoring SM6.6).
//!
//! `db.sql(text, params)` sends `text` to the database as a statement and
//! `params` as its bound values. A value that reaches the statement as text
//! (``db.sql(`… where id = ${id}`)`` or `db.sql("… = '" + name + "'")`) is
//! SQL injection when the value comes from a caller, and the database cannot
//! tell a value from the statement. The `$1` form cannot be confused:
//! `db.sql("… where id = $1", [id])`.
//!
//! [`sql_built_from_values`] finds those two forms in a JavaScript code body,
//! for a save to warn about. It is a **scan, not a parse**. It skips comments,
//! strings and templates, and reads only the first argument of a call to a
//! method named `sql`. A statement held in a variable is not followed, and a
//! regular expression literal that contains `.sql(` can mislead it. That is
//! the right trade for advice, which a save shows and never refuses on:
//! a body that does not parse is the compile check's to report.

/// How a statement was built from values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlBuiltForm {
    /// A template literal with a `${…}` substitution.
    Template,
    /// A string joined with `+`.
    Concatenation,
}

/// One `db.sql()` call whose statement is built from values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlBuiltFromValues {
    /// The 1-based line of the call's `sql`.
    pub line: usize,
    /// How the statement was built.
    pub form: SqlBuiltForm,
}

impl SqlBuiltFromValues {
    /// The warning a save shows, naming the line and the `$1` form.
    pub fn message(&self) -> String {
        let how = match self.form {
            SqlBuiltForm::Template => "a template literal with `${…}`",
            SqlBuiltForm::Concatenation => "strings joined with `+`",
        };
        format!(
            "line {}: the statement given to `db.sql()` is built from {how}, so a value \
             becomes part of the SQL (SQL injection when it comes from a caller). Write the \
             statement as one constant and pass the values bound: \
             `db.sql(\"select * from books where owner = $1\", [owner])`",
            self.line
        )
    }
}

/// Every `db.sql()` call in `code` whose first argument is a template literal
/// with a substitution, or a `+` concatenation (see the module docs).
pub fn sql_built_from_values(code: &str) -> Vec<SqlBuiltFromValues> {
    let b = code.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = line_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => i = comment_end(b, i),
            b'\'' | b'"' => i = string_end(b, i),
            b'`' => i = template_end(b, i).0,
            c if is_ident(c) => {
                let start = i;
                while i < b.len() && is_ident(b[i]) {
                    i += 1;
                }
                if &b[start..i] == b"sql"
                    && after_dot(b, start)
                    && let Some(open) = skip_space(b, i).filter(|&at| b.get(at) == Some(&b'('))
                    && let Some(form) = first_argument(b, open + 1)
                {
                    let line = 1 + b[..start].iter().filter(|&&c| c == b'\n').count();
                    found.push(SqlBuiltFromValues { line, form });
                }
            }
            _ => i += 1,
        }
    }
    found
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// Whether the identifier at `start` follows a `.` (or `?.`), so it is a
/// method name rather than a variable.
fn after_dot(b: &[u8], start: usize) -> bool {
    let mut j = start;
    while j > 0 && b[j - 1].is_ascii_whitespace() {
        j -= 1;
    }
    j > 0 && b[j - 1] == b'.' && !(j > 1 && b[j - 2] == b'.')
}

/// The first byte at or after `i` that is not whitespace or a comment.
fn skip_space(b: &[u8], mut i: usize) -> Option<usize> {
    loop {
        match b.get(i)? {
            c if c.is_ascii_whitespace() => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => i = line_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => i = comment_end(b, i),
            _ => return Some(i),
        }
    }
}

/// How the argument starting at `i` (just past the call's `(`) is built from
/// values, if it is: read up to the `,` or `)` that ends it.
fn first_argument(b: &[u8], mut i: usize) -> Option<SqlBuiltForm> {
    let mut depth = 0usize;
    let mut form = None;
    // Whether the last token could end an operand, so a `+` after it is binary.
    let mut operand = false;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = line_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => i = comment_end(b, i),
            b'\'' | b'"' => {
                i = string_end(b, i);
                operand = true;
            }
            b'`' => {
                let (end, substituted) = template_end(b, i);
                if substituted && depth == 0 {
                    form.get_or_insert(SqlBuiltForm::Template);
                }
                i = end;
                operand = true;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
                operand = false;
            }
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return form;
                }
                depth -= 1;
                i += 1;
                operand = true;
            }
            b',' if depth == 0 => return form,
            b'+' if b.get(i + 1) == Some(&b'+') => {
                i += 2;
            }
            b'+' if b.get(i + 1) == Some(&b'=') => {
                i += 2;
                operand = false;
            }
            b'+' => {
                if operand && depth == 0 {
                    form = Some(SqlBuiltForm::Concatenation);
                }
                i += 1;
                operand = false;
            }
            c if c.is_ascii_whitespace() => i += 1,
            c if is_ident(c) || c == b'.' => {
                i += 1;
                operand = true;
            }
            _ => {
                i += 1;
                operand = false;
            }
        }
    }
    form
}

fn line_end(b: &[u8], i: usize) -> usize {
    b[i..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |n| i + n)
}

fn comment_end(b: &[u8], i: usize) -> usize {
    b[i + 2..]
        .windows(2)
        .position(|w| w == b"*/")
        .map_or(b.len(), |n| i + 2 + n + 2)
}

/// Past the string literal opened at `i`.
fn string_end(b: &[u8], i: usize) -> usize {
    let quote = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == quote => return j + 1,
            b'\n' => return j,
            _ => j += 1,
        }
    }
    b.len()
}

/// Past the template literal opened at `i`, and whether it has a `${…}`.
fn template_end(b: &[u8], i: usize) -> (usize, bool) {
    let mut j = i + 1;
    let mut substituted = false;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'`' => return (j + 1, substituted),
            b'$' if b.get(j + 1) == Some(&b'{') => {
                substituted = true;
                j = substitution_end(b, j + 2);
            }
            _ => j += 1,
        }
    }
    (b.len(), substituted)
}

/// Past the `}` that closes a substitution whose body starts at `i`.
fn substitution_end(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = line_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => i = comment_end(b, i),
            b'\'' | b'"' => i = string_end(b, i),
            b'`' => i = template_end(b, i).0,
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' if depth == 0 => return i + 1,
            b'}' => {
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forms(code: &str) -> Vec<(usize, SqlBuiltForm)> {
        sql_built_from_values(code)
            .into_iter()
            .map(|f| (f.line, f.form))
            .collect()
    }

    #[test]
    fn a_statement_built_from_a_template_or_a_concatenation_is_found() {
        let code = "const owner = row.owner;\n\
                    const a = await db.sql(`select * from books where owner = '${owner}'`);\n\
                    const b = await db.sql(\"select * from books where owner = '\" + owner + \"'\", []);\n\
                    const c = await db\n  .sql(\n    'select ' + cols + ' from books');\n";
        assert_eq!(
            forms(code),
            vec![
                (2, SqlBuiltForm::Template),
                (3, SqlBuiltForm::Concatenation),
                (5, SqlBuiltForm::Concatenation),
            ]
        );
        let message = sql_built_from_values(code)[0].message();
        assert!(message.starts_with("line 2:"), "{message}");
        assert!(message.contains("$1"), "{message}");
    }

    #[test]
    fn a_constant_statement_with_bound_values_is_not() {
        let code = "// db.sql(`x ${y}`) in a comment\n\
                    const s = \"db.sql('a' + b)\";\n\
                    await db.sql(\"select * from books where owner = $1 and pages > $2\", [owner, n + 1]);\n\
                    await db.sql(`select title\n  from books where id = any($1)`, [ids]);\n\
                    await db.sql(query, [`${owner}`]);\n\
                    const t = `${db.sql(\"select 1\")}`;\n\
                    const total = sql + 1;\n";
        assert_eq!(forms(code), vec![]);
    }

    #[test]
    fn only_the_top_level_of_the_argument_is_read() {
        // A statement assembled by a call inside the argument is not followed:
        // the scan reads the argument's own top level, where a `+` or a
        // substituted template is the statement itself.
        assert_eq!(
            forms("db.sql(['select 1', `where id = ${id}`].join(' '))"),
            vec![]
        );
        assert_eq!(
            forms("db.sql(prefix + `where id = ${id}`)"),
            vec![(1, SqlBuiltForm::Concatenation)]
        );
    }
}
