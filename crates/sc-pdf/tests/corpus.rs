//! The pdf.js test corpus, merged file by file (TODO-pdf PD2.6). Ignored: it
//! needs the corpus, a directory of PDFs named by `SC_PDF_CORPUS`:
//!
//! ```sh
//! git clone --depth 1 --filter=blob:none --sparse https://github.com/mozilla/pdf.js
//! git -C pdf.js sparse-checkout set test/pdfs
//! SC_PDF_CORPUS=$PWD/pdf.js/test/pdfs cargo test -p sc-pdf --test corpus -- --ignored --nocapture
//! ```
//!
//! Each file is inspected, then merged with a one-page part after it (so its
//! pages, tags and outline are joined with another's, not just copied). A
//! merge counts as right when the pack has the file's pages plus one, the
//! file's pages as `lopdf` counts them where it can. It prints a summary, the
//! failures by reason, and fails on a panic.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use sc_pdf::{Finish, Part, inspect, merge, page_count};

fn one_page() -> Vec<u8> {
    let body = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in body.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(b"xref\n0 4\n0000000000 65535 f \n");
    for at in offsets {
        out.extend(format!("{at:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").bytes());
    out
}

/// The reason in an error, without the file's own details: what to group by.
fn reason(error: &str) -> String {
    let error = error.split_once(": ").map_or(error, |(_, rest)| rest);
    let error = error
        .split_once("corpus-file: ")
        .map_or(error, |(_, rest)| rest);
    error
        .split(['(', ':'])
        .next()
        .unwrap_or(error)
        .trim()
        .to_owned()
}

#[test]
#[ignore = "needs the pdf.js corpus in SC_PDF_CORPUS"]
fn the_pdfjs_corpus_merges() {
    let Ok(dir) = std::env::var("SC_PDF_CORPUS") else {
        panic!("set SC_PDF_CORPUS to a directory of PDFs, such as pdf.js's test/pdfs");
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    files.sort();
    let filler = one_page();
    std::panic::set_hook(Box::new(|_| {}));

    let mut tally: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut unread: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut wrong = Vec::new();
    let mut panics = Vec::new();
    let mut slow = Vec::new();
    let started = Instant::now();
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(path).unwrap();
        let began = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let seen = inspect(&bytes);
            if !seen.pdf {
                return ("not read", seen.reason.unwrap_or(seen.what));
            }
            if seen.encrypted {
                return ("encrypted", String::new());
            }
            let parts = [
                Part {
                    id: "file",
                    title: Some("The file"),
                    label: "corpus-file",
                    bytes: &bytes,
                },
                Part {
                    id: "filler",
                    title: Some("Filler"),
                    label: "filler",
                    bytes: &filler,
                },
            ];
            match merge(&parts, &Finish::default()) {
                Err(e) => ("failed", e.to_string()),
                Ok(merged) => {
                    let expected = page_count(&bytes).ok().filter(|n| *n > 0).or(seen.pages);
                    match expected {
                        Some(n) if n + 1 != merged.finished.pages => (
                            "wrong count",
                            format!("{} pages, expected {}", merged.finished.pages, n + 1),
                        ),
                        _ => ("merged", String::new()),
                    }
                }
            }
        }));
        let took = began.elapsed();
        if took > Duration::from_secs(10) {
            slow.push(format!("{name} ({took:?})"));
        }
        match outcome {
            Err(_) => panics.push(name),
            Ok((kind, detail)) => {
                *tally.entry(kind).or_default() += 1;
                match kind {
                    "failed" => failures.entry(reason(&detail)).or_default().push(name),
                    "not read" => unread.entry(reason(&detail)).or_default().push(name),
                    "wrong count" => wrong.push(format!("{name}: {detail}")),
                    _ => {}
                }
            }
        }
    }
    let _ = std::panic::take_hook();

    println!("{} files in {:?}", files.len(), started.elapsed());
    for (kind, n) in &tally {
        println!("  {kind}: {n}");
    }
    println!("  panicked: {}", panics.len());
    for (why, names) in &failures {
        println!("failed, {why}: {} ({})", names.len(), names.join(", "));
    }
    for (why, names) in &unread {
        println!("not read, {why}: {} ({})", names.len(), names.join(", "));
    }
    for line in &wrong {
        println!("wrong count: {line}");
    }
    for line in &slow {
        println!("slow: {line}");
    }
    assert!(panics.is_empty(), "panicked on {panics:?}");
}
