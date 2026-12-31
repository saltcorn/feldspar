//! A digital seal (§10, TODO-pdf PD4.4): a PAdES B-B signature over the whole
//! file, added as an incremental update so that what was there is kept
//! byte for byte.
//!
//! Sealing comes in two steps, so a file strangers sent can be prepared in
//! the `pdf-worker` child while the key stays in the server:
//!
//! 1. [`prepare`] adds the signature's field, its widget and an empty
//!    `/Contents` sized for the signature, and says where the gap is
//!    ([`SealSpace`]). In a tagged file the widget is tagged too (a `Form`
//!    element), so a sealed file is still PDF/UA.
//! 2. [`fill`] checks the gap is where it was said to be, hashes everything
//!    but the gap, and writes a detached CMS signature into it.
//!
//! [`seals`] reads seals back (`pdf.inspect`, PD4.5): who sealed, when, and
//! whether the bytes are still the ones sealed and the file has changed
//! since.
//!
//! [`Signer`] is a certificate chain and its key: made here at first use
//! ([`Signer::generate`]), or read from what an administrator uploads
//! ([`Signer::from_pkcs12`]).

use crate::der::{self, Reader, context};
use crate::finish::text_string;
use aws_lc_rs::digest;
use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair, RsaKeyPair};
use chrono::{DateTime, FixedOffset, Utc};
use lopdf::{Dictionary, Document, Object, ObjectId};
use sc_error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;

/// The most bytes a signature may take. Its hex is in a PDF string, and
/// PDF/A-2 allows a string 32,767 bytes at most.
const MOST_SIGNATURE: usize = 16_000;

const SIGNED_DATA: &[u64] = &[1, 2, 840, 113549, 1, 7, 2];
const DATA: &[u64] = &[1, 2, 840, 113549, 1, 7, 1];
const CONTENT_TYPE: &[u64] = &[1, 2, 840, 113549, 1, 9, 3];
const MESSAGE_DIGEST: &[u64] = &[1, 2, 840, 113549, 1, 9, 4];
const SIGNING_CERTIFICATE_V2: &[u64] = &[1, 2, 840, 113549, 1, 9, 16, 2, 47];
const SHA256: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 2, 1];
const SHA384: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 2, 2];
const SHA512: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 2, 3];
const RSA_ENCRYPTION: &[u64] = &[1, 2, 840, 113549, 1, 1, 1];
const SHA256_WITH_RSA: &[u64] = &[1, 2, 840, 113549, 1, 1, 11];
const SHA384_WITH_RSA: &[u64] = &[1, 2, 840, 113549, 1, 1, 12];
const SHA512_WITH_RSA: &[u64] = &[1, 2, 840, 113549, 1, 1, 13];
const ECDSA_SHA256: &[u64] = &[1, 2, 840, 10045, 4, 3, 2];
const ECDSA_SHA384: &[u64] = &[1, 2, 840, 10045, 4, 3, 3];
const EC_PUBLIC_KEY: &[u64] = &[1, 2, 840, 10045, 2, 1];
const P256: &[u64] = &[1, 2, 840, 10045, 3, 1, 7];
const P384: &[u64] = &[1, 3, 132, 0, 34];

// ---------------------------------------------------------------------------
// The signer

enum Key {
    Rsa(RsaKeyPair),
    P256(EcdsaKeyPair),
    P384(EcdsaKeyPair),
}

/// A certificate chain, its first the signer's own, and that certificate's
/// private key.
pub struct Signer {
    chain: Vec<Vec<u8>>,
    key: Key,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer")
            .field("certificates", &self.chain.len())
            .finish_non_exhaustive()
    }
}

/// What a certificate says, for a person to read (the Settings page,
/// `pdf.inspect`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Certificate {
    /// Who it names, as `CN=…, O=…`.
    pub subject: String,
    /// The subject's common name, or the whole subject when it has none.
    pub name: String,
    pub issuer: String,
    /// Its serial number, in hex.
    pub serial: String,
    pub not_before: DateTime<Utc>,
    pub not_after: DateTime<Utc>,
    /// The SHA-256 of its DER, in hex: its fingerprint.
    pub sha256: String,
    /// Issued by itself, so no reader will know it until told to trust it.
    pub self_signed: bool,
    /// `RSA-2048`, `ECDSA P-256`, …
    pub algorithm: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn bad_certificate(what: impl std::fmt::Display) -> Error {
    Error::invalid(format!("the certificate will not do: {what}"))
}

impl Certificate {
    /// The description of the DER certificate `der`.
    pub fn read(der: &[u8]) -> Result<Certificate> {
        let (_, cert) = x509_parser::parse_x509_certificate(der)
            .map_err(|e| bad_certificate(format!("it is not an X.509 certificate ({e})")))?;
        let utc = |t: x509_parser::time::ASN1Time| {
            DateTime::<Utc>::from_timestamp(t.timestamp(), 0).unwrap_or_default()
        };
        let subject = cert.subject().to_string();
        let name = cert
            .subject()
            .iter_common_name()
            .next()
            .and_then(|cn| cn.as_str().ok())
            .map(str::to_string)
            .unwrap_or_else(|| subject.clone());
        Ok(Certificate {
            name,
            subject,
            issuer: cert.issuer().to_string(),
            serial: hex(cert.raw_serial()),
            not_before: utc(cert.validity().not_before),
            not_after: utc(cert.validity().not_after),
            sha256: hex(digest::digest(&digest::SHA256, der).as_ref()),
            self_signed: cert.subject().as_raw() == cert.issuer().as_raw(),
            algorithm: algorithm_name(cert.public_key()),
        })
    }
}

fn algorithm_name(spki: &x509_parser::x509::SubjectPublicKeyInfo<'_>) -> String {
    let oid = spki.algorithm.algorithm.to_id_string();
    if oid == "1.2.840.113549.1.1.1" {
        // The modulus is the first INTEGER of the RSAPublicKey.
        let bits = Reader::new(&spki.subject_public_key.data)
            .expect(der::SEQUENCE)
            .and_then(|seq| seq.children().expect(der::INTEGER))
            .map(|n| {
                let body = n.body;
                let skip = body.iter().take_while(|b| **b == 0).count();
                (body.len() - skip) * 8
            })
            .unwrap_or(0);
        return format!("RSA-{bits}");
    }
    let curve = spki
        .algorithm
        .parameters
        .as_ref()
        .and_then(|p| p.as_oid().ok())
        .map(|o| o.to_id_string());
    match curve.as_deref() {
        Some("1.2.840.10045.3.1.7") => "ECDSA P-256".into(),
        Some("1.3.132.0.34") => "ECDSA P-384".into(),
        _ => oid,
    }
}

/// The DER of the PEM `text`'s certificates, in order.
pub fn pem_certificates(text: &str) -> Result<Vec<Vec<u8>>> {
    use base64::Engine;
    let mut out = Vec::new();
    let mut body: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if line == "-----BEGIN CERTIFICATE-----" {
            body = Some(String::new());
        } else if line == "-----END CERTIFICATE-----" {
            let b64 = body.take().unwrap_or_default();
            let der = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| bad_certificate("its PEM is not base64"))?;
            out.push(der);
        } else if let Some(body) = body.as_mut() {
            body.push_str(line);
        }
    }
    Ok(out)
}

/// The PEM of the DER certificates `chain`.
pub fn pem_of(chain: &[Vec<u8>]) -> String {
    use base64::Engine;
    let mut out = String::new();
    for der in chain {
        out.push_str("-----BEGIN CERTIFICATE-----\n");
        let b64 = base64::engine::general_purpose::STANDARD.encode(der);
        for line in b64.as_bytes().chunks(64) {
            out.push_str(std::str::from_utf8(line).unwrap_or_default());
            out.push('\n');
        }
        out.push_str("-----END CERTIFICATE-----\n");
    }
    out
}

impl Signer {
    /// A new RSA-2048 key and a self-signed certificate for it naming `name`,
    /// valid from `now` for thirty years, for signing documents only. Returns
    /// the key as PKCS#8 too, for the caller to keep (sealed).
    pub fn generate(name: &str, now: DateTime<Utc>) -> Result<(Signer, Vec<u8>)> {
        let internal = |what: &str| Error::msg(format!("making a sealing key: {what}"));
        let pair = RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048)
            .map_err(|_| internal("RSA key generation failed"))?;
        let pkcs8 = pair
            .as_der()
            .map_err(|_| internal("the key will not encode"))?
            .as_ref()
            .to_vec();
        let key = rcgen::KeyPair::try_from(pkcs8.as_slice())
            .map_err(|e| internal(&format!("the key will not load ({e})")))?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|e| internal(&e.to_string()))?;
        let mut dn = rcgen::DistinguishedName::new();
        dn.push(rcgen::DnType::CommonName, name);
        params.distinguished_name = dn;
        let start = time::OffsetDateTime::from_unix_timestamp(now.timestamp())
            .map_err(|_| internal("the time is out of range"))?;
        params.not_before = start;
        params.not_after = start + time::Duration::days(365 * 30 + 7);
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::DigitalSignature,
            rcgen::KeyUsagePurpose::ContentCommitment,
        ];
        let mut serial = [0u8; 16];
        aws_lc_rs::rand::fill(&mut serial).map_err(|_| internal("no random serial"))?;
        serial[0] &= 0x7f;
        params.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));
        let cert = params
            .self_signed(&key)
            .map_err(|e| internal(&format!("the certificate will not sign ({e})")))?;
        let signer = Signer::from_parts(vec![cert.der().to_vec()], &pkcs8)?;
        Ok((signer, pkcs8))
    }

    /// The signer of the DER `chain` (its first the signer's own) and the
    /// PKCS#8 `key`, which must be that certificate's.
    pub fn from_parts(chain: Vec<Vec<u8>>, key: &[u8]) -> Result<Signer> {
        let leaf = chain
            .first()
            .ok_or_else(|| bad_certificate("there is none"))?;
        let (_, cert) = x509_parser::parse_x509_certificate(leaf)
            .map_err(|e| bad_certificate(format!("it is not an X.509 certificate ({e})")))?;
        let public = cert.public_key().subject_public_key.data.as_ref();
        let key = if let Ok(pair) = RsaKeyPair::from_pkcs8(key) {
            if pair.public_modulus_len() < 256 {
                return Err(bad_certificate(
                    "its RSA key is shorter than 2048 bits, which readers no longer trust",
                ));
            }
            (pair.public_key().as_ref() == public).then_some(Key::Rsa(pair))
        } else if let Ok(pair) =
            EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, key)
        {
            (pair.public_key().as_ref() == public).then_some(Key::P256(pair))
        } else if let Ok(pair) =
            EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P384_SHA384_ASN1_SIGNING, key)
        {
            (pair.public_key().as_ref() == public).then_some(Key::P384(pair))
        } else {
            return Err(Error::invalid(
                "the private key is not one this server signs with: RSA, or ECDSA on P-256 or P-384",
            ));
        };
        let key = key.ok_or_else(|| bad_certificate("the private key is not its key"))?;
        Ok(Signer { chain, key })
    }

    /// The signer in a PKCS#12 file: its one private key, and the
    /// certificate that is that key's first, the rest after it. Returns the
    /// key as PKCS#8 too, for the caller to keep (sealed).
    pub fn from_pkcs12(bytes: &[u8], password: &str) -> Result<(Signer, Vec<u8>)> {
        let contents = crate::pkcs12::read(bytes, password)?;
        let [key] = contents.keys.as_slice() else {
            return Err(Error::invalid(format!(
                "the PKCS#12 file has {} private keys, and a seal is made with one",
                contents.keys.len()
            )));
        };
        let mut last = None;
        for (i, cert) in contents.certificates.iter().enumerate() {
            let mut chain = vec![cert.clone()];
            chain.extend(
                contents
                    .certificates
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, c)| c.clone()),
            );
            match Signer::from_parts(chain, key) {
                Ok(signer) => return Ok((signer, key.clone())),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| bad_certificate("the PKCS#12 file holds none")))
    }

    /// The DER certificates, the signer's own first.
    pub fn chain(&self) -> &[Vec<u8>] {
        &self.chain
    }

    /// What the signer's own certificate says.
    pub fn certificate(&self) -> Result<Certificate> {
        Certificate::read(&self.chain[0])
    }

    /// The bytes a signature by this signer can take, with room to spare.
    pub fn reserve(&self) -> usize {
        self.chain.iter().map(Vec::len).sum::<usize>() + 3 * 1024
    }

    fn hash(&self) -> (&'static digest::Algorithm, &'static [u64]) {
        match self.key {
            Key::P384(_) => (&digest::SHA384, SHA384),
            _ => (&digest::SHA256, SHA256),
        }
    }

    fn sign(&self, message: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let rng = SystemRandom::new();
        let failed = || Error::msg("the seal's signature failed");
        Ok(match &self.key {
            Key::Rsa(pair) => {
                let mut out = vec![0; pair.public_modulus_len()];
                pair.sign(&signature::RSA_PKCS1_SHA256, &rng, message, &mut out)
                    .map_err(|_| failed())?;
                (der::algorithm(SHA256_WITH_RSA, true), out)
            }
            Key::P256(pair) => (
                der::algorithm(ECDSA_SHA256, false),
                pair.sign(&rng, message)
                    .map_err(|_| failed())?
                    .as_ref()
                    .to_vec(),
            ),
            Key::P384(pair) => (
                der::algorithm(ECDSA_SHA384, false),
                pair.sign(&rng, message)
                    .map_err(|_| failed())?
                    .as_ref()
                    .to_vec(),
            ),
        })
    }

    /// The detached CMS `SignedData` over content whose hash is `hashed`.
    fn signed_data(&self, hashed: &[u8]) -> Result<Vec<u8>> {
        let (_, hash_oid) = self.hash();
        let leaf = &self.chain[0];
        let (issuer, serial) = issuer_and_serial(leaf)?;
        let cert_hash = digest::digest(&digest::SHA256, leaf);
        // ESSCertIDv2 { certHash, issuerSerial { GeneralNames { [4] Name }, serial } };
        // its hash algorithm, SHA-256, is the default and so not written.
        let general_names = der::sequence(&[&der::of(context(4), &[&issuer])]);
        let ess = der::sequence(&[&der::sequence(&[
            &der::octets(cert_hash.as_ref()),
            &der::sequence(&[&general_names, &serial]),
        ])]);
        let attribute =
            |oid: &[u64], value: &[u8]| der::sequence(&[&der::oid(oid), &der::set_of(&[value])]);
        let attributes = [
            attribute(CONTENT_TYPE, &der::oid(DATA)),
            attribute(MESSAGE_DIGEST, &der::octets(hashed)),
            attribute(SIGNING_CERTIFICATE_V2, &ess),
        ];
        let refs: Vec<&[u8]> = attributes.iter().map(Vec::as_slice).collect();
        // Signed as a SET OF, written as [0].
        let signed = der::set_of(&refs);
        let (signature_algorithm, signature) = self.sign(&signed)?;
        let mut implicit = signed;
        implicit[0] = context(0);
        let digest_algorithm = der::algorithm(hash_oid, true);
        let signer_info = der::sequence(&[
            &der::small_integer(1),
            &der::sequence(&[&issuer, &serial]),
            &digest_algorithm,
            &implicit,
            &signature_algorithm,
            &der::octets(&signature),
        ]);
        let certs: Vec<&[u8]> = self.chain.iter().map(Vec::as_slice).collect();
        let signed_data = der::sequence(&[
            &der::small_integer(1),
            &der::set_of(&[&digest_algorithm]),
            &der::sequence(&[&der::oid(DATA)]),
            &der::of(context(0), &certs),
            &der::set_of(&[&signer_info]),
        ]);
        Ok(der::sequence(&[
            &der::oid(SIGNED_DATA),
            &der::of(context(0), &[&signed_data]),
        ]))
    }
}

/// A certificate's issuer `Name` and serial `INTEGER`, as their DER.
fn issuer_and_serial(cert: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let cert = Reader::new(cert).expect(der::SEQUENCE)?;
    let tbs = cert.children().expect(der::SEQUENCE)?;
    let mut fields = tbs.children();
    fields.optional(context(0))?;
    let serial = fields.expect(der::INTEGER)?.raw.to_vec();
    fields.expect(der::SEQUENCE)?;
    let issuer = fields.expect(der::SEQUENCE)?.raw.to_vec();
    Ok((issuer, serial))
}

// ---------------------------------------------------------------------------
// Preparing and filling

/// Where a prepared file's signature goes: the bytes `start..end`, from its
/// `<` to its `>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealSpace {
    pub start: usize,
    pub end: usize,
}

fn not_sealable(what: impl std::fmt::Display) -> Error {
    Error::invalid(format!("the file cannot be sealed: {what}"))
}

/// The offset `startxref` names, and whether it is a classic table.
fn last_xref(bytes: &[u8]) -> Result<(usize, bool)> {
    let tail = &bytes[bytes.len().saturating_sub(1024)..];
    let at = tail
        .windows(9)
        .rposition(|w| w == b"startxref")
        .ok_or_else(|| not_sealable("it has no `startxref`"))?;
    let rest = std::str::from_utf8(&tail[at + 9..]).unwrap_or_default();
    let offset: usize = rest
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| not_sealable("its `startxref` is not a number"))?;
    if offset >= bytes.len() {
        return Err(not_sealable("its `startxref` is past the end"));
    }
    Ok((offset, bytes[offset..].starts_with(b"xref")))
}

/// `bytes` with a signature field added in an incremental update, and an
/// empty `/Contents` of room for `reserve` bytes of signature; `at` is the
/// time the seal says it was made.
pub fn prepare(
    bytes: &[u8],
    reserve: usize,
    at: &DateTime<FixedOffset>,
) -> Result<(Vec<u8>, SealSpace)> {
    if reserve > MOST_SIGNATURE {
        return Err(not_sealable(format!(
            "its signature would need {reserve} bytes, and the most a PDF/A string holds is \
             {MOST_SIGNATURE}; the certificate chain is too long"
        )));
    }
    let doc =
        Document::load_mem(bytes).map_err(|e| not_sealable(format!("it does not load ({e})")))?;
    if doc.trailer.get(b"Encrypt").is_ok() {
        return Err(not_sealable("it is encrypted"));
    }
    let (prev, classic) = last_xref(bytes)?;
    let root_id = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| not_sealable("it has no catalog"))?;
    let pages = doc.get_pages();
    let (_, &page_id) = pages
        .iter()
        .next_back()
        .ok_or_else(|| not_sealable("it has no pages"))?;

    let size = doc
        .trailer
        .get(b"Size")
        .and_then(Object::as_i64)
        .unwrap_or(0)
        .max(i64::from(doc.max_id) + 1);
    let size =
        u32::try_from(size).map_err(|_| not_sealable("its object numbers are out of range"))?;
    let mut next = size;
    let mut new_id = || {
        next += 1;
        (next - 1, 0u16)
    };
    let sig_id = new_id();
    let widget_id = new_id();
    let mut changed: Vec<(ObjectId, Object)> = Vec::new();

    // The catalog, its form, its fields.
    let mut catalog = doc
        .get_dictionary(root_id)
        .map_err(|_| not_sealable("its catalog is not a dictionary"))?
        .clone();
    let form_ref = catalog
        .get(b"AcroForm")
        .ok()
        .and_then(|o| o.as_reference().ok());
    let mut form = match catalog.get(b"AcroForm") {
        Ok(Object::Reference(id)) => doc.get_dictionary(*id).cloned().unwrap_or_default(),
        Ok(Object::Dictionary(d)) => d.clone(),
        _ => Dictionary::new(),
    };
    let mut fields = match form.get(b"Fields") {
        Ok(Object::Reference(id)) => doc
            .get_object(*id)
            .and_then(Object::as_array)
            .cloned()
            .unwrap_or_default(),
        Ok(Object::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    let seals_before = fields
        .iter()
        .filter_map(|f| f.as_reference().ok())
        .filter_map(|id| doc.get_dictionary(id).ok())
        .filter(|d| d.get(b"FT").and_then(Object::as_name).ok() == Some(b"Sig"))
        .count();
    fields.push(Object::Reference(widget_id));
    form.set("Fields", fields);
    form.set("SigFlags", 3);
    form.remove(b"NeedAppearances");
    match form_ref {
        Some(id) => changed.push((id, Object::Dictionary(form))),
        None => catalog.set("AcroForm", form),
    }

    // The page's annotations, the widget among them.
    let mut page = doc
        .get_dictionary(page_id)
        .map_err(|_| not_sealable("a page is not a dictionary"))?
        .clone();
    match page.get(b"Annots") {
        Ok(Object::Reference(id)) => {
            let mut annots = doc
                .get_object(*id)
                .and_then(Object::as_array)
                .cloned()
                .unwrap_or_default();
            annots.push(Object::Reference(widget_id));
            changed.push((*id, Object::Array(annots)));
        }
        Ok(Object::Array(a)) => {
            let mut annots = a.clone();
            annots.push(Object::Reference(widget_id));
            page.set("Annots", annots);
        }
        _ => page.set("Annots", vec![Object::Reference(widget_id)]),
    }
    page.set("Tabs", Object::Name(b"S".to_vec()));

    let label = "Digital seal";
    let mut widget = Dictionary::new();
    widget.set("Type", Object::Name(b"Annot".to_vec()));
    widget.set("Subtype", Object::Name(b"Widget".to_vec()));
    widget.set("FT", Object::Name(b"Sig".to_vec()));
    widget.set("T", text_string(&format!("Seal{}", seals_before + 1)));
    widget.set("TU", text_string(label));
    widget.set("V", Object::Reference(sig_id));
    // Print and Locked; a zero rectangle, so it is seen nowhere and needs no
    // appearance (PDF/A-2 6.3.3).
    widget.set("F", 132);
    widget.set("Rect", vec![0.into(), 0.into(), 0.into(), 0.into()]);
    widget.set("P", Object::Reference(page_id));

    // In a tagged file, the widget is a Form element's (PDF/UA 7.18.1).
    if let Some(tree_id) = catalog
        .get(b"StructTreeRoot")
        .ok()
        .and_then(|o| o.as_reference().ok())
    {
        let form_elem_id = new_id();
        let parent = tag_widget(&doc, tree_id, form_elem_id, &mut widget, &mut changed)?;
        let mut elem = Dictionary::new();
        elem.set("Type", Object::Name(b"StructElem".to_vec()));
        elem.set("S", Object::Name(b"Form".to_vec()));
        elem.set("Alt", text_string(label));
        elem.set("Pg", Object::Reference(page_id));
        let mut objr = Dictionary::new();
        objr.set("Type", Object::Name(b"OBJR".to_vec()));
        objr.set("Obj", Object::Reference(widget_id));
        objr.set("Pg", Object::Reference(page_id));
        elem.set("K", vec![Object::Dictionary(objr)]);
        elem.set("P", Object::Reference(parent));
        changed.push((form_elem_id, Object::Dictionary(elem)));
    }
    changed.push((root_id, Object::Dictionary(catalog)));
    changed.push((page_id, Object::Dictionary(page)));
    changed.push((widget_id, Object::Dictionary(widget)));
    let size = next;

    // Write the update.
    let mut out = bytes.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let mut offsets: Vec<(ObjectId, usize)> = Vec::new();
    let write_err = |e: std::io::Error| Error::msg(format!("writing the seal: {e}"));
    for (id, object) in &changed {
        offsets.push((*id, out.len()));
        writeln!(out, "{} {} obj", id.0, id.1).ok();
        lopdf::Writer::write_object(&mut out, object).map_err(write_err)?;
        out.extend_from_slice(b"\nendobj\n");
    }

    offsets.push((sig_id, out.len()));
    let (range_at, start, end) = write_signature(&mut out, sig_id, at, reserve)?;

    // The cross-reference section, as the file's last one was written.
    let trailer = update_trailer(&doc, size, classic, root_id, prev)?;
    write_xref(&mut out, offsets, trailer, classic, size)?;

    let range = format!("0 {start} {end} {}", out.len() - end);
    out[range_at..range_at + range.len()].copy_from_slice(range.as_bytes());
    Ok((out, SealSpace { start, end }))
}

/// The signature dictionary, written by hand so its byte range and the room
/// for its `/Contents` can be patched; answers where the range goes and
/// where the room starts and ends.
fn write_signature(
    out: &mut Vec<u8>,
    sig_id: ObjectId,
    at: &DateTime<FixedOffset>,
    reserve: usize,
) -> Result<(usize, usize, usize)> {
    let write_err = |e: std::io::Error| Error::msg(format!("writing the seal: {e}"));
    write!(
        out,
        "{} 0 obj\n<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/ETSI.CAdES.detached/M",
        sig_id.0
    )
    .ok();
    lopdf::Writer::write_object(out, &text_string(&crate::finish::pdf_date(at)))
        .map_err(write_err)?;
    out.extend_from_slice(b"/ByteRange[");
    let range_at = out.len();
    out.extend_from_slice(&[b' '; 40]);
    out.extend_from_slice(b"]/Contents");
    let start = out.len();
    out.push(b'<');
    out.extend(std::iter::repeat_n(b'0', reserve * 2));
    out.push(b'>');
    let end = out.len();
    out.extend_from_slice(b">>\nendobj\n");
    Ok((range_at, start, end))
}

/// The update's trailer: the file's own `Info` and `ID`, and `Prev` to its
/// last cross-reference section.
fn update_trailer(
    doc: &Document,
    size: u32,
    classic: bool,
    root_id: ObjectId,
    prev: usize,
) -> Result<Dictionary> {
    let mut trailer = Dictionary::new();
    trailer.set("Size", i64::from(size) + i64::from(!classic));
    trailer.set("Root", Object::Reference(root_id));
    for key in [&b"Info"[..], b"ID"] {
        if let Ok(value) = doc.trailer.get(key) {
            trailer.set(key, value.clone());
        }
    }
    let prev = i64::try_from(prev).map_err(|_| not_sealable("it is too large"))?;
    trailer.set("Prev", prev);
    Ok(trailer)
}

/// The update's cross-reference section, as the file's last one was
/// written: a table, or a stream (object `size`) where it used streams.
fn write_xref(
    out: &mut Vec<u8>,
    mut offsets: Vec<(ObjectId, usize)>,
    mut trailer: Dictionary,
    classic: bool,
    size: u32,
) -> Result<()> {
    let write_err = |e: std::io::Error| Error::msg(format!("writing the seal: {e}"));
    let xref_at = out.len();
    offsets.sort();
    if classic {
        out.extend_from_slice(b"xref\n");
        for ((id, generation), offset) in &offsets {
            write!(out, "{id} 1\n{offset:010} {generation:05} n\r\n").ok();
        }
        out.extend_from_slice(b"trailer\n");
        lopdf::Writer::write_object(out, &Object::Dictionary(trailer)).map_err(write_err)?;
        out.push(b'\n');
    } else {
        let xref_id = size;
        offsets.push(((xref_id, 0), xref_at));
        let mut index = Vec::new();
        let mut rows = Vec::new();
        for ((id, generation), offset) in &offsets {
            let offset = u32::try_from(*offset).map_err(|_| {
                not_sealable("it is larger than its cross-reference streams can point into")
            })?;
            index.extend([Object::from(i64::from(*id)), Object::from(1)]);
            rows.push(1u8);
            rows.extend_from_slice(&offset.to_be_bytes());
            rows.extend_from_slice(&generation.to_be_bytes());
        }
        trailer.set("Type", Object::Name(b"XRef".to_vec()));
        trailer.set("W", vec![1.into(), 4.into(), 2.into()]);
        trailer.set("Index", index);
        trailer.set("Length", i64::try_from(rows.len()).unwrap_or(i64::MAX));
        writeln!(out, "{xref_id} 0 obj").ok();
        lopdf::Writer::write_object(out, &Object::Dictionary(trailer)).map_err(write_err)?;
        out.extend_from_slice(b"\nstream\n");
        out.extend_from_slice(&rows);
        out.extend_from_slice(b"\nendstream\nendobj\n");
    }
    write!(out, "startxref\n{xref_at}\n%%EOF\n").ok();
    Ok(())
}

/// Puts the widget in the parent tree, and adds the `Form` element
/// `form_elem_id` to the kids of the tree's one top element, or of the tree
/// itself; returns which, the `Form`'s parent.
fn tag_widget(
    doc: &Document,
    tree_id: ObjectId,
    form_elem_id: ObjectId,
    widget: &mut Dictionary,
    changed: &mut Vec<(ObjectId, Object)>,
) -> Result<ObjectId> {
    let mut tree = doc
        .get_dictionary(tree_id)
        .map_err(|_| not_sealable("its structure tree is not a dictionary"))?
        .clone();

    // The parent tree, flattened to one `Nums`, with the widget's key added.
    let mut nums: Vec<(i64, Object)> = Vec::new();
    let parent_tree_ref = tree
        .get(b"ParentTree")
        .ok()
        .and_then(|o| o.as_reference().ok());
    let node = match tree.get(b"ParentTree") {
        Ok(Object::Reference(id)) => doc.get_dictionary(*id).ok(),
        Ok(Object::Dictionary(d)) => Some(d),
        _ => None,
    };
    if let Some(node) = node {
        collect_nums(doc, node, &mut nums, 0);
    }
    let key = nums.iter().map(|(k, _)| k + 1).max().unwrap_or(0).max(
        tree.get(b"ParentTreeNextKey")
            .and_then(Object::as_i64)
            .unwrap_or(0),
    );
    nums.push((key, Object::Reference(form_elem_id)));
    nums.sort_by_key(|(k, _)| *k);
    let mut flat = Dictionary::new();
    flat.set(
        "Nums",
        nums.into_iter()
            .flat_map(|(k, v)| [Object::from(k), v])
            .collect::<Vec<_>>(),
    );
    match parent_tree_ref {
        Some(id) => changed.push((id, Object::Dictionary(flat))),
        None => tree.set("ParentTree", flat),
    }
    tree.set("ParentTreeNextKey", key + 1);
    widget.set("StructParent", key);

    let top = match tree.get(b"K") {
        Ok(Object::Reference(id)) => doc
            .get_dictionary(*id)
            .ok()
            .filter(|d| d.get(b"S").is_ok())
            .map(|d| (*id, d.clone())),
        _ => None,
    };
    let parent = match top {
        Some((id, mut elem)) => {
            append_kid(&mut elem, form_elem_id);
            changed.push((id, Object::Dictionary(elem)));
            id
        }
        None => {
            append_kid(&mut tree, form_elem_id);
            tree_id
        }
    };
    changed.push((tree_id, Object::Dictionary(tree)));
    Ok(parent)
}

fn append_kid(elem: &mut Dictionary, kid: ObjectId) {
    let kids = match elem.get(b"K") {
        Ok(Object::Array(a)) => {
            let mut a = a.clone();
            a.push(Object::Reference(kid));
            a
        }
        Ok(other) => vec![other.clone(), Object::Reference(kid)],
        Err(_) => vec![Object::Reference(kid)],
    };
    elem.set("K", kids);
}

fn collect_nums(doc: &Document, node: &Dictionary, out: &mut Vec<(i64, Object)>, depth: usize) {
    if depth > 32 {
        return;
    }
    if let Ok(nums) = node.get(b"Nums").and_then(Object::as_array) {
        for pair in nums.chunks(2) {
            if let [k, v] = pair
                && let Ok(k) = k.as_i64()
            {
                out.push((k, v.clone()));
            }
        }
    }
    if let Ok(kids) = node.get(b"Kids").and_then(Object::as_array) {
        for kid in kids {
            if let Ok(id) = kid.as_reference()
                && let Ok(kid) = doc.get_dictionary(id)
            {
                collect_nums(doc, kid, out, depth + 1);
            }
        }
    }
}

/// `prepared` with `signer`'s signature in the gap `space`, after checking the
/// gap is an empty `/Contents` whose `/ByteRange` covers the rest.
pub fn fill(mut prepared: Vec<u8>, space: SealSpace, signer: &Signer) -> Result<Vec<u8>> {
    let SealSpace { start, end } = space;
    let wrong = || Error::msg("the prepared seal is not where it was said to be");
    if !(start < end && end <= prepared.len()) {
        return Err(wrong());
    }
    let gap = &prepared[start..end];
    if gap.first() != Some(&b'<')
        || gap.last() != Some(&b'>')
        || gap[1..gap.len() - 1].iter().any(|b| *b != b'0')
    {
        return Err(wrong());
    }
    let range = format!("/ByteRange[0 {start} {end} {}", prepared.len() - end);
    let before = &prepared[..start];
    let at = before
        .windows(range.len())
        .rposition(|w| w == range.as_bytes())
        .ok_or_else(wrong)?;
    if !prepared[at + range.len()..start]
        .iter()
        .all(|b| *b == b' ' || b"]/Contents".contains(b))
    {
        return Err(wrong());
    }
    let (hash, _) = signer.hash();
    let mut ctx = digest::Context::new(hash);
    ctx.update(&prepared[..start]);
    ctx.update(&prepared[end..]);
    let hashed = ctx.finish();
    let cms = signer.signed_data(hashed.as_ref())?;
    let room = (end - start - 2) / 2;
    if cms.len() > room {
        return Err(Error::msg(format!(
            "the seal's signature is {} bytes, and {room} were kept for it",
            cms.len()
        )));
    }
    let text = hex(&cms);
    prepared[start + 1..start + 1 + text.len()].copy_from_slice(text.as_bytes());
    Ok(prepared)
}

/// `bytes` sealed by `signer` at `at`: [`prepare`] then [`fill`].
pub fn seal(bytes: &[u8], signer: &Signer, at: &DateTime<FixedOffset>) -> Result<Vec<u8>> {
    let (prepared, space) = prepare(bytes, signer.reserve(), at)?;
    fill(prepared, space, signer)
}

// ---------------------------------------------------------------------------
// Checking

/// A seal read back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealCheck {
    /// The signer's name, from its certificate.
    pub by: String,
    /// When the seal says it was made (`/M`), as PDF wrote it.
    pub at: Option<String>,
    pub certificate: Option<Certificate>,
    /// The signed bytes are the ones signed, and the signature is the
    /// certificate's.
    pub intact: bool,
    /// Bytes were added after the seal: an incremental update, perhaps a
    /// change. The sealed version is still the first `/ByteRange` covers.
    pub changed_since: bool,
    /// Why `intact` is false, when it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The seals in `bytes`, oldest first. A file that is not a PDF has none.
pub fn seals(bytes: &[u8]) -> Vec<SealCheck> {
    let Ok(doc) = Document::load_mem(bytes) else {
        return Vec::new();
    };
    let mut found: Vec<(i64, SealCheck)> = Vec::new();
    for object in doc.objects.values() {
        let Ok(dict) = object.as_dict() else { continue };
        let is_sig = dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"Sig")
            || dict.get(b"Filter").and_then(Object::as_name).ok() == Some(b"Adobe.PPKLite");
        let (Ok(range), Ok(Object::String(contents, _))) = (
            dict.get(b"ByteRange").and_then(Object::as_array),
            dict.get(b"Contents"),
        ) else {
            continue;
        };
        if !is_sig {
            continue;
        }
        let range: Vec<i64> = range.iter().filter_map(|o| o.as_i64().ok()).collect();
        let at = dict
            .get(b"M")
            .ok()
            .and_then(|m| m.as_str().ok())
            .map(|s| String::from_utf8_lossy(s).into_owned());
        let check = check_one(bytes, &range, contents, at);
        found.push((range.get(2).copied().unwrap_or(0), check));
    }
    found.sort_by_key(|(end, _)| *end);
    found.into_iter().map(|(_, c)| c).collect()
}

fn check_one(bytes: &[u8], range: &[i64], cms: &[u8], at: Option<String>) -> SealCheck {
    let mut check = SealCheck {
        by: String::new(),
        at,
        certificate: None,
        intact: false,
        changed_since: false,
        problem: None,
    };
    match verify(bytes, range, cms, &mut check) {
        Ok(()) => check.intact = true,
        Err(problem) => check.problem = Some(problem),
    }
    check
}

fn verify(
    bytes: &[u8],
    range: &[i64],
    cms: &[u8],
    check: &mut SealCheck,
) -> std::result::Result<(), String> {
    let &[a, b, c, d] = range else {
        return Err("its byte range is not four numbers".into());
    };
    let [a, b, c, d] = [a, b, c, d].map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    if a != 0 || b > c || c.checked_add(d).is_none_or(|e| e > bytes.len()) {
        return Err("its byte range is not of this file".into());
    }
    check.changed_since = c + d < bytes.len();
    let malformed = |e: Error| format!("its signature is not CMS ({e})");
    let info = Reader::new(cms).expect(der::SEQUENCE).map_err(malformed)?;
    let mut info = info.children();
    if !info
        .expect(der::OID)
        .map_err(malformed)?
        .is_oid(SIGNED_DATA)
    {
        return Err("its signature is not CMS SignedData".into());
    }
    let signed = info
        .expect(context(0))
        .and_then(|n| n.children().expect(der::SEQUENCE))
        .map_err(malformed)?;
    let mut parts = signed.children();
    parts.expect(der::INTEGER).map_err(malformed)?;
    parts.expect(der::SET).map_err(malformed)?;
    parts.expect(der::SEQUENCE).map_err(malformed)?;
    let mut certs = Vec::new();
    if let Some(set) = parts.optional(context(0)).map_err(malformed)? {
        let mut kids = set.children();
        while let Some(cert) = kids.next_node().map_err(malformed)? {
            if cert.tag == der::SEQUENCE {
                certs.push(cert.raw.to_vec());
            }
        }
    }
    parts.optional(context(1)).map_err(malformed)?;
    let infos = parts.expect(der::SET).map_err(malformed)?;
    let signer = infos.children().expect(der::SEQUENCE).map_err(malformed)?;
    let mut fields = signer.children();
    fields.expect(der::INTEGER).map_err(malformed)?;
    let sid = fields.node().map_err(malformed)?;
    let digest_oid = fields
        .expect(der::SEQUENCE)
        .and_then(|n| n.children().expect(der::OID))
        .map_err(malformed)?;
    let attrs = fields
        .optional(context(0))
        .map_err(malformed)?
        .ok_or("its signature signs no attributes, which PAdES asks for")?;
    let sig_oid = fields
        .expect(der::SEQUENCE)
        .and_then(|n| n.children().expect(der::OID))
        .map_err(malformed)?;
    let signature = fields.expect(der::OCTET_STRING).map_err(malformed)?.body;

    let cert = certs
        .iter()
        .find(|cert| {
            sid.tag == der::SEQUENCE
                && issuer_and_serial(cert).is_ok_and(|(i, s)| [i, s].concat() == sid.body)
        })
        .or(certs.first())
        .ok_or("its signature carries no certificate")?;
    let described = Certificate::read(cert).map_err(|e| e.to_string())?;
    check.by = described.name.clone();
    check.certificate = Some(described);

    let (hash, rsa) = if digest_oid.is_oid(SHA256) {
        (&digest::SHA256, &signature::RSA_PKCS1_2048_8192_SHA256)
    } else if digest_oid.is_oid(SHA384) {
        (&digest::SHA384, &signature::RSA_PKCS1_2048_8192_SHA384)
    } else if digest_oid.is_oid(SHA512) {
        (&digest::SHA512, &signature::RSA_PKCS1_2048_8192_SHA512)
    } else {
        return Err("its signature uses a hash this server does not check".into());
    };
    let mut ctx = digest::Context::new(hash);
    ctx.update(&bytes[..b]);
    ctx.update(&bytes[c..c + d]);
    let actual = ctx.finish();
    let mut wanted = None;
    let mut kids = attrs.children();
    while let Some(attr) = kids.next_node().map_err(malformed)? {
        let mut parts = attr.children();
        if parts
            .expect(der::OID)
            .map_err(malformed)?
            .is_oid(MESSAGE_DIGEST)
        {
            let value = parts
                .expect(der::SET)
                .and_then(|s| s.children().expect(der::OCTET_STRING))
                .map_err(malformed)?;
            wanted = Some(value.body);
        }
    }
    if wanted != Some(actual.as_ref()) {
        return Err("the sealed bytes have changed".into());
    }

    let (_, x509) = x509_parser::parse_x509_certificate(cert).map_err(|e| e.to_string())?;
    let spki = x509.public_key();
    let key = spki.subject_public_key.data.as_ref();
    let key_oid = spki.algorithm.algorithm.to_id_string();
    let algorithm: &dyn signature::VerificationAlgorithm = if key_oid == "1.2.840.113549.1.1.1" {
        if sig_oid.is_oid(SHA384_WITH_RSA) {
            &signature::RSA_PKCS1_2048_8192_SHA384
        } else if sig_oid.is_oid(SHA512_WITH_RSA) {
            &signature::RSA_PKCS1_2048_8192_SHA512
        } else if sig_oid.is_oid(SHA256_WITH_RSA) || sig_oid.is_oid(RSA_ENCRYPTION) {
            if sig_oid.is_oid(RSA_ENCRYPTION) {
                rsa
            } else {
                &signature::RSA_PKCS1_2048_8192_SHA256
            }
        } else {
            return Err("its signature uses an RSA scheme this server does not check".into());
        }
    } else if spki.algorithm.algorithm.to_id_string() == der_oid_string(EC_PUBLIC_KEY) {
        let curve = spki
            .algorithm
            .parameters
            .as_ref()
            .and_then(|p| p.as_oid().ok())
            .map(|o| o.to_id_string())
            .unwrap_or_default();
        match (curve == der_oid_string(P256), curve == der_oid_string(P384)) {
            (true, _) if sig_oid.is_oid(ECDSA_SHA256) => &signature::ECDSA_P256_SHA256_ASN1,
            (true, _) if sig_oid.is_oid(ECDSA_SHA384) => &signature::ECDSA_P256_SHA384_ASN1,
            (_, true) if sig_oid.is_oid(ECDSA_SHA384) => &signature::ECDSA_P384_SHA384_ASN1,
            (_, true) if sig_oid.is_oid(ECDSA_SHA256) => &signature::ECDSA_P384_SHA256_ASN1,
            _ => {
                return Err("its signature uses an ECDSA scheme this server does not check".into());
            }
        }
    } else {
        return Err("its signature uses a key this server does not check".into());
    };
    // The attributes are signed as a SET OF, not as the [0] they are
    // written as.
    let signed_attrs = der::tlv(der::SET, attrs.body);
    signature::UnparsedPublicKey::new(algorithm, key)
        .verify(&signed_attrs, signature)
        .map_err(|_| "its signature is not its certificate's".to_string())
}

fn der_oid_string(arcs: &[u64]) -> String {
    arcs.iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".")
}
