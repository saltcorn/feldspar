//! Reading a PKCS#12 file (`.p12`, `.pfx`): the certificate and key an
//! administrator uploads to seal with (TODO-pdf PD4.3, §10).
//!
//! Two generations of encryption are in use, and both are read:
//!
//! - **PBES2** (PBKDF2 and AES-CBC): what OpenSSL 3 writes by default, and
//!   Windows when "AES256-SHA256" is chosen.
//! - **The PKCS#12 PBEs** (SHA-1 with 3DES or RC2): what older tools, macOS
//!   Keychain and `openssl pkcs12 -legacy` write.
//!
//! The MAC is checked first, with SHA-1 or SHA-256, so a wrong password says
//! so rather than failing somewhere in the middle. Iteration counts are
//! capped ([`MOST_ITERATIONS`]): an upload cannot make the server spin.

use crate::der::{self, Node, Reader, context};
use aws_lc_rs::{digest, hmac, pbkdf2};
use sc_error::{Error, Result};
use std::num::NonZeroU32;

/// The most iterations of a key derivation honoured. Real files use 2,048
/// (OpenSSL) to 10,000 (Windows); this is sixty times that.
const MOST_ITERATIONS: u64 = 600_000;

const DATA: &[u64] = &[1, 2, 840, 113549, 1, 7, 1];
const ENCRYPTED_DATA: &[u64] = &[1, 2, 840, 113549, 1, 7, 6];
const KEY_BAG: &[u64] = &[1, 2, 840, 113549, 1, 12, 10, 1, 1];
const SHROUDED_KEY_BAG: &[u64] = &[1, 2, 840, 113549, 1, 12, 10, 1, 2];
const CERT_BAG: &[u64] = &[1, 2, 840, 113549, 1, 12, 10, 1, 3];
const X509_CERTIFICATE: &[u64] = &[1, 2, 840, 113549, 1, 9, 22, 1];
const SHA1: &[u64] = &[1, 3, 14, 3, 2, 26];
const SHA256: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 2, 1];
const PBES2: &[u64] = &[1, 2, 840, 113549, 1, 5, 13];
const PBKDF2: &[u64] = &[1, 2, 840, 113549, 1, 5, 12];
const HMAC_SHA1: &[u64] = &[1, 2, 840, 113549, 2, 7];
const HMAC_SHA256: &[u64] = &[1, 2, 840, 113549, 2, 9];
const AES_128_CBC: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 1, 2];
const AES_256_CBC: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 1, 42];
const PBE_SHA1_3DES: &[u64] = &[1, 2, 840, 113549, 1, 12, 1, 3];
const PBE_SHA1_RC2_128: &[u64] = &[1, 2, 840, 113549, 1, 12, 1, 5];
const PBE_SHA1_RC2_40: &[u64] = &[1, 2, 840, 113549, 1, 12, 1, 6];

/// What a file holds.
#[derive(Debug, Default)]
pub(crate) struct Contents {
    /// Private keys, as PKCS#8.
    pub keys: Vec<Vec<u8>>,
    /// Certificates, as DER, in the file's order.
    pub certificates: Vec<Vec<u8>>,
}

fn bad(what: &str) -> Error {
    Error::invalid(format!(
        "this is not a PKCS#12 file this server can read: {what}"
    ))
}

/// The keys and certificates in `bytes`, opened with `password`.
pub(crate) fn read(bytes: &[u8], password: &str) -> Result<Contents> {
    let pfx = Reader::new(bytes)
        .expect(der::SEQUENCE)
        .map_err(|_| bad("it is not ASN.1; a .p12 or .pfx file is"))?;
    let mut parts = pfx.children();
    if parts.expect(der::INTEGER)?.small_integer()? != 3 {
        return Err(bad("its version is not 3"));
    }
    let auth_safe = parts.expect(der::SEQUENCE)?;
    let mut info = auth_safe.children();
    if !info.expect(der::OID)?.is_oid(DATA) {
        return Err(bad("it is signed with a public key, not a password"));
    }
    let content = info.expect(context(0))?.children().node()?.octets()?;
    let bmp = bmp_password(password);
    if let Some(mac) = parts.optional(der::SEQUENCE)? {
        check_mac(&mac, &content, &bmp)?;
    }

    let mut out = Contents::default();
    let mut safes = Reader::new(&content).expect(der::SEQUENCE)?.children();
    while let Some(safe) = safes.next_node()? {
        let mut info = safe.children();
        let kind = info.expect(der::OID)?;
        let body = info.expect(context(0))?.children().node()?;
        let bags = if kind.is_oid(DATA) {
            body.octets()?
        } else if kind.is_oid(ENCRYPTED_DATA) {
            // EncryptedData { version, EncryptedContentInfo { type, alg, [0] content } }
            let mut data = body.children();
            data.expect(der::INTEGER)?;
            let mut eci = data.expect(der::SEQUENCE)?.children();
            eci.expect(der::OID)?;
            let alg = eci.expect(der::SEQUENCE)?;
            let encrypted = eci.node()?;
            if encrypted.tag & 0x1f != 0 {
                return Err(bad("its encrypted content is not where it belongs"));
            }
            decrypt(&alg, &encrypted.octets()?, password, &bmp)?
        } else {
            continue;
        };
        read_bags(&bags, password, &bmp, &mut out)?;
    }
    Ok(out)
}

fn read_bags(bags: &[u8], password: &str, bmp: &[u8], out: &mut Contents) -> Result<()> {
    let mut bags = Reader::new(bags).expect(der::SEQUENCE)?.children();
    while let Some(bag) = bags.next_node()? {
        let mut parts = bag.children();
        let kind = parts.expect(der::OID)?;
        let value = parts.expect(context(0))?.children().node()?;
        if kind.is_oid(KEY_BAG) {
            out.keys.push(value.der());
        } else if kind.is_oid(SHROUDED_KEY_BAG) {
            let mut info = value.children();
            let alg = info.expect(der::SEQUENCE)?;
            let data = info.node()?.octets()?;
            out.keys.push(decrypt(&alg, &data, password, bmp)?);
        } else if kind.is_oid(CERT_BAG) {
            let mut cert = value.children();
            if cert.expect(der::OID)?.is_oid(X509_CERTIFICATE) {
                let der = cert.expect(context(0))?.children().node()?.octets()?;
                out.certificates.push(der);
            }
        }
    }
    Ok(())
}

/// The password as PKCS#12's own PBEs and MAC use it: UTF-16BE, ending in a
/// zero character.
fn bmp_password(password: &str) -> Vec<u8> {
    let mut out: Vec<u8> = password.encode_utf16().flat_map(u16::to_be_bytes).collect();
    out.extend([0, 0]);
    out
}

fn iterations(node: Option<Node<'_>>) -> Result<u64> {
    let n = match node {
        Some(node) => node.small_integer()?,
        None => 1,
    };
    if n == 0 || n > MOST_ITERATIONS {
        return Err(bad(&format!(
            "it asks for {n} iterations of its key derivation, and the most this server \
             does is {MOST_ITERATIONS}"
        )));
    }
    Ok(n)
}

fn check_mac(mac: &Node<'_>, content: &[u8], bmp: &[u8]) -> Result<()> {
    let mut parts = mac.children();
    let mut digest_info = parts.expect(der::SEQUENCE)?.children();
    let alg = digest_info
        .expect(der::SEQUENCE)?
        .children()
        .expect(der::OID)?;
    let expected = digest_info.expect(der::OCTET_STRING)?.body;
    let salt = parts.expect(der::OCTET_STRING)?.body;
    let rounds = iterations(parts.next_node()?)?;
    let (hash, hmac_alg) = if alg.is_oid(SHA1) {
        (
            &digest::SHA1_FOR_LEGACY_USE_ONLY,
            hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        )
    } else if alg.is_oid(SHA256) {
        (&digest::SHA256, hmac::HMAC_SHA256)
    } else {
        return Err(bad(
            "its integrity check uses a hash other than SHA-1 or SHA-256",
        ));
    };
    // An empty password is written by some tools as no bytes at all.
    let empty = bmp == [0, 0];
    for password in [bmp, &[][..]].into_iter().take(if empty { 2 } else { 1 }) {
        let key = pkcs12_kdf(hash, password, salt, rounds, 3, hash.output_len());
        let key = hmac::Key::new(hmac_alg, &key);
        if hmac::verify(&key, content, expected).is_ok() {
            return Ok(());
        }
    }
    Err(Error::invalid(
        "the PKCS#12 file did not open: the password is wrong, or the file is damaged",
    ))
}

/// RFC 7292 Appendix B.2: the key, IV or MAC key (`id` 1, 2 or 3) of `n`
/// bytes for a PKCS#12 PBE.
fn pkcs12_kdf(
    hash: &'static digest::Algorithm,
    password: &[u8],
    salt: &[u8],
    rounds: u64,
    id: u8,
    n: usize,
) -> Vec<u8> {
    let u = hash.output_len();
    let v = hash.block_len();
    let fill = |s: &[u8]| -> Vec<u8> {
        if s.is_empty() {
            return Vec::new();
        }
        let len = v * s.len().div_ceil(v);
        s.iter().copied().cycle().take(len).collect()
    };
    let mut i: Vec<u8> = fill(salt);
    i.extend(fill(password));
    let d = vec![id; v];
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let mut a = {
            let mut ctx = digest::Context::new(hash);
            ctx.update(&d);
            ctx.update(&i);
            ctx.finish().as_ref().to_vec()
        };
        for _ in 1..rounds {
            a = digest::digest(hash, &a).as_ref().to_vec();
        }
        out.extend_from_slice(&a[..u.min(n - out.len())]);
        if out.len() >= n {
            break;
        }
        let b: Vec<u8> = a.iter().copied().cycle().take(v).collect();
        for block in i.chunks_mut(v) {
            // block = (block + b + 1) mod 2^(8v)
            let mut carry = 1u16;
            for (x, y) in block.iter_mut().zip(&b).rev() {
                let sum = *x as u16 + *y as u16 + carry;
                [_, *x] = sum.to_be_bytes();
                carry = sum >> 8;
            }
        }
    }
    out
}

fn decrypt(alg: &Node<'_>, data: &[u8], password: &str, bmp: &[u8]) -> Result<Vec<u8>> {
    let mut parts = alg.children();
    let kind = parts.expect(der::OID)?;
    let params = parts.node()?;
    let wrong = || {
        Error::invalid(
            "the PKCS#12 file did not open: the password is wrong, or the file is damaged",
        )
    };
    if kind.is_oid(PBES2) {
        let mut params = params.children();
        let mut kdf = params.expect(der::SEQUENCE)?.children();
        if !kdf.expect(der::OID)?.is_oid(PBKDF2) {
            return Err(bad("it derives its key with something other than PBKDF2"));
        }
        let mut kdf = kdf.expect(der::SEQUENCE)?.children();
        let salt = kdf.expect(der::OCTET_STRING)?.body;
        let rounds = iterations(Some(kdf.expect(der::INTEGER)?))?;
        let _key_length = kdf.optional(der::INTEGER)?;
        let prf = match kdf.optional(der::SEQUENCE)? {
            None => pbkdf2::PBKDF2_HMAC_SHA1,
            Some(prf) => {
                let prf = prf.children().expect(der::OID)?;
                if prf.is_oid(HMAC_SHA256) {
                    pbkdf2::PBKDF2_HMAC_SHA256
                } else if prf.is_oid(HMAC_SHA1) {
                    pbkdf2::PBKDF2_HMAC_SHA1
                } else {
                    return Err(bad("its PBKDF2 uses an HMAC other than SHA-1 or SHA-256"));
                }
            }
        };
        let mut scheme = params.expect(der::SEQUENCE)?.children();
        let cipher = scheme.expect(der::OID)?;
        let iv: [u8; 16] = scheme
            .expect(der::OCTET_STRING)?
            .body
            .try_into()
            .map_err(|_| bad("its AES IV is not 16 bytes"))?;
        let (algorithm, len) = if cipher.is_oid(AES_256_CBC) {
            (&aws_lc_rs::cipher::AES_256, 32)
        } else if cipher.is_oid(AES_128_CBC) {
            (&aws_lc_rs::cipher::AES_128, 16)
        } else {
            return Err(bad(
                "it is encrypted with a cipher other than AES-128 or AES-256",
            ));
        };
        let mut key = vec![0u8; len];
        let rounds = u32::try_from(rounds)
            .ok()
            .and_then(NonZeroU32::new)
            .ok_or_else(|| bad("its iteration count is zero or out of range"))?;
        pbkdf2::derive(prf, rounds, salt, password.as_bytes(), &mut key);
        let key = aws_lc_rs::cipher::UnboundCipherKey::new(algorithm, &key)
            .and_then(aws_lc_rs::cipher::PaddedBlockDecryptingKey::cbc_pkcs7)
            .map_err(|_| bad("its AES key will not load"))?;
        let mut buf = data.to_vec();
        let plain = key
            .decrypt(
                &mut buf,
                aws_lc_rs::cipher::DecryptionContext::Iv128(iv.into()),
            )
            .map_err(|_| wrong())?;
        return Ok(plain.to_vec());
    }
    // The PKCS#12 PBEs: { salt, iterations }, SHA-1 derivation.
    let mut pbe = params.children();
    let salt = pbe.expect(der::OCTET_STRING)?.body;
    let rounds = iterations(pbe.next_node()?)?;
    let sha1 = &digest::SHA1_FOR_LEGACY_USE_ONLY;
    let iv = pkcs12_kdf(sha1, bmp, salt, rounds, 2, 8);
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockDecryptMut, InnerIvInit, KeyIvInit};
    if kind.is_oid(PBE_SHA1_3DES) {
        let key = pkcs12_kdf(sha1, bmp, salt, rounds, 1, 24);
        let cipher = cbc::Decryptor::<des::TdesEde3>::new_from_slices(&key, &iv)
            .map_err(|_| bad("its 3DES key will not load"))?;
        return cipher
            .decrypt_padded_vec_mut::<Pkcs7>(data)
            .map_err(|_| wrong());
    }
    let (key_len, bits) = if kind.is_oid(PBE_SHA1_RC2_40) {
        (5, 40)
    } else if kind.is_oid(PBE_SHA1_RC2_128) {
        (16, 128)
    } else {
        return Err(bad(
            "it is encrypted with a scheme this server does not know",
        ));
    };
    let key = pkcs12_kdf(sha1, bmp, salt, rounds, 1, key_len);
    let rc2 = rc2::Rc2::new_with_eff_key_len(&key, bits);
    let cipher = cbc::Decryptor::<rc2::Rc2>::inner_iv_slice_init(rc2, &iv)
        .map_err(|_| bad("its RC2 IV will not load"))?;
    cipher
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|_| wrong())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_is_utf_16_with_a_terminator() {
        assert_eq!(bmp_password("ab"), vec![0, b'a', 0, b'b', 0, 0]);
        assert_eq!(bmp_password(""), vec![0, 0]);
    }

    #[test]
    fn the_pkcs12_kdf_matches_a_known_answer() {
        // From the BouncyCastle PKCS12 KDF tests: password "smeg", salt
        // 0A58CF64530D823F, id 1, 1 iteration, 24 bytes.
        let salt = [0x0a, 0x58, 0xcf, 0x64, 0x53, 0x0d, 0x82, 0x3f];
        let key = pkcs12_kdf(
            &digest::SHA1_FOR_LEGACY_USE_ONLY,
            &bmp_password("smeg"),
            &salt,
            1,
            1,
            24,
        );
        let hex: String = key.iter().map(|b| format!("{b:02X}")).collect();
        assert_eq!(hex, "8AAAE6297B6CB04642AB5B077851284EB7128F1A2A7FBCA3");
    }

    #[test]
    fn what_is_not_pkcs12_is_refused_by_name() {
        let err = read(b"-----BEGIN CERTIFICATE-----", "x")
            .unwrap_err()
            .to_string();
        assert!(err.contains("not ASN.1"), "{err}");
    }
}
