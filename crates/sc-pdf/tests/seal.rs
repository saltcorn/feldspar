//! The digital seal (TODO-pdf PD4.3, PD4.4, PD4.5): files sealed here and
//! checked by OpenSSL, which knows nothing of this crate; a changed byte, an
//! update after the seal, and PKCS#12 files written by OpenSSL itself, in
//! its modern and its legacy encryption. veraPDF over a sealed render is
//! `sc-server`'s `pdf_archival`.
//!
//! The OpenSSL checks skip where `openssl` is not on the path.

// The helpers below are not `#[test]`s, which `allow-unwrap-in-tests` covers.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: runs openssl and verapdf, which know nothing of this code, to check its files"
)]

use chrono::{DateTime, FixedOffset, Utc};
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use sc_pdf::{SealSpace, Signer, fill_seal, prepare_seal, seal, seals};
use std::path::{Path, PathBuf};
use std::process::Command;

fn at() -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339("2026-12-31T10:00:00+01:00").unwrap()
}

/// A one-page document, tagged or not, with a link already on the page, and
/// written with a classic table or a cross-reference stream.
fn made(tagged: bool, modern: bool) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();
    let ops = vec![
        Operation::new("BDC", vec!["P".into(), dictionary! { "MCID" => 0 }.into()]),
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
        Operation::new("Td", vec![72.into(), 700.into()]),
        Operation::new("Tj", vec![Object::string_literal("Minutes")]),
        Operation::new("ET", vec![]),
        Operation::new("EMC", vec![]),
    ];
    let content = doc.add_object(Stream::new(
        dictionary! {},
        Content { operations: ops }.encode().unwrap(),
    ));
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        "F" => 4,
    });
    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            "Annots" => vec![link.into()], "StructParents" => 0,
        }),
    );
    doc.objects.insert(
        pages_id,
        Object::Dictionary(
            dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 },
        ),
    );
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
    if tagged {
        let root_id = doc.new_object_id();
        let doc_el = doc.new_object_id();
        let p = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => doc_el, "Pg" => page_id, "K" => 0,
        });
        doc.objects.insert(
            doc_el,
            Object::Dictionary(dictionary! {
                "Type" => "StructElem", "S" => "Document", "P" => root_id, "K" => vec![p.into()],
            }),
        );
        let nums =
            doc.add_object(dictionary! { "Nums" => vec![0.into(), vec![Object::from(p)].into()] });
        doc.objects.insert(
            root_id,
            Object::Dictionary(dictionary! {
                "Type" => "StructTreeRoot", "K" => doc_el, "ParentTree" => nums, "ParentTreeNextKey" => 1,
            }),
        );
        catalog.set("StructTreeRoot", root_id);
        catalog.set("MarkInfo", dictionary! { "Marked" => true });
    }
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", catalog);
    let id = Object::String(
        b"0123456789abcdef".to_vec(),
        lopdf::StringFormat::Hexadecimal,
    );
    doc.trailer.set("ID", vec![id.clone(), id]);
    let mut bytes = Vec::new();
    if modern {
        doc.save_modern(&mut bytes).unwrap();
    } else {
        doc.save_to(&mut bytes).unwrap();
    }
    bytes
}

fn signer() -> Signer {
    Signer::generate("Riverside Housing Co-op", Utc::now())
        .unwrap()
        .0
}

fn openssl() -> Option<&'static str> {
    Command::new("openssl")
        .arg("version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| "openssl")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sc-pdf-seal-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The `/ByteRange` and the decoded `/Contents` of the file's last seal, read
/// as plain text, not through this crate.
fn byte_range(bytes: &[u8]) -> ([usize; 4], Vec<u8>) {
    let key = b"/ByteRange[";
    let at = bytes.windows(key.len()).rposition(|w| w == key).unwrap() + key.len();
    let end = bytes[at..].iter().position(|b| *b == b']').unwrap() + at;
    let n: Vec<usize> = std::str::from_utf8(&bytes[at..end])
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let hex = std::str::from_utf8(&bytes[n[1] + 1..n[2] - 1]).unwrap();
    let der: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    ([n[0], n[1], n[2], n[3]], der)
}

/// Whether OpenSSL says the file's last seal is a valid signature by `cert`
/// over what its byte range covers.
fn openssl_verifies(dir: &Path, bytes: &[u8], cert_pem: &str) -> bool {
    let ([_, b, c, d], cms) = byte_range(bytes);
    let mut signed = bytes[..b].to_vec();
    signed.extend_from_slice(&bytes[c..c + d]);
    std::fs::write(dir.join("signed.bin"), signed).unwrap();
    // The gap is zero-padded past the DER: write only the DER.
    let len = match cms[1] {
        n if n < 0x80 => 2 + n as usize,
        n => {
            let k = (n & 0x7f) as usize;
            2 + k
                + cms[2..2 + k]
                    .iter()
                    .fold(0usize, |acc, b| (acc << 8) | *b as usize)
        }
    };
    std::fs::write(dir.join("sig.der"), &cms[..len]).unwrap();
    std::fs::write(dir.join("cert.pem"), cert_pem).unwrap();
    let out = Command::new("openssl")
        .args([
            "cms",
            "-verify",
            "-binary",
            "-inform",
            "DER",
            "-purpose",
            "any",
            "-partial_chain",
        ])
        .arg("-in")
        .arg(dir.join("sig.der"))
        .arg("-content")
        .arg(dir.join("signed.bin"))
        .arg("-CAfile")
        .arg(dir.join("cert.pem"))
        .args(["-out", "/dev/null"])
        .output()
        .unwrap();
    if !out.status.success() {
        eprintln!("{}", String::from_utf8_lossy(&out.stderr));
    }
    out.status.success()
}

#[test]
fn a_sealed_file_verifies_and_keeps_what_was_there() {
    let signer = signer();
    for (tagged, modern) in [(true, false), (false, false), (true, true)] {
        let before = made(tagged, modern);
        let sealed = seal(&before, &signer, &at()).unwrap();
        assert!(
            sealed.starts_with(&before),
            "an incremental update keeps every byte"
        );
        assert!(sealed.ends_with(b"%%EOF\n"));

        let ([a, b, c, d], _) = byte_range(&sealed);
        assert_eq!(
            (a, c + d),
            (0, sealed.len()),
            "the range covers all but the gap"
        );
        assert_eq!(sealed[b], b'<');
        assert_eq!(sealed[c - 1], b'>');

        let doc = Document::load_mem(&sealed).unwrap();
        let catalog = doc.catalog().unwrap();
        let form = catalog.get(b"AcroForm").unwrap().as_dict().unwrap();
        assert_eq!(form.get(b"SigFlags").unwrap().as_i64().unwrap(), 3);
        let page = doc
            .get_dictionary(*doc.get_pages().values().next().unwrap())
            .unwrap();
        let annots = page.get(b"Annots").unwrap().as_array().unwrap();
        assert_eq!(annots.len(), 2, "the link is kept and the widget added");
        let widget = doc
            .get_dictionary(annots[1].as_reference().unwrap())
            .unwrap();
        assert_eq!(widget.get(b"FT").unwrap().as_name().unwrap(), b"Sig");
        assert_eq!(widget.get(b"F").unwrap().as_i64().unwrap(), 132);

        if tagged {
            // The widget is a Form's, under the Document, and in the parent tree.
            let key = widget.get(b"StructParent").unwrap().as_i64().unwrap();
            assert_eq!(key, 1);
            let tree = doc
                .get_dictionary(
                    catalog
                        .get(b"StructTreeRoot")
                        .unwrap()
                        .as_reference()
                        .unwrap(),
                )
                .unwrap();
            assert_eq!(tree.get(b"ParentTreeNextKey").unwrap().as_i64().unwrap(), 2);
            let nums = doc
                .get_dictionary(tree.get(b"ParentTree").unwrap().as_reference().unwrap())
                .unwrap()
                .get(b"Nums")
                .unwrap()
                .as_array()
                .unwrap();
            assert_eq!(nums.len(), 4);
            let form_el = doc.get_dictionary(nums[3].as_reference().unwrap()).unwrap();
            assert_eq!(form_el.get(b"S").unwrap().as_name().unwrap(), b"Form");
            let parent = doc
                .get_dictionary(form_el.get(b"P").unwrap().as_reference().unwrap())
                .unwrap();
            assert_eq!(parent.get(b"S").unwrap().as_name().unwrap(), b"Document");
            assert_eq!(parent.get(b"K").unwrap().as_array().unwrap().len(), 2);
        } else {
            assert!(widget.get(b"StructParent").is_err());
        }

        let found = seals(&sealed);
        assert_eq!(found.len(), 1);
        let check = &found[0];
        assert!(check.intact, "{:?}", check.problem);
        assert!(!check.changed_since);
        assert_eq!(check.by, "Riverside Housing Co-op");
        assert_eq!(check.at.as_deref(), Some("D:20261231100000+01'00'"));
        assert!(check.certificate.as_ref().unwrap().self_signed);

        if openssl().is_some() {
            let dir = scratch("verify");
            let pem = sc_pdf::pem_of(signer.chain());
            assert!(
                openssl_verifies(&dir, &sealed, &pem),
                "tagged {tagged}, modern {modern}"
            );
        }
    }
    assert!(seals(&made(true, false)).is_empty());
}

#[test]
fn a_changed_byte_breaks_the_seal_and_an_update_after_it_is_seen() {
    let signer = signer();
    let sealed = seal(&made(true, false), &signer, &at()).unwrap();

    // "Minutes" made "Minutez", inside the signed range.
    let at_text = sealed.windows(7).position(|w| w == b"Minutes").unwrap();
    let mut changed = sealed.clone();
    changed[at_text + 6] = b'z';
    let check = &seals(&changed)[0];
    assert!(!check.intact);
    assert_eq!(
        check.problem.as_deref(),
        Some("the sealed bytes have changed")
    );
    if openssl().is_some() {
        let dir = scratch("changed");
        assert!(!openssl_verifies(
            &dir,
            &changed,
            &sc_pdf::pem_of(signer.chain())
        ));
    }

    // An incremental update after the seal: still intact, but changed since.
    let mut later = sealed.clone();
    later.extend_from_slice(b"% a later update\n%%EOF\n");
    let check = &seals(&later)[0];
    assert!(check.intact, "{:?}", check.problem);
    assert!(check.changed_since);

    // Sealed twice: two seals, the first changed since the second was added.
    let twice = seal(&sealed, &signer, &at()).unwrap();
    let both = seals(&twice);
    assert_eq!(both.len(), 2);
    assert!(both.iter().all(|c| c.intact));
    assert!(both[0].changed_since);
    assert!(!both[1].changed_since);
}

#[test]
fn a_gap_that_is_not_where_it_was_said_is_not_filled() {
    let signer = signer();
    let (prepared, space) = prepare_seal(&made(false, false), signer.reserve(), &at()).unwrap();
    let moved = SealSpace {
        start: space.start + 2,
        end: space.end,
    };
    assert!(fill_seal(prepared.clone(), moved, &signer).is_err());
    let mut tampered = prepared.clone();
    tampered[space.start + 5] = b'1';
    assert!(fill_seal(tampered, space, &signer).is_err());
    assert!(fill_seal(prepared, space, &signer).is_ok());
}

/// A key and a self-signed certificate made by OpenSSL, exported as PKCS#12
/// with `extra` arguments (`-legacy`, …).
fn openssl_pkcs12(dir: &Path, key_args: &[&str], extra: &[&str]) -> (Vec<u8>, String) {
    let run = |args: &[&str]| {
        let out = Command::new("openssl")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let mut req = vec![
        "req",
        "-x509",
        "-nodes",
        "-days",
        "30",
        "-subj",
        "/CN=Clerk of the Co-op/O=Riverside",
    ];
    req.extend_from_slice(key_args);
    req.extend_from_slice(&["-keyout", "key.pem", "-out", "cert.pem"]);
    run(&req);
    let mut export = vec![
        "pkcs12",
        "-export",
        "-inkey",
        "key.pem",
        "-in",
        "cert.pem",
        "-out",
        "seal.p12",
        "-passout",
        "pass:s3cret é",
    ];
    export.extend_from_slice(extra);
    run(&export);
    (
        std::fs::read(dir.join("seal.p12")).unwrap(),
        std::fs::read_to_string(dir.join("cert.pem")).unwrap(),
    )
}

#[test]
fn pkcs12_files_openssl_writes_are_read_and_seal() {
    if openssl().is_none() {
        eprintln!("skipped: no openssl");
        return;
    }
    let rsa: &[&str] = &["-newkey", "rsa:2048"];
    let ec: &[&str] = &["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256"];
    let p384: &[&str] = &["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-384"];
    let cases: [(&str, &[&str], &[&str], &str); 5] = [
        ("modern", rsa, &[], "RSA-2048"),
        ("legacy", rsa, &["-legacy"], "RSA-2048"),
        ("sha256-mac", ec, &["-macalg", "sha256"], "ECDSA P-256"),
        ("p384", p384, &[], "ECDSA P-384"),
        (
            "aes128",
            rsa,
            &["-keypbe", "AES-128-CBC", "-certpbe", "AES-128-CBC"],
            "RSA-2048",
        ),
    ];
    for (name, key, extra, algorithm) in cases {
        let dir = scratch(name);
        let (p12, pem) = openssl_pkcs12(&dir, key, extra);
        let wrong = Signer::from_pkcs12(&p12, "not it").unwrap_err().to_string();
        assert!(wrong.contains("password is wrong"), "{name}: {wrong}");

        let (signer, pkcs8) =
            Signer::from_pkcs12(&p12, "s3cret é").unwrap_or_else(|e| panic!("{name}: {e}"));
        let cert = signer.certificate().unwrap();
        assert_eq!(cert.name, "Clerk of the Co-op", "{name}");
        assert_eq!(cert.algorithm, algorithm, "{name}");
        assert!(cert.self_signed);
        // What is kept loads again.
        Signer::from_parts(signer.chain().to_vec(), &pkcs8).unwrap();

        let sealed = seal(&made(true, false), &signer, &at()).unwrap();
        assert!(seals(&sealed)[0].intact, "{name}");
        assert!(openssl_verifies(&dir, &sealed, &pem), "{name}");
    }
}

#[test]
fn a_key_that_is_not_the_certificates_is_refused() {
    let (a, _) = Signer::generate("A", Utc::now()).unwrap();
    let (_, other_key) = Signer::generate("B", Utc::now()).unwrap();
    let err = Signer::from_parts(a.chain().to_vec(), &other_key)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not its key"), "{err}");
    let pem = sc_pdf::pem_of(a.chain());
    assert_eq!(sc_pdf::pem_certificates(&pem).unwrap(), a.chain());
    let cert = a.certificate().unwrap();
    assert_eq!(cert.algorithm, "RSA-2048");
    assert!(cert.not_after > Utc::now() + chrono::Duration::days(365 * 29));
}
