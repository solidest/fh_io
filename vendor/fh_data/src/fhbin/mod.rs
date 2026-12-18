mod decode;
mod encode;
mod varint;

use crate::doc::{Doc, Store, View};
use crate::error::Result;
use crate::node::NodeId;

pub(crate) use encode::encode_into;
pub(crate) fn encode_new(view: View<'_>, root: NodeId) -> Result<Vec<u8>> {
    encode::encode_new(view, root)
}

/// Optional resource limits for decoding untrusted input.
///
/// `max_alloc_bytes` bounds the peak logical capacity (in bytes) of the
/// decoder's node/key tables plus wide-object validation scratch. `usize::MAX`
/// disables a limit. `decode` uses `DecodeLimits::unlimited()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    pub max_nodes: usize,
    pub max_keys: usize,
    pub max_alloc_bytes: usize,
}

impl DecodeLimits {
    /// Builds decode limits matching a previously measured document.
    pub fn from_memory_usage(usage: &crate::DocMemory) -> Self {
        usage.to_decode_limits()
    }

    /// No limits (same behavior as [`decode`]).
    pub const fn unlimited() -> Self {
        DecodeLimits {
            max_nodes: usize::MAX,
            max_keys: usize::MAX,
            max_alloc_bytes: usize::MAX,
        }
    }

    #[inline]
    pub(crate) const fn is_unlimited(&self) -> bool {
        self.max_nodes == usize::MAX
            && self.max_keys == usize::MAX
            && self.max_alloc_bytes == usize::MAX
    }
}

/// Decodes a FhBin document borrowing the input buffer (zero-copy).
#[inline(always)]
pub fn decode(input: &[u8]) -> Result<Doc<'_>> {
    let _span = crate::trace::span_decode();
    let res = match decode::decode_into(input) {
        Ok((nodes, keys)) => Ok(Doc {
            store: Store {
                nodes,
                keys,
                owned: Vec::new(),
                borrowed: input,
                aux: Vec::new(),
            },
        }),
        Err(e) => Err(e),
    };
    crate::trace::record_result("decode", "fhbin", Some(input.len()), &res);
    res
}

/// Decodes a FhBin document with explicit resource limits (zero-copy).
#[inline(always)]
pub fn decode_with_limits(input: &[u8], limits: DecodeLimits) -> Result<Doc<'_>> {
    let _span = crate::trace::span_decode();
    let res = match decode::decode_into_limits(input, limits) {
        Ok((nodes, keys)) => Ok(Doc {
            store: Store {
                nodes,
                keys,
                owned: Vec::new(),
                borrowed: input,
                aux: Vec::new(),
            },
        }),
        Err(e) => Err(e),
    };
    crate::trace::record_result("decode", "fhbin", Some(input.len()), &res);
    res
}

/// Decodes a FhBin document, taking ownership of the input buffer.
#[inline(always)]
pub fn decode_owned(input: Vec<u8>) -> Result<Doc<'static>> {
    let _span = crate::trace::span_decode();
    let len = input.len();
    let res = match decode::decode_into(&input) {
        Ok((nodes, keys)) => Ok(Doc {
            store: Store {
                nodes,
                keys,
                owned: input,
                borrowed: &[],
                aux: Vec::new(),
            },
        }),
        Err(e) => Err(e),
    };
    crate::trace::record_result("decode", "fhbin", Some(len), &res);
    res
}

/// Decodes an owned FhBin input with explicit resource limits.
#[inline(always)]
pub fn decode_owned_with_limits(input: Vec<u8>, limits: DecodeLimits) -> Result<Doc<'static>> {
    let _span = crate::trace::span_decode();
    let len = input.len();
    let res = match decode::decode_into_limits(&input, limits) {
        Ok((nodes, keys)) => Ok(Doc {
            store: Store {
                nodes,
                keys,
                owned: input,
                borrowed: &[],
                aux: Vec::new(),
            },
        }),
        Err(e) => Err(e),
    };
    crate::trace::record_result("decode", "fhbin", Some(len), &res);
    res
}

/// Encodes a document to FhBin bytes.
pub fn encode(doc: &Doc<'_>) -> Result<Vec<u8>> {
    doc.encode_fhbin()
}
