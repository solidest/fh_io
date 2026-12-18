use crate::doc::{Doc, Store};
use crate::error::{Error, ErrorCode, Result};
use crate::node::{KeyRef, Node, NodeId, ValueTag, DATA_AUX, KEY_AUX, NO_KEY, TEXT_VALIDATED};

#[derive(Clone, Copy)]
struct PendingKey {
    off: u32,
    len: u32,
    needs_aux_flag: bool,
}

/// Append-only document builder with buffer recycling and borrowed-source writes.
pub struct DocBuilder<'src> {
    pub(crate) nodes: Vec<Node>,
    pub(crate) keys: Vec<KeyRef>,
    pub(crate) aux: Vec<u8>,
    source: Option<&'src [u8]>,
    stack: [NodeId; 128],
    top: u8,
    pending_key: Option<PendingKey>,
}

impl<'src> DocBuilder<'src> {
    fn blank(source: Option<&'src [u8]>) -> DocBuilder<'src> {
        DocBuilder {
            nodes: Vec::with_capacity(8),
            keys: Vec::new(),
            aux: Vec::with_capacity(64),
            source,
            stack: [0; 128],
            top: 0,
            pending_key: None,
        }
    }

    /// Creates an empty builder for owned construction.
    pub fn new() -> DocBuilder<'static> {
        DocBuilder::blank(None)
    }

    /// Creates a builder that can record zero-copy slices from `source`.
    pub fn with_source(source: &'src [u8]) -> DocBuilder<'src> {
        DocBuilder::blank(Some(source))
    }

    fn aux_flag(&self) -> u8 {
        if self.source.is_some() {
            DATA_AUX
        } else {
            0
        }
    }

    fn aux_key_flag(&self) -> bool {
        self.source.is_some()
    }

    #[inline]
    fn check_can_add(&self, is_container: bool) -> Result<()> {
        if self.top == 0 {
            if !self.nodes.is_empty() {
                return Err(Error::simple(ErrorCode::InvalidOperation));
            }
            if self.pending_key.is_some() {
                return Err(Error::simple(ErrorCode::InvalidOperation));
            }
        } else {
            let parent_idx = self.stack[(self.top - 1) as usize];
            let parent_is_object = self.nodes[parent_idx as usize].tag == ValueTag::Object as u8;
            if parent_is_object {
                if self.pending_key.is_none() {
                    return Err(Error::simple(ErrorCode::InvalidOperation));
                }
            } else if self.pending_key.is_some() {
                return Err(Error::simple(ErrorCode::InvalidOperation));
            }
            if is_container && (self.top as usize) >= 128 {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
        }
        if self.nodes.len() >= u32::MAX as usize {
            return Err(Error::simple(ErrorCode::LimitExceeded));
        }
        if self.pending_key.is_some() && self.keys.len() >= NO_KEY as usize {
            return Err(Error::simple(ErrorCode::LimitExceeded));
        }
        Ok(())
    }

    #[inline]
    fn append_node(&mut self, mut node: Node) -> NodeId {
        if let Some(pk) = self.pending_key.take() {
            let key_idx = self.keys.len() as u32;
            self.keys.push(KeyRef::new(pk.off, pk.len));
            node.key = key_idx;
            if pk.needs_aux_flag {
                node.flags |= KEY_AUX;
            }
        }
        let id = self.nodes.len() as u32;
        if self.top > 0 {
            let parent_idx = self.stack[(self.top - 1) as usize];
            self.nodes[parent_idx as usize].data += 1;
        }
        self.nodes.push(node);
        id
    }

    #[inline]
    fn check_aux_fit(&self, len: usize) -> Result<()> {
        let off = self.aux.len();
        if off > u32::MAX as usize || len > u32::MAX as usize || len > u32::MAX as usize - off {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        Ok(())
    }

    #[inline]
    fn push_aux(&mut self, bytes: &[u8]) -> Result<(u32, u32)> {
        self.check_aux_fit(bytes.len())?;
        let off = self.aux.len() as u32;
        self.aux.extend_from_slice(bytes);
        Ok((off, bytes.len() as u32))
    }

    fn borrowed_span(&self, slice: &[u8]) -> Result<(u32, u32)> {
        let src = self
            .source
            .ok_or(Error::simple(ErrorCode::InvalidOperation))?;
        if slice.is_empty() {
            return Ok((0, 0));
        }
        let base = src.as_ptr() as usize;
        let src_end = base
            .checked_add(src.len())
            .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
        let start = slice.as_ptr() as usize;
        let end = start
            .checked_add(slice.len())
            .ok_or(Error::simple(ErrorCode::LengthOverflow))?;
        if start < base || end > src_end {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        let off = start - base;
        let len = slice.len();
        if off > u32::MAX as usize || len > u32::MAX as usize || off + len > u32::MAX as usize {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        Ok((off as u32, len as u32))
    }

    #[inline]
    pub fn begin_array(&mut self) -> Result<()> {
        self.begin_container(ValueTag::Array)
    }

    #[inline]
    pub fn end_array(&mut self) -> Result<()> {
        self.end_container(ValueTag::Array)
    }

    #[inline]
    pub fn begin_object(&mut self) -> Result<()> {
        self.begin_container(ValueTag::Object)?;
        if self.keys.capacity() == 0 {
            self.keys.reserve(8);
        }
        Ok(())
    }

    #[inline]
    pub fn end_object(&mut self) -> Result<()> {
        self.end_container(ValueTag::Object)
    }

    #[inline]
    fn begin_container(&mut self, tag: ValueTag) -> Result<()> {
        self.check_can_add(true)?;
        let id = self.append_node(Node::container(tag, 0, 0));
        self.stack[self.top as usize] = id;
        self.top += 1;
        Ok(())
    }

    #[inline]
    fn end_container(&mut self, tag: ValueTag) -> Result<()> {
        if self.top == 0 {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        let frame_idx = self.stack[(self.top - 1) as usize];
        let frame_is_object = self.nodes[frame_idx as usize].tag == ValueTag::Object as u8;
        if frame_is_object != (tag == ValueTag::Object) {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        if self.pending_key.is_some() {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        self.top -= 1;
        let subtree_size = self.nodes.len() as u32 - frame_idx;
        self.nodes[frame_idx as usize].set_subtree_size(subtree_size);
        Ok(())
    }

    #[inline]
    pub fn key(&mut self, key: impl AsRef<[u8]>) -> Result<()> {
        let key = key.as_ref();
        if self.top == 0 {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        let frame_idx = self.stack[(self.top - 1) as usize];
        if self.nodes[frame_idx as usize].tag != ValueTag::Object as u8 {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        if self.pending_key.is_some() {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        if key.len() > u32::MAX as usize {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        let (off, len) = self.push_aux(key)?;
        self.pending_key = Some(PendingKey {
            off,
            len,
            needs_aux_flag: self.aux_key_flag(),
        });
        Ok(())
    }

    /// Records a pending object key as a borrowed slice of the bound source.
    #[cfg(any(feature = "json", feature = "msgpack"))]
    #[inline]
    pub(crate) fn key_borrowed(&mut self, slice: &'src [u8]) -> Result<()> {
        if self.top == 0 {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        let frame_idx = self.stack[(self.top - 1) as usize];
        if self.nodes[frame_idx as usize].tag != ValueTag::Object as u8 {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        if self.pending_key.is_some() {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        let (off, len) = self.borrowed_span(slice)?;
        self.pending_key = Some(PendingKey {
            off,
            len,
            needs_aux_flag: false,
        });
        Ok(())
    }

    #[inline]
    fn finish_scalar(&mut self, node: Node) -> Result<()> {
        self.check_can_add(false)?;
        self.append_node(node);
        Ok(())
    }

    #[inline]
    pub fn null(&mut self) -> Result<()> {
        self.finish_scalar(Node::null())
    }

    #[inline]
    pub fn bool(&mut self, v: bool) -> Result<()> {
        self.finish_scalar(Node::bool(v))
    }

    #[inline]
    pub fn int(&mut self, v: i64) -> Result<()> {
        self.finish_scalar(Node::int(v))
    }

    #[inline]
    pub fn dec(&mut self, v: f64) -> Result<()> {
        self.finish_scalar(Node::dec(v))
    }

    #[inline]
    fn write_text_bytes(&mut self, bytes: &[u8], validated: bool) -> Result<()> {
        self.check_can_add(false)?;
        let off = self.aux.len();
        let len = bytes.len();
        if off > u32::MAX as usize || len > u32::MAX as usize || len > u32::MAX as usize - off {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        self.aux.extend_from_slice(bytes);
        let mut flags = self.aux_flag();
        if validated {
            flags |= TEXT_VALIDATED;
        }
        self.append_node(Node::bytes_node(
            ValueTag::Text,
            off as u32,
            len as u32,
            flags,
        ));
        Ok(())
    }

    #[inline]
    fn write_bin_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.check_can_add(false)?;
        let off = self.aux.len();
        let len = bytes.len();
        if off > u32::MAX as usize || len > u32::MAX as usize || len > u32::MAX as usize - off {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        self.aux.extend_from_slice(bytes);
        let flags = self.aux_flag();
        self.append_node(Node::bytes_node(
            ValueTag::Bin,
            off as u32,
            len as u32,
            flags,
        ));
        Ok(())
    }

    /// Copies a valid UTF-8 string into the document.
    #[inline]
    pub fn str(&mut self, s: &str) -> Result<()> {
        self.write_text_bytes(s.as_bytes(), true)
    }

    /// Copies raw text bytes (lazy UTF-8 validation).
    #[inline]
    pub fn text_bytes(&mut self, b: &[u8]) -> Result<()> {
        self.write_text_bytes(b, false)
    }

    /// Copies arbitrary bytes into a `Bin` value.
    #[inline]
    pub fn bytes(&mut self, b: &[u8]) -> Result<()> {
        self.write_bin_bytes(b)
    }

    /// Writes a borrowed UTF-8 text slice from the bound source buffer.
    pub fn str_borrowed(&mut self, s: &'src [u8]) -> Result<()> {
        self.check_can_add(false)?;
        let (off, len) = self.borrowed_span(s)?;
        self.append_node(Node::bytes_node(ValueTag::Text, off, len, 0));
        Ok(())
    }

    /// Writes borrowed bytes from the bound source buffer.
    pub fn bytes_borrowed(&mut self, b: &'src [u8]) -> Result<()> {
        self.check_can_add(false)?;
        let (off, len) = self.borrowed_span(b)?;
        self.append_node(Node::bytes_node(ValueTag::Bin, off, len, 0));
        Ok(())
    }

    /// Finishes and returns the built document. The builder is left reset
    /// (empty buffers) and may be used again.
    #[inline]
    pub fn finish(&mut self) -> Result<Doc<'src>> {
        if self.top != 0 || self.pending_key.is_some() || self.nodes.is_empty() {
            return Err(Error::simple(ErrorCode::InvalidOperation));
        }
        let nodes = core::mem::take(&mut self.nodes);
        let keys = core::mem::take(&mut self.keys);
        let aux = core::mem::take(&mut self.aux);
        self.top = 0;
        self.pending_key = None;
        let doc = match self.source {
            Some(src) => Doc {
                store: Store {
                    nodes,
                    keys,
                    owned: Vec::new(),
                    borrowed: src,
                    aux,
                },
            },
            None => Doc {
                store: Store {
                    nodes,
                    keys,
                    owned: aux,
                    borrowed: &[],
                    aux: Vec::new(),
                },
            },
        };
        Ok(doc)
    }

    /// Clears construction state, retaining buffer capacity and source binding.
    pub fn reset(&mut self) {
        self.nodes.clear();
        self.keys.clear();
        self.aux.clear();
        self.top = 0;
        self.pending_key = None;
    }

    /// Recycles the buffers of an owned document.
    pub fn recycle(&mut self, doc: Doc<'static>) {
        let store = doc.store;
        let mut nodes = store.nodes;
        let mut keys = store.keys;
        let mut aux = reclaim_buffer(store.owned, store.aux);
        nodes.clear();
        keys.clear();
        aux.clear();
        self.nodes = nodes;
        self.keys = keys;
        self.aux = aux;
        self.source = None;
        self.top = 0;
        self.pending_key = None;
    }

    /// Recycles the buffers of a mutable document.
    pub fn recycle_mut(&mut self, doc: crate::DocMut) {
        let store = doc.store;
        let mut nodes = store.nodes;
        let mut keys = store.keys;
        let mut aux = store.owned;
        nodes.clear();
        keys.clear();
        aux.clear();
        self.nodes = nodes;
        self.keys = keys;
        self.aux = aux;
        self.source = None;
        self.top = 0;
        self.pending_key = None;
    }
}

impl Default for DocBuilder<'static> {
    fn default() -> Self {
        DocBuilder::new()
    }
}

pub(crate) fn builder_from_doc_parts(
    mut nodes: Vec<Node>,
    mut keys: Vec<KeyRef>,
    owned: Vec<u8>,
    _borrowed: &[u8],
    doc_aux: Vec<u8>,
) -> DocBuilder<'static> {
    let mut aux = reclaim_buffer(owned, doc_aux);
    nodes.clear();
    keys.clear();
    aux.clear();
    DocBuilder {
        nodes,
        keys,
        aux,
        source: None,
        stack: [0; 128],
        top: 0,
        pending_key: None,
    }
}

pub(crate) fn builder_from_mut_parts(
    mut nodes: Vec<Node>,
    mut keys: Vec<KeyRef>,
    mut buf: Vec<u8>,
) -> DocBuilder<'static> {
    nodes.clear();
    keys.clear();
    buf.clear();
    DocBuilder {
        nodes,
        keys,
        aux: buf,
        source: None,
        stack: [0; 128],
        top: 0,
        pending_key: None,
    }
}

/// Selects the largest reusable owned byte buffer; the document is being
/// cleared so offsets/flags are irrelevant.
fn reclaim_buffer(owned: Vec<u8>, doc_aux: Vec<u8>) -> Vec<u8> {
    if doc_aux.capacity() > owned.capacity() {
        doc_aux
    } else {
        owned
    }
}
