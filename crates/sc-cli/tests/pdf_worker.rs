//! `feldspar pdf-worker` (TODO-pdf PD2.1): uploaded PDFs are read in a child
//! of the real binary, and a file that eats memory, runs past the deadline or
//! kills its reader is an error that says so — the server goes on.
#![cfg(unix)]

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use sc_pdf::{Input, PdfWorker};

fn feldspar() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_feldspar"))
}

/// A one-page PDF with `extra` objects beside its page, written with a plain
/// cross-reference table so every one of them is read.
fn pdf_with(extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>".to_vec(),
    ];
    objects.extend(extra.iter().cloned());
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for at in offsets {
        out.extend(format!("{at:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

/// An object stream whose `content` is deflated: small on disk, as large as
/// it likes once read.
fn object_stream(objects: usize, first: usize, content: &[u8]) -> Vec<u8> {
    let mut deflate = ZlibEncoder::new(Vec::new(), Compression::best());
    deflate.write_all(content).unwrap();
    let packed = deflate.finish().unwrap();
    let mut body = format!(
        "<< /Type /ObjStm /N {objects} /First {first} /Filter /FlateDecode /Length {} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend(packed);
    body.extend(b"\nendstream");
    body
}

fn input(label: &str, bytes: Vec<u8>) -> Input {
    Input {
        label: label.to_owned(),
        bytes,
    }
}

#[tokio::test]
async fn a_good_file_is_read_in_the_child() {
    let worker = PdfWorker::child(feldspar());
    assert!(worker.isolated());
    let answer = worker
        .inspect(
            vec![input("good.pdf", pdf_with(&[]))],
            Instant::now() + Duration::from_secs(60),
        )
        .await
        .unwrap();
    assert!(answer[0].pdf, "{answer:?}");
    assert_eq!(answer[0].pages, Some(1));
}

/// PD6: text and thumbnails are read in the child too, with hayro.
#[tokio::test]
async fn text_and_a_thumbnail_are_read_in_the_child() {
    let content = b"BT /F1 12 Tf 72 700 Td (Minutes) Tj ET BT /F1 12 Tf 200 700 Td (2026) Tj ET";
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend(content);
    stream.extend(b"\nendstream");
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
          /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_vec(),
        stream,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend(format!("{} 0 obj\n", i + 1).bytes());
        bytes.extend(body);
        bytes.extend(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for at in offsets {
        bytes.extend(format!("{at:010} 00000 n \n").bytes());
    }
    bytes.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    let worker = PdfWorker::child(feldspar());
    let deadline = Instant::now() + Duration::from_secs(60);
    let text = worker
        .text(input("minutes.pdf", bytes.clone()), None, deadline)
        .await
        .unwrap();
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].page, 1);
    assert_eq!(text[0].text, "Minutes 2026");
    let (png, answer) = worker
        .thumbnail(input("minutes.pdf", bytes), 1, 102, deadline)
        .await
        .unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!((answer.width, answer.height), (102, 132));
    let error = worker
        .text(
            input("scan.docx", b"PK\x03\x04word/document.xml".to_vec()),
            None,
            deadline,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("scan.docx"), "{error}");
    assert!(error.contains("Word document"), "{error}");
}

/// An array of 40 million zeros: 80 MB deflated to a few hundred KB, well
/// under the parser's own 256 MB bound on a stream, and gigabytes once each
/// zero is an object. The child runs out of its gigabyte, not the server.
/// PD3: stamping, where the pack holds uploads, is done in the child too.
#[tokio::test]
async fn a_pack_is_stamped_in_the_child() {
    let worker = PdfWorker::child(feldspar());
    let (bytes, answer) = worker
        .stamp(
            pdf_with(&[]),
            pdf_with(&[]),
            vec![0],
            sc_pdf::Describe {
                title: Some("Stamped".to_owned()),
                ..Default::default()
            },
            Instant::now() + Duration::from_secs(60),
        )
        .await
        .unwrap();
    assert_eq!(answer.pages, 1);
    assert!(bytes.starts_with(b"%PDF-"));
    let err = worker
        .stamp(
            pdf_with(&[]),
            pdf_with(&[]),
            vec![0, 0],
            sc_pdf::Describe::default(),
            Instant::now() + Duration::from_secs(60),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("not the 2 pages to stamp"), "{err}");
}

/// PD4.4: the room for a seal is made in the child, which parses the pack;
/// the key stays here and fills it in.
#[tokio::test]
async fn the_room_for_a_seal_is_made_in_the_child() {
    let worker = PdfWorker::child(feldspar());
    let (signer, _) = sc_pdf::Signer::generate("Worker test", chrono::Utc::now()).unwrap();
    let at = chrono::Utc::now().fixed_offset();
    let (prepared, space) = worker
        .prepare_seal(
            pdf_with(&[]),
            signer.reserve(),
            at,
            Instant::now() + Duration::from_secs(60),
        )
        .await
        .unwrap();
    let sealed = sc_pdf::fill_seal(prepared, space, &signer).unwrap();
    let seals = sc_pdf::seals(&sealed);
    assert_eq!(seals.len(), 1);
    assert!(seals[0].intact, "{:?}", seals[0]);
    let err = worker
        .prepare_seal(
            b"not a pdf".to_vec(),
            signer.reserve(),
            at,
            Instant::now() + Duration::from_secs(60),
        )
        .await
        .unwrap_err();
    assert!(!err.to_string().is_empty());
}

#[tokio::test]
async fn a_file_that_exhausts_memory_is_refused_by_name() {
    let mut content = b"4 0 [".to_vec();
    let first = 4;
    content.extend(std::iter::repeat_n(b"0 ".as_slice(), 40_000_000).flatten());
    content.extend(b"]");
    let bomb = pdf_with(&[object_stream(1, first, &content)]);
    assert!(bomb.len() < 4 << 20, "{} bytes", bomb.len());

    let started = Instant::now();
    let error = PdfWorker::child(feldspar())
        .inspect(
            vec![input("good.pdf", pdf_with(&[])), input("bomb.pdf", bomb)],
            Instant::now() + Duration::from_secs(120),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("pdf.inspect: the PDF worker ran out of the 1024 MB of memory it may use while reading bomb.pdf"),
        "{error}"
    );
    eprintln!("refused in {:?}", started.elapsed());
}

/// Hundreds of streams of spaces, each 32 MB once inflated: little memory at
/// a time, and many seconds of work. The child is stopped at the deadline.
#[tokio::test]
async fn a_file_that_runs_past_the_deadline_is_stopped() {
    let spaces = vec![b' '; 32 << 20];
    let one = object_stream(0, 0, &spaces);
    let slow = pdf_with(&vec![one; 500]);

    let started = Instant::now();
    let error = PdfWorker::child(feldspar())
        .inspect(
            vec![input("slow.pdf", slow)],
            Instant::now() + Duration::from_millis(500),
        )
        .await
        .unwrap_err()
        .to_string();
    let took = started.elapsed();
    assert!(
        error.contains("pdf.inspect: the PDF work ran past the code body's time"),
        "{error}"
    );
    assert!(error.contains("timeout_ms"), "{error}");
    assert!(took < Duration::from_secs(10), "stopped after {took:?}");
}

/// No file this parser reads is known to crash it (the pdf.js corpus does
/// not), so the child that crashes is a stand-in: it says what it is reading,
/// as the worker does, and dies of a signal, as a parser that overflowed its
/// stack would.
#[tokio::test]
async fn a_worker_that_crashes_is_an_error_naming_the_file() {
    let dir = std::env::temp_dir().join(format!("feldspar-pdf-crash-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("crashing-worker");
    std::fs::write(
        &script,
        "#!/bin/sh\necho 'working on: crash.pdf' >&2\nkill -SEGV $$\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let error = PdfWorker::child(script)
        .inspect(
            vec![input("crash.pdf", pdf_with(&[]))],
            Instant::now() + Duration::from_secs(30),
        )
        .await
        .unwrap_err()
        .to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        error.contains("pdf.inspect: the PDF worker crashed while reading crash.pdf (signal 11)"),
        "{error}"
    );
}

/// The worker's job is a file name in its own directory, never a path.
#[test]
fn the_child_reads_only_files_in_its_directory() {
    let dir = std::env::temp_dir().join(format!("feldspar-pdf-job-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    #[allow(
        clippy::disallowed_methods,
        reason = "test fixture: runs the binary under test"
    )]
    let output =
        std::process::Command::new(feldspar())
            .args(["pdf-worker", dir.to_str().unwrap()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                child.stdin.take().unwrap().write_all(
                    br#"{"op":"inspect","files":[{"file":"../etc/passwd","label":"x"}]}"#,
                )?;
                child.wait_with_output()
            })
            .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        reply["error"], "invalid: x: not a file of the job",
        "{reply}"
    );
}
