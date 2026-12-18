use crate::doc::View;
use crate::error::{Error, ErrorCode, Result};
use crate::fhbin::varint::{encode_varint, zigzag_encode};
use crate::node::{NodeId, ValueTag, NO_KEY, TEXT_VALIDATED};

const MAGIC: &[u8; 4] = b"FHB2";
const VERSION: u8 = 2;
const HEADER_BASE: usize = 10;
const TAG_LONG_ARRAY: u8 = 0x07;
const TAG_LONG_OBJECT: u8 = 0x08;
const TAG_SHORT_TEXT_BASE: u8 = 0x09;
const TAG_SHORT_BIN_BASE: u8 = 0x19;
const TAG_SHORT_ARRAY_BASE: u8 = 0x29;
const TAG_SHORT_OBJECT_BASE: u8 = 0x39;
const TAG_FIXINT_BASE: u8 = 0x49;

#[derive(Clone, Copy)]
struct Frame {
    remaining: u32,
    is_object: bool,
}

const EMPTY_FRAME: Frame = Frame {
    remaining: 0,
    is_object: false,
};

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[inline]
fn fnv_key(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

#[inline]
fn fast_key_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0x9e3779b97f4a7c15 ^ (bytes.len() as u64);
    let mut chunks = bytes.chunks_exact(8);
    for c in &mut chunks {
        let v = u64::from_le_bytes(c.try_into().unwrap());
        h ^= v.wrapping_mul(0xbf58476d1ce4e5b9);
        h = h.rotate_left(27).wrapping_mul(0x94d049bb133111eb);
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let mut tail = 0u64;
        for (i, &b) in rem.iter().enumerate() {
            tail |= (b as u64) << (i * 8);
        }
        h ^= tail.wrapping_mul(0xbf58476d1ce4e5b9);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58476d1ce4e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d049bb133111eb);
    h ^ (h >> 31)
}

/// Decides whether the key dictionary should be enabled for this range.
fn should_use_dict(view: View<'_>, start: usize, end: usize) -> Result<bool> {
    let count = end - start;
    if count < 128 || view.keys.is_empty() {
        return Ok(false);
    }
    let mut hashes = [0u64; 48];
    let mut sampled = 0usize;
    for idx in (start + 1)..end {
        let node = view.nodes[idx];
        if node.key == NO_KEY {
            continue;
        }
        let key = view
            .node_key_bytes(node)
            .ok_or(Error::new(ErrorCode::InvalidStructure, idx as u32))?;
        let h = fnv_key(key);
        for prev in hashes.iter().take(sampled) {
            if *prev == h {
                return Ok(true);
            }
        }
        hashes[sampled] = h;
        sampled += 1;
        if sampled == hashes.len() {
            break;
        }
    }
    Ok(false)
}

/// Fast equality for short keys; avoids libc `bcmp` calls in the hot key
/// dictionary cache path while remaining exact for all inputs.
#[inline(always)]
fn key_bytes_eq(a: &[u8], b: &[u8]) -> bool {
    let len = a.len();
    if len != b.len() {
        return false;
    }
    if len >= 4 {
        if len <= 8 {
            let a0 = u32::from_le_bytes([a[0], a[1], a[2], a[3]]);
            let b0 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            if a0 != b0 {
                return false;
            }
            let a1 = u32::from_le_bytes([a[len - 4], a[len - 3], a[len - 2], a[len - 1]]);
            let b1 = u32::from_le_bytes([b[len - 4], b[len - 3], b[len - 2], b[len - 1]]);
            return a1 == b1;
        }
        if len <= 16 {
            let a0 = u64::from_le_bytes([a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]]);
            let b0 = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            if a0 != b0 {
                return false;
            }
            let a1 = u64::from_le_bytes([
                a[len - 8],
                a[len - 7],
                a[len - 6],
                a[len - 5],
                a[len - 4],
                a[len - 3],
                a[len - 2],
                a[len - 1],
            ]);
            let b1 = u64::from_le_bytes([
                b[len - 8],
                b[len - 7],
                b[len - 6],
                b[len - 5],
                b[len - 4],
                b[len - 3],
                b[len - 2],
                b[len - 1],
            ]);
            return a1 == b1;
        }
        return a == b;
    }
    match len {
        0 => true,
        1 => a[0] == b[0],
        2 => a[0] == b[0] && a[1] == b[1],
        _ => a[0] == b[0] && a[1] == b[1] && a[2] == b[2],
    }
}

struct DictBuilder<'d> {
    entries: Vec<&'d [u8]>,
    hashes: Vec<u64>,
    slots: Vec<u32>,
    mask: usize,
    cache: [u32; 64],
}

const SLOT_EMPTY: u32 = u32::MAX;

impl<'d> DictBuilder<'d> {
    fn new() -> DictBuilder<'d> {
        DictBuilder {
            entries: Vec::new(),
            hashes: Vec::new(),
            slots: vec![SLOT_EMPTY; 32],
            mask: 31,
            cache: [SLOT_EMPTY; 64],
        }
    }

    fn grow(&mut self) {
        let new_cap = self.slots.len().saturating_mul(2).max(32);
        let mut new_slots = vec![SLOT_EMPTY; new_cap];
        let mask = new_cap - 1;
        for (i, &h) in self.hashes.iter().enumerate() {
            let mut pos = (h as usize) & mask;
            while new_slots[pos] != SLOT_EMPTY {
                pos = (pos + 1) & mask;
            }
            new_slots[pos] = i as u32;
        }
        self.slots = new_slots;
        self.mask = mask;
    }

    fn intern(&mut self, key: &'d [u8]) -> u32 {
        let cache_idx =
            (key.len().wrapping_mul(33) ^ key.first().copied().unwrap_or(0) as usize) & 63;
        let cached = self.cache[cache_idx];
        if cached != SLOT_EMPTY {
            if let Some(e) = self.entries.get(cached as usize) {
                if key_bytes_eq(e, key) {
                    return cached;
                }
            }
        }
        if (self.entries.len() + 1) * 2 >= self.slots.len() {
            self.grow();
        }
        let hash = fast_key_hash(key);
        let mut pos = (hash as usize) & self.mask;
        loop {
            let slot = self.slots[pos];
            if slot == SLOT_EMPTY {
                let idx = self.entries.len() as u32;
                self.entries.push(key);
                self.hashes.push(hash);
                self.slots[pos] = idx;
                self.cache[cache_idx] = idx;
                return idx;
            }
            let idx = slot as usize;
            if self.hashes[idx] == hash && key_bytes_eq(self.entries[idx], key) {
                self.cache[cache_idx] = slot;
                return slot;
            }
            pos = (pos + 1) & self.mask;
        }
    }
}

#[inline(always)]
fn write_int_fast(v: i64, out: &mut Vec<u8>) {
    let fix = v.wrapping_add(32) as u64;
    if fix <= 159 {
        out.push(TAG_FIXINT_BASE + fix as u8);
        return;
    }
    out.push(0x03);
    let z = zigzag_encode(v);
    if z < 0x80 {
        out.push(z as u8);
    } else if z < 0x4000 {
        out.push((z as u8) | 0x80);
        out.push((z >> 7) as u8);
    } else if z < 0x20_0000 {
        out.push((z as u8) | 0x80);
        out.push(((z >> 7) as u8) | 0x80);
        out.push((z >> 14) as u8);
    } else {
        encode_varint(z, out);
    }
}

#[inline(always)]
fn write_member_key<'a>(
    view: View<'a>,
    node: crate::node::Node,
    idx: usize,
    dict: &mut Option<DictBuilder<'a>>,
    out: &mut Vec<u8>,
) -> Result<()> {
    let key = view
        .node_key_bytes(node)
        .ok_or(Error::new(ErrorCode::InvalidStructure, idx as u32))?;
    if let Some(d) = dict.as_mut() {
        let di = d.intern(key);
        if di < 0x80 {
            out.push(di as u8);
        } else {
            encode_varint(di as u64, out);
        }
    } else {
        encode_varint(key.len() as u64, out);
        append_bytes(out, key);
    }
    Ok(())
}

#[inline(always)]
fn write_scalar_record(
    view: View<'_>,
    node: crate::node::Node,
    idx: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    match node.tag() {
        ValueTag::Null => out.push(0x00),
        ValueTag::Bool => out.push(if node.data != 0 { 0x02 } else { 0x01 }),
        ValueTag::Int => write_int_fast(node.data as i64, out),
        ValueTag::Dec => {
            let mut buf = [0u8; 9];
            buf[0] = 0x04;
            buf[1..9].copy_from_slice(&node.data.to_le_bytes());
            out.extend_from_slice(&buf);
        }
        ValueTag::Text | ValueTag::Bin => {
            let bytes = view
                .node_data_bytes(node)
                .ok_or(Error::new(ErrorCode::InvalidStructure, idx as u32))?;
            let is_text = matches!(node.tag(), ValueTag::Text);
            if is_text && node.flags & TEXT_VALIDATED == 0 && core::str::from_utf8(bytes).is_err() {
                return Err(Error::new(ErrorCode::InvalidUtf8, idx as u32));
            }
            let len = bytes.len();
            if len <= 15 {
                let tag = if is_text {
                    TAG_SHORT_TEXT_BASE
                } else {
                    TAG_SHORT_BIN_BASE
                };
                out.push(tag + len as u8);
            } else {
                out.push(if is_text { 0x05 } else { 0x06 });
                encode_varint(len as u64, out);
            }
            append_bytes(out, bytes);
        }
        ValueTag::Array | ValueTag::Object => {
            return Err(Error::new(ErrorCode::InvalidStructure, idx as u32));
        }
    }
    Ok(())
}

#[inline(always)]
pub(crate) fn encode_new(view: View<'_>, root: NodeId) -> Result<Vec<u8>> {
    let _span = crate::trace::span_encode();
    // Size the output buffer from both node-count and available byte payload
    // so string-heavy documents and wide inline-key objects do not reallocate
    // mid-encode. `aux` is the copied payload when a borrowed source is mixed
    // in; when empty, `primary` is the owned/decoded byte payload.
    let node_est = view.nodes.len().saturating_mul(16).saturating_add(64);
    let data_len = if view.primary.is_empty() {
        view.aux.len()
    } else if view.aux.is_empty() {
        view.primary.len()
    } else {
        // Mixed borrowed-source document: sum live text/bin payload and key
        // bytes across both buffers instead of sizing only from `aux` (which
        // would ignore large borrowed payloads in `primary`).
        let mut live = 0usize;
        for node in view.nodes {
            match node.tag() {
                ValueTag::Text | ValueTag::Bin => {
                    live = live.saturating_add(node.len() as usize);
                }
                _ => {}
            }
            if node.key != NO_KEY {
                if let Some(k) = view.node_key_bytes(*node) {
                    live = live.saturating_add(k.len());
                }
            }
        }
        live
    };
    let data_est = data_len
        .saturating_add(view.nodes.len().saturating_mul(4))
        .saturating_add(64);
    let mut out = Vec::with_capacity(node_est.max(data_est));
    let res = match encode_inner(view, root, &mut out) {
        Ok(()) => Ok(out),
        Err(e) => Err(e),
    };
    crate::trace::record_result("encode", "fhbin", None, &res);
    res
}

#[inline(always)]
pub(crate) fn encode_into(view: View<'_>, root: NodeId, out: &mut Vec<u8>) -> Result<()> {
    let _span = crate::trace::span_encode();
    out.clear();
    let res = encode_inner(view, root, out);
    if res.is_err() {
        out.clear();
    }
    crate::trace::record_result("encode", "fhbin", None, &res);
    res
}

/// Appends a variable-length byte slice without going through
/// `Vec::append_elements`/`memcpy` call overhead on short segments. Fixed-size
/// chunk stores are inlined inside this single helper, keeping code size small.
#[inline(never)]
fn append_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    macro_rules! arm {
        ($n:literal, $src:expr) => {{
            let mut a = [0u8; $n];
            a.copy_from_slice($src);
            out.extend_from_slice(&a);
        }};
    }
    let len = bytes.len();
    if len <= 16 {
        match len {
            0 => {}
            1 => arm!(1, bytes),
            2 => arm!(2, bytes),
            3 => arm!(3, bytes),
            4 => arm!(4, bytes),
            5 => arm!(5, bytes),
            6 => arm!(6, bytes),
            7 => arm!(7, bytes),
            8 => arm!(8, bytes),
            9 => arm!(9, bytes),
            10 => arm!(10, bytes),
            11 => arm!(11, bytes),
            12 => arm!(12, bytes),
            13 => arm!(13, bytes),
            14 => arm!(14, bytes),
            15 => arm!(15, bytes),
            _ => arm!(16, bytes),
        }
        return;
    }
    let mut chunks = bytes.chunks_exact(16);
    for c in &mut chunks {
        let a: [u8; 16] = c.try_into().unwrap();
        out.extend_from_slice(&a);
    }
    let rem = chunks.remainder();
    match rem.len() {
        0 => {}
        1 => arm!(1, rem),
        2 => arm!(2, rem),
        3 => arm!(3, rem),
        4 => arm!(4, rem),
        5 => arm!(5, rem),
        6 => arm!(6, rem),
        7 => arm!(7, rem),
        8 => arm!(8, rem),
        9 => arm!(9, rem),
        10 => arm!(10, rem),
        11 => arm!(11, rem),
        12 => arm!(12, rem),
        13 => arm!(13, rem),
        14 => arm!(14, rem),
        _ => arm!(15, rem),
    }
}

macro_rules! write_scalar_child {
    ($view:expr, $child:expr, $ctag:expr, $idx:expr, $out:expr) => {{
        let child = $child;
        match $ctag {
            0 => $out.push(0x00),
            1 => $out.push(if child.data != 0 { 0x02 } else { 0x01 }),
            2 => write_int_fast(child.data as i64, $out),
            3 => {
                let mut buf = [0u8; 9];
                buf[0] = 0x04;
                buf[1..9].copy_from_slice(&child.data.to_le_bytes());
                $out.extend_from_slice(&buf);
            }
            4 | 5 => {
                let off = child.off() as usize;
                let len = child.len() as usize;
                let end_off = off
                    .checked_add(len)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, $idx as u32))?;
                let buf: &[u8] = if child.flags & crate::node::DATA_AUX != 0 {
                    $view.aux
                } else {
                    $view.primary
                };
                let bytes = buf
                    .get(off..end_off)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, $idx as u32))?;
                if $ctag == 4
                    && child.flags & TEXT_VALIDATED == 0
                    && core::str::from_utf8(bytes).is_err()
                {
                    return Err(Error::new(ErrorCode::InvalidUtf8, $idx as u32));
                }
                let len = bytes.len();
                if len <= 15 {
                    let tag = if $ctag == 4 {
                        TAG_SHORT_TEXT_BASE
                    } else {
                        TAG_SHORT_BIN_BASE
                    };
                    $out.push(tag + len as u8);
                } else {
                    $out.push(if $ctag == 4 { 0x05 } else { 0x06 });
                    encode_varint(len as u64, $out);
                }
                append_bytes($out, bytes);
            }
            _ => return Err(Error::new(ErrorCode::InvalidStructure, $idx as u32)),
        }
    }};
}

fn encode_inner(view: View<'_>, root: NodeId, out: &mut Vec<u8>) -> Result<()> {
    let root_node = *view
        .get_node(root)
        .ok_or(Error::new(ErrorCode::IndexOutOfBounds, root))?;
    let start = root as usize;
    let count = root_node.subtree_size() as usize;
    let end = start
        .checked_add(count)
        .ok_or(Error::new(ErrorCode::InvalidStructure, root))?;
    if count == 0 || end > view.nodes.len() {
        return Err(Error::new(ErrorCode::InvalidStructure, root));
    }
    let src_nodes = &view.nodes[start..end];

    let use_dict = should_use_dict(view, start, end)?;

    // Header placeholder (v2 compact adaptive header: base 10 bytes, +4 if
    // dictionary flag is set).
    let header_pos = out.len();
    let header_len = HEADER_BASE + if use_dict { 4 } else { 0 };
    out.resize(header_pos + header_len, 0);
    let node_start = out.len();

    let mut dict: Option<DictBuilder<'_>> = if use_dict {
        Some(DictBuilder::new())
    } else {
        None
    };

    let mut frames = [EMPTY_FRAME; 128];
    let mut sp = 0usize;

    let mut rel = 0usize;
    while rel < count {
        let idx = start + rel;
        let node = src_nodes[rel];
        let mut consumed_extra = 0usize;

        if rel > 0 {
            while sp > 0 && frames[sp - 1].remaining == 0 {
                sp -= 1;
            }
            if sp == 0 {
                return Err(Error::new(ErrorCode::InvalidStructure, idx as u32));
            }
            let top = &mut frames[sp - 1];
            if top.remaining == 0 {
                return Err(Error::new(ErrorCode::InvalidStructure, idx as u32));
            }
            let parent_is_object = top.is_object;
            top.remaining -= 1;
            if parent_is_object {
                write_member_key(view, node, idx, &mut dict, out)?;
            }
        }

        let tag = node.tag();
        match tag {
            ValueTag::Null
            | ValueTag::Bool
            | ValueTag::Int
            | ValueTag::Dec
            | ValueTag::Text
            | ValueTag::Bin => {
                write_scalar_record(view, node, idx, out)?;
            }
            ValueTag::Array | ValueTag::Object => {
                let cc = node.child_count();
                if cc <= 15 {
                    let base = if tag == ValueTag::Array {
                        TAG_SHORT_ARRAY_BASE
                    } else {
                        TAG_SHORT_OBJECT_BASE
                    };
                    out.push(base + cc as u8);
                } else {
                    out.push(if tag == ValueTag::Array {
                        TAG_LONG_ARRAY
                    } else {
                        TAG_LONG_OBJECT
                    });
                    encode_varint(cc as u64, out);
                }
                if cc > 0 {
                    if sp >= frames.len() {
                        return Err(Error::new(ErrorCode::DepthLimit, idx as u32));
                    }
                    frames[sp] = Frame {
                        remaining: cc,
                        is_object: tag == ValueTag::Object,
                    };
                    sp += 1;
                    // Fast path: write runs of scalar children directly,
                    // skipping per-node frame bookkeeping.
                    let is_object = tag == ValueTag::Object;
                    let mut remaining = cc;
                    let mut crel = rel + 1;
                    if is_object {
                        if let Some(d) = dict.as_mut() {
                            while remaining > 0 && crel < src_nodes.len() {
                                let next_idx = start + crel;
                                let child = src_nodes[crel];
                                let ctag = child.tag;
                                if ctag >= 6 {
                                    break;
                                }
                                let key = view.node_key_bytes(child).ok_or(Error::new(
                                    ErrorCode::InvalidStructure,
                                    next_idx as u32,
                                ))?;
                                let di = d.intern(key);
                                if di < 0x80 {
                                    out.push(di as u8);
                                } else {
                                    encode_varint(di as u64, out);
                                }
                                write_scalar_child!(view, child, ctag, next_idx, out);
                                remaining -= 1;
                                crel += 1;
                                consumed_extra += 1;
                            }
                        } else {
                            while remaining > 0 && crel < src_nodes.len() {
                                let next_idx = start + crel;
                                let child = src_nodes[crel];
                                let ctag = child.tag;
                                if ctag >= 6 {
                                    break;
                                }
                                let key = view.node_key_bytes(child).ok_or(Error::new(
                                    ErrorCode::InvalidStructure,
                                    next_idx as u32,
                                ))?;
                                let klen = key.len();
                                if klen < 0x80 {
                                    out.push(klen as u8);
                                } else {
                                    encode_varint(klen as u64, out);
                                }
                                out.extend_from_slice(key);
                                write_scalar_child!(view, child, ctag, next_idx, out);
                                remaining -= 1;
                                crel += 1;
                                consumed_extra += 1;
                            }
                        }
                    } else {
                        let tail = src_nodes.get(crel..).unwrap_or(&[]);
                        let mut written = 0usize;
                        for child in tail.iter().take(remaining as usize) {
                            let ctag = child.tag;
                            if ctag >= 6 {
                                break;
                            }
                            write_scalar_child!(view, *child, ctag, start + crel + written, out);
                            written += 1;
                        }
                        remaining -= written as u32;
                        consumed_extra += written;
                    }
                    frames[sp - 1].remaining = remaining;
                    if remaining == 0 {
                        sp -= 1;
                    }
                }
            }
        }
        rel += 1 + consumed_extra;
    }

    while sp > 0 && frames[sp - 1].remaining == 0 {
        sp -= 1;
    }
    if sp != 0 {
        return Err(Error::simple(ErrorCode::InvalidStructure));
    }

    let node_len = out.len() - node_start;
    if node_len > u32::MAX as usize {
        return Err(Error::simple(ErrorCode::LengthOverflow));
    }
    let mut dict_len = 0usize;
    if let Some(d) = dict {
        let dict_start = out.len();
        encode_varint(d.entries.len() as u64, out);
        for key in &d.entries {
            encode_varint(key.len() as u64, out);
            out.extend_from_slice(key);
        }
        dict_len = out.len() - dict_start;
        if dict_len > u32::MAX as usize {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
    }
    let total_len = header_len + node_len + dict_len;
    if total_len > u32::MAX as usize {
        return Err(Error::simple(ErrorCode::LengthOverflow));
    }
    write_header(
        out,
        header_pos,
        if use_dict { 0x01 } else { 0x00 },
        node_len as u32,
        dict_len as u32,
    );
    Ok(())
}

fn write_header(out: &mut [u8], pos: usize, flags: u8, node_len: u32, dict_len: u32) {
    let len = HEADER_BASE + if flags & 0x01 != 0 { 4 } else { 0 };
    let h = &mut out[pos..pos + len];
    h[0..4].copy_from_slice(MAGIC);
    h[4] = VERSION;
    h[5] = flags;
    h[6..10].copy_from_slice(&node_len.to_le_bytes());
    if flags & 0x01 != 0 {
        h[10..14].copy_from_slice(&dict_len.to_le_bytes());
    }
}
