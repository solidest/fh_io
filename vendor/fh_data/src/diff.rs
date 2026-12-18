//! Deterministic semantic diff and validated patch application.

use crate::builder::DocBuilder;
use crate::diag_path::{owned_pointer, OwnedSeg};
use crate::doc::{Doc, NodeView};
use crate::error::{Error, ErrorCode, Result};
use crate::node::ValueTag;
use crate::value::Value;
use core::cmp::Ordering;
use core::fmt;

fn dec_eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

pub(crate) fn node_to_value(node: NodeView<'_>) -> Value {
    match node.tag() {
        ValueTag::Null => Value::Null,
        ValueTag::Bool => Value::Bool(node.as_bool().unwrap_or(false)),
        ValueTag::Int => Value::Int(node.as_i64().unwrap_or(0)),
        ValueTag::Dec => Value::Dec(node.as_f64().unwrap_or(0.0)),
        ValueTag::Text => {
            let raw = node.as_str_raw_bytes().unwrap_or(&[]);
            match core::str::from_utf8(raw) {
                Ok(s) => Value::Text(s.to_owned()),
                Err(_) => Value::TextBytes(raw.to_vec()),
            }
        }
        ValueTag::Bin => Value::Bytes(node.as_bytes().unwrap_or(&[]).to_vec()),
        ValueTag::Array => Value::Array(node.iter().map(node_to_value).collect()),
        ValueTag::Object => Value::Object(
            node.entries()
                .map(|(k, v)| (k.to_vec(), node_to_value(v)))
                .collect(),
        ),
    }
}

pub(crate) fn value_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Dec(x), Value::Dec(y)) => dec_eq(*x, *y),
        (Value::Text(x), Value::Text(y)) => x == y,
        (Value::Text(x), Value::TextBytes(y)) | (Value::TextBytes(y), Value::Text(x)) => {
            x.as_bytes() == y.as_slice()
        }
        (Value::TextBytes(x), Value::TextBytes(y)) => x == y,
        (Value::Bytes(x), Value::Bytes(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| value_eq(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            if x.len() != y.len() {
                return false;
            }
            if x.len() <= 32 {
                x.iter().all(|(kx, vx)| {
                    y.iter()
                        .find(|(ky, _)| ky == kx)
                        .map(|(_, vy)| value_eq(vx, vy))
                        .unwrap_or(false)
                })
            } else {
                let mut xs: Vec<&(Vec<u8>, Value)> = x.iter().collect();
                let mut ys: Vec<&(Vec<u8>, Value)> = y.iter().collect();
                xs.sort_by(|a, b| a.0.cmp(&b.0));
                ys.sort_by(|a, b| a.0.cmp(&b.0));
                xs.iter()
                    .zip(ys.iter())
                    .all(|(a, b)| a.0 == b.0 && value_eq(&a.1, &b.1))
            }
        }
        _ => false,
    }
}

fn node_eq<'a, 'b>(a: NodeView<'a>, b: NodeView<'b>) -> bool {
    if a.tag() != b.tag() {
        return false;
    }
    match a.tag() {
        ValueTag::Null => true,
        ValueTag::Bool => a.as_bool() == b.as_bool(),
        ValueTag::Int => a.as_i64() == b.as_i64(),
        ValueTag::Dec => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => dec_eq(x, y),
            _ => false,
        },
        ValueTag::Text => a.as_str_raw_bytes() == b.as_str_raw_bytes(),
        ValueTag::Bin => a.as_bytes() == b.as_bytes(),
        ValueTag::Array => {
            a.len() == b.len()
                && (0..a.len()).all(|i| match (a.get_index(i), b.get_index(i)) {
                    (Some(x), Some(y)) => node_eq(x, y),
                    _ => false,
                })
        }
        ValueTag::Object => {
            if a.len() != b.len() {
                return false;
            }
            if a.len() <= 32 {
                for (key, av) in a.entries() {
                    match b.get_key(key) {
                        Some(bv) if node_eq(av, bv) => {}
                        _ => return false,
                    }
                }
                true
            } else {
                let mut ae: Vec<(&[u8], NodeView<'a>)> = a.entries().collect();
                let mut be: Vec<(&[u8], NodeView<'b>)> = b.entries().collect();
                ae.sort_by(|x, y| x.0.cmp(y.0));
                be.sort_by(|x, y| x.0.cmp(y.0));
                ae.iter()
                    .zip(be.iter())
                    .all(|((ak, av), (bk, bv))| ak == bk && node_eq(*av, *bv))
            }
        }
    }
}

fn value_to_builder(value: &Value, b: &mut DocBuilder<'static>) -> Result<()> {
    match value {
        Value::Null => b.null(),
        Value::Bool(v) => b.bool(*v),
        Value::Int(v) => b.int(*v),
        Value::Dec(v) => b.dec(*v),
        Value::Text(v) => b.str(v),
        Value::TextBytes(v) => b.text_bytes(v),
        Value::Bytes(v) => b.bytes(v),
        Value::Array(items) => {
            b.begin_array()?;
            for item in items {
                value_to_builder(item, b)?;
            }
            b.end_array()
        }
        Value::Object(entries) => {
            b.begin_object()?;
            for (k, v) in entries {
                b.key(k)?;
                value_to_builder(v, b)?;
            }
            b.end_object()
        }
    }
}

pub(crate) fn value_to_doc(value: &Value) -> Result<Doc<'static>> {
    let mut b = DocBuilder::new();
    value_to_builder(value, &mut b)?;
    b.finish()
}

fn push_key(path: &mut Vec<OwnedSeg>, key: &[u8]) {
    path.push(OwnedSeg::Key(key.to_vec()));
}

fn push_index(path: &mut Vec<OwnedSeg>, idx: u32) {
    path.push(OwnedSeg::Index(idx));
}

/// Semantic diff operation kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Added,
    Removed,
    Changed,
}

impl fmt::Display for DiffKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiffKind::Added => f.write_str("+"),
            DiffKind::Removed => f.write_str("-"),
            DiffKind::Changed => f.write_str("~"),
        }
    }
}

/// One deterministic diff entry at an RFC 6901 JSON Pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffEntry {
    pub kind: DiffKind,
    pub pointer: String,
    pub old: Option<Value>,
    pub new: Option<Value>,
}

/// Deterministic ordered list of diff entries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub entries: Vec<DiffEntry>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn to_patch(&self) -> Patch {
        let mut ops = Vec::with_capacity(self.entries.len());
        for e in &self.entries {
            match e.kind {
                DiffKind::Added => ops.push(PatchOp::Add {
                    pointer: e.pointer.clone(),
                    value: e.new.clone().unwrap_or(Value::Null),
                }),
                DiffKind::Removed => ops.push(PatchOp::Remove {
                    pointer: e.pointer.clone(),
                    old: e.old.clone().unwrap_or(Value::Null),
                }),
                DiffKind::Changed => ops.push(PatchOp::Replace {
                    pointer: e.pointer.clone(),
                    old: e.old.clone().unwrap_or(Value::Null),
                    new: e.new.clone().unwrap_or(Value::Null),
                }),
            }
        }
        Patch { ops }
    }

    pub fn apply(&self, old: &Doc<'_>) -> Result<Doc<'static>> {
        self.to_patch().apply(old)
    }

    /// Deterministic byte serialization of the diff entries (for audit/equality).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"fh_data.diff.v1\0");
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for e in &self.entries {
            out.push(match e.kind {
                DiffKind::Added => 1,
                DiffKind::Removed => 2,
                DiffKind::Changed => 3,
            });
            let p = e.pointer.as_bytes();
            out.extend_from_slice(&(p.len() as u32).to_le_bytes());
            out.extend_from_slice(p);
            for v in [&e.old, &e.new] {
                match v {
                    None => out.push(0),
                    Some(v) => {
                        out.push(1);
                        match value_to_doc(v) {
                            Ok(doc) => match doc.canonical_bytes() {
                                Ok(b) => out.extend_from_slice(&b),
                                Err(_) => out.push(0),
                            },
                            Err(_) => out.push(0),
                        }
                    }
                }
            }
        }
        out
    }
}

impl fmt::Display for Diff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for e in &self.entries {
            writeln!(f, "{} {}", e.kind, e.pointer)?;
        }
        Ok(())
    }
}

fn diff_nodes<'o, 'n>(
    old: Option<NodeView<'o>>,
    new: Option<NodeView<'n>>,
    path: &mut Vec<OwnedSeg>,
    entries: &mut Vec<DiffEntry>,
) {
    match (old, new) {
        (None, Some(n)) => entries.push(DiffEntry {
            kind: DiffKind::Added,
            pointer: owned_pointer(path),
            old: None,
            new: Some(node_to_value(n)),
        }),
        (Some(o), None) => entries.push(DiffEntry {
            kind: DiffKind::Removed,
            pointer: owned_pointer(path),
            old: Some(node_to_value(o)),
            new: None,
        }),
        (Some(o), Some(n)) => {
            if o.tag() == ValueTag::Object && n.tag() == ValueTag::Object {
                if o.len() <= 32 && n.len() <= 32 {
                    let mut keys: Vec<Vec<u8>> = Vec::new();
                    for (k, _) in o.entries() {
                        if !keys.iter().any(|x| x == k) {
                            keys.push(k.to_vec());
                        }
                    }
                    for (k, _) in n.entries() {
                        if !keys.iter().any(|x| x == k) {
                            keys.push(k.to_vec());
                        }
                    }
                    keys.sort_unstable();
                    for key in keys {
                        let ov = o.get_key(&key);
                        let nv = n.get_key(&key);
                        push_key(path, &key);
                        diff_nodes(ov, nv, path, entries);
                        path.pop();
                    }
                } else {
                    // Wide objects: sort member entries and merge-join in
                    // O(m log m) instead of O(m²) key lookups.
                    let mut oe: Vec<(&[u8], NodeView<'o>)> = o.entries().collect();
                    let mut ne: Vec<(&[u8], NodeView<'n>)> = n.entries().collect();
                    oe.sort_by(|x, y| x.0.cmp(y.0));
                    ne.sort_by(|x, y| x.0.cmp(y.0));
                    oe.dedup_by(|x, y| x.0 == y.0);
                    ne.dedup_by(|x, y| x.0 == y.0);
                    let mut i = 0usize;
                    let mut j = 0usize;
                    while i < oe.len() || j < ne.len() {
                        let ord = match (oe.get(i), ne.get(j)) {
                            (None, None) => break,
                            (None, Some(_)) => Ordering::Greater,
                            (Some(_), None) => Ordering::Less,
                            (Some((ok, _)), Some((nk, _))) => ok.cmp(nk),
                        };
                        match ord {
                            Ordering::Less => {
                                let (k, ov) = oe[i];
                                push_key(path, k);
                                diff_nodes(Some(ov), None, path, entries);
                                path.pop();
                                i += 1;
                            }
                            Ordering::Greater => {
                                let (k, nv) = ne[j];
                                push_key(path, k);
                                diff_nodes(None, Some(nv), path, entries);
                                path.pop();
                                j += 1;
                            }
                            Ordering::Equal => {
                                let (ok, ov) = oe[i];
                                let (_, nv) = ne[j];
                                push_key(path, ok);
                                diff_nodes(Some(ov), Some(nv), path, entries);
                                path.pop();
                                i += 1;
                                j += 1;
                            }
                        }
                    }
                }
            } else if o.tag() == ValueTag::Array && n.tag() == ValueTag::Array {
                let old_len = o.len();
                let new_len = n.len();
                let common = old_len.min(new_len);
                // Shared positions first (same indexes on both sides).
                for i in 0..common {
                    push_index(path, i as u32);
                    diff_nodes(o.get_index(i), n.get_index(i), path, entries);
                    path.pop();
                }
                // Appends in ascending index order.
                for i in old_len..new_len {
                    push_index(path, i as u32);
                    diff_nodes(None, n.get_index(i), path, entries);
                    path.pop();
                }
                // Removals in descending index order so sequential patch
                // application stays index-valid.
                for i in (new_len..old_len).rev() {
                    push_index(path, i as u32);
                    diff_nodes(o.get_index(i), None, path, entries);
                    path.pop();
                }
            } else if node_eq(o, n) {
                // semantically equal
            } else {
                entries.push(DiffEntry {
                    kind: DiffKind::Changed,
                    pointer: owned_pointer(path),
                    old: Some(node_to_value(o)),
                    new: Some(node_to_value(n)),
                });
            }
        }
        (None, None) => {}
    }
}

/// Computes a deterministic semantic diff. Objects are compared order-
/// independently by sorted raw key bytes; arrays are compared by index.
pub fn diff(old: &Doc<'_>, new: &Doc<'_>) -> Diff {
    let mut entries = Vec::new();
    let mut path = Vec::new();
    diff_nodes(Some(old.root()), Some(new.root()), &mut path, &mut entries);
    Diff { entries }
}

/// One validated patch operation with expected old value.
#[derive(Clone, Debug, PartialEq)]
pub enum PatchOp {
    Add {
        pointer: String,
        value: Value,
    },
    Remove {
        pointer: String,
        old: Value,
    },
    Replace {
        pointer: String,
        old: Value,
        new: Value,
    },
}

/// Deterministic ordered patch. Applying to the old document recreates the
/// target semantically; each operation is validated before mutation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub ops: Vec<PatchOp>,
}

impl Patch {
    pub fn apply(&self, old: &Doc<'_>) -> Result<Doc<'static>> {
        let mut root = node_to_value(old.root());
        for op in &self.ops {
            apply_op(&mut root, op)?;
        }
        value_to_doc(&root)
    }

    pub fn validate(&self, old: &Doc<'_>) -> Result<()> {
        let _ = self.apply(old)?;
        Ok(())
    }
}

/// Applies a validated patch to a document, returning a new owned document.
pub fn apply_patch(old: &Doc<'_>, patch: &Patch) -> Result<Doc<'static>> {
    patch.apply(old)
}

fn parse_pointer(pointer: &str) -> Result<Vec<Vec<u8>>> {
    if pointer.is_empty() {
        return Ok(Vec::new());
    }
    if !pointer.starts_with('/') {
        return Err(Error::simple(ErrorCode::InvalidPath));
    }
    let mut tokens = Vec::new();
    for raw in pointer[1..].split('/') {
        let bytes = raw.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'~' {
                match bytes.get(i + 1) {
                    Some(b'0') => {
                        out.push(b'~');
                        i += 2;
                    }
                    Some(b'1') => {
                        out.push(b'/');
                        i += 2;
                    }
                    Some(&h @ (b'8'..=b'9' | b'a'..=b'f' | b'A'..=b'F')) => {
                        let Some(lo) = bytes
                            .get(i + 2)
                            .copied()
                            .and_then(crate::diag_path::hex_digit)
                        else {
                            return Err(Error::simple(ErrorCode::InvalidPath));
                        };
                        let hi = crate::diag_path::hex_digit(h).unwrap_or(0);
                        out.push((hi << 4) | lo);
                        i += 3;
                    }
                    _ => return Err(Error::simple(ErrorCode::InvalidPath)),
                }
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        tokens.push(out);
    }
    Ok(tokens)
}

fn parse_array_index(token: &[u8]) -> Result<usize> {
    if token.is_empty() || !token.iter().all(|b| b.is_ascii_digit()) {
        return Err(Error::simple(ErrorCode::InvalidPath));
    }
    if token.len() > 1 && token[0] == b'0' {
        return Err(Error::simple(ErrorCode::InvalidPath));
    }
    core::str::from_utf8(token)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(|| Error::simple(ErrorCode::IndexOutOfBounds))
}

fn get_mut<'v>(root: &'v mut Value, tokens: &[Vec<u8>]) -> Result<&'v mut Value> {
    let mut cur = root;
    for tok in tokens {
        match cur {
            Value::Object(entries) => {
                let pos = entries
                    .iter()
                    .position(|(k, _)| k == tok)
                    .ok_or_else(|| Error::simple(ErrorCode::KeyNotFound))?;
                cur = &mut entries[pos].1;
            }
            Value::Array(items) => {
                let idx = parse_array_index(tok)?;
                if idx >= items.len() {
                    return Err(Error::simple(ErrorCode::IndexOutOfBounds));
                }
                cur = &mut items[idx];
            }
            _ => return Err(Error::simple(ErrorCode::TypeMismatch)),
        }
    }
    Ok(cur)
}

fn apply_op(root: &mut Value, op: &PatchOp) -> Result<()> {
    match op {
        PatchOp::Add { pointer, value } => {
            let tokens = parse_pointer(pointer)?;
            let Some((last, parents)) = tokens.split_last() else {
                return Err(Error::simple(ErrorCode::InvalidOperation));
            };
            let parent = get_mut(root, parents)?;
            match parent {
                Value::Object(entries) => {
                    if entries.iter().any(|(k, _)| k == last) {
                        return Err(Error::simple(ErrorCode::KeyExists));
                    }
                    entries.push((last.clone(), value.clone()));
                    Ok(())
                }
                Value::Array(items) => {
                    let idx = parse_array_index(last)?;
                    if idx > items.len() {
                        return Err(Error::simple(ErrorCode::IndexOutOfBounds));
                    }
                    items.insert(idx, value.clone());
                    Ok(())
                }
                _ => Err(Error::simple(ErrorCode::TypeMismatch)),
            }
        }
        PatchOp::Remove { pointer, old } => {
            let tokens = parse_pointer(pointer)?;
            let Some((last, parents)) = tokens.split_last() else {
                return Err(Error::simple(ErrorCode::InvalidOperation));
            };
            let parent = get_mut(root, parents)?;
            match parent {
                Value::Object(entries) => {
                    let pos = entries
                        .iter()
                        .position(|(k, _)| k == last)
                        .ok_or_else(|| Error::simple(ErrorCode::KeyNotFound))?;
                    if !value_eq(&entries[pos].1, old) {
                        return Err(Error::simple(ErrorCode::InvalidOperation));
                    }
                    entries.remove(pos);
                    Ok(())
                }
                Value::Array(items) => {
                    let idx = parse_array_index(last)?;
                    if idx >= items.len() {
                        return Err(Error::simple(ErrorCode::IndexOutOfBounds));
                    }
                    if !value_eq(&items[idx], old) {
                        return Err(Error::simple(ErrorCode::InvalidOperation));
                    }
                    items.remove(idx);
                    Ok(())
                }
                _ => Err(Error::simple(ErrorCode::TypeMismatch)),
            }
        }
        PatchOp::Replace { pointer, old, new } => {
            let tokens = parse_pointer(pointer)?;
            if tokens.is_empty() {
                if !value_eq(root, old) {
                    return Err(Error::simple(ErrorCode::InvalidOperation));
                }
                *root = new.clone();
                return Ok(());
            }
            let (last, parents) = tokens.split_last().unwrap();
            let parent = get_mut(root, parents)?;
            match parent {
                Value::Object(entries) => {
                    let pos = entries
                        .iter()
                        .position(|(k, _)| k == last)
                        .ok_or_else(|| Error::simple(ErrorCode::KeyNotFound))?;
                    if !value_eq(&entries[pos].1, old) {
                        return Err(Error::simple(ErrorCode::InvalidOperation));
                    }
                    entries[pos].1 = new.clone();
                    Ok(())
                }
                Value::Array(items) => {
                    let idx = parse_array_index(last)?;
                    if idx >= items.len() {
                        return Err(Error::simple(ErrorCode::IndexOutOfBounds));
                    }
                    if !value_eq(&items[idx], old) {
                        return Err(Error::simple(ErrorCode::InvalidOperation));
                    }
                    items[idx] = new.clone();
                    Ok(())
                }
                _ => Err(Error::simple(ErrorCode::TypeMismatch)),
            }
        }
    }
}

impl Doc<'_> {
    /// Computes a deterministic semantic diff from this document to `new`.
    pub fn diff(&self, new: &Doc<'_>) -> Diff {
        diff(self, new)
    }
}
