//! Streaming, allocation-free document traversal and memory/size accounting.
//!
//! `DocCursor` walks the flat pre-order representation with a fixed-size
//! stack (nesting depth is bounded by 128) and a fixed-size path stack, so
//! traversal performs no heap allocation regardless of document size.

use crate::diagnostic::PathStack;
use crate::doc::{Doc, DocView, NodeView};
use crate::fhbin::DecodeLimits;
use crate::node::ValueTag;

const MAX_DEPTH: usize = 129;

/// Event emitted by [`DocCursor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorEvent {
    /// Entering a node in pre-order.
    Enter,
    /// Leaving a container node after all its children.
    Leave,
}

/// One item produced by [`DocCursor::next`].
#[derive(Clone, Copy, Debug)]
pub struct CursorItem<'d> {
    pub node: NodeView<'d>,
    pub depth: usize,
    pub event: CursorEvent,
}

#[derive(Clone, Copy)]
struct Frame<'d> {
    node: NodeView<'d>,
    next_id: crate::node::NodeId,
    remaining: u32,
    child_index: u32,
    path_pushed: bool,
}

/// Zero-allocation pre-order cursor with enter/leave events and path tracking.
pub struct DocCursor<'d> {
    frames: [Option<Frame<'d>>; MAX_DEPTH],
    stack_len: usize,
    path: PathStack<'d>,
    done: bool,
    emitted_root: bool,
    pending_pop: bool,
    current_depth: usize,
    current_is_container_frame: bool,
}

impl<'d> DocCursor<'d> {
    /// Creates a cursor over the document root.
    pub fn new(doc: &'d Doc<'_>) -> Self {
        Self::seeded(doc.as_view(), doc.root())
    }

    /// Creates a cursor over a borrowed document view.
    pub fn from_view(view: DocView<'d>) -> Self {
        Self::seeded(view, view.root())
    }

    /// Path of the item most recently returned by [`next_item`](Self::next_item).
    #[inline]
    pub fn path(&self) -> &PathStack<'d> {
        &self.path
    }

    /// Depth of the most recently returned item (root is depth 0).
    #[inline]
    pub fn depth(&self) -> usize {
        self.current_depth
    }

    /// Skips the remaining children of the container just entered; the next
    /// call to [`next_item`](Self::next_item) will produce its `Leave` event.
    /// Calling this after a non-container `Enter` (or a `Leave`) is a no-op.
    #[inline]
    pub fn skip_children(&mut self) {
        if !self.current_is_container_frame {
            return;
        }
        if let Some(Some(frame)) = self.frames.get_mut(self.stack_len.saturating_sub(1)) {
            frame.remaining = 0;
        }
    }

    fn push_segment(&mut self, parent: NodeView<'d>, idx: u32, child: NodeView<'d>) -> bool {
        if parent.is_object() {
            match child.key_bytes() {
                Some(k) => self.path.push_key(k),
                None => false,
            }
        } else {
            self.path.push_index(idx)
        }
    }

    /// Returns the next enter/leave event, or `None` when traversal completes.
    pub fn next_item(&mut self) -> Option<CursorItem<'d>> {
        if self.done && self.stack_len == 0 {
            return None;
        }
        if self.pending_pop {
            self.path.pop();
            self.pending_pop = false;
        }
        if !self.emitted_root {
            self.emitted_root = true;
            let root = match self.frames[0] {
                Some(f) => f.node,
                None => {
                    self.done = true;
                    return None;
                }
            };
            self.current_depth = 0;
            self.current_is_container_frame = root.tag().is_container();
            if !root.tag().is_container() {
                // A scalar root has no children and no Leave event.
                self.stack_len = 0;
                self.done = true;
            }
            return Some(CursorItem {
                node: root,
                depth: 0,
                event: CursorEvent::Enter,
            });
        }
        loop {
            let top_idx = self.stack_len.checked_sub(1)?;
            let top = match self.frames[top_idx] {
                Some(f) => f,
                None => {
                    self.stack_len = top_idx;
                    continue;
                }
            };
            if top.remaining > 0 {
                let child_id = top.next_id;
                let raw = match top.node.store.get_node(child_id) {
                    Some(&n) => n,
                    None => {
                        // Truncated/invalid flat storage: leave safely.
                        if let Some(frame) = self.frames[top_idx].as_mut() {
                            frame.remaining = 0;
                        }
                        continue;
                    }
                };
                let idx = top.child_index;
                let subtree = raw.subtree_size();
                if let Some(frame) = self.frames[top_idx].as_mut() {
                    frame.remaining -= 1;
                    frame.next_id = frame.next_id.saturating_add(subtree);
                    frame.child_index = frame.child_index.saturating_add(1);
                }
                let child = NodeView::unknown(top.node.store, child_id);
                let depth = self.stack_len;
                let pushed = self.push_segment(top.node, idx, child);
                self.current_depth = depth;
                if child.tag().is_container() {
                    if self.stack_len < MAX_DEPTH {
                        self.frames[self.stack_len] = Some(Frame {
                            node: child,
                            next_id: child.id.saturating_add(1),
                            remaining: child.child_count(),
                            child_index: 0,
                            path_pushed: pushed,
                        });
                        self.stack_len += 1;
                        self.current_is_container_frame = true;
                        return Some(CursorItem {
                            node: child,
                            depth,
                            event: CursorEvent::Enter,
                        });
                    }
                    // Documents validated at depth <= 128 never reach this;
                    // degrade safely by treating the over-deep node as a leaf.
                    self.pending_pop = pushed;
                    self.current_is_container_frame = false;
                    return Some(CursorItem {
                        node: child,
                        depth,
                        event: CursorEvent::Enter,
                    });
                }
                self.pending_pop = pushed;
                self.current_is_container_frame = false;
                return Some(CursorItem {
                    node: child,
                    depth,
                    event: CursorEvent::Enter,
                });
            }
            let frame = self.frames[top_idx].take()?;
            self.stack_len -= 1;
            let depth = self.stack_len;
            self.current_depth = depth;
            self.current_is_container_frame = false;
            self.pending_pop = frame.path_pushed;
            if self.stack_len == 0 {
                self.done = true;
            }
            return Some(CursorItem {
                node: frame.node,
                depth,
                event: CursorEvent::Leave,
            });
        }
    }
}

impl<'d> Iterator for DocCursor<'d> {
    type Item = CursorItem<'d>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_item()
    }
}

/// Control returned by [`DocVisitor::enter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisitControl {
    Continue,
    /// Do not descend into the current container (its `leave` still fires).
    SkipChildren,
    /// Stop the walk immediately.
    Stop,
}

/// Streaming visitor over a document's nodes.
pub trait DocVisitor<'d> {
    fn enter(&mut self, node: NodeView<'d>, depth: usize, path: &PathStack<'d>) -> VisitControl {
        let _ = (node, depth, path);
        VisitControl::Continue
    }
    fn leave(&mut self, node: NodeView<'d>, depth: usize, path: &PathStack<'d>) {
        let _ = (node, depth, path);
    }
}

/// Walks all nodes of `doc` in pre-order without allocating.
pub fn walk_doc<'d, V: DocVisitor<'d> + ?Sized>(doc: &'d Doc<'_>, visitor: &mut V) {
    walk_view(doc.as_view(), visitor);
}

impl<'d> DocCursor<'d> {
    fn seeded(_view: DocView<'d>, root: NodeView<'d>) -> Self {
        let remaining = if root.tag().is_container() {
            root.child_count()
        } else {
            0
        };
        let mut cursor = DocCursor {
            frames: [None; MAX_DEPTH],
            stack_len: 0,
            path: PathStack::new(),
            done: false,
            emitted_root: false,
            pending_pop: false,
            current_depth: 0,
            current_is_container_frame: false,
        };
        cursor.frames[0] = Some(Frame {
            node: root,
            next_id: root.id.saturating_add(1),
            remaining,
            child_index: 0,
            path_pushed: false,
        });
        cursor.stack_len = 1;
        cursor
    }
}

fn root_of_view<'d>(view: DocView<'d>) -> NodeView<'d> {
    view.root()
}

/// Walks a borrowed document view in pre-order without allocating.
pub fn walk_view<'d, V: DocVisitor<'d> + ?Sized>(view: DocView<'d>, visitor: &mut V) {
    let mut cursor = DocCursor::seeded(view, root_of_view(view));
    while let Some(item) = cursor.next_item() {
        match item.event {
            CursorEvent::Enter => match visitor.enter(item.node, item.depth, cursor.path()) {
                VisitControl::Continue => {}
                VisitControl::SkipChildren => cursor.skip_children(),
                VisitControl::Stop => break,
            },
            CursorEvent::Leave => visitor.leave(item.node, item.depth, cursor.path()),
        }
    }
}

/// Memory and logical-size accounting for a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DocMemory {
    /// Logical payload bytes: key bytes + text bytes + bin bytes + scalar
    /// payload bytes (Null 0, Bool 1, Int/Dec 8, containers 0).
    pub logical_size: usize,
    pub node_count: usize,
    /// Used flat node array bytes (`node_count * 16`).
    pub node_storage_bytes: usize,
    pub key_count: usize,
    /// Key table reference bytes (`key_count * 8`).
    pub key_table_bytes: usize,
    /// Sum of key payload lengths over nodes that carry a key.
    pub key_payload_bytes: usize,
    /// Sum of Text payload lengths.
    pub text_bytes: usize,
    /// Sum of Bin payload lengths.
    pub bin_bytes: usize,
    /// Length of the primary input/owned byte buffer.
    pub primary_bytes: usize,
    /// Length of the auxiliary builder-written byte buffer.
    pub aux_bytes: usize,
    /// Sum of used storage: node storage + key table + primary + aux.
    pub total_bytes: usize,
}

impl DocMemory {
    /// Maps this accounting into decode resource limits suitable for
    /// decoding a document of comparable size.
    pub fn to_decode_limits(&self) -> DecodeLimits {
        // Decoding a wide object (>32 members) validates key uniqueness with
        // a reusable scratch hash table of `cap = m + m/2` u64 slots. The
        // largest possible wide object is bounded by the document's key
        // count, so include that worst-case scratch budget in `max_alloc_bytes`.
        let scratch_bytes = if self.key_count > 32 {
            self.key_count
                .saturating_add(self.key_count / 2)
                .max(8)
                .saturating_mul(core::mem::size_of::<u64>())
        } else {
            0
        };
        DecodeLimits {
            max_nodes: self.node_count,
            max_keys: self.key_count,
            max_alloc_bytes: self
                .node_storage_bytes
                .saturating_add(self.key_table_bytes)
                .saturating_add(scratch_bytes),
        }
    }
}

fn memory_usage_of(view: DocView<'_>) -> DocMemory {
    let store = view.store;
    let mut key_payload_bytes = 0usize;
    let mut text_bytes = 0usize;
    let mut bin_bytes = 0usize;
    let mut scalar_bytes = 0usize;
    for n in store.nodes.iter() {
        let tag = n.tag();
        match tag {
            ValueTag::Null => {}
            ValueTag::Bool => scalar_bytes += 1,
            ValueTag::Int | ValueTag::Dec => scalar_bytes += 8,
            ValueTag::Text => {
                text_bytes += n.len() as usize;
            }
            ValueTag::Bin => {
                bin_bytes += n.len() as usize;
            }
            ValueTag::Array | ValueTag::Object => {}
        }
        if let Some(k) = store.node_key_bytes(*n) {
            key_payload_bytes += k.len();
        }
    }
    let node_count = store.nodes.len();
    let node_storage_bytes = node_count * core::mem::size_of::<crate::node::Node>();
    let key_count = store.keys.len();
    let key_table_bytes = key_count * core::mem::size_of::<crate::node::KeyRef>();
    let primary_bytes = if store.owned.is_empty() {
        store.borrowed.len()
    } else {
        store.owned.len()
    };
    let aux_bytes = store.aux.len();
    let total_bytes = node_storage_bytes + key_table_bytes + primary_bytes + aux_bytes;
    let logical_size = key_payload_bytes + text_bytes + bin_bytes + scalar_bytes;
    DocMemory {
        logical_size,
        node_count,
        node_storage_bytes,
        key_count,
        key_table_bytes,
        key_payload_bytes,
        text_bytes,
        bin_bytes,
        primary_bytes,
        aux_bytes,
        total_bytes,
    }
}

impl Doc<'_> {
    /// Returns memory and logical-size accounting without allocating.
    pub fn memory_usage(&self) -> DocMemory {
        memory_usage_of(self.as_view())
    }

    /// Returns the logical payload size in bytes.
    pub fn logical_size(&self) -> usize {
        self.memory_usage().logical_size
    }
}

impl DocView<'_> {
    /// Returns memory and logical-size accounting without allocating.
    pub fn memory_usage(self) -> DocMemory {
        memory_usage_of(self)
    }

    /// Returns the logical payload size in bytes.
    pub fn logical_size(self) -> usize {
        self.memory_usage().logical_size
    }
}
