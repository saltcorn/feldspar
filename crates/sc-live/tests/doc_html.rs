//! A collaborative document as HTML (TODO-pdf PD1.7): `CollabDoc::html`, what
//! `live.document(…).html()` answers.
//!
//! The documents are built with `yrs` the way `y-prosemirror` stores TipTap's:
//! an element per node, named as ProseMirror names it, and marks as formatting
//! on the text. One is the document the JavaScript `yjs` package recorded
//! (`fixtures/yjs_updates.json`), so the marks are read as a real editor writes
//! them.

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sc_live::doc::{CollabDoc, DocShape, RootKind};
use yrs::types::xml::XmlFragment;
use yrs::{Any, Doc, ReadTxn, Text, Transact, Xml, XmlElementPrelim, XmlElementRef, XmlTextPrelim};

/// Marks, as `y-prosemirror` writes them: a mark's name to its attributes
/// (an empty map for one with none).
fn marks(list: &[(&str, Any)]) -> HashMap<Arc<str>, Any> {
    list.iter()
        .map(|(name, value)| (Arc::from(*name), value.clone()))
        .collect()
}

fn none() -> Any {
    Any::Map(Arc::new(HashMap::new()))
}

fn href(url: &str) -> Any {
    Any::Map(Arc::new(
        [("href".to_owned(), Any::String(Arc::from(url)))]
            .into_iter()
            .collect(),
    ))
}

/// Build a document under root `default` with `build`, and load it as a
/// server's room would.
fn tiptap(build: impl FnOnce(&mut yrs::TransactionMut, &yrs::XmlFragmentRef)) -> CollabDoc {
    let doc = Doc::new();
    let root = doc.get_or_insert_xml_fragment("default");
    {
        let mut txn = doc.transact_mut();
        build(&mut txn, &root);
    }
    let state = doc
        .transact()
        .encode_state_as_update_v1(&yrs::StateVector::default());
    CollabDoc::load(DocShape::new("default", RootKind::Xml), Some(&state)).unwrap()
}

/// A child element of `parent` with `attrs`.
fn element(
    txn: &mut yrs::TransactionMut,
    parent: &impl XmlFragment,
    tag: &str,
    attrs: &[(&str, &str)],
) -> XmlElementRef {
    let e = parent.push_back(txn, XmlElementPrelim::empty(tag));
    for (k, v) in attrs {
        e.insert_attribute(txn, *k, *v);
    }
    e
}

/// A textblock `tag` holding `text`, unmarked.
fn textblock(
    txn: &mut yrs::TransactionMut,
    parent: &impl XmlFragment,
    tag: &str,
    attrs: &[(&str, &str)],
    text: &str,
) -> XmlElementRef {
    let e = element(txn, parent, tag, attrs);
    e.push_back(txn, XmlTextPrelim::new(text));
    e
}

#[test]
fn tiptaps_schema_is_written_as_escaped_html() {
    let doc = tiptap(|txn, root| {
        textblock(txn, root, "heading", &[("level", "2")], "Minutes <draft>");
        // A paragraph with marks, a link and a hard break.
        let p = element(txn, root, "paragraph", &[]);
        let text = p.push_back(txn, XmlTextPrelim::new(""));
        text.insert(txn, 0, "Present: ");
        text.insert_with_attributes(txn, 9, "Ada & Bob", marks(&[("bold", none())]));
        text.insert_with_attributes(
            txn,
            18,
            " minutes",
            marks(&[
                ("link", href("https://example.org/m?a=1&b=2")),
                ("italic", none()),
            ]),
        );
        p.push_back(txn, XmlElementPrelim::empty("hardBreak"));
        p.push_back(txn, XmlTextPrelim::new("next line"));
        // Lists, ordered from 3, with a nested bullet.
        let ol = element(txn, root, "orderedList", &[("start", "3")]);
        let li = element(txn, &ol, "listItem", &[]);
        textblock(txn, &li, "paragraph", &[], "Apologies");
        let ul = element(txn, &li, "bulletList", &[]);
        let inner = element(txn, &ul, "listItem", &[]);
        textblock(txn, &inner, "paragraph", &[], "Cy");
        // A task list.
        let tasks = element(txn, root, "taskList", &[]);
        let done = element(txn, &tasks, "taskItem", &[("checked", "true")]);
        textblock(txn, &done, "paragraph", &[], "Agree budget");
        // A table with a header and a spanning cell.
        let table = element(txn, root, "table", &[]);
        let head = element(txn, &table, "tableRow", &[]);
        let th = element(txn, &head, "tableHeader", &[("colspan", "2")]);
        textblock(txn, &th, "paragraph", &[], "Votes");
        let row = element(txn, &table, "tableRow", &[]);
        for n in ["For", "4"] {
            let td = element(txn, &row, "tableCell", &[("colspan", "1")]);
            textblock(txn, &td, "paragraph", &[], n);
        }
        // Quote, code, rule, image.
        let quote = element(txn, root, "blockquote", &[]);
        textblock(txn, &quote, "paragraph", &[], "So moved");
        textblock(
            txn,
            root,
            "codeBlock",
            &[("language", "sql")],
            "select 1 < 2;",
        );
        element(txn, root, "horizontalRule", &[]);
        element(
            txn,
            root,
            "image",
            &[("src", "logo.png"), ("alt", "The \"Trust\" logo")],
        );
    });
    assert_eq!(
        doc.html(),
        concat!(
            "<h2>Minutes &lt;draft&gt;</h2>",
            "<p>Present: <strong>Ada &amp; Bob</strong>",
            "<a href=\"https://example.org/m?a=1&amp;b=2\"><em> minutes</em></a>",
            "<br>next line</p>",
            "<ol start=\"3\"><li><p>Apologies</p><ul><li><p>Cy</p></li></ul></li></ol>",
            "<ul data-type=\"taskList\"><li data-type=\"taskItem\" data-checked=\"true\">",
            "<input type=\"checkbox\" disabled checked><p>Agree budget</p></li></ul>",
            "<table><tbody><tr><th colspan=\"2\"><p>Votes</p></th></tr>",
            "<tr><td><p>For</p></td><td><p>4</p></td></tr></tbody></table>",
            "<blockquote><p>So moved</p></blockquote>",
            "<pre><code class=\"language-sql\">select 1 &lt; 2;</code></pre>",
            "<hr>",
            "<img src=\"logo.png\" alt=\"The &quot;Trust&quot; logo\">",
        )
    );
}

#[test]
fn what_is_unknown_keeps_its_text_and_a_script_url_is_dropped() {
    let doc = tiptap(|txn, root| {
        // A node of some extension: a textblock, and a wrapper of blocks.
        textblock(txn, root, "callout", &[("tone", "warn")], "Mind the gap");
        let wrapper = element(txn, root, "details", &[]);
        textblock(txn, &wrapper, "paragraph", &[], "Inside");
        // A mark this does not know, and a link that is a script.
        let p = element(txn, root, "paragraph", &[]);
        let text = p.push_back(txn, XmlTextPrelim::new(""));
        text.insert_with_attributes(txn, 0, "glow", marks(&[("sparkle", none())]));
        text.insert_with_attributes(
            txn,
            4,
            " click",
            marks(&[("link", href("javascript:alert(1)"))]),
        );
        element(
            txn,
            root,
            "image",
            &[("src", "JavaScript:alert(1)"), ("alt", "x")],
        );
        // What an editor's user typed, as text.
        textblock(txn, root, "paragraph", &[], "<script>alert(1)</script>");
    });
    assert_eq!(
        doc.html(),
        concat!(
            "<p>Mind the gap</p>",
            "<p>Inside</p>",
            "<p>glow click</p>",
            "<img alt=\"x\">",
            "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>",
        )
    );
}

#[test]
fn a_document_yjs_wrote_reads_as_html_and_a_text_root_is_a_paragraph_a_line() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/yjs_updates.json")).unwrap();
    let state = STANDARD
        .decode(fixture["xml"]["state"].as_str().unwrap())
        .unwrap();
    let doc = CollabDoc::load(DocShape::new("default", RootKind::Xml), Some(&state)).unwrap();
    assert_eq!(
        doc.html(),
        "<h1>Notes</h1><p>First line, <strong>bold</strong></p>\
         <p>Second paragraph by Bob</p><p></p>"
    );

    let text = &fixture["text"];
    let state = STANDARD.decode(text["state"].as_str().unwrap()).unwrap();
    let doc = CollabDoc::load(
        DocShape::new(text["root"].as_str().unwrap(), RootKind::Text),
        Some(&state),
    )
    .unwrap();
    let expected: String = text["text"]
        .as_str()
        .unwrap()
        .split('\n')
        .map(|line| {
            format!(
                "<p>{}</p>",
                line.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            )
        })
        .collect();
    assert_eq!(doc.html(), expected);
}
