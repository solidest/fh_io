//! Canonical content encoding and stable digest (`fh_data.canonical.v1`).
//!
//! The canonical form is independent of FhBin wire encoding and of object key
//! insertion order. It is a stream-oriented, length-prefixed binary encoding
//! with a version prefix, suitable for content addressing and audit digests.

use crate::doc::{Doc, NodeView};
use crate::error::{Error, ErrorCode, Result};
use crate::node::ValueTag;

/// Version/domain prefix for canonical form v1.
pub const CANONICAL_PREFIX: &[u8] = b"fh_data.canonical.v1\0";

const TAG_NULL: u8 = 0x00;
const TAG_FALSE: u8 = 0x01;
const TAG_TRUE: u8 = 0x02;
const TAG_INT: u8 = 0x03;
const TAG_DEC: u8 = 0x04;
const TAG_TEXT: u8 = 0x05;
const TAG_BIN: u8 = 0x06;
const TAG_ARRAY: u8 = 0x07;
const TAG_OBJECT: u8 = 0x08;

/// Sink for canonical bytes; implement to plug in a custom hasher or writer.
pub trait CanonicalSink {
    fn write(&mut self, bytes: &[u8]);
}

impl CanonicalSink for Vec<u8> {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

impl<T: CanonicalSink + ?Sized> CanonicalSink for &mut T {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        (**self).write(bytes);
    }
}

fn canonical_dec_bits(v: f64) -> u64 {
    if v.is_nan() {
        0x7ff8_0000_0000_0000
    } else if v == 0.0 {
        0
    } else {
        v.to_bits()
    }
}

fn write_len(sink: &mut impl CanonicalSink, len: usize) -> Result<()> {
    let n = u32::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
    sink.write(&n.to_le_bytes());
    Ok(())
}

/// Streams the canonical encoding of `node` into `sink` without buffering the
/// whole document.
pub fn write_canonical_node(node: NodeView<'_>, sink: &mut impl CanonicalSink) -> Result<()> {
    match node.tag() {
        ValueTag::Null => {
            sink.write(&[TAG_NULL]);
            Ok(())
        }
        ValueTag::Bool => {
            sink.write(&[if node.as_bool() == Some(true) {
                TAG_TRUE
            } else {
                TAG_FALSE
            }]);
            Ok(())
        }
        ValueTag::Int => {
            sink.write(&[TAG_INT]);
            sink.write(&node.as_i64().unwrap_or(0).to_le_bytes());
            Ok(())
        }
        ValueTag::Dec => {
            sink.write(&[TAG_DEC]);
            sink.write(&canonical_dec_bits(node.as_f64().unwrap_or(0.0)).to_le_bytes());
            Ok(())
        }
        ValueTag::Text => {
            let raw = node
                .as_str_raw_bytes()
                .ok_or_else(|| Error::simple(ErrorCode::InvalidStructure))?;
            core::str::from_utf8(raw).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
            sink.write(&[TAG_TEXT]);
            write_len(sink, raw.len())?;
            sink.write(raw);
            Ok(())
        }
        ValueTag::Bin => {
            let raw = node
                .as_bytes()
                .ok_or_else(|| Error::simple(ErrorCode::InvalidStructure))?;
            sink.write(&[TAG_BIN]);
            write_len(sink, raw.len())?;
            sink.write(raw);
            Ok(())
        }
        ValueTag::Array => {
            sink.write(&[TAG_ARRAY]);
            write_len(sink, node.len())?;
            for child in node.iter() {
                write_canonical_node(child, sink)?;
            }
            Ok(())
        }
        ValueTag::Object => {
            let count = node.len();
            let mut entries: Vec<(&[u8], NodeView<'_>)> = Vec::with_capacity(count);
            for (key, value) in node.entries() {
                core::str::from_utf8(key).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
                entries.push((key, value));
            }
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            for pair in entries.windows(2) {
                if pair[0].0 == pair[1].0 {
                    return Err(Error::simple(ErrorCode::DuplicateKey));
                }
            }
            sink.write(&[TAG_OBJECT]);
            write_len(sink, entries.len())?;
            for (key, value) in entries {
                write_len(sink, key.len())?;
                sink.write(key);
                write_canonical_node(value, sink)?;
            }
            Ok(())
        }
    }
}

/// Streams the full canonical form (version prefix + root node) into `sink`.
pub fn write_canonical(doc: &Doc<'_>, sink: &mut impl CanonicalSink) -> Result<()> {
    sink.write(CANONICAL_PREFIX);
    write_canonical_node(doc.root(), sink)
}

/// Returns the canonical bytes of `doc` (version prefix + canonical encoding).
pub fn canonical_bytes(doc: &Doc<'_>) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(doc.node_count().saturating_mul(8) + 32);
    write_canonical(doc, &mut out)?;
    Ok(out)
}

/// Minimal pure-Rust SHA-256 implementation used by [`StableHasher`].
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    len: u64,
    buf: [u8; 64],
    buf_len: usize,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    pub fn new() -> Self {
        Sha256 {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            len: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Sha256::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        let mut chunks = data.chunks_exact(64);
        for chunk in &mut chunks {
            let mut block = [0u8; 64];
            block.copy_from_slice(chunk);
            Sha256::compress(&mut self.state, &block);
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            self.buf[..rest.len()].copy_from_slice(rest);
            self.buf_len = rest.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Sha256::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let block = self.buf;
        Sha256::compress(&mut self.state, &block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

impl Default for Sha256 {
    fn default() -> Self {
        Sha256::new()
    }
}

impl CanonicalSink for Sha256 {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        self.update(bytes);
    }
}

/// Streaming canonical digester (SHA-256 with the v1 domain prefix).
#[derive(Clone)]
pub struct StableHasher {
    hasher: Sha256,
}

impl StableHasher {
    pub fn new() -> Self {
        StableHasher {
            hasher: Sha256::new(),
        }
    }

    /// Streams the canonical form of `doc` into this digester without building
    /// a full canonical byte buffer.
    pub fn write_doc(&mut self, doc: &Doc<'_>) -> Result<()> {
        write_canonical(doc, &mut self.hasher)
    }

    /// Feeds raw bytes (for callers composing their own domain-separated data).
    pub fn update(&mut self, bytes: &[u8]) {
        self.hasher.update(bytes);
    }

    pub fn finalize(self) -> [u8; 32] {
        self.hasher.finalize()
    }
}

impl Default for StableHasher {
    fn default() -> Self {
        StableHasher::new()
    }
}

impl CanonicalSink for StableHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        self.hasher.update(bytes);
    }
}

/// Computes the SHA-256 digest of the canonical form of `doc`.
pub fn stable_hash(doc: &Doc<'_>) -> Result<[u8; 32]> {
    let mut h = StableHasher::new();
    h.write_doc(doc)?;
    Ok(h.finalize())
}

impl Doc<'_> {
    /// Returns canonical bytes (`fh_data.canonical.v1` prefix + encoding).
    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        canonical_bytes(self)
    }

    /// Returns the canonical SHA-256 digest.
    pub fn stable_hash(&self) -> Result<[u8; 32]> {
        stable_hash(self)
    }
}
