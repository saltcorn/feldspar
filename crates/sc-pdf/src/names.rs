//! Name trees and number trees (ISO 32000 §7.9.6, §7.9.7), read tolerantly:
//! a cycle, a node of the wrong type, or a tree too deep ends that branch.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::repair::{deref, dict};

/// How deep a tree is followed.
const DEPTH: usize = 64;

fn walk<K>(
    doc: &Document,
    node: &Dictionary,
    leaves: &[u8],
    key: &dyn Fn(&Object) -> Option<K>,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
    out: &mut Vec<(K, Object)>,
) {
    if depth > DEPTH {
        return;
    }
    if let Some(Object::Array(pairs)) = node.get(leaves).ok().and_then(|l| deref(doc, l)) {
        for pair in pairs.chunks(2) {
            if let [k, v] = pair
                && let Some(k) = deref(doc, k).and_then(key)
            {
                out.push((k, v.clone()));
            }
        }
    }
    if let Some(Object::Array(kids)) = node.get(b"Kids").ok().and_then(|k| deref(doc, k)) {
        for kid in kids {
            if let Object::Reference(id) = kid
                && !seen.insert(*id)
            {
                continue;
            }
            if let Some(kid) = dict(doc, kid) {
                walk(doc, kid, leaves, key, depth + 1, seen, out);
            }
        }
    }
}

/// The entries of the name tree `root`, in its order.
pub(crate) fn flatten(doc: &Document, root: &Dictionary) -> Vec<(Vec<u8>, Object)> {
    let mut out = Vec::new();
    let key = |k: &Object| match k {
        Object::String(s, _) => Some(s.clone()),
        Object::Name(n) => Some(n.clone()),
        _ => None,
    };
    walk(doc, root, b"Names", &key, 0, &mut HashSet::new(), &mut out);
    out
}

/// The entries of the number tree `root`, in its order.
pub(crate) fn flatten_numbers(doc: &Document, root: &Dictionary) -> Vec<(i64, Object)> {
    let mut out = Vec::new();
    let key = |k: &Object| k.as_i64().ok();
    walk(doc, root, b"Nums", &key, 0, &mut HashSet::new(), &mut out);
    out
}
