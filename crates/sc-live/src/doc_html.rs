//! A collaborative document as HTML (TODO-pdf PD1.7): what `live.document(…).html()`
//! answers, so a TipTap document can be printed (`pdf.render`) or mailed
//! without a second copy of its content in a template language.
//!
//! The walk follows TipTap's schema as `y-prosemirror` stores it: an element
//! per node, named as ProseMirror names it (`paragraph`, `heading` with
//! `level`, `bulletList`, `tableCell` with `colspan`, …), and the marks
//! (`bold`, `link` with `href`, …) as formatting on the text. Everything typed —
//! text and every attribute value — is escaped, so what comes out is markup the
//! document's editors cannot have written into: a `<script>` typed in a
//! paragraph is text. A node this does not know keeps its text (a paragraph,
//! or its children's blocks); a mark it does not know is left off its text. A
//! link or an image whose URL is a script (`javascript:`, `vbscript:`) keeps its
//! text and loses its URL.
//!
//! A `text` root (CodeMirror, Monaco) is plain text: a paragraph a line, which
//! is what its editors see (a line typed blank is an empty paragraph).

use std::collections::BTreeMap;

use yrs::types::text::YChange;
use yrs::types::xml::{XmlFragment, XmlOut};
use yrs::{GetString, ReadTxn, Text, Xml};

/// A `text` root's string as HTML: a paragraph a line.
pub(crate) fn text_html(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for line in text.split('\n') {
        out.push_str("<p>");
        escape(line.trim_end_matches('\r'), false, &mut out);
        out.push_str("</p>");
    }
    out
}

/// An `xml` root's children as HTML.
pub(crate) fn xml_html<T: ReadTxn>(children: impl Iterator<Item = XmlOut>, txn: &T) -> String {
    let mut out = String::new();
    for child in children {
        block(&child, txn, &mut out);
    }
    out
}

/// An element's attributes, by name, as strings.
fn attributes<T: ReadTxn>(e: &yrs::XmlElementRef, txn: &T) -> BTreeMap<String, String> {
    e.attributes(txn)
        .map(|(k, v)| (k.to_owned(), v.to_string(txn)))
        .filter(|(_, v)| !v.is_empty() && v != "null")
        .collect()
}

/// Write a block node.
fn block<T: ReadTxn>(node: &XmlOut, txn: &T, out: &mut String) {
    let e = match node {
        // Text straight under the root or a block: a paragraph of it.
        XmlOut::Text(_) => {
            out.push_str("<p>");
            inline(node, txn, out);
            out.push_str("</p>");
            return;
        }
        XmlOut::Fragment(f) => {
            for child in f.children(txn) {
                block(&child, txn, out);
            }
            return;
        }
        XmlOut::Element(e) => e,
    };
    let attrs = attributes(e, txn);
    let tag = e.tag().to_string();
    let children = |out: &mut String| {
        for child in e.children(txn) {
            block(&child, txn, out);
        }
    };
    let inlines = |out: &mut String| {
        for child in e.children(txn) {
            inline(&child, txn, out);
        }
    };
    match tag.as_str() {
        "paragraph" => wrap("p", &[], out, inlines),
        "heading" => {
            let level = attrs
                .get("level")
                .and_then(|l| whole(l))
                .map_or(1, |l| l.clamp(1, 6));
            wrap(&format!("h{level}"), &[], out, inlines);
        }
        "blockquote" => wrap("blockquote", &[], out, children),
        "bulletList" => wrap("ul", &[], out, children),
        "orderedList" => {
            let start = attrs
                .get("start")
                .and_then(|s| whole(s))
                .filter(|s| *s != 1)
                .map(|s| ("start", s.to_string()));
            wrap("ol", start.as_slice(), out, children);
        }
        "listItem" => wrap("li", &[], out, children),
        "taskList" => wrap("ul", &[("data-type", "taskList".to_owned())], out, children),
        "taskItem" => {
            let checked = attrs.get("checked").is_some_and(|c| c == "true");
            out.push_str(&format!(
                "<li data-type=\"taskItem\" data-checked=\"{checked}\"><input type=\"checkbox\" disabled{}>",
                if checked { " checked" } else { "" }
            ));
            children(out);
            out.push_str("</li>");
        }
        "codeBlock" => {
            let class = attrs
                .get("language")
                .map(|l| ("class", format!("language-{l}")));
            out.push_str("<pre>");
            wrap("code", class.as_slice(), out, |out| {
                for child in e.children(txn) {
                    plain(&child, txn, out);
                }
            });
            out.push_str("</pre>");
        }
        "horizontalRule" => out.push_str("<hr>"),
        "image" => image(&attrs, out),
        "table" => {
            out.push_str("<table><tbody>");
            children(out);
            out.push_str("</tbody></table>");
        }
        "tableRow" => wrap("tr", &[], out, children),
        "tableCell" | "tableHeader" => {
            let span = |name: &'static str| {
                attrs
                    .get(name)
                    .and_then(|s| whole(s))
                    .filter(|n| *n > 1)
                    .map(|n| (name, n.to_string()))
            };
            let spans: Vec<(&str, String)> = [span("colspan"), span("rowspan")]
                .into_iter()
                .flatten()
                .collect();
            let cell = if tag == "tableHeader" { "th" } else { "td" };
            wrap(cell, &spans, out, children);
        }
        "hardBreak" => out.push_str("<br>"),
        // Not a node of TipTap's: its text, as a paragraph if it holds text
        // (a textblock), or its children's blocks.
        _ => {
            let holds_text = e
                .children(txn)
                .any(|c| matches!(c, XmlOut::Text(_)) || is_break(&c));
            if holds_text {
                wrap("p", &[], out, inlines);
            } else {
                children(out);
            }
        }
    }
}

/// `<tag attrs…>`, what `inner` writes, `</tag>`.
fn wrap(tag: &str, attrs: &[(&str, String)], out: &mut String, inner: impl FnOnce(&mut String)) {
    out.push('<');
    out.push_str(tag);
    for (name, value) in attrs {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape(value, true, out);
        out.push('"');
    }
    out.push('>');
    inner(out);
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn is_break(node: &XmlOut) -> bool {
    matches!(node, XmlOut::Element(e) if e.tag().as_ref() == "hardBreak")
}

/// Write `<img>` from an `image` node's attributes.
fn image(attrs: &BTreeMap<String, String>, out: &mut String) {
    let mut list: Vec<(&str, String)> = Vec::new();
    if let Some(src) = attrs.get("src").filter(|s| safe_url(s)) {
        list.push(("src", src.clone()));
    }
    list.push(("alt", attrs.get("alt").cloned().unwrap_or_default()));
    if let Some(title) = attrs.get("title") {
        list.push(("title", title.clone()));
    }
    out.push_str("<img");
    for (name, value) in list {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape(&value, true, out);
        out.push('"');
    }
    out.push('>');
}

/// Whether `url` may be written into an `href` or `src`: anything but a
/// script.
fn safe_url(url: &str) -> bool {
    let scheme: String = url
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
        .take_while(|c| *c != ':' && *c != '/' && *c != '?' && *c != '#')
        .collect::<String>()
        .to_ascii_lowercase();
    let has_scheme = url
        .trim_start()
        .chars()
        .take_while(|c| *c != '/' && *c != '?' && *c != '#')
        .any(|c| c == ':');
    !(has_scheme && matches!(scheme.as_str(), "javascript" | "vbscript"))
}

/// The marks this writes, outermost first, with their tag.
const MARKS: [(&str, &str); 9] = [
    ("link", "a"),
    ("bold", "strong"),
    ("italic", "em"),
    ("underline", "u"),
    ("strike", "s"),
    ("code", "code"),
    ("subscript", "sub"),
    ("superscript", "sup"),
    ("highlight", "mark"),
];

/// Write an inline node: text with its marks, a hard break, an image, or the
/// inline content of something this does not know.
fn inline<T: ReadTxn>(node: &XmlOut, txn: &T, out: &mut String) {
    match node {
        XmlOut::Text(t) => {
            for chunk in t.diff(txn, YChange::identity) {
                let yrs::Out::Any(yrs::Any::String(s)) = &chunk.insert else {
                    continue;
                };
                let marks = chunk.attributes.as_deref();
                let mut open: Vec<&str> = Vec::new();
                for (mark, tag) in MARKS {
                    let Some(value) = marks.and_then(|m| m.get(mark)) else {
                        continue;
                    };
                    if matches!(value, yrs::Any::Null | yrs::Any::Bool(false)) {
                        continue;
                    }
                    if mark == "link" {
                        let href = match value {
                            yrs::Any::Map(m) => m.get("href").map(ToString::to_string),
                            _ => None,
                        }
                        .filter(|h| safe_url(h));
                        let Some(href) = href else { continue };
                        out.push_str("<a href=\"");
                        escape(&href, true, out);
                        out.push_str("\">");
                    } else {
                        out.push('<');
                        out.push_str(tag);
                        out.push('>');
                    }
                    open.push(tag);
                }
                escape(s, false, out);
                for tag in open.iter().rev() {
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                }
            }
        }
        XmlOut::Element(e) if e.tag().as_ref() == "hardBreak" => out.push_str("<br>"),
        XmlOut::Element(e) if e.tag().as_ref() == "image" => image(&attributes(e, txn), out),
        XmlOut::Element(e) => {
            for child in e.children(txn) {
                inline(&child, txn, out);
            }
        }
        XmlOut::Fragment(f) => {
            for child in f.children(txn) {
                inline(&child, txn, out);
            }
        }
    }
}

/// Write a code block's text, marks left off; a hard break is a newline.
fn plain<T: ReadTxn>(node: &XmlOut, txn: &T, out: &mut String) {
    match node {
        XmlOut::Text(t) => escape(&t.get_string(txn), false, out),
        XmlOut::Element(e) if e.tag().as_ref() == "hardBreak" => out.push('\n'),
        XmlOut::Element(e) => {
            for child in e.children(txn) {
                plain(&child, txn, out);
            }
        }
        XmlOut::Fragment(f) => {
            for child in f.children(txn) {
                plain(&child, txn, out);
            }
        }
    }
}

/// Escape `s` for HTML text, or for a double-quoted attribute.
fn escape(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\r' => {}
            '\n' | '\t' => out.push(c),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
}

/// A whole number as an attribute holds one: Yjs keeps a number as a float,
/// so `2` may read as `2` or `2.0`. Anything else is no number.
fn whole(s: &str) -> Option<i64> {
    let s = s.trim();
    s.parse::<i64>().ok().or_else(|| {
        let f = s.parse::<f64>().ok()?;
        if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 {
            format!("{f:.0}").parse().ok()
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_root_is_a_paragraph_a_line_escaped() {
        assert_eq!(text_html(""), "");
        assert_eq!(
            text_html("a <b>\n\nc & d"),
            "<p>a &lt;b&gt;</p><p></p><p>c &amp; d</p>"
        );
    }

    #[test]
    fn a_script_url_is_not_safe() {
        for bad in [
            "javascript:alert(1)",
            " JavaScript:x",
            "java\tscript:x",
            "vbscript:x",
        ] {
            assert!(!safe_url(bad), "{bad}");
        }
        for good in [
            "https://example.org/a",
            "/x.png",
            "logo.png",
            "#top",
            "mailto:a@b.c",
            "a/b:c",
        ] {
            assert!(safe_url(good), "{good}");
        }
    }
}
