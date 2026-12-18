//! Generic multi-document merging with leaf origins, conflict reporting and
//! pluggable resolution policies. No FH domain semantics are embedded.

use crate::builder::DocBuilder;
use crate::diag_path::{owned_pointer, OwnedSeg};
use crate::doc::{Doc, NodeView};
use crate::error::{Error, ErrorCode, Result};
use crate::node::{NodeId, ValueTag};
use crate::source::{SourceMap, SourceSpan};
use std::collections::HashMap;

/// One merge input document with a stable identifier and optional source map.
#[derive(Clone, Copy)]
pub struct MergeInput<'a, 'b, 'd> {
    pub id: &'a str,
    pub doc: &'d Doc<'b>,
    pub source_map: Option<&'a SourceMap>,
}

/// Origin of a value: input document id plus optional source map span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin<'a> {
    pub doc_id: &'a str,
    pub span: Option<SourceSpan>,
}

/// Resolution action for a conflicting value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictAction {
    TakeLeft,
    TakeRight,
    Error,
    AppendArrays,
}

/// Merge conflict resolution strategy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeStrategy {
    /// Later input replaces conflicting values (default).
    Overwrite,
    /// Earlier input wins (keeps existing value).
    KeepExisting,
    /// Any conflict fails with `ErrorCode::KeyExists`.
    Error,
    /// Concatenate arrays on conflict; otherwise later input wins.
    AppendArrays,
}

impl MergeStrategy {
    pub fn action(&self, left: ValueTag, right: ValueTag) -> ConflictAction {
        match self {
            MergeStrategy::Overwrite => ConflictAction::TakeRight,
            MergeStrategy::KeepExisting => ConflictAction::TakeLeft,
            MergeStrategy::Error => ConflictAction::Error,
            MergeStrategy::AppendArrays => {
                if left == ValueTag::Array && right == ValueTag::Array {
                    ConflictAction::AppendArrays
                } else {
                    ConflictAction::TakeRight
                }
            }
        }
    }
}

/// Hook for custom merge conflict resolution.
pub trait MergePolicy {
    fn resolve(&self, pointer: &str, left: ValueTag, right: ValueTag) -> ConflictAction;
}

impl MergePolicy for MergeStrategy {
    fn resolve(&self, _pointer: &str, left: ValueTag, right: ValueTag) -> ConflictAction {
        self.action(left, right)
    }
}

impl<F> MergePolicy for F
where
    F: Fn(&str, ValueTag, ValueTag) -> ConflictAction,
{
    fn resolve(&self, pointer: &str, left: ValueTag, right: ValueTag) -> ConflictAction {
        self(pointer, left, right)
    }
}

/// Conflict report with both side origins and pointer path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict<'a> {
    pub pointer: String,
    pub left: Origin<'a>,
    pub right: Origin<'a>,
    pub left_tag: ValueTag,
    pub right_tag: ValueTag,
}

impl Conflict<'_> {
    pub fn path(&self) -> &str {
        &self.pointer
    }
}

/// Source origins of the final merged document nodes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OriginMap<'a> {
    entries: Vec<(NodeId, Origin<'a>)>,
}

impl<'a> OriginMap<'a> {
    pub fn get(&self, node_id: NodeId) -> Option<Origin<'a>> {
        self.entries
            .binary_search_by_key(&node_id, |&(id, _)| id)
            .ok()
            .map(|idx| self.entries[idx].1)
    }

    pub fn origin_by_pointer(&self, doc: &Doc<'_>, pointer: &str) -> Option<Origin<'a>> {
        let node = doc.pointer(pointer)?;
        self.get(node.id())
    }

    pub fn origin_by_path(&self, doc: &Doc<'_>, path: &str) -> Option<Origin<'a>> {
        let node = doc.get_path(path)?;
        self.get(node.id())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (NodeId, Origin<'a>)> + '_ {
        self.entries.iter().copied()
    }
}

/// Result of `merge_with_origin` / `merge_with_policy`.
#[derive(Debug)]
pub struct MergeResult<'a> {
    pub doc: Doc<'static>,
    pub origins: OriginMap<'a>,
    pub conflicts: Vec<Conflict<'a>>,
}

enum MVal<'a> {
    Null(Origin<'a>),
    Bool(bool, Origin<'a>),
    Int(i64, Origin<'a>),
    Dec(f64, Origin<'a>),
    Text(Vec<u8>, Origin<'a>),
    Bin(Vec<u8>, Origin<'a>),
    Array(Vec<MVal<'a>>, Origin<'a>),
    Object(Vec<(Vec<u8>, MVal<'a>)>, Origin<'a>),
}

impl<'a> MVal<'a> {
    fn tag(&self) -> ValueTag {
        match self {
            MVal::Null(_) => ValueTag::Null,
            MVal::Bool(..) => ValueTag::Bool,
            MVal::Int(..) => ValueTag::Int,
            MVal::Dec(..) => ValueTag::Dec,
            MVal::Text(..) => ValueTag::Text,
            MVal::Bin(..) => ValueTag::Bin,
            MVal::Array(..) => ValueTag::Array,
            MVal::Object(..) => ValueTag::Object,
        }
    }

    fn origin(&self) -> Origin<'a> {
        match self {
            MVal::Null(o)
            | MVal::Bool(_, o)
            | MVal::Int(_, o)
            | MVal::Dec(_, o)
            | MVal::Text(_, o)
            | MVal::Bin(_, o)
            | MVal::Array(_, o)
            | MVal::Object(_, o) => *o,
        }
    }
}

fn dec_eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

fn mval_eq(a: &MVal<'_>, b: &MVal<'_>) -> bool {
    match (a, b) {
        (MVal::Null(_), MVal::Null(_)) => true,
        (MVal::Bool(x, _), MVal::Bool(y, _)) => x == y,
        (MVal::Int(x, _), MVal::Int(y, _)) => x == y,
        (MVal::Dec(x, _), MVal::Dec(y, _)) => dec_eq(*x, *y),
        (MVal::Text(x, _), MVal::Text(y, _)) => x == y,
        (MVal::Bin(x, _), MVal::Bin(y, _)) => x == y,
        (MVal::Array(x, _), MVal::Array(y, _)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| mval_eq(a, b))
        }
        (MVal::Object(x, _), MVal::Object(y, _)) => {
            if x.len() != y.len() {
                return false;
            }
            if x.len() <= 32 {
                for (kx, vx) in x {
                    match y.iter().find(|(ky, _)| ky == kx) {
                        Some((_, vy)) if mval_eq(vx, vy) => {}
                        _ => return false,
                    }
                }
                true
            } else {
                let mut xs: Vec<&(Vec<u8>, MVal<'_>)> = x.iter().collect();
                let mut ys: Vec<&(Vec<u8>, MVal<'_>)> = y.iter().collect();
                xs.sort_by(|a, b| a.0.cmp(&b.0));
                ys.sort_by(|a, b| a.0.cmp(&b.0));
                xs.iter()
                    .zip(ys.iter())
                    .all(|(a, b)| a.0 == b.0 && mval_eq(&a.1, &b.1))
            }
        }
        _ => false,
    }
}

fn node_to_mval<'a>(
    node: NodeView<'_>,
    doc_id: &'a str,
    map: Option<&SourceMap>,
) -> Result<MVal<'a>> {
    let origin = Origin {
        doc_id,
        span: map.and_then(|m| m.span(node.id())),
    };
    match node.tag() {
        ValueTag::Null => Ok(MVal::Null(origin)),
        ValueTag::Bool => Ok(MVal::Bool(node.as_bool().unwrap_or(false), origin)),
        ValueTag::Int => Ok(MVal::Int(node.as_i64().unwrap_or(0), origin)),
        ValueTag::Dec => Ok(MVal::Dec(node.as_f64().unwrap_or(0.0), origin)),
        ValueTag::Text => {
            let raw = node
                .as_str_raw_bytes()
                .ok_or_else(|| Error::simple(ErrorCode::InvalidStructure))?;
            Ok(MVal::Text(raw.to_vec(), origin))
        }
        ValueTag::Bin => {
            let raw = node
                .as_bytes()
                .ok_or_else(|| Error::simple(ErrorCode::InvalidStructure))?;
            Ok(MVal::Bin(raw.to_vec(), origin))
        }
        ValueTag::Array => {
            let mut items = Vec::with_capacity(node.len());
            for child in node.iter() {
                items.push(node_to_mval(child, doc_id, map)?);
            }
            Ok(MVal::Array(items, origin))
        }
        ValueTag::Object => {
            let mut entries = Vec::with_capacity(node.len());
            for (key, child) in node.entries() {
                entries.push((key.to_vec(), node_to_mval(child, doc_id, map)?));
            }
            Ok(MVal::Object(entries, origin))
        }
    }
}

fn push_seg_key(path: &mut Vec<OwnedSeg>, key: &[u8]) {
    path.push(OwnedSeg::Key(key.to_vec()));
}

fn merge_mval<'a>(
    left: &mut MVal<'a>,
    right: MVal<'a>,
    path: &mut Vec<OwnedSeg>,
    policy: &dyn MergePolicy,
    conflicts: &mut Vec<Conflict<'a>>,
) -> Result<()> {
    if matches!(left, MVal::Object(..)) && matches!(right, MVal::Object(..)) {
        let MVal::Object(right_entries, _) = right else {
            unreachable!()
        };
        let MVal::Object(left_entries, _) = left else {
            unreachable!()
        };
        if left_entries.len().saturating_mul(right_entries.len()) > 1024 {
            // Wide objects: index the left side once to avoid O(m²) lookup.
            let mut index: HashMap<Vec<u8>, usize> = HashMap::with_capacity(left_entries.len());
            for (i, (k, _)) in left_entries.iter().enumerate() {
                index.insert(k.clone(), i);
            }
            for (key, rval) in right_entries {
                if let Some(&idx) = index.get(&key) {
                    push_seg_key(path, &key);
                    let res = merge_mval(&mut left_entries[idx].1, rval, path, policy, conflicts);
                    path.pop();
                    res?;
                } else {
                    let idx = left_entries.len();
                    index.insert(key.clone(), idx);
                    left_entries.push((key, rval));
                }
            }
        } else {
            for (key, rval) in right_entries {
                if let Some((_, lval)) = left_entries.iter_mut().find(|(k, _)| k == &key) {
                    push_seg_key(path, &key);
                    let res = merge_mval(lval, rval, path, policy, conflicts);
                    path.pop();
                    res?;
                } else {
                    left_entries.push((key, rval));
                }
            }
        }
        return Ok(());
    }

    if matches!(left, MVal::Array(..)) && matches!(right, MVal::Array(..)) {
        if mval_eq(left, &right) {
            return Ok(());
        }
        let pointer = owned_pointer(path);
        let action = policy.resolve(&pointer, left.tag(), right.tag());
        conflicts.push(Conflict {
            pointer,
            left: left.origin(),
            right: right.origin(),
            left_tag: left.tag(),
            right_tag: right.tag(),
        });
        match action {
            ConflictAction::TakeLeft => Ok(()),
            ConflictAction::TakeRight => {
                *left = right;
                Ok(())
            }
            ConflictAction::Error => Err(Error::simple(ErrorCode::KeyExists)),
            ConflictAction::AppendArrays => {
                let MVal::Array(r_items, _) = right else {
                    unreachable!()
                };
                let MVal::Array(l_items, _) = left else {
                    unreachable!()
                };
                l_items.extend(r_items);
                Ok(())
            }
        }
    } else if mval_eq(left, &right) {
        Ok(())
    } else {
        let pointer = owned_pointer(path);
        let action = policy.resolve(&pointer, left.tag(), right.tag());
        conflicts.push(Conflict {
            pointer,
            left: left.origin(),
            right: right.origin(),
            left_tag: left.tag(),
            right_tag: right.tag(),
        });
        match action {
            ConflictAction::TakeLeft => Ok(()),
            ConflictAction::TakeRight | ConflictAction::AppendArrays => {
                *left = right;
                Ok(())
            }
            ConflictAction::Error => Err(Error::simple(ErrorCode::KeyExists)),
        }
    }
}

fn build_mval<'a>(
    val: &MVal<'a>,
    builder: &mut DocBuilder<'static>,
    origins: &mut Vec<(NodeId, Origin<'a>)>,
) -> Result<()> {
    let node_id = builder.nodes.len() as NodeId;
    match val {
        MVal::Null(_) => builder.null()?,
        MVal::Bool(v, _) => builder.bool(*v)?,
        MVal::Int(v, _) => builder.int(*v)?,
        MVal::Dec(v, _) => builder.dec(*v)?,
        MVal::Text(bytes, _) => builder.text_bytes(bytes)?,
        MVal::Bin(bytes, _) => builder.bytes(bytes)?,
        MVal::Array(items, _) => {
            builder.begin_array()?;
            for item in items {
                build_mval(item, builder, origins)?;
            }
            builder.end_array()?;
        }
        MVal::Object(entries, _) => {
            builder.begin_object()?;
            for (key, value) in entries {
                builder.key(key)?;
                build_mval(value, builder, origins)?;
            }
            builder.end_object()?;
        }
    }
    origins.push((node_id, val.origin()));
    Ok(())
}

fn merge_impl<'a, 'b, 'd>(
    inputs: &[MergeInput<'a, 'b, 'd>],
    policy: &dyn MergePolicy,
) -> Result<MergeResult<'a>> {
    if inputs.is_empty() {
        return Err(Error::simple(ErrorCode::InvalidOperation));
    }
    let mut acc = node_to_mval(inputs[0].doc.root(), inputs[0].id, inputs[0].source_map)?;
    let mut conflicts = Vec::new();
    let mut path: Vec<OwnedSeg> = Vec::new();
    for input in &inputs[1..] {
        let next = node_to_mval(input.doc.root(), input.id, input.source_map)?;
        merge_mval(&mut acc, next, &mut path, policy, &mut conflicts)?;
    }
    let mut builder = DocBuilder::new();
    let mut origins = Vec::new();
    build_mval(&acc, &mut builder, &mut origins)?;
    let doc = builder.finish()?;
    let mut entries = origins;
    entries.sort_by_key(|&(id, _)| id);
    Ok(MergeResult {
        doc,
        origins: OriginMap { entries },
        conflicts,
    })
}

/// Merges documents with the default overwrite policy, discarding origins.
pub fn merge<'a, 'b, 'd>(inputs: &[MergeInput<'a, 'b, 'd>]) -> Result<Doc<'static>> {
    Ok(merge_impl(inputs, &MergeStrategy::Overwrite)?.doc)
}

/// Merges documents with the default overwrite policy, returning leaf origins
/// and a conflict report with both sides.
pub fn merge_with_origin<'a, 'b, 'd>(inputs: &[MergeInput<'a, 'b, 'd>]) -> Result<MergeResult<'a>> {
    merge_impl(inputs, &MergeStrategy::Overwrite)
}

/// Merges documents with an explicit built-in strategy.
pub fn merge_with_strategy<'a, 'b, 'd>(
    inputs: &[MergeInput<'a, 'b, 'd>],
    strategy: MergeStrategy,
) -> Result<Doc<'static>> {
    Ok(merge_impl(inputs, &strategy)?.doc)
}

/// Merges documents with a custom policy hook, returning origins and conflicts.
pub fn merge_with_policy<'a, 'b, 'd>(
    inputs: &[MergeInput<'a, 'b, 'd>],
    policy: &dyn MergePolicy,
) -> Result<MergeResult<'a>> {
    merge_impl(inputs, policy)
}
