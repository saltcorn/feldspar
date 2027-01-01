//! An sRGB ICC profile, made here rather than shipped (TODO-pdf PD4.1).
//!
//! PDF/A asks for an output intent: an ICC profile saying what the file's
//! colours mean. The profiles people copy around come under licences that
//! `deny.toml` does not list, or under none at all. A profile is only numbers
//! that IEC 61966-2-1 publishes — three primaries, a white point and a tone
//! curve — so this module writes them out as an ICC version 2 display profile.
//! What it makes is the project's own work, under the workspace's licence.
//!
//! The primaries are the sRGB ones adapted to the D50 profile connection
//! space by the Bradford transform, the values every sRGB profile carries; the
//! curve is sRGB's, sampled at 1024 points.

/// The profile's description, as a reader shows it.
pub(crate) const DESCRIPTION: &str = "sRGB IEC61966-2.1";

/// `v` as an ICC `s15Fixed16Number`.
fn fixed(v: f64) -> [u8; 4] {
    // In range for every value written here (|v| < 2).
    #[allow(clippy::cast_possible_truncation)]
    let n = (v * 65536.0).round() as i32;
    n.to_be_bytes()
}

fn xyz(x: f64, y: f64, z: f64) -> Vec<u8> {
    let mut out = b"XYZ \0\0\0\0".to_vec();
    for v in [x, y, z] {
        out.extend_from_slice(&fixed(v));
    }
    out
}

/// sRGB's decoding curve: from a stored value in 0–1 to linear light.
fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn curve() -> Vec<u8> {
    const POINTS: u32 = 1024;
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&POINTS.to_be_bytes());
    for i in 0..POINTS {
        let v = srgb_to_linear(f64::from(i) / f64::from(POINTS - 1));
        // In 0..=65535.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (v * 65535.0).round() as u16;
        out.extend_from_slice(&n.to_be_bytes());
    }
    out
}

/// ICC v2's `textDescriptionType`: ASCII, with empty Unicode and ScriptCode
/// parts.
fn description(text: &str) -> Vec<u8> {
    let mut out = b"desc\0\0\0\0".to_vec();
    let len = u32::try_from(text.len() + 1).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    // Unicode language code and count; ScriptCode code, count and its 67 bytes.
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&[0; 2 + 1 + 67]);
    out
}

fn text(text: &str) -> Vec<u8> {
    let mut out = b"text\0\0\0\0".to_vec();
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

/// The profile's bytes.
pub(crate) fn srgb_profile() -> Vec<u8> {
    let trc = curve();
    // Tag signature, data; the three curves share one copy.
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", description(DESCRIPTION)),
        (
            b"cprt",
            text("No copyright: made by Saltcorn Feldspar from IEC 61966-2-1's published values"),
        ),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"rXYZ", xyz(0.436_074_7, 0.222_504_5, 0.013_932_2)),
        (b"gXYZ", xyz(0.385_064_9, 0.716_878_6, 0.097_104_5)),
        (b"bXYZ", xyz(0.143_080_4, 0.060_616_9, 0.714_173_3)),
        (b"rTRC", trc),
    ];
    let shared: [&[u8; 4]; 2] = [b"gTRC", b"bTRC"];
    let count = tags.len() + shared.len();
    let table_len = 4 + 12 * count;
    let mut data = Vec::new();
    let mut entries: Vec<([u8; 4], u32, u32)> = Vec::new();
    let mut offset = 128 + table_len;
    for (sig, bytes) in &tags {
        let len = bytes.len();
        entries.push((
            **sig,
            u32::try_from(offset).unwrap_or(0),
            u32::try_from(len).unwrap_or(0),
        ));
        data.extend_from_slice(bytes);
        // Each tag begins on a four-byte boundary.
        let pad = (4 - len % 4) % 4;
        data.extend(std::iter::repeat_n(0u8, pad));
        offset += len + pad;
    }
    let (_, trc_offset, trc_len) = entries[entries.len() - 1];
    for sig in shared {
        entries.push((*sig, trc_offset, trc_len));
    }
    let size = 128 + table_len + data.len();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&u32::try_from(size).unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&[0; 4]); // preferred CMM
    out.extend_from_slice(&[0x02, 0x10, 0, 0]); // version 2.1
    out.extend_from_slice(b"mntrRGB XYZ ");
    // Its date: fixed, so that every file carries the same profile.
    for v in [2026u16, 1, 1, 0, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(b"acsp");
    out.extend_from_slice(&[0; 4]); // platform
    out.extend_from_slice(&[0; 4]); // flags
    out.extend_from_slice(&[0; 8]); // manufacturer, model
    out.extend_from_slice(&[0; 8]); // attributes
    out.extend_from_slice(&[0; 4]); // rendering intent: perceptual
    for v in [0.9642, 1.0, 0.8249] {
        out.extend_from_slice(&fixed(v)); // the connection space's illuminant
    }
    out.extend_from_slice(&[0; 4]); // creator
    out.extend_from_slice(&[0; 44]); // reserved (and v4's profile ID)
    debug_assert_eq!(out.len(), 128);
    out.extend_from_slice(&u32::try_from(count).unwrap_or(0).to_be_bytes());
    for (sig, offset, len) in entries {
        out.extend_from_slice(&sig);
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
    }
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn u32_at(b: &[u8], at: usize) -> usize {
        u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
    }

    #[test]
    fn the_profile_is_a_well_formed_v2_display_profile() {
        let p = srgb_profile();
        assert_eq!(u32_at(&p, 0), p.len());
        assert_eq!(&p[8..10], &[2, 0x10]);
        assert_eq!(&p[12..24], b"mntrRGB XYZ ");
        assert_eq!(&p[36..40], b"acsp");
        let count = u32_at(&p, 128);
        assert_eq!(count, 9);
        let mut sigs = Vec::new();
        for i in 0..count {
            let at = 132 + 12 * i;
            let (offset, len) = (u32_at(&p, at + 4), u32_at(&p, at + 8));
            assert_eq!(offset % 4, 0);
            assert!(offset + len <= p.len());
            // Each tag's data begins with its type's signature.
            let ty = &p[offset..offset + 4];
            assert!(
                [b"desc", b"text", b"XYZ ", b"curv"]
                    .iter()
                    .any(|t| ty == *t)
            );
            sigs.push(std::str::from_utf8(&p[at..at + 4]).unwrap().to_owned());
        }
        for needed in [
            "desc", "wtpt", "rXYZ", "gXYZ", "bXYZ", "rTRC", "gTRC", "bTRC",
        ] {
            assert!(sigs.iter().any(|s| s == needed), "{needed} in {sigs:?}");
        }
        // The same each time.
        assert_eq!(p, srgb_profile());
    }

    #[test]
    fn the_curve_is_srgbs() {
        assert!((srgb_to_linear(0.5) - 0.214_041).abs() < 1e-5);
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-12);
    }
}
