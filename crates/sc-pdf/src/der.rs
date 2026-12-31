//! Just enough ASN.1 for a seal (TODO-pdf PD4): a DER writer for the CMS
//! signature this server makes, and a BER reader for what it reads — its own
//! seals, other people's, and an administrator's PKCS#12 file, which Windows
//! writes with indefinite lengths and octet strings in pieces.
//!
//! The reader is bounded: every length is checked against what is left, and
//! nesting stops at [`DEPTH`], so a hostile file is an error, never a panic or
//! a stack overflow.

use sc_error::{Error, Result};

/// The deepest nesting read. A certificate is about eight deep, a PKCS#12
/// file about twelve.
const DEPTH: usize = 48;

pub(crate) const SEQUENCE: u8 = 0x30;
pub(crate) const SET: u8 = 0x31;
pub(crate) const INTEGER: u8 = 0x02;
pub(crate) const OCTET_STRING: u8 = 0x04;
pub(crate) const NULL: u8 = 0x05;
pub(crate) const OID: u8 = 0x06;

/// `[n]`, constructed: the context-specific tags CMS and PKCS#12 use.
pub(crate) const fn context(n: u8) -> u8 {
    0xa0 | n
}

// ---------------------------------------------------------------------------
// Writing

/// One element: its tag, its length, its content.
pub(crate) fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.push(tag);
    let bytes = content.len().to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count();
    match &bytes[skip..] {
        // Short form: the length itself, below 0x80.
        [] => out.push(0),
        [len] if *len < 0x80 => out.push(*len),
        // Long form: how many bytes the length takes (at most 8), then them.
        long => {
            out.push(0x80 | long.len().to_be_bytes()[std::mem::size_of::<usize>() - 1]);
            out.extend_from_slice(long);
        }
    }
    out.extend_from_slice(content);
    out
}

/// A constructed element of the parts given, in order.
pub(crate) fn of(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    tlv(tag, &parts.concat())
}

pub(crate) fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    of(SEQUENCE, parts)
}

/// A SET OF, its members in DER's order (by their encodings).
pub(crate) fn set_of(parts: &[&[u8]]) -> Vec<u8> {
    let mut sorted: Vec<&[u8]> = parts.to_vec();
    sorted.sort();
    of(SET, &sorted)
}

pub(crate) fn octets(content: &[u8]) -> Vec<u8> {
    tlv(OCTET_STRING, content)
}

pub(crate) fn null() -> Vec<u8> {
    tlv(NULL, &[])
}

pub(crate) fn small_integer(n: u8) -> Vec<u8> {
    if n < 0x80 {
        tlv(INTEGER, &[n])
    } else {
        tlv(INTEGER, &[0, n])
    }
}

/// An object identifier from its arcs, as in `oid(&[1, 2, 840, 113549, 1, 7, 2])`.
pub(crate) fn oid(arcs: &[u64]) -> Vec<u8> {
    let mut body = Vec::new();
    let (first, rest) = match arcs {
        [a, b, rest @ ..] => (a * 40 + b, rest),
        _ => (0, &[][..]),
    };
    for arc in std::iter::once(first).chain(rest.iter().copied()) {
        let mut chunk = vec![(arc & 0x7f) as u8];
        let mut arc = arc >> 7;
        while arc > 0 {
            chunk.push(0x80 | (arc & 0x7f) as u8);
            arc >>= 7;
        }
        chunk.reverse();
        body.extend(chunk);
    }
    tlv(OID, &body)
}

/// An `AlgorithmIdentifier` with no parameters, or with NULL ones.
pub(crate) fn algorithm(arcs: &[u64], null_parameters: bool) -> Vec<u8> {
    if null_parameters {
        sequence(&[&oid(arcs), &null()])
    } else {
        sequence(&[&oid(arcs)])
    }
}

// ---------------------------------------------------------------------------
// Reading

/// One element read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Node<'a> {
    pub tag: u8,
    /// The content: up to, not including, the end-of-contents of an
    /// indefinite length.
    pub body: &'a [u8],
    /// The whole element, tag and length included.
    pub raw: &'a [u8],
    depth: usize,
}

fn bad(what: &str) -> Error {
    Error::invalid(format!("malformed ASN.1: {what}"))
}

/// The elements of `input`, one after another.
pub(crate) struct Reader<'a> {
    input: &'a [u8],
    depth: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        Reader { input, depth: 0 }
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    /// The next element, or `None` at the end (or an end-of-contents).
    pub(crate) fn next_node(&mut self) -> Result<Option<Node<'a>>> {
        if self.input.is_empty() || self.input.starts_with(&[0, 0]) {
            return Ok(None);
        }
        let (node, used) = read_one(self.input, self.depth)?;
        self.input = &self.input[used..];
        Ok(Some(node))
    }

    /// The next element, which must be there.
    pub(crate) fn node(&mut self) -> Result<Node<'a>> {
        self.next_node()?
            .ok_or_else(|| bad("an element is missing"))
    }

    /// The next element, which must have `tag`.
    pub(crate) fn expect(&mut self, tag: u8) -> Result<Node<'a>> {
        let node = self.node()?;
        if node.tag != tag {
            return Err(bad(&format!(
                "expected tag {tag:#04x}, found {:#04x}",
                node.tag
            )));
        }
        Ok(node)
    }

    /// The next element if it has `tag`.
    pub(crate) fn optional(&mut self, tag: u8) -> Result<Option<Node<'a>>> {
        if self.input.first() == Some(&tag) {
            self.node().map(Some)
        } else {
            Ok(None)
        }
    }
}

fn read_one(input: &[u8], depth: usize) -> Result<(Node<'_>, usize)> {
    if depth > DEPTH {
        return Err(bad("nested too deeply"));
    }
    let tag = *input.first().ok_or_else(|| bad("truncated"))?;
    if tag & 0x1f == 0x1f {
        return Err(bad("a long-form tag"));
    }
    let first = *input.get(1).ok_or_else(|| bad("truncated"))?;
    let (len, header) = if first < 0x80 {
        (Some(first as usize), 2)
    } else if first == 0x80 {
        (None, 2)
    } else {
        let n = (first & 0x7f) as usize;
        if n > 4 {
            return Err(bad("a length too long"));
        }
        let bytes = input.get(2..2 + n).ok_or_else(|| bad("truncated"))?;
        let len = bytes.iter().fold(0usize, |acc, b| (acc << 8) | *b as usize);
        (Some(len), 2 + n)
    };
    match len {
        Some(len) => {
            let end = header
                .checked_add(len)
                .filter(|end| *end <= input.len())
                .ok_or_else(|| bad("a length past the end"))?;
            Ok((
                Node {
                    tag,
                    body: &input[header..end],
                    raw: &input[..end],
                    depth,
                },
                end,
            ))
        }
        None => {
            // Indefinite: only for a constructed element. Read the children
            // to find where it ends.
            if tag & 0x20 == 0 {
                return Err(bad("an indefinite length on a primitive"));
            }
            let mut at = header;
            loop {
                let rest = input.get(at..).ok_or_else(|| bad("truncated"))?;
                if rest.starts_with(&[0, 0]) {
                    break;
                }
                if rest.is_empty() {
                    return Err(bad("no end-of-contents"));
                }
                let (_, used) = read_one(rest, depth + 1)?;
                at += used;
            }
            Ok((
                Node {
                    tag,
                    body: &input[header..at],
                    raw: &input[..at + 2],
                    depth,
                },
                at + 2,
            ))
        }
    }
}

impl<'a> Node<'a> {
    /// Its children, for a constructed element.
    pub(crate) fn children(&self) -> Reader<'a> {
        Reader {
            input: self.body,
            depth: self.depth + 1,
        }
    }

    /// The bytes of an OCTET STRING, whole or (in BER) in pieces.
    pub(crate) fn octets(&self) -> Result<Vec<u8>> {
        if self.tag & 0x20 == 0 {
            return Ok(self.body.to_vec());
        }
        let mut out = Vec::new();
        let mut kids = self.children();
        while let Some(kid) = kids.next_node()? {
            out.extend(kid.octets()?);
        }
        Ok(out)
    }

    /// A small non-negative INTEGER.
    pub(crate) fn small_integer(&self) -> Result<u64> {
        if self.tag != INTEGER || self.body.is_empty() || self.body.len() > 8 {
            return Err(bad("an integer out of range"));
        }
        if self.body[0] & 0x80 != 0 {
            return Err(bad("a negative integer"));
        }
        Ok(self.body.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64))
    }

    /// Whether this is the OBJECT IDENTIFIER `arcs`.
    pub(crate) fn is_oid(&self, arcs: &[u64]) -> bool {
        self.tag == OID && oid(arcs).get(2..) == Some(self.body)
    }

    /// The bytes of the element's encoding, with a DER definite length,
    /// as a signature over it needs. `raw` already is, for a DER element.
    pub(crate) fn der(&self) -> Vec<u8> {
        tlv(self.tag, self.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let written = sequence(&[&oid(&[1, 2, 840, 113549, 1, 7, 2]), &small_integer(200)]);
        assert_eq!(&written[..4], &[0x30, 0x0f, 0x06, 0x09]);
        let mut top = Reader::new(&written);
        let seq = top.expect(SEQUENCE).unwrap();
        let mut kids = seq.children();
        assert!(kids.node().unwrap().is_oid(&[1, 2, 840, 113549, 1, 7, 2]));
        assert_eq!(kids.node().unwrap().small_integer().unwrap(), 200);
        assert!(kids.is_empty());
    }

    #[test]
    fn a_long_length_is_written_in_the_fewest_bytes() {
        let long = tlv(OCTET_STRING, &[7; 300]);
        assert_eq!(&long[..4], &[0x04, 0x82, 0x01, 0x2c]);
        assert_eq!(Reader::new(&long).node().unwrap().body.len(), 300);
    }

    #[test]
    fn ber_indefinite_lengths_and_pieces_are_read() {
        // SEQUENCE (indefinite) { OCTET STRING (constructed, indefinite) { "ab", "c" } }
        let ber = [
            0x30, 0x80, 0x24, 0x80, 0x04, 0x02, b'a', b'b', 0x04, 0x01, b'c', 0, 0, 0, 0,
        ];
        let seq = Reader::new(&ber).node().unwrap();
        assert_eq!(seq.raw.len(), ber.len());
        let inner = seq.children().node().unwrap();
        assert_eq!(inner.octets().unwrap(), b"abc");
    }

    #[test]
    fn a_hostile_input_is_an_error() {
        assert!(Reader::new(&[0x30, 0x05, 0x01]).node().is_err());
        assert!(
            Reader::new(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff])
                .node()
                .is_err()
        );
        assert!(Reader::new(&[0x04, 0x80, 0, 0]).node().is_err());
        let deep: Vec<u8> = std::iter::repeat_n([0x30u8, 0x80], 200).flatten().collect();
        assert!(Reader::new(&deep).node().is_err());
    }
}
