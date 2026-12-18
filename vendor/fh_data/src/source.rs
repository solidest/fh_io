//! Source position mapping for text formats (JSON / TOML).
//!
//! `SourceMap` stores a sparse per-node range table plus line-start and
//! multi-byte continuation offsets, so lookup is bounded by the node/line
//! counts and does not retain or copy the original source text. Binary formats
//! (FhBin / MessagePack) have no text line/column mapping.

use crate::doc::{Doc, NodeView};
use crate::node::NodeId;

/// One-based line/column position; columns count Unicode scalar values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineCol {
    pub line: u32,
    pub column: u32,
}

/// Byte and line/column interval for a node in the original text source.
/// `line_start`/`column_start` are inclusive, `line_end`/`column_end` are
/// exclusive (the position just after the last byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceSpan {
    pub byte_start: u32,
    pub byte_end: u32,
    pub line_start: u32,
    pub column_start: u32,
    pub line_end: u32,
    pub column_end: u32,
}

impl SourceSpan {
    #[inline]
    pub fn start(&self) -> LineCol {
        LineCol {
            line: self.line_start,
            column: self.column_start,
        }
    }

    #[inline]
    pub fn end(&self) -> LineCol {
        LineCol {
            line: self.line_end,
            column: self.column_end,
        }
    }

    #[inline]
    pub fn byte_range(&self) -> core::ops::Range<usize> {
        self.byte_start as usize..self.byte_end as usize
    }
}

/// Sparse source map keyed by document `NodeId`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceMap {
    /// Sorted by NodeId: (node_id, byte_start, byte_end).
    spans: Vec<(u32, u32, u32)>,
    /// Byte offsets of the start of each line (first entry is 0).
    line_starts: Vec<u32>,
    /// Byte offsets of UTF-8 continuation bytes (sorted), used to compute
    /// Unicode scalar columns without retaining the source text.
    continuation_bytes: Vec<u32>,
    /// Total source length in bytes (offsets beyond it are invalid).
    source_len: u32,
}

impl SourceMap {
    /// Creates an empty source map (no text positions).
    pub const fn empty() -> Self {
        SourceMap {
            spans: Vec::new(),
            line_starts: Vec::new(),
            continuation_bytes: Vec::new(),
            source_len: 0,
        }
    }

    #[cfg(any(feature = "json", feature = "toml"))]
    pub(crate) fn from_parts(
        mut spans: Vec<(u32, u32, u32)>,
        line_starts: Vec<u32>,
        continuation_bytes: Vec<u32>,
        source_len: u32,
    ) -> Self {
        spans.sort_unstable_by_key(|&(id, _, _)| id);
        spans.dedup_by_key(|&mut (id, _, _)| id);
        SourceMap {
            spans,
            line_starts,
            continuation_bytes,
            source_len,
        }
    }

    /// Total source length in bytes.
    #[inline]
    pub fn source_len(&self) -> usize {
        self.source_len as usize
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Estimated heap bytes retained by this source map (sparse per-node
    /// spans plus line-start and UTF-8 continuation offset tables; the source
    /// text itself is never copied).
    pub fn memory_bytes(&self) -> usize {
        self.spans.capacity() * core::mem::size_of::<(u32, u32, u32)>()
            + self.line_starts.capacity() * core::mem::size_of::<u32>()
            + self.continuation_bytes.capacity() * core::mem::size_of::<u32>()
    }

    /// Returns the source span for a node id.
    pub fn span(&self, node: NodeId) -> Option<SourceSpan> {
        let idx = self
            .spans
            .binary_search_by_key(&node, |&(id, _, _)| id)
            .ok()?;
        let (_, start, end) = self.spans[idx];
        let (line_start, column_start) = self.line_col_u32(start)?;
        let (line_end, column_end) = self.line_col_u32(end)?;
        Some(SourceSpan {
            byte_start: start,
            byte_end: end,
            line_start,
            column_start,
            line_end,
            column_end,
        })
    }

    /// Returns the source span for a node view.
    pub fn span_for_node(&self, node: NodeView<'_>) -> Option<SourceSpan> {
        self.span(node.id())
    }

    /// Resolves an RFC 6901 JSON Pointer against `doc` and returns its span.
    pub fn span_by_pointer(&self, doc: &Doc<'_>, pointer: &str) -> Option<SourceSpan> {
        let node = doc.pointer(pointer)?;
        self.span(node.id())
    }

    /// Resolves a dot/bracket path (`a.b[2]`) against `doc` and returns its span.
    pub fn span_by_path(&self, doc: &Doc<'_>, path: &str) -> Option<SourceSpan> {
        let node = doc.get_path(path)?;
        self.span(node.id())
    }

    /// Maps a byte offset to a one-based line/column (Unicode scalar column).
    ///
    /// Returns `None` when the map is empty, `byte_offset > source_len()`, or
    /// `byte_offset` points at a UTF-8 continuation byte (i.e. inside a
    /// multi-byte scalar rather than at a character boundary).
    pub fn line_col(&self, byte_offset: usize) -> Option<LineCol> {
        let (line, column) = self.line_col_u32(u32::try_from(byte_offset).ok()?)?;
        Some(LineCol { line, column })
    }

    fn line_col_u32(&self, byte_offset: u32) -> Option<(u32, u32)> {
        if self.line_starts.is_empty() || byte_offset > self.source_len {
            return None;
        }
        if self.continuation_bytes.binary_search(&byte_offset).is_ok() {
            return None;
        }
        let line_idx = self.line_starts.partition_point(|&s| s <= byte_offset);
        if line_idx == 0 {
            return Some((1, 1));
        }
        let line_start = self.line_starts[line_idx - 1];
        if byte_offset < line_start {
            return None;
        }
        let cont_before = self
            .continuation_bytes
            .partition_point(|&b| b < byte_offset);
        let cont_before_line = self.continuation_bytes.partition_point(|&b| b < line_start);
        let continuation = cont_before.saturating_sub(cont_before_line) as u32;
        let col = (byte_offset - line_start).saturating_sub(continuation) + 1;
        Some((line_idx as u32, col.max(1)))
    }
}

/// Internal builder used while parsing a text format. Only instantiated when
/// source positions are requested; the default parse paths allocate nothing.
#[cfg(any(feature = "json", feature = "toml"))]
pub(crate) struct SourceMapBuilder {
    spans: Vec<(u32, u32, u32)>,
    line_starts: Vec<u32>,
    continuation_bytes: Vec<u32>,
    source_len: u32,
}

#[cfg(any(feature = "json", feature = "toml"))]
impl SourceMapBuilder {
    pub(crate) fn new(src: &str) -> Self {
        let bytes = src.as_bytes();
        let mut line_starts = Vec::with_capacity(bytes.len() / 32 + 1);
        line_starts.push(0);
        let mut continuation_bytes = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                line_starts.push((i + 1) as u32);
            } else if b & 0xC0 == 0x80 {
                continuation_bytes.push(i as u32);
            }
        }
        SourceMapBuilder {
            spans: Vec::with_capacity(bytes.len() / 16 + 1),
            line_starts,
            continuation_bytes,
            source_len: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
        }
    }

    #[inline]
    pub(crate) fn record(&mut self, node_id: NodeId, start: usize, end: usize) {
        let (Ok(s), Ok(e)) = (u32::try_from(start), u32::try_from(end)) else {
            return;
        };
        let e = e.max(s);
        self.spans.push((node_id, s, e));
    }

    pub(crate) fn finish(self) -> SourceMap {
        SourceMap::from_parts(
            self.spans,
            self.line_starts,
            self.continuation_bytes,
            self.source_len,
        )
    }
}
