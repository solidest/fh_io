use crate::error::{Error, ErrorCode, Result};
use crate::index::{build_object_index, ObjectIndex, ObjectIndexes};
use crate::node::{KeyRef, Node, NodeId, ValueTag, DATA_AUX, KEY_AUX, NO_KEY, TEXT_VALIDATED};
use crate::path;
use crate::validate;
use core::fmt;

/// Owned storage for the nodes, key table and byte buffers of a document.
///
/// `borrowed` holds externally owned primary bytes (zero-copy decode or a
/// source-bound builder); `owned` holds owned primary bytes (owned decode,
/// owned builder, `DocMut`). They are never both populated for the same
/// document's primary text, so `owned.is_empty()` selects the borrowed slice.
/// `aux` holds builder-written bytes flagged `DATA_AUX`/`KEY_AUX` alongside a
/// borrowed primary.
pub(crate) struct Store<'a> {
    pub(crate) nodes: Vec<Node>,
    pub(crate) keys: Vec<KeyRef>,
    pub(crate) owned: Vec<u8>,
    pub(crate) borrowed: &'a [u8],
    pub(crate) aux: Vec<u8>,
}

impl Store<'_> {
    #[inline]
    fn primary(&self) -> &[u8] {
        if self.owned.is_empty() {
            self.borrowed
        } else {
            self.owned.as_slice()
        }
    }

    #[inline]
    pub(crate) fn view(&self) -> View<'_> {
        View {
            nodes: self.nodes.as_slice(),
            keys: self.keys.as_slice(),
            primary: self.primary(),
            aux: self.aux.as_slice(),
        }
    }

    #[inline]
    pub(crate) fn get_node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id as usize)
    }

    /// Returns the node or a Null node when the id is out of range.
    #[inline]
    pub(crate) fn node(&self, id: NodeId) -> Node {
        match self.nodes.get(id as usize) {
            Some(&n) => n,
            None => Node::null(),
        }
    }

    #[inline]
    pub(crate) fn node_data_bytes(&self, node: Node) -> Option<&[u8]> {
        match node.tag() {
            ValueTag::Text | ValueTag::Bin => {}
            _ => return None,
        }
        let off = node.off() as usize;
        let len = node.len() as usize;
        let end = off.checked_add(len)?;
        let buf = if node.flags & DATA_AUX != 0 {
            self.aux.as_slice()
        } else {
            self.primary()
        };
        buf.get(off..end)
    }

    #[inline]
    pub(crate) fn node_key_bytes(&self, node: Node) -> Option<&[u8]> {
        if node.key == NO_KEY {
            return None;
        }
        let kr = *self.keys.get(node.key as usize)?;
        let off = kr.off as usize;
        let len = kr.len as usize;
        let end = off.checked_add(len)?;
        let buf = if node.flags & KEY_AUX != 0 {
            self.aux.as_slice()
        } else {
            self.primary()
        };
        buf.get(off..end)
    }

    #[inline(always)]
    pub(crate) fn get_index(&self, array_id: NodeId, index: usize) -> Option<NodeId> {
        let parent = *self.nodes.get(array_id as usize)?;
        if parent.tag != ValueTag::Array as u8 || index >= parent.data as u32 as usize {
            return None;
        }
        let nodes = self.nodes.as_slice();
        let mut c = (array_id as usize) + 1;
        let mut remaining = index;
        while remaining > 0 {
            let cn = *nodes.get(c)?;
            if cn.tag >= ValueTag::Array as u8 {
                c = c.checked_add((cn.data >> 32) as usize)?;
            } else {
                // `c < nodes.len()` was checked by `nodes.get(c)` above, so
                // incrementing by one cannot overflow `usize`.
                c += 1;
            }
            remaining -= 1;
        }
        if c < nodes.len() {
            Some(c as NodeId)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn find_key(&self, object_id: NodeId, key: &[u8]) -> Option<NodeId> {
        let object = *self.nodes.get(object_id as usize)?;
        if object.tag != ValueTag::Object as u8 {
            return None;
        }
        let nodes = self.nodes.as_slice();
        let mut c = object_id.checked_add(1)?;
        let mut remaining = object.data as u32;
        while remaining > 0 {
            let node = *nodes.get(c as usize)?;
            if let Some(k) = self.node_key_bytes(node) {
                if k.len() == key.len() && k == key {
                    return Some(c);
                }
            }
            let step = if node.tag >= ValueTag::Array as u8 {
                (node.data >> 32) as u32
            } else {
                1
            };
            c = c.checked_add(step)?;
            remaining -= 1;
        }
        None
    }
}

/// Borrowed internal view over the flat representation.
#[derive(Clone, Copy)]
pub(crate) struct View<'d> {
    pub(crate) nodes: &'d [Node],
    pub(crate) keys: &'d [KeyRef],
    pub(crate) primary: &'d [u8],
    pub(crate) aux: &'d [u8],
}

impl<'d> View<'d> {
    #[inline]
    pub(crate) fn get_node(&self, id: NodeId) -> Option<&'d Node> {
        let nodes: &'d [Node] = self.nodes;
        nodes.get(id as usize)
    }

    /// Returns the node or a Null node when the id is out of range.
    #[inline]
    pub(crate) fn node(&self, id: NodeId) -> Node {
        let nodes: &'d [Node] = self.nodes;
        match nodes.get(id as usize) {
            Some(&n) => n,
            None => Node::null(),
        }
    }

    #[inline]
    pub(crate) fn tag(&self, id: NodeId) -> ValueTag {
        self.node(id).tag()
    }

    #[inline(always)]
    pub(crate) fn node_data_bytes(&self, node: Node) -> Option<&'d [u8]> {
        match node.tag() {
            ValueTag::Text | ValueTag::Bin => {}
            _ => return None,
        }
        let off = node.off() as usize;
        let len = node.len() as usize;
        let end = off.checked_add(len)?;
        let buf: &'d [u8] = if node.flags & DATA_AUX != 0 {
            self.aux
        } else {
            self.primary
        };
        buf.get(off..end)
    }

    #[inline(always)]
    pub(crate) fn node_key_bytes(&self, node: Node) -> Option<&'d [u8]> {
        if node.key == NO_KEY {
            return None;
        }
        let keys: &'d [KeyRef] = self.keys;
        let kr = *keys.get(node.key as usize)?;
        let off = kr.off as usize;
        let len = kr.len as usize;
        let end = off.checked_add(len)?;
        let buf: &'d [u8] = if node.flags & KEY_AUX != 0 {
            self.aux
        } else {
            self.primary
        };
        buf.get(off..end)
    }

    /// Returns the nth direct child of an Array or Object.
    #[inline]
    pub(crate) fn child_at(&self, parent_id: NodeId, n: usize) -> Option<NodeId> {
        let parent = *self.get_node(parent_id)?;
        if !parent.tag().is_container() {
            return None;
        }
        if n >= parent.child_count() as usize {
            return None;
        }
        let mut c = parent_id.checked_add(1)?;
        let nodes: &'d [Node] = self.nodes;
        for _ in 0..n {
            let cn = *nodes.get(c as usize)?;
            c = c.checked_add(cn.subtree_size())?;
        }
        if (c as usize) < nodes.len() {
            Some(c)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn find_key(&self, object_id: NodeId, key: &[u8]) -> Option<NodeId> {
        let object = *self.get_node(object_id)?;
        if object.tag() != ValueTag::Object {
            return None;
        }
        let nodes: &'d [Node] = self.nodes;
        let mut c = object_id.checked_add(1)?;
        let mut remaining = object.child_count();
        while remaining > 0 {
            let node = *nodes.get(c as usize)?;
            if let Some(k) = self.node_key_bytes(node) {
                if k.len() == key.len() && k == key {
                    return Some(c);
                }
            }
            c = c.checked_add(node.subtree_size())?;
            remaining -= 1;
        }
        None
    }

    #[inline]
    pub(crate) fn get_index(&self, array_id: NodeId, index: usize) -> Option<NodeId> {
        if self.tag(array_id) != ValueTag::Array {
            return None;
        }
        self.child_at(array_id, index)
    }
}

/// Read-only document, either borrowing an input buffer or owning one.
pub struct Doc<'a> {
    pub(crate) store: Store<'a>,
}

impl<'a> Doc<'a> {
    #[inline]
    pub(crate) fn view(&self) -> View<'_> {
        self.store.view()
    }

    /// Returns a read-only borrowed view.
    #[inline]
    pub fn as_view(&self) -> DocView<'_> {
        DocView { store: &self.store }
    }

    #[inline]
    pub fn root(&self) -> NodeView<'_> {
        NodeView::unknown(&self.store, 0)
    }

    #[inline]
    pub fn node(&self, id: NodeId) -> NodeView<'_> {
        NodeView::unknown(&self.store, id)
    }

    #[inline]
    pub fn try_node(&self, id: NodeId) -> Option<NodeView<'_>> {
        if (id as usize) < self.store.nodes.len() {
            Some(self.node(id))
        } else {
            None
        }
    }

    #[inline]
    pub fn node_count(&self) -> usize {
        self.store.nodes.len()
    }

    #[inline]
    pub fn iter_nodes(&self) -> DocIter<'_> {
        DocIter {
            store: &self.store,
            next_id: 0,
        }
    }

    #[inline]
    pub fn get_path(&self, path: &str) -> Option<NodeView<'_>> {
        let v = self.view();
        let id = path::resolve(&v, 0, path)?;
        Some(NodeView::unknown(&self.store, id))
    }

    #[inline]
    pub fn pointer(&self, pointer: &str) -> Option<NodeView<'_>> {
        let v = self.view();
        let id = path::resolve_pointer(&v, 0, pointer)?;
        Some(NodeView::unknown(&self.store, id))
    }

    pub fn object_index(&self, node: NodeId) -> Option<ObjectIndex<'_>> {
        build_object_index(self.view(), node)
    }

    pub fn build_indexes(&self, min_members: usize) -> ObjectIndexes<'_> {
        ObjectIndexes::build(self.view(), min_members)
    }

    pub fn validate(&self) -> Result<()> {
        validate::validate_view(&self.view(), false)
    }

    pub fn validate_strict(&self) -> Result<()> {
        validate::validate_view(&self.view(), true)
    }

    /// Deep copies the document into an owned `Doc<'static>`.
    pub fn to_owned(&self) -> Doc<'static> {
        let owned = if self.store.owned.is_empty() {
            self.store.primary().to_vec()
        } else {
            self.store.owned.clone()
        };
        Doc {
            store: Store {
                nodes: self.store.nodes.clone(),
                keys: self.store.keys.clone(),
                owned,
                borrowed: &[],
                aux: self.store.aux.clone(),
            },
        }
    }

    /// Shrinks internal storage capacities to fit their current contents.
    /// Owned primary buffers are shrunk; borrowed input slices cannot be shrunk.
    pub fn shrink_to_fit(&mut self) {
        self.store.nodes.shrink_to_fit();
        self.store.keys.shrink_to_fit();
        self.store.owned.shrink_to_fit();
        self.store.aux.shrink_to_fit();
    }

    /// Explicit deep copy into an editable document. Text values and object
    /// keys must be valid UTF-8.
    pub fn to_mut(&self) -> Result<crate::DocMut> {
        to_mut_impl(self.view(), false)
    }

    /// Shallow copy: scalar values are copied, containers become empty.
    pub fn to_mut_shallow(&self) -> Result<crate::DocMut> {
        to_mut_impl(self.view(), true)
    }

    /// Returns the backing buffers to a fresh builder.
    pub fn into_builder(self) -> crate::DocBuilder<'static> {
        let store = self.store;
        crate::builder::builder_from_doc_parts(
            store.nodes,
            store.keys,
            store.owned,
            store.borrowed,
            store.aux,
        )
    }

    pub fn encode_fhbin(&self) -> Result<Vec<u8>> {
        crate::fhbin::encode_new(self.view(), 0)
    }

    pub fn encode_fhbin_into(&self, out: &mut Vec<u8>) -> Result<()> {
        crate::fhbin::encode_into(self.view(), 0, out)
    }

    pub fn encode_node_fhbin(&self, node: NodeId) -> Result<Vec<u8>> {
        if (node as usize) >= self.store.nodes.len() {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, node));
        }
        crate::fhbin::encode_new(self.view(), node)
    }

    pub fn encode_node_fhbin_into(&self, node: NodeId, out: &mut Vec<u8>) -> Result<()> {
        if (node as usize) >= self.store.nodes.len() {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, node));
        }
        crate::fhbin::encode_into(self.view(), node, out)
    }

    /// Order-sensitive equality (objects compare members in position).
    pub fn eq_ordered(&self, other: &Doc<'_>) -> bool {
        nodes_eq(&self.view(), 0, &other.view(), 0, true)
    }
}

impl fmt::Debug for Doc<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Doc(nodes={})", self.store.nodes.len())
    }
}

impl PartialEq for Doc<'_> {
    fn eq(&self, other: &Self) -> bool {
        nodes_eq(&self.view(), 0, &other.view(), 0, false)
    }
}

impl core::hash::Hash for Doc<'_> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(canonical_hash(&self.view(), 0));
    }
}

/// Borrowed read-only view shared by `Doc` and `DocMut`.
#[derive(Clone, Copy)]
pub struct DocView<'d> {
    pub(crate) store: &'d Store<'d>,
}

impl<'d> DocView<'d> {
    #[inline]
    pub fn root(self) -> NodeView<'d> {
        NodeView::unknown(self.store, 0)
    }

    #[inline]
    pub fn node(self, id: NodeId) -> NodeView<'d> {
        NodeView::unknown(self.store, id)
    }

    #[inline]
    pub fn try_node(self, id: NodeId) -> Option<NodeView<'d>> {
        if (id as usize) < self.store.nodes.len() {
            Some(self.node(id))
        } else {
            None
        }
    }

    #[inline]
    pub fn node_count(self) -> usize {
        self.store.nodes.len()
    }

    #[inline]
    pub fn iter_nodes(self) -> DocIter<'d> {
        DocIter {
            store: self.store,
            next_id: 0,
        }
    }

    #[inline]
    pub fn get_path(self, path: &str) -> Option<NodeView<'d>> {
        let v = self.store.view();
        let id = path::resolve(&v, 0, path)?;
        Some(NodeView::unknown(self.store, id))
    }

    #[inline]
    pub fn pointer(self, pointer: &str) -> Option<NodeView<'d>> {
        let v = self.store.view();
        let id = path::resolve_pointer(&v, 0, pointer)?;
        Some(NodeView::unknown(self.store, id))
    }

    pub fn object_index(self, node: NodeId) -> Option<ObjectIndex<'d>> {
        let v = self.store.view();
        build_object_index(v, node)
    }

    pub fn build_indexes(self, min_members: usize) -> ObjectIndexes<'d> {
        ObjectIndexes::build(self.store.view(), min_members)
    }

    pub fn validate(&self) -> Result<()> {
        validate::validate_view(&self.store.view(), false)
    }

    pub fn validate_strict(&self) -> Result<()> {
        validate::validate_view(&self.store.view(), true)
    }

    pub fn to_owned(self) -> Doc<'static> {
        Doc {
            store: Store {
                nodes: self.store.nodes.clone(),
                keys: self.store.keys.clone(),
                owned: self.store.primary().to_vec(),
                borrowed: &[],
                aux: self.store.aux.clone(),
            },
        }
    }

    pub fn to_mut(&self) -> Result<crate::DocMut> {
        to_mut_impl(self.store.view(), false)
    }

    pub fn to_mut_shallow(&self) -> Result<crate::DocMut> {
        to_mut_impl(self.store.view(), true)
    }

    pub fn encode_fhbin(&self) -> Result<Vec<u8>> {
        let v = self.store.view();
        crate::fhbin::encode_new(v, 0)
    }

    pub fn encode_fhbin_into(&self, out: &mut Vec<u8>) -> Result<()> {
        let v = self.store.view();
        crate::fhbin::encode_into(v, 0, out)
    }

    pub fn encode_node_fhbin(self, node: NodeId) -> Result<Vec<u8>> {
        if (node as usize) >= self.store.nodes.len() {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, node));
        }
        let v = self.store.view();
        crate::fhbin::encode_new(v, node)
    }

    pub fn encode_node_fhbin_into(self, node: NodeId, out: &mut Vec<u8>) -> Result<()> {
        if (node as usize) >= self.store.nodes.len() {
            return Err(Error::new(ErrorCode::IndexOutOfBounds, node));
        }
        let v = self.store.view();
        crate::fhbin::encode_into(v, node, out)
    }

    pub fn eq_ordered(&self, other: &DocView<'_>) -> bool {
        let va = self.store.view();
        let vb = other.store.view();
        nodes_eq(&va, 0, &vb, 0, true)
    }
}

impl fmt::Debug for DocView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DocView(nodes={})", self.store.nodes.len())
    }
}

impl PartialEq for DocView<'_> {
    fn eq(&self, other: &Self) -> bool {
        let va = self.store.view();
        let vb = other.store.view();
        nodes_eq(&va, 0, &vb, 0, false)
    }
}

impl PartialEq<DocView<'_>> for Doc<'_> {
    fn eq(&self, other: &DocView<'_>) -> bool {
        let va = self.view();
        let vb = other.store.view();
        nodes_eq(&va, 0, &vb, 0, false)
    }
}

impl PartialEq<Doc<'_>> for DocView<'_> {
    fn eq(&self, other: &Doc<'_>) -> bool {
        let va = self.store.view();
        let vb = other.view();
        nodes_eq(&va, 0, &vb, 0, false)
    }
}

impl core::hash::Hash for DocView<'_> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        let v = self.store.view();
        state.write_u64(canonical_hash(&v, 0));
    }
}

/// Sentinel child count meaning "not cached yet"; valid container child
/// counts are strictly less than `u32::MAX` (the node stream alone is bounded
/// by the 4 GiB document limit).
const CHILDREN_UNKNOWN: u32 = u32::MAX;

#[inline]
fn node_children(node: Node) -> u32 {
    if node.tag >= ValueTag::Array as u8 {
        node.data as u32
    } else {
        0
    }
}

/// Lightweight copyable node view bound to a document's lifetime (16 bytes
/// including a cached direct-child count).
#[derive(Clone, Copy)]
pub struct NodeView<'d> {
    pub(crate) store: &'d Store<'d>,
    pub(crate) id: NodeId,
    children: u32,
}

impl<'d> NodeView<'d> {
    #[inline(always)]
    pub(crate) fn unknown(store: &'d Store<'d>, id: NodeId) -> Self {
        NodeView {
            store,
            id,
            children: CHILDREN_UNKNOWN,
        }
    }

    #[inline]
    fn with_node(store: &'d Store<'d>, id: NodeId, node: Node) -> Self {
        NodeView {
            store,
            id,
            children: node_children(node),
        }
    }
}

impl<'d> NodeView<'d> {
    #[inline]
    pub fn id(&self) -> NodeId {
        self.id
    }

    #[inline]
    pub fn tag(&self) -> ValueTag {
        self.store.node(self.id).tag()
    }

    #[inline]
    pub fn is_null(&self) -> bool {
        self.tag() == ValueTag::Null
    }

    #[inline]
    pub fn is_bool(&self) -> bool {
        self.tag() == ValueTag::Bool
    }

    #[inline]
    pub fn is_int(&self) -> bool {
        self.tag() == ValueTag::Int
    }

    #[inline]
    pub fn is_dec(&self) -> bool {
        self.tag() == ValueTag::Dec
    }

    #[inline]
    pub fn is_text(&self) -> bool {
        self.tag() == ValueTag::Text
    }

    #[inline]
    pub fn is_bin(&self) -> bool {
        self.tag() == ValueTag::Bin
    }

    #[inline]
    pub fn is_array(&self) -> bool {
        self.tag() == ValueTag::Array
    }

    #[inline]
    pub fn is_object(&self) -> bool {
        self.tag() == ValueTag::Object
    }

    #[inline]
    pub fn as_bool(&self) -> Option<bool> {
        let n = self.store.node(self.id);
        match n.tag() {
            ValueTag::Bool => Some(n.data != 0),
            _ => None,
        }
    }

    #[inline]
    pub fn as_i64(&self) -> Option<i64> {
        let n = *self.store.nodes.get(self.id as usize)?;
        match n.tag {
            t if t == ValueTag::Int as u8 => Some(n.data as i64),
            t if t == ValueTag::Dec as u8 => Some(f64::from_bits(n.data) as i64),
            _ => None,
        }
    }

    #[inline]
    pub fn as_f64(&self) -> Option<f64> {
        let n = self.store.node(self.id);
        match n.tag() {
            ValueTag::Dec => Some(f64::from_bits(n.data)),
            ValueTag::Int => Some(n.data as i64 as f64),
            _ => None,
        }
    }

    #[inline]
    pub fn get_bool(&self) -> bool {
        self.as_bool().unwrap_or(false)
    }

    #[inline]
    pub fn get_i64(&self) -> i64 {
        self.as_i64().unwrap_or(0)
    }

    #[inline]
    pub fn get_f64(&self) -> f64 {
        self.as_f64().unwrap_or(0.0)
    }

    /// Exposes text as `&str` only after UTF-8 validation.
    #[inline]
    pub fn as_str(&self) -> Result<&'d str> {
        let n = self.store.node(self.id);
        if n.tag() != ValueTag::Text {
            return Err(Error::new(ErrorCode::InvalidTag, self.id));
        }
        let bytes = self
            .store
            .node_data_bytes(n)
            .ok_or(Error::new(ErrorCode::InvalidStructure, self.id))?;
        core::str::from_utf8(bytes).map_err(|_| Error::new(ErrorCode::InvalidUtf8, self.id))
    }

    /// Raw text bytes without UTF-8 validation.
    #[inline]
    pub fn as_str_raw_bytes(&self) -> Option<&'d [u8]> {
        let n = self.store.node(self.id);
        if n.tag() == ValueTag::Text {
            self.store.node_data_bytes(n)
        } else {
            None
        }
    }

    /// Bytes of a `Bin` node.
    #[inline]
    pub fn as_bytes(&self) -> Option<&'d [u8]> {
        let n = self.store.node(self.id);
        if n.tag() == ValueTag::Bin {
            self.store.node_data_bytes(n)
        } else {
            None
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        let n = self.store.node(self.id);
        match n.tag() {
            ValueTag::Text | ValueTag::Bin => n.len() as usize,
            ValueTag::Array | ValueTag::Object => n.child_count() as usize,
            _ => 0,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn child_count(&self) -> u32 {
        self.store.node(self.id).child_count()
    }

    #[inline]
    pub fn subtree_size(&self) -> u32 {
        self.store.node(self.id).subtree_size()
    }

    #[inline]
    pub fn subtree_end(&self) -> NodeId {
        self.id
            .saturating_add(self.store.node(self.id).subtree_size())
    }

    #[inline]
    pub fn key_bytes(&self) -> Option<&'d [u8]> {
        let n = self.store.node(self.id);
        self.store.node_key_bytes(n)
    }

    pub fn key_str(&self) -> Option<&'d str> {
        core::str::from_utf8(self.key_bytes()?).ok()
    }

    #[inline]
    pub fn as_array(&self) -> Option<ArrayView<'d>> {
        if self.is_array() {
            Some(ArrayView {
                store: self.store,
                id: self.id,
            })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_object(&self) -> Option<ObjectView<'d>> {
        if self.is_object() {
            Some(ObjectView {
                store: self.store,
                id: self.id,
            })
        } else {
            None
        }
    }

    #[inline(always)]
    pub fn get_index(&self, i: usize) -> Option<NodeView<'d>> {
        let id = self.store.get_index(self.id, i)?;
        Some(NodeView::unknown(self.store, id))
    }

    #[inline]
    pub fn get_key(&self, key: impl AsRef<[u8]>) -> Option<NodeView<'d>> {
        let id = self.store.find_key(self.id, key.as_ref())?;
        Some(NodeView::unknown(self.store, id))
    }

    #[inline]
    pub fn get_path(&self, path: &str) -> Option<NodeView<'d>> {
        let v = self.store.view();
        let id = path::resolve(&v, self.id, path)?;
        Some(NodeView::unknown(self.store, id))
    }

    #[inline]
    pub fn pointer(&self, pointer: &str) -> Option<NodeView<'d>> {
        let v = self.store.view();
        let id = path::resolve_pointer(&v, self.id, pointer)?;
        Some(NodeView::unknown(self.store, id))
    }

    /// Iterates direct children of an array or object (object values only).
    #[inline]
    pub fn iter(&self) -> Children<'d> {
        let remaining = if self.children != CHILDREN_UNKNOWN {
            self.children
        } else {
            self.store.node(self.id).child_count()
        };
        if remaining > 0 {
            Children {
                store: self.store,
                next: self.id.wrapping_add(1),
                remaining,
            }
        } else {
            Children {
                store: self.store,
                next: 0,
                remaining: 0,
            }
        }
    }

    /// Iterates object members as `(raw_key_bytes, value)`.
    #[inline]
    pub fn entries(&self) -> Entries<'d> {
        if self.is_object() {
            entries_of(self.store, self.id)
        } else {
            Entries {
                store: self.store,
                next: 0,
                remaining: 0,
            }
        }
    }

    pub fn encode_fhbin(&self) -> Result<Vec<u8>> {
        let v = self.store.view();
        crate::fhbin::encode_new(v, self.id)
    }

    pub fn encode_fhbin_into(&self, out: &mut Vec<u8>) -> Result<()> {
        let v = self.store.view();
        crate::fhbin::encode_into(v, self.id, out)
    }

    pub fn eq_ordered(&self, other: &NodeView<'_>) -> bool {
        let va = self.store.view();
        let vb = other.store.view();
        nodes_eq(&va, self.id, &vb, other.id, true)
    }
}

impl fmt::Debug for NodeView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeView(id={}, tag={:?})", self.id, self.tag())
    }
}

impl PartialEq for NodeView<'_> {
    fn eq(&self, other: &Self) -> bool {
        let va = self.store.view();
        let vb = other.store.view();
        nodes_eq(&va, self.id, &vb, other.id, false)
    }
}

impl core::hash::Hash for NodeView<'_> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        let v = self.store.view();
        state.write_u64(canonical_hash(&v, self.id));
    }
}

/// Array view over a node.
#[derive(Clone, Copy)]
pub struct ArrayView<'d> {
    store: &'d Store<'d>,
    id: NodeId,
}

impl<'d> ArrayView<'d> {
    #[inline]
    pub fn len(&self) -> usize {
        self.store.node(self.id).child_count() as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> Option<NodeView<'d>> {
        let id = self.store.get_index(self.id, i)?;
        Some(NodeView::unknown(self.store, id))
    }

    #[inline]
    pub fn iter(&self) -> Children<'d> {
        children_of(self.store, self.id)
    }
}

impl<'d> IntoIterator for ArrayView<'d> {
    type Item = NodeView<'d>;
    type IntoIter = Children<'d>;

    fn into_iter(self) -> Self::IntoIter {
        children_of(self.store, self.id)
    }
}

/// Object view over a node.
#[derive(Clone, Copy)]
pub struct ObjectView<'d> {
    store: &'d Store<'d>,
    id: NodeId,
}

impl<'d> ObjectView<'d> {
    #[inline]
    pub fn len(&self) -> usize {
        self.store.node(self.id).child_count() as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, key: impl AsRef<[u8]>) -> Option<NodeView<'d>> {
        let id = self.store.find_key(self.id, key.as_ref())?;
        Some(NodeView::unknown(self.store, id))
    }

    #[inline]
    pub fn iter(&self) -> Children<'d> {
        children_of(self.store, self.id)
    }

    #[inline]
    pub fn entries(&self) -> Entries<'d> {
        entries_of(self.store, self.id)
    }
}

impl<'d> IntoIterator for ObjectView<'d> {
    type Item = (&'d [u8], NodeView<'d>);
    type IntoIter = Entries<'d>;

    fn into_iter(self) -> Self::IntoIter {
        entries_of(self.store, self.id)
    }
}

#[inline(always)]
fn container_subtree(node: Node) -> u32 {
    core::hint::black_box((node.data >> 32) as u32)
}

#[inline]
fn children_of<'d>(store: &'d Store<'d>, id: NodeId) -> Children<'d> {
    let node = store.get_node(id);
    match node {
        Some(&n) if n.tag().is_container() && n.child_count() > 0 => Children {
            store,
            next: id.wrapping_add(1),
            remaining: n.child_count(),
        },
        _ => Children {
            store,
            next: 0,
            remaining: 0,
        },
    }
}

#[inline]
fn entries_of<'d>(store: &'d Store<'d>, id: NodeId) -> Entries<'d> {
    let node = store.get_node(id);
    match node {
        Some(&n) if n.tag() == ValueTag::Object && n.child_count() > 0 => Entries {
            store,
            next: id.wrapping_add(1),
            remaining: n.child_count(),
        },
        _ => Entries {
            store,
            next: 0,
            remaining: 0,
        },
    }
}

/// Iterator over direct children of an array/object.
#[derive(Clone, Copy)]
pub struct Children<'d> {
    store: &'d Store<'d>,
    next: NodeId,
    remaining: u32,
}

impl<'d> Iterator for Children<'d> {
    type Item = NodeView<'d>;

    #[inline]
    fn next(&mut self) -> Option<NodeView<'d>> {
        if self.remaining == 0 {
            return None;
        }
        let id = self.next;
        let nodes = self.store.nodes.as_slice();
        let node = *nodes.get(id as usize)?;
        self.remaining -= 1;
        self.next = if node.tag >= ValueTag::Array as u8 {
            id.wrapping_add(container_subtree(node))
        } else {
            id.wrapping_add(1)
        };
        Some(NodeView::with_node(self.store, id, node))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining as usize;
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for Children<'_> {
    fn len(&self) -> usize {
        self.remaining as usize
    }
}

/// Iterator over object members preserving raw key bytes.
#[derive(Clone, Copy)]
pub struct Entries<'d> {
    store: &'d Store<'d>,
    next: NodeId,
    remaining: u32,
}

impl<'d> Iterator for Entries<'d> {
    type Item = (&'d [u8], NodeView<'d>);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let id = self.next;
        let nodes = self.store.nodes.as_slice();
        let node = *nodes.get(id as usize)?;
        self.remaining -= 1;
        self.next = if node.tag >= ValueTag::Array as u8 {
            id.wrapping_add(container_subtree(node))
        } else {
            id.wrapping_add(1)
        };
        let key = self.store.node_key_bytes(node).unwrap_or(&[]);
        Some((key, NodeView::with_node(self.store, id, node)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining as usize;
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for Entries<'_> {
    fn len(&self) -> usize {
        self.remaining as usize
    }
}

/// Sequential pre-order iterator over all nodes in the document.
#[derive(Clone, Copy)]
pub struct DocIter<'d> {
    store: &'d Store<'d>,
    next_id: u32,
}

impl<'d> Iterator for DocIter<'d> {
    type Item = NodeView<'d>;

    #[inline]
    fn next(&mut self) -> Option<NodeView<'d>> {
        if (self.next_id as usize) >= self.store.nodes.len() {
            return None;
        }
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        Some(NodeView::unknown(self.store, id))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.store.nodes.len().saturating_sub(self.next_id as usize);
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for DocIter<'_> {}

// ---------------------------------------------------------------------------
// Equality and hashing
// ---------------------------------------------------------------------------

#[inline]
fn dec_eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

#[inline]
fn bytes_eq(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

pub(crate) fn nodes_eq(
    va: &View<'_>,
    ia: NodeId,
    vb: &View<'_>,
    ib: NodeId,
    ordered: bool,
) -> bool {
    let na = va.node(ia);
    let nb = vb.node(ib);
    let ta = na.tag();
    if ta != nb.tag() {
        return false;
    }
    match ta {
        ValueTag::Null => true,
        ValueTag::Bool => (na.data != 0) == (nb.data != 0),
        ValueTag::Int => na.data == nb.data,
        ValueTag::Dec => dec_eq(f64::from_bits(na.data), f64::from_bits(nb.data)),
        ValueTag::Text | ValueTag::Bin => bytes_eq(va.node_data_bytes(na), vb.node_data_bytes(nb)),
        ValueTag::Array => {
            let count = na.child_count();
            if count != nb.child_count() {
                return false;
            }
            let mut ca = ia.wrapping_add(1);
            let mut cb = ib.wrapping_add(1);
            for _ in 0..count {
                if !nodes_eq(va, ca, vb, cb, ordered) {
                    return false;
                }
                let na_child = va.node(ca);
                let nb_child = vb.node(cb);
                ca = ca.wrapping_add(na_child.subtree_size());
                cb = cb.wrapping_add(nb_child.subtree_size());
            }
            true
        }
        ValueTag::Object => {
            let count = na.child_count();
            if count != nb.child_count() {
                return false;
            }
            if ordered {
                let mut ca = ia.wrapping_add(1);
                let mut cb = ib.wrapping_add(1);
                for _ in 0..count {
                    let na_child = va.node(ca);
                    let nb_child = vb.node(cb);
                    let ka = va.node_key_bytes(na_child);
                    let kb = vb.node_key_bytes(nb_child);
                    if !bytes_eq(ka, kb) || !nodes_eq(va, ca, vb, cb, ordered) {
                        return false;
                    }
                    ca = ca.wrapping_add(na_child.subtree_size());
                    cb = cb.wrapping_add(nb_child.subtree_size());
                }
                true
            } else {
                if count == 0 {
                    return true;
                }
                // Fast path: same order also satisfies order-insensitive equality.
                if object_eq_ordered_quick(va, ia, vb, ib, count) {
                    return true;
                }
                if count <= 32 {
                    object_eq_unordered_small(va, ia, vb, ib, count)
                } else {
                    object_eq_unordered_large(va, ia, vb, ib, count)
                }
            }
        }
    }
}

fn object_eq_ordered_quick(
    va: &View<'_>,
    ia: NodeId,
    vb: &View<'_>,
    ib: NodeId,
    count: u32,
) -> bool {
    let mut ca = ia.wrapping_add(1);
    let mut cb = ib.wrapping_add(1);
    for _ in 0..count {
        let na = va.node(ca);
        let nb = vb.node(cb);
        if !bytes_eq(va.node_key_bytes(na), vb.node_key_bytes(nb))
            || !nodes_eq(va, ca, vb, cb, false)
        {
            return false;
        }
        ca = ca.wrapping_add(na.subtree_size());
        cb = cb.wrapping_add(nb.subtree_size());
    }
    true
}

fn object_eq_unordered_small(
    va: &View<'_>,
    ia: NodeId,
    vb: &View<'_>,
    ib: NodeId,
    count: u32,
) -> bool {
    let mut ca = ia.wrapping_add(1);
    for _ in 0..count {
        let na = va.node(ca);
        let key = match va.node_key_bytes(na) {
            Some(k) => k,
            None => return false,
        };
        match vb.find_key(ib, key) {
            Some(matched) => {
                if !nodes_eq(va, ca, vb, matched, false) {
                    return false;
                }
            }
            None => return false,
        }
        ca = ca.wrapping_add(na.subtree_size());
    }
    true
}

fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
    const PRIME: u64 = 0x100000001b3;
    let mut h = seed;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

const FNV_OFFSET: u64 = 0xcbf29ce484222325;

fn object_eq_unordered_large(
    va: &View<'_>,
    ia: NodeId,
    vb: &View<'_>,
    ib: NodeId,
    count: u32,
) -> bool {
    // Documented exception (DESIGN 6.7 / PRD FR-04.4): reordered wide-object
    // equality uses O(m) scratch to keep exact matching at O(m log m); the
    // common same-order fast path, <=32 member objects, Hash and eq_ordered
    // are allocation-free.
    // Build a hash-sorted table of B's member keys: O(m log m), no O(m^2).
    let mut entries: Vec<(u64, NodeId)> = Vec::with_capacity(count as usize);
    let mut cb = ib.wrapping_add(1);
    for _ in 0..count {
        let nb = vb.node(cb);
        let key = vb.node_key_bytes(nb).unwrap_or(&[]);
        entries.push((fnv1a(key, FNV_OFFSET), cb));
        cb = cb.wrapping_add(nb.subtree_size());
    }
    entries.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| {
            let ka = vb.node_key_bytes(vb.node(a.1)).unwrap_or(&[]);
            let kb = vb.node_key_bytes(vb.node(b.1)).unwrap_or(&[]);
            ka.cmp(kb)
        })
    });

    let mut ca = ia.wrapping_add(1);
    for _ in 0..count {
        let na = va.node(ca);
        let key = match va.node_key_bytes(na) {
            Some(k) => k,
            None => return false,
        };
        let h = fnv1a(key, FNV_OFFSET);
        let pos = entries.binary_search_by(|&(eh, id)| {
            if eh != h {
                eh.cmp(&h)
            } else {
                let ek = vb.node_key_bytes(vb.node(id)).unwrap_or(&[]);
                ek.cmp(key)
            }
        });
        let matched = match pos {
            Ok(i) => entries[i].1,
            Err(_) => return false,
        };
        if !nodes_eq(va, ca, vb, matched, false) {
            return false;
        }
        ca = ca.wrapping_add(na.subtree_size());
    }
    true
}

#[inline]
fn mix_hash(mut h: u64, v: u64) -> u64 {
    const PRIME: u64 = 0x100000001b3;
    h ^= v;
    h = h.wrapping_mul(PRIME);
    h ^= h >> 29;
    h = h.wrapping_mul(PRIME);
    h
}

#[inline]
fn mix_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x100000001b3;
    h = mix_hash(h, bytes.len() as u64);
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// Deterministic FNV-1a-based canonical hash consistent with `nodes_eq`.
pub(crate) fn canonical_hash(v: &View<'_>, id: NodeId) -> u64 {
    let n = v.node(id);
    let tag = n.tag();
    let mut h = FNV_OFFSET;
    h = mix_hash(h, tag as u64);
    match tag {
        ValueTag::Null => h,
        ValueTag::Bool => mix_hash(h, (n.data != 0) as u64),
        ValueTag::Int => mix_hash(h, n.data),
        ValueTag::Dec => {
            let f = f64::from_bits(n.data);
            let bits = if f.is_nan() {
                0x7ff8_0000_0000_0000u64
            } else if f == 0.0 {
                0.0f64.to_bits()
            } else {
                n.data
            };
            mix_hash(h, bits)
        }
        ValueTag::Text | ValueTag::Bin => {
            let bytes = v.node_data_bytes(n).unwrap_or(&[]);
            mix_bytes(h, bytes)
        }
        ValueTag::Array => {
            let count = n.child_count();
            h = mix_hash(h, count as u64);
            let mut c = id.wrapping_add(1);
            for _ in 0..count {
                let nc = v.node(c);
                h = mix_hash(h, canonical_hash(v, c));
                c = c.wrapping_add(nc.subtree_size());
            }
            h
        }
        ValueTag::Object => {
            let count = n.child_count();
            let mut xor_acc = 0u64;
            let mut c = id.wrapping_add(1);
            for _ in 0..count {
                let nc = v.node(c);
                let key = v.node_key_bytes(nc).unwrap_or(&[]);
                let mut mh = fnv1a(key, FNV_OFFSET);
                mh = mix_hash(mh, canonical_hash(v, c));
                xor_acc ^= mh;
                c = c.wrapping_add(nc.subtree_size());
            }
            h = mix_hash(h, count as u64);
            mix_hash(h, xor_acc)
        }
    }
}

// ---------------------------------------------------------------------------
// to_mut / to_mut_shallow
// ---------------------------------------------------------------------------

fn push_bytes(buf: &mut Vec<u8>, bytes: &[u8]) -> Result<u32> {
    let off = buf.len();
    let len = bytes.len();
    if off > u32::MAX as usize || len > u32::MAX as usize || off + len > u32::MAX as usize {
        return Err(Error::simple(ErrorCode::LengthOverflow));
    }
    buf.extend_from_slice(bytes);
    Ok(off as u32)
}

fn to_mut_impl(view: View<'_>, shallow: bool) -> Result<crate::DocMut> {
    // Validate every Text value and every live object key as UTF-8.
    let mut live_bytes: usize = 0;
    let nodes: &[Node] = view.nodes;
    for node in nodes {
        match node.tag() {
            ValueTag::Text => {
                let b = view
                    .node_data_bytes(*node)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
                if core::str::from_utf8(b).is_err() {
                    return Err(Error::new(ErrorCode::InvalidUtf8, 0));
                }
                live_bytes = live_bytes.saturating_add(b.len());
            }
            ValueTag::Bin => {
                let b = view
                    .node_data_bytes(*node)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
                live_bytes = live_bytes.saturating_add(b.len());
            }
            _ => {}
        }
        if node.key != NO_KEY {
            let kb = view
                .node_key_bytes(*node)
                .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
            if core::str::from_utf8(kb).is_err() {
                return Err(Error::new(ErrorCode::InvalidUtf8, 0));
            }
            live_bytes = live_bytes.saturating_add(kb.len());
        }
    }

    // A Doc created by DocBuilder may contain duplicate object keys (DocBuilder
    // deliberately skips uniqueness checks). Do not propagate that invalid
    // state into a DocMut.
    crate::validate::validate_object_keys_unique(&view)?;

    if shallow {
        let root = nodes
            .first()
            .copied()
            .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
        let mut buf = Vec::new();
        let tag = root.tag();
        let new_node = match tag {
            ValueTag::Text | ValueTag::Bin => {
                let bytes = view
                    .node_data_bytes(root)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
                let off = push_bytes(&mut buf, bytes)?;
                let flags = if tag == ValueTag::Text {
                    TEXT_VALIDATED
                } else {
                    0
                };
                Node::bytes_node(tag, off, bytes.len() as u32, flags)
            }
            ValueTag::Array => Node::container(ValueTag::Array, 0, 1),
            ValueTag::Object => Node::container(ValueTag::Object, 0, 1),
            _ => Node::new_scalar(tag, root.data, 0),
        };
        return Ok(crate::DocMut::from_parts(vec![new_node], Vec::new(), buf));
    }

    let mut buf = Vec::with_capacity(live_bytes.min(1 << 24));
    let mut new_nodes: Vec<Node> = Vec::with_capacity(nodes.len());
    let mut new_keys: Vec<KeyRef> = Vec::with_capacity(view.keys.len());
    for _ in 0..view.keys.len() {
        new_keys.push(KeyRef::new(u32::MAX, u32::MAX));
    }

    for &orig in nodes {
        let mut node = orig;
        if node.key != NO_KEY {
            let idx = node.key as usize;
            if idx >= new_keys.len() {
                return Err(Error::new(ErrorCode::InvalidStructure, 0));
            }
            if new_keys[idx].off == u32::MAX {
                let kb = view
                    .node_key_bytes(orig)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
                let off = push_bytes(&mut buf, kb)?;
                new_keys[idx] = KeyRef::new(off, kb.len() as u32);
            }
            node.flags &= !KEY_AUX;
        }
        match node.tag() {
            ValueTag::Text | ValueTag::Bin => {
                let bytes = view
                    .node_data_bytes(orig)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, 0))?;
                let off = push_bytes(&mut buf, bytes)?;
                node.data = (off as u64) | ((bytes.len() as u64) << 32);
                node.flags &= !DATA_AUX;
                if node.tag() == ValueTag::Text {
                    node.flags |= TEXT_VALIDATED;
                }
            }
            _ => {}
        }
        new_nodes.push(node);
    }
    for kr in &mut new_keys {
        if kr.off == u32::MAX {
            *kr = KeyRef::new(0, 0);
        }
    }
    Ok(crate::DocMut::from_parts(new_nodes, new_keys, buf))
}
