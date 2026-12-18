use crate::builder::builder_from_mut_parts;
use crate::doc::{Doc, DocView, Store};
use crate::error::{Error, ErrorCode, Result};
use crate::node::{KeyRef, Node, NodeId, ValueTag, DATA_AUX, KEY_AUX, NO_KEY, TEXT_VALIDATED};
use crate::value::Value;
use core::fmt;
use core::marker::PhantomData;

const MAX_PATH_IDS: usize = 130;
const MAX_PATH_SEGS: usize = 256;

/// Mutable owned document.
pub struct DocMut {
    pub(crate) store: crate::doc::Store<'static>,
    root_key_bloom: u64,
    wide_cache: Option<Box<WideCache>>,
    pub(crate) _not_sync: PhantomData<core::cell::Cell<()>>,
}

impl fmt::Debug for DocMut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DocMut(nodes={})", self.store.nodes.len())
    }
}

enum SingleValue<'v> {
    Bool(bool),
    Int(i64),
    Dec(f64),
    Text(&'v str),
    Bytes(&'v [u8]),
}

#[inline(always)]
fn prepare_single(value: SingleValue<'_>) -> (Node, Option<&[u8]>) {
    match value {
        SingleValue::Bool(v) => (Node::bool(v), None),
        SingleValue::Int(v) => (Node::int(v), None),
        SingleValue::Dec(v) => (Node::dec(v), None),
        SingleValue::Text(s) => (
            Node::bytes_node(ValueTag::Text, 0, 0, TEXT_VALIDATED),
            Some(s.as_bytes()),
        ),
        SingleValue::Bytes(b) => (Node::bytes_node(ValueTag::Bin, 0, 0, 0), Some(b)),
    }
}

#[inline(always)]
fn prepare_value_single(value: &Value) -> Option<(Node, Option<&[u8]>)> {
    match value {
        Value::Null => Some((Node::null(), None)),
        Value::Bool(v) => Some((Node::bool(*v), None)),
        Value::Int(v) => Some((Node::int(*v), None)),
        Value::Dec(v) => Some((Node::dec(*v), None)),
        Value::Text(s) => Some((
            Node::bytes_node(ValueTag::Text, 0, 0, TEXT_VALIDATED),
            Some(s.as_bytes()),
        )),
        Value::TextBytes(b) => Some((Node::bytes_node(ValueTag::Text, 0, 0, 0), Some(b))),
        Value::Bytes(b) => Some((Node::bytes_node(ValueTag::Bin, 0, 0, 0), Some(b))),
        Value::Array(items) if items.is_empty() => {
            Some((Node::container(ValueTag::Array, 0, 1), None))
        }
        Value::Object(entries) if entries.is_empty() => {
            Some((Node::container(ValueTag::Object, 0, 1), None))
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Default)]
struct ValueStats {
    nodes: u64,
    bytes: u64,
    keys: u64,
}

#[derive(Clone, Copy)]
struct PathIds {
    ids: [NodeId; MAX_PATH_IDS],
    len: usize,
}

impl PathIds {
    fn as_slice(&self) -> &[NodeId] {
        &self.ids[..self.len]
    }
}

#[allow(clippy::large_enum_variant)]
enum Ancestors {
    Root,
    Deep(PathIds),
}

impl Ancestors {
    fn slice(&self) -> &[NodeId] {
        match self {
            Ancestors::Root => &[0],
            Ancestors::Deep(p) => p.as_slice(),
        }
    }

    fn depth(&self) -> usize {
        match self {
            Ancestors::Root => 1,
            Ancestors::Deep(p) => p.len,
        }
    }
}

#[derive(Clone, Copy)]
enum Seg<'p> {
    Key(&'p [u8]),
    Index(usize),
}

// ---------------------------------------------------------------------------
// Lazy wide-object key index for DocMut (keeps repeated edits O(1) amortized
// for objects with more than 32 members; avoids O(m^2) linear scan chains).
// ---------------------------------------------------------------------------

const WIDE_OBJECT_THRESHOLD: u32 = 32;
const CACHE_SLOT_EMPTY: u32 = u32::MAX;

#[inline]
fn fnv_key(key: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in key {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[inline(always)]
fn root_key_bit(key: &[u8]) -> u64 {
    let first = key.first().copied().unwrap_or(0) as u64;
    let last = key.last().copied().unwrap_or(0) as u64;
    let mut h = ((key.len() as u64) << 16) ^ (first << 8) ^ last;
    h = h.wrapping_mul(0x9e3779b97f4a7c15);
    h ^= h >> 32;
    1u64 << ((h >> 56) & 63)
}

#[inline]
fn key_bytes_at<'a>(keys: &[KeyRef], buf: &'a [u8], key_idx: u32) -> Option<&'a [u8]> {
    let kr = *keys.get(key_idx as usize)?;
    let off = kr.off as usize;
    let len = kr.len as usize;
    buf.get(off..off.checked_add(len)?)
}

#[derive(Clone, Copy)]
struct CacheSlot {
    hash: u64,
    key_idx: u32,
    node_id: u32,
}

const CACHE_SLOT_INIT: CacheSlot = CacheSlot {
    hash: 0,
    key_idx: 0,
    node_id: CACHE_SLOT_EMPTY,
};

impl CacheSlot {
    #[inline]
    fn is_live(&self) -> bool {
        self.node_id != CACHE_SLOT_EMPTY && self.key_idx != NO_KEY
    }
}

struct WideCache {
    object: NodeId,
    members: u32,
    slots: Vec<CacheSlot>,
    mask: usize,
    len: usize,
    tombstones: usize,
}

impl WideCache {
    fn new(object: NodeId, hint: u32) -> WideCache {
        let cap = (hint as usize).saturating_mul(2).next_power_of_two().max(8);
        WideCache {
            object,
            members: hint,
            slots: vec![CACHE_SLOT_INIT; cap],
            mask: cap - 1,
            len: 0,
            tombstones: 0,
        }
    }

    fn insert_no_grow(&mut self, hash: u64, key_idx: u32, node_id: u32) {
        let mut pos = hash as usize & self.mask;
        let mut tombstone_pos = None;
        loop {
            let slot = self.slots[pos];
            if slot.node_id == CACHE_SLOT_EMPTY {
                let target = tombstone_pos.unwrap_or(pos);
                if tombstone_pos.is_some() {
                    self.tombstones -= 1;
                }
                self.slots[target] = CacheSlot {
                    hash,
                    key_idx,
                    node_id,
                };
                self.len += 1;
                return;
            }
            if slot.key_idx == NO_KEY && tombstone_pos.is_none() {
                tombstone_pos = Some(pos);
            }
            pos = (pos + 1) & self.mask;
        }
    }

    fn rehash(&mut self, new_cap: usize) {
        let cap = new_cap.max(8).next_power_of_two();
        let old_slots = core::mem::take(&mut self.slots);
        self.slots = vec![CACHE_SLOT_INIT; cap];
        self.mask = cap - 1;
        self.len = 0;
        self.tombstones = 0;
        for slot in old_slots {
            if slot.is_live() {
                self.insert_no_grow(slot.hash, slot.key_idx, slot.node_id);
            }
        }
    }

    fn insert_raw(&mut self, hash: u64, key_idx: u32, node_id: u32) {
        if (self.len + self.tombstones + 1).saturating_mul(2) > self.slots.len() {
            self.rehash(self.slots.len().saturating_mul(2));
        }
        self.insert_no_grow(hash, key_idx, node_id);
    }

    fn lookup(&self, keys: &[KeyRef], buf: &[u8], key: &[u8]) -> Option<NodeId> {
        let hash = fnv_key(key);
        let mut pos = hash as usize & self.mask;
        loop {
            let slot = self.slots[pos];
            if slot.node_id == CACHE_SLOT_EMPTY {
                return None;
            }
            if slot.key_idx != NO_KEY && slot.hash == hash {
                if let Some(kb) = key_bytes_at(keys, buf, slot.key_idx) {
                    if kb == key {
                        return Some(slot.node_id);
                    }
                }
            }
            pos = (pos + 1) & self.mask;
        }
    }

    fn cleanup_tombstones(&mut self) {
        if self.tombstones * 4 > self.slots.len() {
            let cap = self.slots.len();
            self.rehash(cap);
        }
    }
}

fn checked_u32_len(len: usize) -> Result<u32> {
    if len > u32::MAX as usize {
        Err(Error::simple(ErrorCode::LengthOverflow))
    } else {
        Ok(len as u32)
    }
}

impl DocMut {
    pub(crate) fn from_parts(nodes: Vec<Node>, keys: Vec<KeyRef>, buf: Vec<u8>) -> DocMut {
        let mut bloom = 0u64;
        if let Some(root) = nodes.first() {
            if root.tag() == ValueTag::Object {
                let mut c = 1usize;
                for _ in 0..root.child_count() {
                    let Some(n) = nodes.get(c) else { break };
                    if n.key != NO_KEY {
                        if let Some(kr) = keys.get(n.key as usize) {
                            let off = kr.off as usize;
                            let end = off.saturating_add(kr.len as usize);
                            if let Some(kb) = buf.get(off..end) {
                                bloom |= root_key_bit(kb);
                            }
                        }
                    }
                    c = c.saturating_add(n.subtree_size() as usize);
                }
            }
        }
        DocMut {
            store: Store {
                nodes,
                keys,
                owned: buf,
                borrowed: &[],
                aux: Vec::new(),
            },
            root_key_bloom: bloom,
            wide_cache: None,
            _not_sync: PhantomData,
        }
    }

    fn with_root(root: Node) -> DocMut {
        DocMut::from_parts(vec![root], Vec::new(), Vec::new())
    }

    pub fn null() -> DocMut {
        DocMut::with_root(Node::null())
    }

    pub fn bool(v: bool) -> DocMut {
        DocMut::with_root(Node::bool(v))
    }

    pub fn int(v: i64) -> DocMut {
        DocMut::with_root(Node::int(v))
    }

    pub fn dec(v: f64) -> DocMut {
        DocMut::with_root(Node::dec(v))
    }

    pub fn empty_array() -> DocMut {
        let mut nodes = Vec::with_capacity(8);
        nodes.push(Node::container(ValueTag::Array, 0, 1));
        DocMut::from_parts(nodes, Vec::new(), Vec::new())
    }

    #[inline(always)]
    pub fn empty_object() -> DocMut {
        let mut nodes = Vec::with_capacity(8);
        nodes.push(Node::container(ValueTag::Object, 0, 1));
        DocMut::from_parts(nodes, Vec::with_capacity(8), Vec::with_capacity(32))
    }

    pub fn str(s: &str) -> Result<DocMut> {
        Self::text(s)
    }

    pub fn text(s: &str) -> Result<DocMut> {
        let len = checked_u32_len(s.len())?;
        let mut buf = Vec::with_capacity(s.len());
        buf.extend_from_slice(s.as_bytes());
        Ok(DocMut::from_parts(
            vec![Node::bytes_node(ValueTag::Text, 0, len, TEXT_VALIDATED)],
            Vec::new(),
            buf,
        ))
    }

    pub fn text_bytes(b: &[u8]) -> Result<DocMut> {
        let len = checked_u32_len(b.len())?;
        let mut buf = Vec::with_capacity(b.len());
        buf.extend_from_slice(b);
        Ok(DocMut::from_parts(
            vec![Node::bytes_node(ValueTag::Text, 0, len, 0)],
            Vec::new(),
            buf,
        ))
    }

    pub fn bytes(b: &[u8]) -> Result<DocMut> {
        let len = checked_u32_len(b.len())?;
        let mut buf = Vec::with_capacity(b.len());
        buf.extend_from_slice(b);
        Ok(DocMut::from_parts(
            vec![Node::bytes_node(ValueTag::Bin, 0, len, 0)],
            Vec::new(),
            buf,
        ))
    }

    fn scalar_array_nodes(len: usize) -> Result<Vec<Node>> {
        if len >= u32::MAX as usize {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        let mut nodes = Vec::with_capacity(len + 1);
        nodes.push(Node::container(ValueTag::Array, len as u32, len as u32 + 1));
        Ok(nodes)
    }

    /// Convenience constructor for an array of `i64` scalars.
    pub fn int_array(values: &[i64]) -> Result<DocMut> {
        let mut nodes = Self::scalar_array_nodes(values.len())?;
        for &v in values {
            nodes.push(Node::int(v));
        }
        Ok(DocMut::from_parts(nodes, Vec::new(), Vec::new()))
    }

    /// Convenience constructor for an array of `f64` scalars.
    pub fn dec_array(values: &[f64]) -> Result<DocMut> {
        let mut nodes = Self::scalar_array_nodes(values.len())?;
        for &v in values {
            nodes.push(Node::dec(v));
        }
        Ok(DocMut::from_parts(nodes, Vec::new(), Vec::new()))
    }

    /// Convenience constructor for an array of `f32` scalars (stored as `Dec`).
    pub fn f32_array(values: &[f32]) -> Result<DocMut> {
        let mut nodes = Self::scalar_array_nodes(values.len())?;
        for &v in values {
            nodes.push(Node::dec(v as f64));
        }
        Ok(DocMut::from_parts(nodes, Vec::new(), Vec::new()))
    }

    /// Convenience constructor for an array of booleans.
    pub fn bool_array(values: &[bool]) -> Result<DocMut> {
        let mut nodes = Self::scalar_array_nodes(values.len())?;
        for &v in values {
            nodes.push(Node::bool(v));
        }
        Ok(DocMut::from_parts(nodes, Vec::new(), Vec::new()))
    }

    /// Builds a mutable document from an owned value tree.
    pub fn from_value(value: impl Into<Value>) -> Result<DocMut> {
        let value = value.into();
        let stats = validate_value(&value, 0)?;
        let mut m = DocMut::from_parts(Vec::new(), Vec::new(), Vec::new());
        m.check_stats_fit(&stats)?;
        m.write_value(&value, NO_KEY);
        m.root_key_bloom = 0;
        if m.store.nodes.first().map(|n| n.tag()) == Some(ValueTag::Object) {
            let mut c = 1usize;
            let cc = m.store.nodes[0].child_count();
            for _ in 0..cc {
                let n = m.store.nodes.get(c).copied();
                let Some(n) = n else { break };
                if n.key != NO_KEY {
                    if let Some(kr) = m.store.keys.get(n.key as usize).copied() {
                        let off = kr.off as usize;
                        let end = off.saturating_add(kr.len as usize);
                        if let Some(kb) = m.store.owned.get(off..end) {
                            m.root_key_bloom |= root_key_bit(kb);
                        }
                    }
                }
                c = c.saturating_add(n.subtree_size() as usize);
            }
        }
        Ok(m)
    }

    /// Read-only borrowed view sharing navigation with `Doc`.
    #[inline]
    pub fn as_doc(&self) -> DocView<'_> {
        DocView { store: &self.store }
    }

    pub fn validate(&self) -> Result<()> {
        self.as_doc().validate()
    }

    pub fn validate_strict(&self) -> Result<()> {
        self.as_doc().validate_strict()
    }

    /// Moves the document into a read-only `Doc<'static>` without copying.
    #[inline]
    pub fn freeze(self) -> Doc<'static> {
        Doc {
            store: Store {
                nodes: self.store.nodes,
                keys: self.store.keys,
                owned: self.store.owned,
                borrowed: &[],
                aux: Vec::new(),
            },
        }
    }

    /// Returns the backing buffers to a builder.
    pub fn into_builder(self) -> crate::DocBuilder<'static> {
        builder_from_mut_parts(self.store.nodes, self.store.keys, self.store.owned)
    }

    // ---- internal helpers -------------------------------------------------

    #[inline]
    fn check_stats_fit(&self, stats: &ValueStats) -> Result<()> {
        let limit = u32::MAX as u64;
        if (self.store.nodes.len() as u64) + stats.nodes > limit {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        if (self.store.owned.len() as u64) + stats.bytes > limit {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        if (self.store.keys.len() as u64) + stats.keys > limit {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        Ok(())
    }

    #[inline]
    fn get_node(&self, id: NodeId) -> Result<Node> {
        self.store
            .nodes
            .get(id as usize)
            .copied()
            .ok_or(Error::new(ErrorCode::NotFound, id))
    }

    fn node_key_bytes(&self, node: &Node) -> Option<&[u8]> {
        if node.key == NO_KEY {
            return None;
        }
        let kr = *self.store.keys.get(node.key as usize)?;
        let off = kr.off as usize;
        let len = kr.len as usize;
        let end = off.checked_add(len)?;
        self.store.owned.get(off..end)
    }

    fn node_data_bytes(&self, node: &Node) -> &[u8] {
        let off = node.off() as usize;
        let len = node.len() as usize;
        match off
            .checked_add(len)
            .and_then(|end| self.store.owned.get(off..end))
        {
            Some(s) => s,
            None => &[],
        }
    }

    fn nth_child(&self, parent: NodeId, index: usize) -> Result<NodeId> {
        self.get_node(parent)?;
        let mut c = parent
            .checked_add(1)
            .ok_or(Error::new(ErrorCode::NotFound, parent))?;
        for _ in 0..index {
            let cn = self.get_node(c)?;
            c = c
                .checked_add(cn.subtree_size())
                .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
        }
        if (c as usize) >= self.store.nodes.len() {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, index as u32));
        }
        Ok(c)
    }

    #[inline]
    fn ancestors_of(&self, target: NodeId) -> Result<Ancestors> {
        if target == 0 {
            if (target as usize) >= self.store.nodes.len() {
                return Err(Error::new(ErrorCode::NotFound, target));
            }
            return Ok(Ancestors::Root);
        }
        Ok(Ancestors::Deep(self.build_path_ids(target)?))
    }

    fn build_path_ids(&self, target: NodeId) -> Result<PathIds> {
        if (target as usize) >= self.store.nodes.len() {
            return Err(Error::new(ErrorCode::NotFound, target));
        }
        let mut path = PathIds {
            ids: [0; MAX_PATH_IDS],
            len: 1,
        };
        path.ids[0] = 0;
        let mut cur: usize = 0;
        let mut used = 1usize;
        loop {
            let node = self.store.nodes[cur];
            if !node.tag().is_container() {
                return Err(Error::new(ErrorCode::InvalidStructure, target));
            }
            let mut c = cur + 1;
            let mut found = false;
            for _ in 0..node.child_count() {
                let cn = *self
                    .store
                    .nodes
                    .get(c)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c as u32))?;
                let end = c + cn.subtree_size() as usize;
                if c == target as usize {
                    if used >= MAX_PATH_IDS {
                        return Err(Error::simple(ErrorCode::DepthLimit));
                    }
                    path.ids[used] = c as NodeId;
                    used += 1;
                    path.len = used;
                    return Ok(path);
                }
                if (target as usize) > c && (target as usize) < end {
                    if used >= MAX_PATH_IDS {
                        return Err(Error::simple(ErrorCode::DepthLimit));
                    }
                    path.ids[used] = c as NodeId;
                    used += 1;
                    cur = c;
                    found = true;
                    break;
                }
                c = end;
            }
            if !found {
                return Err(Error::new(ErrorCode::NotFound, target));
            }
        }
    }

    #[inline]
    fn apply_adjust(nodes: &mut [Node], path: &[NodeId], delta_sub: i64, parent_child_delta: i64) {
        if path.is_empty() {
            return;
        }
        for &id in &path[..path.len() - 1] {
            let n = &mut nodes[id as usize];
            let new = (n.subtree_size() as i64 + delta_sub) as u32;
            n.set_subtree_size(new);
        }
        let parent = *path.last().unwrap();
        let n = &mut nodes[parent as usize];
        let new_sub = (n.subtree_size() as i64 + delta_sub) as u32;
        if parent_child_delta != 0 {
            let new_cc = (n.child_count() as i64 + parent_child_delta) as u32;
            n.set_container_counts(new_cc, new_sub);
        } else {
            n.set_subtree_size(new_sub);
        }
    }

    /// Writes a pre-validated value at the end of the node array.
    #[inline(always)]
    fn write_value(&mut self, value: &Value, root_key: u32) {
        match value {
            Value::Null => {
                let mut n = Node::null();
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::Bool(v) => {
                let mut n = Node::bool(*v);
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::Int(v) => {
                let mut n = Node::int(*v);
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::Dec(v) => {
                let mut n = Node::dec(*v);
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::Text(s) => {
                let off = self.store.owned.len() as u32;
                let bytes = s.as_bytes();
                self.store.owned.extend_from_slice(bytes);
                let mut n =
                    Node::bytes_node(ValueTag::Text, off, bytes.len() as u32, TEXT_VALIDATED);
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::TextBytes(b) => {
                let off = self.store.owned.len() as u32;
                self.store.owned.extend_from_slice(b);
                let mut n = Node::bytes_node(ValueTag::Text, off, b.len() as u32, 0);
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::Bytes(b) => {
                let off = self.store.owned.len() as u32;
                self.store.owned.extend_from_slice(b);
                let mut n = Node::bytes_node(ValueTag::Bin, off, b.len() as u32, 0);
                n.key = root_key;
                self.store.nodes.push(n);
            }
            Value::Array(items) => {
                let idx = self.store.nodes.len();
                let mut n = Node::container(ValueTag::Array, items.len() as u32, 0);
                n.key = root_key;
                self.store.nodes.push(n);
                for item in items {
                    self.write_value(item, NO_KEY);
                }
                let sub = (self.store.nodes.len() - idx) as u32;
                self.store.nodes[idx].set_container_counts(items.len() as u32, sub);
            }
            Value::Object(entries) => {
                let idx = self.store.nodes.len();
                let mut n = Node::container(ValueTag::Object, entries.len() as u32, 0);
                n.key = root_key;
                self.store.nodes.push(n);
                for (k, v) in entries {
                    let off = self.store.owned.len() as u32;
                    self.store.owned.extend_from_slice(k);
                    let kidx = self.store.keys.len() as u32;
                    self.store.keys.push(KeyRef::new(off, k.len() as u32));
                    self.write_value(v, kidx);
                }
                let sub = (self.store.nodes.len() - idx) as u32;
                self.store.nodes[idx].set_container_counts(entries.len() as u32, sub);
            }
        }
    }

    #[inline]
    fn place_appended_subtree(&mut self, old_len: usize, insert_pos: usize, new_size: usize) {
        if insert_pos < old_len {
            self.store.nodes[insert_pos..old_len + new_size].rotate_right(new_size);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn replace_built_subtree(
        &mut self,
        old_id: usize,
        old_size: usize,
        new_start: usize,
        new_size: usize,
        path: &[NodeId],
        delta_sub: i64,
        parent_child_delta: i64,
    ) {
        let len = self.store.nodes.len();
        self.store.nodes.copy_within(old_id + old_size.., old_id);
        self.store.nodes.truncate(len - old_size);
        let new_start_after = new_start - old_size;
        if old_id < new_start_after {
            self.store.nodes[old_id..new_start_after + new_size].rotate_right(new_size);
        }
        Self::apply_adjust(&mut self.store.nodes, path, delta_sub, parent_child_delta);
    }

    fn build_wide_cache(&mut self, object: NodeId, child_count: u32) -> Result<()> {
        let mut cache = WideCache::new(object, child_count);
        let mut c = object
            .checked_add(1)
            .ok_or(Error::new(ErrorCode::InvalidStructure, object))?;
        for _ in 0..child_count {
            let n = *self
                .store
                .nodes
                .get(c as usize)
                .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
            if n.key != NO_KEY {
                let kr = *self
                    .store
                    .keys
                    .get(n.key as usize)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
                let off = kr.off as usize;
                let len = kr.len as usize;
                let end = off
                    .checked_add(len)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
                let kb = self
                    .store
                    .owned
                    .get(off..end)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
                cache.insert_raw(fnv_key(kb), n.key, c);
            }
            c = c
                .checked_add(n.subtree_size())
                .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
        }
        cache.members = child_count;
        self.wide_cache = Some(Box::new(cache));
        Ok(())
    }

    #[inline(always)]
    fn cache_note_insert(
        &mut self,
        insert_pos: usize,
        new_size: usize,
        new_member: Option<(NodeId, NodeId, u32)>,
    ) {
        let Some(cache) = self.wide_cache.as_mut() else {
            return;
        };
        let insert_pos = insert_pos as u32;
        let new_size = new_size as u32;
        let added = new_member.map(|(obj, node_id, key_idx)| {
            let hash = key_bytes_at(&self.store.keys, &self.store.owned, key_idx)
                .map(fnv_key)
                .unwrap_or(0);
            (obj, node_id, key_idx, hash)
        });
        if cache.object >= insert_pos {
            cache.object = cache.object.saturating_add(new_size);
        }
        for slot in cache.slots.iter_mut() {
            if slot.is_live() && slot.node_id >= insert_pos {
                slot.node_id = slot.node_id.saturating_add(new_size);
            }
        }
        if let Some((obj, node_id, key_idx, hash)) = added {
            if cache.object == obj {
                cache.insert_raw(hash, key_idx, node_id);
                cache.members = cache.members.saturating_add(1);
            }
        }
    }

    #[inline(always)]
    fn cache_note_replace(&mut self, old_id: usize, old_size: usize, new_size: usize) {
        let old = old_id as i64;
        let old_end = old + old_size as i64;
        let delta = new_size as i64 - old_size as i64;
        let invalid = if let Some(cache) = self.wide_cache.as_mut() {
            let obj = cache.object as i64;
            if obj >= old && obj < old_end {
                true
            } else {
                if obj >= old_end {
                    cache.object = (obj + delta) as u32;
                }
                let mut bad = false;
                for slot in cache.slots.iter_mut() {
                    if !slot.is_live() {
                        continue;
                    }
                    let nid = slot.node_id as i64;
                    if nid >= old && nid < old_end {
                        // Only replacing a direct member's value keeps its root
                        // at the same node id; any other overlap is unexpected.
                        if !(nid == old && obj < old) {
                            bad = true;
                            break;
                        }
                    } else if nid >= old_end {
                        slot.node_id = (nid + delta) as u32;
                    }
                }
                bad
            }
        } else {
            return;
        };
        if invalid {
            self.wide_cache = None;
        }
    }

    #[inline(always)]
    fn cache_note_remove(&mut self, removed_id: usize, removed_size: usize) {
        let rid = removed_id as i64;
        let rend = rid + removed_size as i64;
        let invalid = if let Some(cache) = self.wide_cache.as_mut() {
            let obj = cache.object as i64;
            if obj >= rid && obj < rend {
                true
            } else {
                if obj >= rend {
                    cache.object = (obj - removed_size as i64) as u32;
                }
                let mut bad = false;
                let mut removed_member = false;
                for slot in cache.slots.iter_mut() {
                    if !slot.is_live() {
                        continue;
                    }
                    let nid = slot.node_id as i64;
                    if nid >= rid && nid < rend {
                        if nid == rid {
                            slot.key_idx = NO_KEY;
                            slot.node_id = 0;
                            removed_member = true;
                        } else {
                            bad = true;
                            break;
                        }
                    } else if nid >= rend {
                        slot.node_id = (nid - removed_size as i64) as u32;
                    }
                }
                if !bad && removed_member {
                    cache.len -= 1;
                    cache.tombstones += 1;
                    cache.members = cache.members.saturating_sub(1);
                    cache.cleanup_tombstones();
                }
                bad
            }
        } else {
            return;
        };
        if invalid {
            self.wide_cache = None;
        }
    }

    #[inline]
    fn find_key_pos(&mut self, object: NodeId, key: &[u8]) -> Result<Option<NodeId>> {
        let onode = self.get_node(object)?;
        if onode.tag() != ValueTag::Object {
            return Err(Error::new(ErrorCode::TypeMismatch, object));
        }
        if object == 0 && self.root_key_bloom & root_key_bit(key) == 0 {
            return Ok(None);
        }
        let child_count = onode.child_count();
        if child_count <= WIDE_OBJECT_THRESHOLD {
            let mut c = object
                .checked_add(1)
                .ok_or(Error::new(ErrorCode::InvalidStructure, object))?;
            for _ in 0..child_count {
                let n = match self.store.nodes.get(c as usize) {
                    Some(&n) => n,
                    None => return Err(Error::new(ErrorCode::InvalidStructure, c)),
                };
                if n.key != NO_KEY {
                    if let Some(&kr) = self.store.keys.get(n.key as usize) {
                        if kr.len as usize == key.len() {
                            let off = kr.off as usize;
                            if let Some(kb) = self.store.owned.get(off..off + kr.len as usize) {
                                if kb == key {
                                    return Ok(Some(c));
                                }
                            }
                        }
                    }
                }
                c = c
                    .checked_add(n.subtree_size())
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c))?;
            }
            return Ok(None);
        }
        let cache_ok = self
            .wide_cache
            .as_ref()
            .is_some_and(|c| c.object == object && c.members == child_count);
        if !cache_ok {
            self.build_wide_cache(object, child_count)?;
        }
        let cache = self.wide_cache.as_ref().unwrap();
        Ok(cache.lookup(&self.store.keys, &self.store.owned, key))
    }

    fn extract_value(&self, id: NodeId) -> Value {
        let node = self.store.nodes[id as usize];
        match node.tag() {
            ValueTag::Null => Value::Null,
            ValueTag::Bool => Value::Bool(node.data != 0),
            ValueTag::Int => Value::Int(node.data as i64),
            ValueTag::Dec => Value::Dec(f64::from_bits(node.data)),
            ValueTag::Text => {
                let bytes = self.node_data_bytes(&node);
                match core::str::from_utf8(bytes) {
                    Ok(s) => Value::Text(s.to_owned()),
                    Err(_) => Value::TextBytes(bytes.to_vec()),
                }
            }
            ValueTag::Bin => Value::Bytes(self.node_data_bytes(&node).to_vec()),
            ValueTag::Array => {
                let count = node.child_count();
                let mut out = Vec::with_capacity(count as usize);
                let mut c = id + 1;
                for _ in 0..count {
                    out.push(self.extract_value(c));
                    c += self.store.nodes[c as usize].subtree_size();
                }
                Value::Array(out)
            }
            ValueTag::Object => {
                let count = node.child_count();
                let mut out = Vec::with_capacity(count as usize);
                let mut c = id + 1;
                for _ in 0..count {
                    let n = self.store.nodes[c as usize];
                    let key = self.node_key_bytes(&n).unwrap_or(&[]).to_vec();
                    out.push((key, self.extract_value(c)));
                    c += n.subtree_size();
                }
                Value::Object(out)
            }
        }
    }

    fn remove_raw(&mut self, node_id: NodeId, size: usize, path: &[NodeId]) -> Result<()> {
        let id = node_id as usize;
        let len = self.store.nodes.len();
        self.store.nodes.copy_within(id + size.., id);
        self.store.nodes.truncate(len - size);
        Self::apply_adjust(&mut self.store.nodes, path, -(size as i64), -1);
        self.cache_note_remove(id, size);
        Ok(())
    }

    // ---- public editing API ----------------------------------------------

    /// Appends a value to an array and returns its node id.
    pub fn push(&mut self, parent: NodeId, value: impl Into<Value>) -> Result<NodeId> {
        let value = value.into();
        let pnode = self.get_node(parent)?;
        if pnode.tag() != ValueTag::Array {
            return Err(Error::new(ErrorCode::TypeMismatch, parent));
        }
        let path = self.ancestors_of(parent)?;
        let stats = validate_value(&value, path.depth())?;
        self.check_stats_fit(&stats)?;
        let old_len = self.store.nodes.len();
        let insert_pos = parent as usize + pnode.subtree_size() as usize;
        let new_size = stats.nodes as usize;
        self.write_value(&value, NO_KEY);
        self.place_appended_subtree(old_len, insert_pos, new_size);
        Self::apply_adjust(&mut self.store.nodes, path.slice(), new_size as i64, 1);
        self.cache_note_insert(insert_pos, new_size, None);
        Ok(insert_pos as NodeId)
    }

    /// Inserts a value at `pos` within an array (`pos <= len`).
    pub fn insert_at(&mut self, parent: NodeId, pos: usize, value: impl Into<Value>) -> Result<()> {
        let value = value.into();
        let pnode = self.get_node(parent)?;
        if pnode.tag() != ValueTag::Array {
            return Err(Error::new(ErrorCode::TypeMismatch, parent));
        }
        if pos > pnode.child_count() as usize {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, pos as u32));
        }
        let path = self.ancestors_of(parent)?;
        let stats = validate_value(&value, path.depth())?;
        self.check_stats_fit(&stats)?;
        let insert_pos = if pos == 0 {
            parent as usize + 1
        } else {
            let prev = self.nth_child(parent, pos - 1)?;
            prev as usize + self.store.nodes[prev as usize].subtree_size() as usize
        };
        let old_len = self.store.nodes.len();
        let new_size = stats.nodes as usize;
        self.write_value(&value, NO_KEY);
        self.place_appended_subtree(old_len, insert_pos, new_size);
        Self::apply_adjust(&mut self.store.nodes, path.slice(), new_size as i64, 1);
        self.cache_note_insert(insert_pos, new_size, None);
        Ok(())
    }

    /// Upserts a member of an object; existing keys keep their position.
    #[inline(always)]
    pub fn insert(
        &mut self,
        object: NodeId,
        key: impl AsRef<[u8]>,
        value: impl Into<Value>,
    ) -> Result<()> {
        let key = key.as_ref();
        let value = value.into();
        if let Some((node, bytes)) = prepare_value_single(&value) {
            return self.insert_prepared(object, key, node, bytes);
        }
        let onode = self.get_node(object)?;
        if onode.tag != ValueTag::Object as u8 {
            return Err(Error::new(ErrorCode::TypeMismatch, object));
        }
        let deep;
        let path: &[NodeId] = if object == 0 {
            &[0]
        } else {
            deep = self.build_path_ids(object)?;
            deep.as_slice()
        };
        let stats = validate_value(&value, path.len())?;
        if let Some(child_id) = self.find_key_pos(object, key)? {
            self.check_stats_fit(&stats)?;
            let old_node = self.store.nodes[child_id as usize];
            let old_size = old_node.subtree_size() as usize;
            let new_size = stats.nodes as usize;
            let delta = new_size as i64 - old_size as i64;
            let old_len = self.store.nodes.len();
            self.write_value(&value, old_node.key);
            self.replace_built_subtree(
                child_id as usize,
                old_size,
                old_len,
                new_size,
                path,
                delta,
                0,
            );
            self.cache_note_replace(child_id as usize, old_size, new_size);
            Ok(())
        } else {
            self.insert_new_key_checked(object, &onode, path, key, &value, &stats)
        }
    }

    /// Upserts a text member directly from a borrowed `&str` without creating
    /// an owned `Value::Text(String)`.
    #[inline]
    pub fn insert_text(
        &mut self,
        object: NodeId,
        key: impl AsRef<[u8]>,
        value: &str,
    ) -> Result<()> {
        let key = key.as_ref();
        let (node, bytes) = prepare_single(SingleValue::Text(value));
        self.insert_prepared(object, key, node, bytes)
    }

    /// Upserts a `Bin` member directly from borrowed bytes.
    #[inline]
    pub fn insert_bytes(
        &mut self,
        object: NodeId,
        key: impl AsRef<[u8]>,
        value: &[u8],
    ) -> Result<()> {
        let key = key.as_ref();
        let (node, bytes) = prepare_single(SingleValue::Bytes(value));
        self.insert_prepared(object, key, node, bytes)
    }

    /// Upserts an `Int` member without constructing an intermediate `Value`.
    #[inline]
    pub fn insert_int(&mut self, object: NodeId, key: impl AsRef<[u8]>, value: i64) -> Result<()> {
        let key = key.as_ref();
        let (node, bytes) = prepare_single(SingleValue::Int(value));
        self.insert_prepared(object, key, node, bytes)
    }

    /// Upserts a `Dec` member without constructing an intermediate `Value`.
    #[inline]
    pub fn insert_dec(&mut self, object: NodeId, key: impl AsRef<[u8]>, value: f64) -> Result<()> {
        let key = key.as_ref();
        let (node, bytes) = prepare_single(SingleValue::Dec(value));
        self.insert_prepared(object, key, node, bytes)
    }

    /// Upserts a `Bool` member without constructing an intermediate `Value`.
    #[inline]
    pub fn insert_bool(
        &mut self,
        object: NodeId,
        key: impl AsRef<[u8]>,
        value: bool,
    ) -> Result<()> {
        let key = key.as_ref();
        let (node, bytes) = prepare_single(SingleValue::Bool(value));
        self.insert_prepared(object, key, node, bytes)
    }

    /// Inserts a new member; returns an error if the key already exists.
    #[inline]
    pub fn insert_new(
        &mut self,
        object: NodeId,
        key: impl AsRef<[u8]>,
        value: impl Into<Value>,
    ) -> Result<()> {
        let key = key.as_ref();
        let value = value.into();
        let onode = self.get_node(object)?;
        if onode.tag != ValueTag::Object as u8 {
            return Err(Error::new(ErrorCode::TypeMismatch, object));
        }
        if self.find_key_pos(object, key)?.is_some() {
            return Err(Error::new(ErrorCode::KeyExists, object));
        }
        let deep;
        let path: &[NodeId] = if object == 0 {
            &[0]
        } else {
            deep = self.build_path_ids(object)?;
            deep.as_slice()
        };
        let stats = validate_value(&value, path.len())?;
        self.insert_new_key_checked(object, &onode, path, key, &value, &stats)
    }

    #[inline(always)]
    fn try_insert_root_prepared(
        &mut self,
        key: &[u8],
        mut node: Node,
        bytes: Option<&[u8]>,
        root: Node,
        bit: u64,
    ) -> Result<bool> {
        let old_nodes = self.store.nodes.len();
        if (root.data >> 32) as usize != old_nodes {
            return Ok(false);
        }
        let bytes_len = bytes.map_or(0, |b| b.len());
        let limit = u32::MAX as u64;
        if old_nodes as u64 + 1 > limit
            || (self.store.owned.len() as u64) + bytes_len as u64 + key.len() as u64 > limit
            || (self.store.keys.len() as u64) + 1 > limit
        {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        let key_off = self.store.owned.len() as u32;
        self.store.owned.extend_from_slice(key);
        let key_idx = self.store.keys.len() as u32;
        self.store.keys.push(KeyRef::new(key_off, key.len() as u32));
        if let Some(b) = bytes {
            let byte_off = self.store.owned.len() as u32;
            self.store.owned.extend_from_slice(b);
            node.data = (byte_off as u64) | ((b.len() as u64) << 32);
        }
        node.key = key_idx;
        let insert_pos = old_nodes;
        self.store.nodes.push(node);
        let data = self.store.nodes[0].data;
        let new_cc = (data as u32) + 1;
        let new_sub = ((data >> 32) as u32) + 1;
        self.store.nodes[0].data = (new_cc as u64) | ((new_sub as u64) << 32);
        self.root_key_bloom |= bit;
        self.cache_note_insert(insert_pos, 1, Some((0, insert_pos as NodeId, key_idx)));
        Ok(true)
    }

    /// Writes a prepared single node at the end of `nodes`, appending its
    /// payload bytes if present and assigning `root_key`.
    #[inline(always)]
    fn write_prepared(&mut self, mut node: Node, bytes: Option<&[u8]>, root_key: u32) {
        if let Some(b) = bytes {
            let off = self.store.owned.len() as u32;
            self.store.owned.extend_from_slice(b);
            node.data = (off as u64) | ((b.len() as u64) << 32);
        }
        node.key = root_key;
        self.store.nodes.push(node);
    }

    #[inline(always)]
    fn insert_prepared(
        &mut self,
        object: NodeId,
        key: &[u8],
        node: Node,
        bytes: Option<&[u8]>,
    ) -> Result<()> {
        let onode = self.get_node(object)?;
        if onode.tag != ValueTag::Object as u8 {
            return Err(Error::new(ErrorCode::TypeMismatch, object));
        }
        let root_bit = if object == 0 {
            let bit = root_key_bit(key);
            if self.root_key_bloom & bit == 0
                && self.try_insert_root_prepared(key, node, bytes, onode, bit)?
            {
                return Ok(());
            }
            Some(bit)
        } else {
            None
        };
        let deep;
        let path: &[NodeId] = if object == 0 {
            &[0]
        } else {
            deep = self.build_path_ids(object)?;
            deep.as_slice()
        };
        let bytes_len = bytes.map_or(0, |b| b.len()) as u64;
        let stats = ValueStats {
            nodes: 1,
            bytes: bytes_len,
            keys: 0,
        };
        if let Some(child_id) = self.find_key_pos(object, key)? {
            self.check_stats_fit(&stats)?;
            let old_node = self.store.nodes[child_id as usize];
            let old_size = old_node.subtree_size() as usize;
            let delta = 1 - old_size as i64;
            let old_len = self.store.nodes.len();
            self.write_prepared(node, bytes, old_node.key);
            self.replace_built_subtree(child_id as usize, old_size, old_len, 1, path, delta, 0);
            self.cache_note_replace(child_id as usize, old_size, 1);
            Ok(())
        } else {
            let limit = u32::MAX as u64;
            if (self.store.nodes.len() as u64) + 1 > limit
                || (self.store.owned.len() as u64) + bytes_len + key.len() as u64 > limit
                || (self.store.keys.len() as u64) + 1 > limit
            {
                return Err(Error::simple(ErrorCode::LengthOverflow));
            }
            let old_len = self.store.nodes.len();
            let insert_pos = object as usize + onode.subtree_size() as usize;
            let key_off = self.store.owned.len() as u32;
            self.store.owned.extend_from_slice(key);
            let kidx = self.store.keys.len() as u32;
            self.store.keys.push(KeyRef::new(key_off, key.len() as u32));
            self.write_prepared(node, bytes, kidx);
            self.place_appended_subtree(old_len, insert_pos, 1);
            Self::apply_adjust(&mut self.store.nodes, path, 1, 1);
            if let Some(bit) = root_bit {
                self.root_key_bloom |= bit;
            }
            self.cache_note_insert(insert_pos, 1, Some((object, insert_pos as NodeId, kidx)));
            Ok(())
        }
    }

    #[inline]
    fn insert_new_key_checked(
        &mut self,
        object: NodeId,
        onode: &Node,
        path: &[NodeId],
        key: &[u8],
        value: &Value,
        stats: &ValueStats,
    ) -> Result<()> {
        // Account for the new key bytes and KeyRef entry in one check.
        let limit = u32::MAX as u64;
        if (self.store.nodes.len() as u64) + stats.nodes > limit
            || (self.store.owned.len() as u64) + stats.bytes + key.len() as u64 > limit
            || (self.store.keys.len() as u64) + stats.keys + 1 > limit
        {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        let new_size = stats.nodes as usize;
        let old_len = self.store.nodes.len();
        let insert_pos = object as usize + onode.subtree_size() as usize;
        let off = self.store.owned.len() as u32;
        self.store.owned.extend_from_slice(key);
        let kidx = self.store.keys.len() as u32;
        self.store.keys.push(KeyRef::new(off, key.len() as u32));
        self.write_value(value, kidx);
        self.place_appended_subtree(old_len, insert_pos, new_size);
        Self::apply_adjust(&mut self.store.nodes, path, new_size as i64, 1);
        if object == 0 {
            self.root_key_bloom |= root_key_bit(key);
        }
        self.cache_note_insert(
            insert_pos,
            new_size,
            Some((object, insert_pos as NodeId, kidx)),
        );
        Ok(())
    }

    /// Removes an array element at `pos`.
    pub fn remove(&mut self, parent: NodeId, pos: usize) -> Result<()> {
        let pnode = self.get_node(parent)?;
        if pnode.tag() != ValueTag::Array {
            return Err(Error::new(ErrorCode::TypeMismatch, parent));
        }
        if pos >= pnode.child_count() as usize {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, pos as u32));
        }
        let child = self.nth_child(parent, pos)?;
        let size = self.store.nodes[child as usize].subtree_size() as usize;
        let path = self.ancestors_of(parent)?;
        self.remove_raw(child, size, path.slice())
    }

    /// Removes an object member by key.
    pub fn remove_key(&mut self, object: NodeId, key: impl AsRef<[u8]>) -> Result<()> {
        let key = key.as_ref();
        let child = self
            .find_key_pos(object, key)?
            .ok_or_else(|| Error::new(ErrorCode::KeyNotFound, object))?;
        let size = self.store.nodes[child as usize].subtree_size() as usize;
        let path = self.ancestors_of(object)?;
        self.remove_raw(child, size, path.slice())
    }

    /// Removes and returns an array element.
    pub fn take(&mut self, parent: NodeId, pos: usize) -> Result<Value> {
        let pnode = self.get_node(parent)?;
        if pnode.tag() != ValueTag::Array {
            return Err(Error::new(ErrorCode::TypeMismatch, parent));
        }
        if pos >= pnode.child_count() as usize {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, pos as u32));
        }
        let child = self.nth_child(parent, pos)?;
        let size = self.store.nodes[child as usize].subtree_size() as usize;
        let path = self.ancestors_of(parent)?;
        let value = self.extract_value(child);
        let id = child as usize;
        let len = self.store.nodes.len();
        self.store.nodes.copy_within(id + size.., id);
        self.store.nodes.truncate(len - size);
        Self::apply_adjust(&mut self.store.nodes, path.slice(), -(size as i64), -1);
        self.cache_note_remove(id, size);
        Ok(value)
    }

    /// Removes and returns an object member.
    pub fn take_key(&mut self, object: NodeId, key: impl AsRef<[u8]>) -> Result<Value> {
        let key = key.as_ref();
        let child = self
            .find_key_pos(object, key)?
            .ok_or_else(|| Error::new(ErrorCode::KeyNotFound, object))?;
        let size = self.store.nodes[child as usize].subtree_size() as usize;
        let path = self.ancestors_of(object)?;
        let value = self.extract_value(child);
        let id = child as usize;
        let len = self.store.nodes.len();
        self.store.nodes.copy_within(id + size.., id);
        self.store.nodes.truncate(len - size);
        Self::apply_adjust(&mut self.store.nodes, path.slice(), -(size as i64), -1);
        self.cache_note_remove(id, size);
        Ok(value)
    }

    /// Replaces the `pos`-th child of an array or object (keeping object keys
    /// and member order).
    #[inline(always)]
    fn set_prepared(
        &mut self,
        parent: NodeId,
        pos: usize,
        node: Node,
        bytes: Option<&[u8]>,
    ) -> Result<()> {
        let pnode = self.get_node(parent)?;
        if !pnode.tag().is_container() {
            return Err(Error::new(ErrorCode::TypeMismatch, parent));
        }
        if pos >= pnode.child_count() as usize {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, pos as u32));
        }
        let child = self.nth_child(parent, pos)?;
        let path = self.ancestors_of(parent)?;
        let stats = ValueStats {
            nodes: 1,
            bytes: bytes.map_or(0, |b| b.len()) as u64,
            keys: 0,
        };
        self.check_stats_fit(&stats)?;
        let old_node = self.store.nodes[child as usize];
        let old_size = old_node.subtree_size() as usize;
        let delta = 1 - old_size as i64;
        let old_len = self.store.nodes.len();
        self.write_prepared(node, bytes, old_node.key);
        self.replace_built_subtree(child as usize, old_size, old_len, 1, path.slice(), delta, 0);
        self.cache_note_replace(child as usize, old_size, 1);
        Ok(())
    }

    /// Replaces an array element or object member value with borrowed text.
    #[inline]
    pub fn set_text(&mut self, parent: NodeId, pos: usize, value: &str) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Text(value));
        self.set_prepared(parent, pos, node, bytes)
    }

    /// Replaces a value with borrowed `Bin` bytes.
    #[inline]
    pub fn set_bytes(&mut self, parent: NodeId, pos: usize, value: &[u8]) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Bytes(value));
        self.set_prepared(parent, pos, node, bytes)
    }

    /// Replaces a value with an integer without constructing an intermediate `Value`.
    #[inline]
    pub fn set_int(&mut self, parent: NodeId, pos: usize, value: i64) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Int(value));
        self.set_prepared(parent, pos, node, bytes)
    }

    /// Replaces a value with a float without constructing an intermediate `Value`.
    #[inline]
    pub fn set_dec(&mut self, parent: NodeId, pos: usize, value: f64) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Dec(value));
        self.set_prepared(parent, pos, node, bytes)
    }

    /// Replaces a value with a boolean without constructing an intermediate `Value`.
    #[inline]
    pub fn set_bool(&mut self, parent: NodeId, pos: usize, value: bool) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Bool(value));
        self.set_prepared(parent, pos, node, bytes)
    }

    #[inline]
    fn set_path_prepared(&mut self, path: &str, node: Node, bytes: Option<&[u8]>) -> Result<()> {
        let mut segs = [Seg::Key(&[]); MAX_PATH_SEGS];
        let count = parse_path_segments(path, &mut segs)?;
        let bytes_len = bytes.map_or(0, |b| b.len()) as u64;
        let stats = ValueStats {
            nodes: 1,
            bytes: bytes_len,
            keys: 0,
        };
        if count == 0 {
            self.check_stats_fit(&stats)?;
            let old_len = self.store.nodes.len();
            self.write_prepared(node, bytes, NO_KEY);
            self.replace_built_subtree(0, old_len, old_len, 1, &[], 0, 0);
            self.cache_note_replace(0, old_len, 1);
            self.root_key_bloom = 0;
            return Ok(());
        }
        let mut ids = [0u32; MAX_PATH_IDS];
        ids[0] = 0;
        let mut used = 1usize;
        let mut cur: NodeId = 0;
        for seg in &segs[..count - 1] {
            let pnode = self.get_node(cur)?;
            let next = match seg {
                Seg::Key(k) => {
                    if pnode.tag() != ValueTag::Object {
                        return Err(Error::new(ErrorCode::TypeMismatch, cur));
                    }
                    match self.find_key_pos(cur, k)? {
                        Some(child) => child,
                        None => return Err(Error::new(ErrorCode::KeyNotFound, cur)),
                    }
                }
                Seg::Index(i) => {
                    if pnode.tag() != ValueTag::Array {
                        return Err(Error::new(ErrorCode::TypeMismatch, cur));
                    }
                    if *i >= pnode.child_count() as usize {
                        return Err(Error::new(ErrorCode::IndexOutOfBounds, *i as u32));
                    }
                    self.nth_child(cur, *i)?
                }
            };
            if used >= MAX_PATH_IDS {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            ids[used] = next;
            used += 1;
            cur = next;
        }
        let parent = cur;
        let pnode = self.get_node(parent)?;
        let ancestors = &ids[..used];
        match segs[count - 1] {
            Seg::Key(k) => {
                if pnode.tag() != ValueTag::Object {
                    return Err(Error::new(ErrorCode::TypeMismatch, parent));
                }
                let existing = self.find_key_pos(parent, k)?;
                if let Some(child) = existing {
                    self.check_stats_fit(&stats)?;
                    let old_node = self.store.nodes[child as usize];
                    let old_size = old_node.subtree_size() as usize;
                    let delta = 1 - old_size as i64;
                    let old_len = self.store.nodes.len();
                    self.write_prepared(node, bytes, old_node.key);
                    self.replace_built_subtree(
                        child as usize,
                        old_size,
                        old_len,
                        1,
                        ancestors,
                        delta,
                        0,
                    );
                    self.cache_note_replace(child as usize, old_size, 1);
                    Ok(())
                } else {
                    let limit = u32::MAX as u64;
                    if (self.store.nodes.len() as u64) + 1 > limit
                        || (self.store.owned.len() as u64) + bytes_len + k.len() as u64 > limit
                        || (self.store.keys.len() as u64) + 1 > limit
                    {
                        return Err(Error::simple(ErrorCode::LengthOverflow));
                    }
                    let old_len = self.store.nodes.len();
                    let insert_pos = parent as usize + pnode.subtree_size() as usize;
                    let off = self.store.owned.len() as u32;
                    self.store.owned.extend_from_slice(k);
                    let kidx = self.store.keys.len() as u32;
                    self.store.keys.push(KeyRef::new(off, k.len() as u32));
                    self.write_prepared(node, bytes, kidx);
                    self.place_appended_subtree(old_len, insert_pos, 1);
                    Self::apply_adjust(&mut self.store.nodes, ancestors, 1, 1);
                    if parent == 0 {
                        self.root_key_bloom |= root_key_bit(k);
                    }
                    self.cache_note_insert(
                        insert_pos,
                        1,
                        Some((parent, insert_pos as NodeId, kidx)),
                    );
                    Ok(())
                }
            }
            Seg::Index(i) => {
                if pnode.tag() != ValueTag::Array {
                    return Err(Error::new(ErrorCode::TypeMismatch, parent));
                }
                self.check_stats_fit(&stats)?;
                let len = pnode.child_count() as usize;
                if i < len {
                    let child = self.nth_child(parent, i)?;
                    let old_node = self.store.nodes[child as usize];
                    let old_size = old_node.subtree_size() as usize;
                    let delta = 1 - old_size as i64;
                    let old_len = self.store.nodes.len();
                    self.write_prepared(node, bytes, old_node.key);
                    self.replace_built_subtree(
                        child as usize,
                        old_size,
                        old_len,
                        1,
                        ancestors,
                        delta,
                        0,
                    );
                    self.cache_note_replace(child as usize, old_size, 1);
                    Ok(())
                } else if i == len {
                    let old_len = self.store.nodes.len();
                    let insert_pos = parent as usize + pnode.subtree_size() as usize;
                    self.write_prepared(node, bytes, NO_KEY);
                    self.place_appended_subtree(old_len, insert_pos, 1);
                    Self::apply_adjust(&mut self.store.nodes, ancestors, 1, 1);
                    self.cache_note_insert(insert_pos, 1, None);
                    Ok(())
                } else {
                    Err(Error::new(ErrorCode::IndexOutOfBounds, i as u32))
                }
            }
        }
    }

    /// Replaces a value at a dot/bracket path with borrowed text.
    #[inline]
    pub fn set_path_text(&mut self, path: &str, value: &str) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Text(value));
        self.set_path_prepared(path, node, bytes)
    }

    /// Replaces a value at a path with borrowed `Bin` bytes.
    #[inline]
    pub fn set_path_bytes(&mut self, path: &str, value: &[u8]) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Bytes(value));
        self.set_path_prepared(path, node, bytes)
    }

    /// Replaces a value at a path with an integer.
    #[inline]
    pub fn set_path_int(&mut self, path: &str, value: i64) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Int(value));
        self.set_path_prepared(path, node, bytes)
    }

    /// Replaces a value at a path with a float.
    #[inline]
    pub fn set_path_dec(&mut self, path: &str, value: f64) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Dec(value));
        self.set_path_prepared(path, node, bytes)
    }

    /// Replaces a value at a path with a boolean.
    #[inline]
    pub fn set_path_bool(&mut self, path: &str, value: bool) -> Result<()> {
        let (node, bytes) = prepare_single(SingleValue::Bool(value));
        self.set_path_prepared(path, node, bytes)
    }

    pub fn set(&mut self, parent: NodeId, pos: usize, value: impl Into<Value>) -> Result<()> {
        let value = value.into();
        if let Some((node, bytes)) = prepare_value_single(&value) {
            return self.set_prepared(parent, pos, node, bytes);
        }
        let pnode = self.get_node(parent)?;
        if !pnode.tag().is_container() {
            return Err(Error::new(ErrorCode::TypeMismatch, parent));
        }
        if pos >= pnode.child_count() as usize {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, pos as u32));
        }
        let child = self.nth_child(parent, pos)?;
        let path = self.ancestors_of(parent)?;
        let stats = validate_value(&value, path.depth())?;
        self.check_stats_fit(&stats)?;
        let old_node = self.store.nodes[child as usize];
        let old_size = old_node.subtree_size() as usize;
        let new_size = stats.nodes as usize;
        let delta = new_size as i64 - old_size as i64;
        let old_len = self.store.nodes.len();
        self.write_value(&value, old_node.key);
        self.replace_built_subtree(
            child as usize,
            old_size,
            old_len,
            new_size,
            path.slice(),
            delta,
            0,
        );
        self.cache_note_replace(child as usize, old_size, new_size);
        Ok(())
    }

    /// Writes at a dot/bracket path. Intermediate paths must exist; a missing
    /// final object key is inserted, and an array index equal to the array
    /// length appends.
    pub fn set_path(&mut self, path: &str, value: impl Into<Value>) -> Result<()> {
        let value = value.into();
        if let Some((node, bytes)) = prepare_value_single(&value) {
            return self.set_path_prepared(path, node, bytes);
        }
        let mut segs = [Seg::Key(&[]); MAX_PATH_SEGS];
        let count = parse_path_segments(path, &mut segs)?;
        if count == 0 {
            let stats = validate_value(&value, 0)?;
            self.check_stats_fit(&stats)?;
            let old_len = self.store.nodes.len();
            let new_size = stats.nodes as usize;
            self.write_value(&value, NO_KEY);
            self.replace_built_subtree(0, old_len, old_len, new_size, &[], 0, 0);
            self.cache_note_replace(0, old_len, new_size);
            self.root_key_bloom = 0;
            if self.store.nodes.first().map(|n| n.tag()) == Some(ValueTag::Object) {
                let mut c = 1usize;
                let cc = self.store.nodes[0].child_count();
                for _ in 0..cc {
                    let Some(n) = self.store.nodes.get(c).copied() else {
                        break;
                    };
                    if n.key != NO_KEY {
                        if let Some(kr) = self.store.keys.get(n.key as usize).copied() {
                            let off = kr.off as usize;
                            let end = off.saturating_add(kr.len as usize);
                            if let Some(kb) = self.store.owned.get(off..end) {
                                self.root_key_bloom |= root_key_bit(kb);
                            }
                        }
                    }
                    c = c.saturating_add(n.subtree_size() as usize);
                }
            }
            return Ok(());
        }
        let mut ids = [0u32; MAX_PATH_IDS];
        ids[0] = 0;
        let mut used = 1usize;
        let mut cur: NodeId = 0;
        for seg in &segs[..count - 1] {
            let node = self.get_node(cur)?;
            let next = match seg {
                Seg::Key(k) => {
                    if node.tag() != ValueTag::Object {
                        return Err(Error::new(ErrorCode::TypeMismatch, cur));
                    }
                    match self.find_key_pos(cur, k)? {
                        Some(child) => child,
                        None => return Err(Error::new(ErrorCode::KeyNotFound, cur)),
                    }
                }
                Seg::Index(i) => {
                    if node.tag() != ValueTag::Array {
                        return Err(Error::new(ErrorCode::TypeMismatch, cur));
                    }
                    if *i >= node.child_count() as usize {
                        return Err(Error::new(ErrorCode::IndexOutOfBounds, *i as u32));
                    }
                    self.nth_child(cur, *i)?
                }
            };
            if used >= MAX_PATH_IDS {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            ids[used] = next;
            used += 1;
            cur = next;
        }
        let parent = cur;
        let pnode = self.get_node(parent)?;
        let ancestors = &ids[..used];
        let last = segs[count - 1];
        match last {
            Seg::Key(k) => {
                if pnode.tag() != ValueTag::Object {
                    return Err(Error::new(ErrorCode::TypeMismatch, parent));
                }
                let existing = self.find_key_pos(parent, k)?;
                let stats = validate_value(&value, used)?;
                match existing {
                    Some(child) => {
                        self.check_stats_fit(&stats)?;
                        let old_node = self.store.nodes[child as usize];
                        let old_size = old_node.subtree_size() as usize;
                        let new_size = stats.nodes as usize;
                        let delta = new_size as i64 - old_size as i64;
                        let old_len = self.store.nodes.len();
                        self.write_value(&value, old_node.key);
                        self.replace_built_subtree(
                            child as usize,
                            old_size,
                            old_len,
                            new_size,
                            ancestors,
                            delta,
                            0,
                        );
                        self.cache_note_replace(child as usize, old_size, new_size);
                        Ok(())
                    }
                    None => {
                        let limit = u32::MAX as u64;
                        if (self.store.nodes.len() as u64) + stats.nodes > limit
                            || (self.store.owned.len() as u64) + stats.bytes + k.len() as u64
                                > limit
                            || (self.store.keys.len() as u64) + stats.keys + 1 > limit
                        {
                            return Err(Error::simple(ErrorCode::LengthOverflow));
                        }
                        let new_size = stats.nodes as usize;
                        let old_len = self.store.nodes.len();
                        let insert_pos = parent as usize + pnode.subtree_size() as usize;
                        let off = self.store.owned.len() as u32;
                        self.store.owned.extend_from_slice(k);
                        let kidx = self.store.keys.len() as u32;
                        self.store.keys.push(KeyRef::new(off, k.len() as u32));
                        self.write_value(&value, kidx);
                        self.place_appended_subtree(old_len, insert_pos, new_size);
                        Self::apply_adjust(&mut self.store.nodes, ancestors, new_size as i64, 1);
                        if parent == 0 {
                            self.root_key_bloom |= root_key_bit(k);
                        }
                        self.cache_note_insert(
                            insert_pos,
                            new_size,
                            Some((parent, insert_pos as NodeId, kidx)),
                        );
                        Ok(())
                    }
                }
            }
            Seg::Index(i) => {
                if pnode.tag() != ValueTag::Array {
                    return Err(Error::new(ErrorCode::TypeMismatch, parent));
                }
                let stats = validate_value(&value, used)?;
                self.check_stats_fit(&stats)?;
                let len = pnode.child_count() as usize;
                if i < len {
                    let child = self.nth_child(parent, i)?;
                    let old_node = self.store.nodes[child as usize];
                    let old_size = old_node.subtree_size() as usize;
                    let new_size = stats.nodes as usize;
                    let delta = new_size as i64 - old_size as i64;
                    let old_len = self.store.nodes.len();
                    self.write_value(&value, old_node.key);
                    self.replace_built_subtree(
                        child as usize,
                        old_size,
                        old_len,
                        new_size,
                        ancestors,
                        delta,
                        0,
                    );
                    self.cache_note_replace(child as usize, old_size, new_size);
                    Ok(())
                } else if i == len {
                    let new_size = stats.nodes as usize;
                    let old_len = self.store.nodes.len();
                    let insert_pos = parent as usize + pnode.subtree_size() as usize;
                    self.write_value(&value, NO_KEY);
                    self.place_appended_subtree(old_len, insert_pos, new_size);
                    Self::apply_adjust(&mut self.store.nodes, ancestors, new_size as i64, 1);
                    self.cache_note_insert(insert_pos, new_size, None);
                    Ok(())
                } else {
                    Err(Error::new(ErrorCode::IndexOutOfBounds, i as u32))
                }
            }
        }
    }

    /// Compacts dead blob bytes and unreferenced key table entries, then
    /// shrinks internal capacities to fit the live document.
    pub fn compact(&mut self) {
        self.wide_cache = None;
        let DocMut { store, .. } = self;
        let Store {
            nodes,
            keys,
            owned: buf,
            ..
        } = store;
        let old_buf: &[u8] = buf.as_slice();

        // Mark referenced key entries and compute exact live byte sizes.
        let mut key_map: Vec<u32> = vec![u32::MAX; keys.len()];
        let mut referenced_keys = 0usize;
        for node in nodes.iter() {
            if node.key != NO_KEY {
                if let Some(slot) = key_map.get_mut(node.key as usize) {
                    if *slot == u32::MAX {
                        *slot = u32::MAX - 1;
                        referenced_keys += 1;
                    }
                }
            }
        }
        let mut live_bytes = 0usize;
        for node in nodes.iter() {
            match node.tag() {
                ValueTag::Text | ValueTag::Bin => {
                    live_bytes += node.len() as usize;
                }
                _ => {}
            }
        }
        for (idx, kr) in keys.iter().enumerate() {
            if key_map[idx] == u32::MAX - 1 {
                live_bytes += kr.len as usize;
            }
        }

        let mut new_buf: Vec<u8> = Vec::with_capacity(live_bytes);
        let mut new_keys: Vec<KeyRef> = Vec::with_capacity(referenced_keys);
        for node in nodes.iter_mut() {
            node.flags &= !(DATA_AUX | KEY_AUX);
            match node.tag() {
                ValueTag::Text | ValueTag::Bin => {
                    let off = node.off() as usize;
                    let len = node.len() as usize;
                    let bytes = off
                        .checked_add(len)
                        .and_then(|end| old_buf.get(off..end))
                        .unwrap_or(&[]);
                    let new_off = new_buf.len() as u32;
                    new_buf.extend_from_slice(bytes);
                    node.data = (new_off as u64) | ((len as u64) << 32);
                }
                _ => {}
            }
            if node.key != NO_KEY {
                let old_idx = node.key as usize;
                if old_idx < keys.len() {
                    let mapped = key_map[old_idx];
                    if mapped == u32::MAX - 1 {
                        let kr = keys[old_idx];
                        let off = kr.off as usize;
                        let len = kr.len as usize;
                        let bytes = off
                            .checked_add(len)
                            .and_then(|end| old_buf.get(off..end))
                            .unwrap_or(&[]);
                        let new_off = new_buf.len() as u32;
                        new_buf.extend_from_slice(bytes);
                        let new_idx = new_keys.len() as u32;
                        new_keys.push(KeyRef::new(new_off, len as u32));
                        key_map[old_idx] = new_idx;
                        node.key = new_idx;
                    } else if mapped != u32::MAX {
                        node.key = mapped;
                    }
                }
            }
        }
        new_buf.shrink_to_fit();
        new_keys.shrink_to_fit();
        nodes.shrink_to_fit();
        *buf = new_buf;
        *keys = new_keys;
    }

    /// Shrinks internal storage capacities to fit the live document (also
    /// compacts dead blob/key bytes via [`DocMut::compact`]).
    pub fn shrink_to_fit(&mut self) {
        self.compact();
    }
}

fn parse_path_segments<'p>(path: &'p str, out: &mut [Seg<'p>; MAX_PATH_SEGS]) -> Result<usize> {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return Ok(0);
    }
    let mut count = 0usize;
    let mut i = 0usize;
    loop {
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
            i += 1;
        }
        if i == key_start || count >= MAX_PATH_SEGS {
            return Err(Error::simple(ErrorCode::InvalidPath));
        }
        out[count] = Seg::Key(&bytes[key_start..i]);
        count += 1;
        while i < bytes.len() && bytes[i] == b'[' {
            i += 1;
            let digits_start = i;
            let mut index: usize = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                index = index
                    .checked_mul(10)
                    .and_then(|v| v.checked_add((bytes[i] - b'0') as usize))
                    .ok_or(Error::simple(ErrorCode::InvalidPath))?;
                i += 1;
            }
            if i == digits_start || i >= bytes.len() || bytes[i] != b']' {
                return Err(Error::simple(ErrorCode::InvalidPath));
            }
            i += 1;
            if count >= MAX_PATH_SEGS {
                return Err(Error::simple(ErrorCode::InvalidPath));
            }
            out[count] = Seg::Index(index);
            count += 1;
        }
        if i == bytes.len() {
            return Ok(count);
        }
        if bytes[i] == b'.' {
            i += 1;
            if i == bytes.len() {
                return Err(Error::simple(ErrorCode::InvalidPath));
            }
        } else {
            return Err(Error::simple(ErrorCode::InvalidPath));
        }
    }
}

fn add_stats(a: &mut ValueStats, b: &ValueStats) -> Result<()> {
    a.nodes = a
        .nodes
        .checked_add(b.nodes)
        .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
    a.bytes = a
        .bytes
        .checked_add(b.bytes)
        .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
    a.keys = a
        .keys
        .checked_add(b.keys)
        .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
    Ok(())
}

fn check_value_keys_unique(entries: &[(Vec<u8>, Value)]) -> Result<()> {
    let m = entries.len();
    if m <= 1 {
        return Ok(());
    }
    if m <= 32 {
        for i in 0..m {
            for j in (i + 1)..m {
                if entries[i].0 == entries[j].0 {
                    return Err(Error::new(ErrorCode::DuplicateKey, i as u32));
                }
            }
        }
    } else {
        let mut scratch: Vec<(u64, usize)> = Vec::with_capacity(m);
        for (i, (k, _)) in entries.iter().enumerate() {
            let mut h = 0xcbf29ce484222325u64;
            for &b in k {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
            scratch.push((h, i));
        }
        scratch.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| entries[a.1].0.cmp(&entries[b.1].0))
        });
        for w in scratch.windows(2) {
            if entries[w[0].1].0 == entries[w[1].1].0 {
                return Err(Error::new(ErrorCode::DuplicateKey, w[0].1 as u32));
            }
        }
    }
    Ok(())
}

#[inline(always)]
fn validate_value(value: &Value, open_ancestors: usize) -> Result<ValueStats> {
    match value {
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Dec(_) => Ok(ValueStats {
            nodes: 1,
            bytes: 0,
            keys: 0,
        }),
        Value::Text(s) => Ok(ValueStats {
            nodes: 1,
            bytes: s.len() as u64,
            keys: 0,
        }),
        Value::TextBytes(b) | Value::Bytes(b) => Ok(ValueStats {
            nodes: 1,
            bytes: b.len() as u64,
            keys: 0,
        }),
        Value::Array(items) => {
            if open_ancestors >= 128 {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            let mut stats = ValueStats {
                nodes: 1,
                bytes: 0,
                keys: 0,
            };
            for item in items {
                let st = validate_value(item, open_ancestors + 1)?;
                add_stats(&mut stats, &st)?;
            }
            Ok(stats)
        }
        Value::Object(entries) => {
            if open_ancestors >= 128 {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            check_value_keys_unique(entries)?;
            let mut stats = ValueStats {
                nodes: 1,
                bytes: 0,
                keys: 0,
            };
            for (k, v) in entries {
                stats.bytes = stats
                    .bytes
                    .checked_add(k.len() as u64)
                    .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
                stats.keys = stats
                    .keys
                    .checked_add(1)
                    .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
                let st = validate_value(v, open_ancestors + 1)?;
                add_stats(&mut stats, &st)?;
            }
            Ok(stats)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_u32_len_boundaries() {
        assert_eq!(checked_u32_len(0).unwrap(), 0);
        assert_eq!(checked_u32_len(u32::MAX as usize).unwrap(), u32::MAX);
        assert_eq!(
            checked_u32_len(u32::MAX as usize + 1).unwrap_err().code(),
            ErrorCode::LengthOverflow
        );
    }

    #[test]
    fn compact_truncates_unreferenced_keys_and_capacity() {
        let mut m = DocMut::empty_object();
        for i in 0..100 {
            m.insert(
                0,
                format!("key_{i:03}").as_bytes(),
                format!("value-{i:03}-long-payload"),
            )
            .unwrap();
        }
        for i in 0..90 {
            m.remove_key(0, format!("key_{i:03}").as_bytes()).unwrap();
        }
        let keys_before = m.store.keys.len();
        let buf_cap_before = m.store.owned.capacity();
        m.compact();
        assert_eq!(keys_before, 100);
        assert_eq!(m.store.keys.len(), 10);
        assert!(m.store.owned.len() < buf_cap_before || buf_cap_before == m.store.owned.capacity());
        assert!(m.store.owned.capacity() <= buf_cap_before);
        assert_eq!(m.as_doc().root().len(), 10);
        for i in 90..100 {
            assert_eq!(
                m.as_doc()
                    .root()
                    .get_key(format!("key_{i:03}").as_bytes())
                    .unwrap()
                    .as_str()
                    .unwrap(),
                format!("value-{i:03}-long-payload")
            );
        }
        m.as_doc().validate().unwrap();
    }
}
