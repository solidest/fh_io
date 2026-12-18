use super::DecodeLimits;
use crate::doc::View;
use crate::error::{Error, ErrorCode, Result};
use crate::fhbin::varint::{decode_varint, zigzag_decode};
use crate::node::{KeyRef, Node, ValueTag, NO_KEY};
use crate::validate::{
    validate_decoded_root_key_refs_unique, validate_decoded_root_wide_object_keys_unique,
    validate_decoded_wide_object_keys_unique,
};

const HEADER_BASE: usize = 10;
const MAGIC_V2: &[u8; 4] = b"FHB2";
const VERSION_V2: u8 = 2;
const TAG_LONG_ARRAY: u8 = 0x07;
const TAG_LONG_OBJECT: u8 = 0x08;
const TAG_SHORT_TEXT_BASE: u8 = 0x09;
const TAG_SHORT_BIN_BASE: u8 = 0x19;
const TAG_SHORT_ARRAY_BASE: u8 = 0x29;
const TAG_SHORT_OBJECT_BASE: u8 = 0x39;
const TAG_FIXINT_BASE: u8 = 0x49;
const TAG_FIXINT_LAST: u8 = 0xE8;

#[derive(Clone, Copy)]
struct DecFrame {
    remaining: u32,
    node_idx: u32,
    len_mask: u64,
    is_object: bool,
    track_dup: bool,
}

const EMPTY_FRAME: DecFrame = DecFrame {
    remaining: 0,
    node_idx: 0,
    len_mask: 0,
    is_object: false,
    track_dup: false,
};

#[inline]
fn read_u32(input: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([input[off], input[off + 1], input[off + 2], input[off + 3]])
}

#[inline]
fn initial_decode_capacity(node_len_us: usize) -> usize {
    (node_len_us / 64 + 8).clamp(32, 1 << 20)
}

#[inline(always)]
fn is_scalar_tag(tag: u8) -> bool {
    tag <= 0x06
        || (TAG_SHORT_TEXT_BASE..=0x28).contains(&tag)
        || (TAG_FIXINT_BASE..=TAG_FIXINT_LAST).contains(&tag)
}

/// Decodes a scalar v2 node after its tag byte has been consumed at `*pos`.
#[inline(always)]
fn decode_scalar_v2(
    input: &[u8],
    pos: &mut usize,
    node_end: usize,
    tag: u8,
    tag_pos: usize,
) -> Result<Node> {
    if (TAG_FIXINT_BASE..=TAG_FIXINT_LAST).contains(&tag) {
        let v = (tag - TAG_FIXINT_BASE) as i64 - 32;
        return Ok(Node::int(v));
    }
    match tag {
        0x00 => Ok(Node::null()),
        0x01 => Ok(Node::bool(false)),
        0x02 => Ok(Node::bool(true)),
        0x03 => {
            let u = decode_varint(input, pos, node_end)?;
            let v = zigzag_decode(u);
            if (-32..=127).contains(&v) {
                return Err(Error::new(ErrorCode::InvalidStructure, tag_pos as u32));
            }
            Ok(Node::int(v))
        }
        0x04 => {
            if node_end - *pos < 8 {
                return Err(Error::new(ErrorCode::UnexpectedEof, *pos as u32));
            }
            let p = *pos;
            let bits = u64::from_le_bytes([
                input[p],
                input[p + 1],
                input[p + 2],
                input[p + 3],
                input[p + 4],
                input[p + 5],
                input[p + 6],
                input[p + 7],
            ]);
            *pos = p + 8;
            Ok(Node::new_scalar(ValueTag::Dec, bits, 0))
        }
        0x05 | 0x06 => {
            let len_u64 = decode_varint(input, pos, node_end)?;
            if len_u64 <= 15 {
                return Err(Error::new(ErrorCode::InvalidStructure, tag_pos as u32));
            }
            if len_u64 > (node_end - *pos) as u64 {
                return Err(Error::new(ErrorCode::Truncated, *pos as u32));
            }
            let len = len_u64 as usize;
            let off = *pos;
            *pos += len;
            let vt = if tag == 0x05 {
                ValueTag::Text
            } else {
                ValueTag::Bin
            };
            Ok(Node::bytes_node(vt, off as u32, len as u32, 0))
        }
        TAG_SHORT_TEXT_BASE..=0x18 => {
            let len = (tag - TAG_SHORT_TEXT_BASE) as usize;
            if len > node_end - *pos {
                return Err(Error::new(ErrorCode::Truncated, *pos as u32));
            }
            let off = *pos;
            *pos += len;
            Ok(Node::bytes_node(ValueTag::Text, off as u32, len as u32, 0))
        }
        TAG_SHORT_BIN_BASE..=0x28 => {
            let len = (tag - TAG_SHORT_BIN_BASE) as usize;
            if len > node_end - *pos {
                return Err(Error::new(ErrorCode::Truncated, *pos as u32));
            }
            let off = *pos;
            *pos += len;
            Ok(Node::bytes_node(ValueTag::Bin, off as u32, len as u32, 0))
        }
        _ => Err(Error::new(ErrorCode::InvalidTag, tag_pos as u32)),
    }
}

/// Parses one v2 node record at `*pos` (which must point at its tag byte).
/// Enforces canonical tag forms and all payload bounds.
#[inline(always)]
fn decode_v2_node(input: &[u8], pos: &mut usize, node_end: usize) -> Result<Node> {
    let tag_pos = *pos;
    if tag_pos >= node_end {
        return Err(Error::new(ErrorCode::UnexpectedEof, tag_pos as u32));
    }
    let tag = input[tag_pos];
    *pos = tag_pos + 1;
    if (TAG_FIXINT_BASE..=TAG_FIXINT_LAST).contains(&tag) {
        let v = (tag - TAG_FIXINT_BASE) as i64 - 32;
        return Ok(Node::int(v));
    }
    match tag {
        0x07 | 0x08 => {
            let cc_u64 = decode_varint(input, pos, node_end)?;
            if cc_u64 <= 15 {
                return Err(Error::new(ErrorCode::InvalidStructure, tag_pos as u32));
            }
            if cc_u64 > (node_end - *pos) as u64 {
                return Err(Error::new(ErrorCode::Truncated, *pos as u32));
            }
            let cc = cc_u64 as u32;
            let vt = if tag == 0x07 {
                ValueTag::Array
            } else {
                ValueTag::Object
            };
            Ok(Node::container(vt, cc, 0))
        }
        TAG_SHORT_ARRAY_BASE..=0x38 => {
            let cc = (tag - TAG_SHORT_ARRAY_BASE) as u32;
            Ok(if cc == 0 {
                Node::container(ValueTag::Array, 0, 1)
            } else {
                Node::container(ValueTag::Array, cc, 0)
            })
        }
        TAG_SHORT_OBJECT_BASE..=0x48 => {
            let cc = (tag - TAG_SHORT_OBJECT_BASE) as u32;
            Ok(if cc == 0 {
                Node::container(ValueTag::Object, 0, 1)
            } else {
                Node::container(ValueTag::Object, cc, 0)
            })
        }
        TAG_FIXINT_BASE..=TAG_FIXINT_LAST => {
            let v = (tag - TAG_FIXINT_BASE) as i64 - 32;
            Ok(Node::int(v))
        }
        _ => decode_scalar_v2(input, pos, node_end, tag, tag_pos),
    }
}

/// Grows a decode table based on the observed bytes-per-entry ratio so that
/// dense or string-heavy node streams need at most one reallocation.
/// Grows a decode table based on the observed bytes-per-entry ratio so that
/// dense or string-heavy node streams need at most one reallocation.
#[cold]
#[inline(never)]
fn grow_decode_table<T>(
    vec: &mut Vec<T>,
    pos: usize,
    node_start: usize,
    node_len_us: usize,
    max_elems: usize,
    other_bytes: usize,
    max_alloc_bytes: usize,
) -> Result<()> {
    if vec.len() >= max_elems {
        return Err(Error::simple(ErrorCode::LimitExceeded));
    }
    let consumed = pos.saturating_sub(node_start).max(1) as u128;
    let max_cap = node_len_us.max(1);
    let count = vec.len().max(1) as u128;
    let est = (count * node_len_us as u128 / consumed).min(max_cap as u128) as usize;
    let target = est
        .saturating_add(est / 4)
        .saturating_add(32)
        .min(max_cap)
        .min(max_elems)
        .max(vec.len() + 1);
    if max_alloc_bytes != usize::MAX {
        let bytes = target
            .checked_mul(core::mem::size_of::<T>())
            .and_then(|b| b.checked_add(other_bytes))
            .unwrap_or(usize::MAX);
        if bytes > max_alloc_bytes {
            return Err(Error::simple(ErrorCode::LimitExceeded));
        }
    }
    vec.reserve_exact(target.saturating_sub(vec.len()));
    Ok(())
}

/// Ultra-compact fast path for tiny scalar-only root objects (≤8 members).
/// Its small stack footprint keeps fixed overhead low for very small docs;
/// nested/oversized inputs fall through to the general small-object path.
#[inline]
fn try_decode_small_root_scalars(
    input: &[u8],
    node_start: usize,
    node_end: usize,
) -> Result<Option<(Vec<Node>, Vec<KeyRef>)>> {
    let mut pos = node_start;
    let root = match decode_v2_node(input, &mut pos, node_end) {
        Ok(n) => n,
        Err(_) => return Ok(None),
    };
    if root.tag != ValueTag::Object as u8 {
        return Ok(None);
    }
    let cc = root.child_count() as usize;
    if cc > 8 {
        return Ok(None);
    }
    if cc == 0 {
        if pos != node_end {
            return Ok(None);
        }
        return Ok(Some((vec![root], Vec::new())));
    }
    let mut nodes_arr = [Node::null(); 9];
    nodes_arr[0] = root;
    let mut keys_arr = [KeyRef::new(0, 0); 8];
    for i in 0..cc {
        let len_u64 = match decode_varint(input, &mut pos, node_end) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if len_u64 > (node_end - pos) as u64 {
            return Ok(None);
        }
        let len = len_u64 as usize;
        let off = pos;
        pos += len;
        for kr in &keys_arr[..i] {
            if kr.len as usize == len
                && input[kr.off as usize..kr.off as usize + kr.len as usize]
                    == input[off..off + len]
            {
                return Ok(None);
            }
        }
        keys_arr[i] = KeyRef::new(off as u32, len as u32);
        if pos >= node_end {
            return Ok(None);
        }
        let tag_byte = input[pos];
        if !is_scalar_tag(tag_byte) {
            return Ok(None);
        }
        let mut node = match decode_v2_node(input, &mut pos, node_end) {
            Ok(n) => n,
            Err(_) => return Ok(None),
        };
        node.key = i as u32;
        nodes_arr[i + 1] = node;
    }
    if pos != node_end {
        return Ok(None);
    }
    nodes_arr[0].set_container_counts(cc as u32, (cc + 1) as u32);
    Ok(Some((
        nodes_arr[..cc + 1].to_vec(),
        keys_arr[..cc].to_vec(),
    )))
}

const SMALL_MAX_NODES: usize = 32;
const SMALL_MAX_DEPTH: usize = 16;

#[derive(Clone, Copy)]
struct SmallFrame {
    remaining: u32,
    node_idx: u32,
    is_object: bool,
}

/// Fast path for small root objects with inline keys, no dictionary/extra
/// segment and a short node stream. Parses using stack arrays and only commits
/// to exact-sized vectors once the whole document validates; any structural
/// oddity (malformed input, too many nodes, deep nesting) falls back to the
/// general decoder so error codes/positions are identical.
#[inline]
fn try_decode_small_root_object(
    input: &[u8],
    node_start: usize,
    node_end: usize,
) -> Result<Option<(Vec<Node>, Vec<KeyRef>)>> {
    let mut pos = node_start;
    let root = match decode_v2_node(input, &mut pos, node_end) {
        Ok(n) => n,
        Err(_) => return Ok(None),
    };
    if root.tag != ValueTag::Object as u8 {
        return Ok(None);
    }
    let cc = root.child_count();
    if cc > 8 {
        return Ok(None);
    }
    if cc == 0 {
        if pos != node_end {
            return Ok(None);
        }
        return Ok(Some((vec![root], Vec::new())));
    }
    let mut nodes_buf = [Node::null(); SMALL_MAX_NODES];
    let mut keys_buf = [KeyRef::new(0, 0); SMALL_MAX_NODES];
    let mut frames = [SmallFrame {
        remaining: 0,
        node_idx: 0,
        is_object: false,
    }; SMALL_MAX_DEPTH];
    nodes_buf[0] = root;
    let mut node_count = 1usize;
    let mut key_count = 0usize;
    frames[0] = SmallFrame {
        remaining: cc,
        node_idx: 0,
        is_object: true,
    };
    let mut sp = 1usize;

    loop {
        while sp > 0 && frames[sp - 1].remaining == 0 {
            let frame = frames[sp - 1];
            sp -= 1;
            let sub = (node_count - frame.node_idx as usize) as u32;
            nodes_buf[frame.node_idx as usize].set_subtree_size(sub);
        }
        if sp == 0 {
            break;
        }
        let parent_is_object = frames[sp - 1].is_object;
        let parent_idx = frames[sp - 1].node_idx as usize;
        let mut key_idx_val = NO_KEY;
        if parent_is_object {
            let len_u64 = match decode_varint(input, &mut pos, node_end) {
                Ok(v) => v,
                Err(_) => return Ok(None),
            };
            if len_u64 > (node_end - pos) as u64 {
                return Ok(None);
            }
            let len = len_u64 as usize;
            let off = pos;
            pos += len;
            let mut c = parent_idx + 1;
            while c < node_count {
                let child = nodes_buf[c];
                if child.key != NO_KEY {
                    if let Some(kr) = keys_buf.get(child.key as usize) {
                        if kr.len as usize == len
                            && input[kr.off as usize..(kr.off as usize + kr.len as usize)]
                                == input[off..off + len]
                        {
                            return Ok(None);
                        }
                    }
                }
                let step = child.subtree_size() as usize;
                if step == 0 {
                    return Ok(None);
                }
                c += step;
            }
            if key_count >= SMALL_MAX_NODES {
                return Ok(None);
            }
            key_idx_val = key_count as u32;
            keys_buf[key_count] = KeyRef::new(off as u32, len as u32);
            key_count += 1;
        }
        frames[sp - 1].remaining -= 1;
        if pos >= node_end {
            return Ok(None);
        }
        let mut node = match decode_v2_node(input, &mut pos, node_end) {
            Ok(n) => n,
            Err(_) => return Ok(None),
        };
        if node_count >= SMALL_MAX_NODES {
            return Ok(None);
        }
        let mut push_cc = 0u32;
        let mut push_obj = false;
        if node.tag >= ValueTag::Array as u8 {
            if sp >= SMALL_MAX_DEPTH {
                return Ok(None);
            }
            let cc = node.child_count();
            if cc > 0 {
                push_cc = cc;
                push_obj = node.tag == ValueTag::Object as u8;
            }
        }
        node.key = if parent_is_object {
            key_idx_val
        } else {
            NO_KEY
        };
        let node_idx = node_count as u32;
        nodes_buf[node_count] = node;
        node_count += 1;
        if push_cc > 0 {
            frames[sp] = SmallFrame {
                remaining: push_cc,
                node_idx,
                is_object: push_obj,
            };
            sp += 1;
        }
    }
    if pos != node_end {
        return Ok(None);
    }
    Ok(Some((
        nodes_buf[..node_count].to_vec(),
        keys_buf[..key_count].to_vec(),
    )))
}

pub(crate) fn decode_into(input: &[u8]) -> Result<(Vec<Node>, Vec<KeyRef>)> {
    decode_into_impl::<false>(input, DecodeLimits::unlimited())
}

pub(crate) fn decode_into_limits(
    input: &[u8],
    limits: DecodeLimits,
) -> Result<(Vec<Node>, Vec<KeyRef>)> {
    if limits.is_unlimited() {
        decode_into(input)
    } else {
        decode_into_impl::<true>(input, limits)
    }
}

fn decode_into_impl<const LIMITED: bool>(
    input: &[u8],
    limits: DecodeLimits,
) -> Result<(Vec<Node>, Vec<KeyRef>)> {
    if input.len() < HEADER_BASE {
        return Err(Error::new(ErrorCode::Truncated, input.len() as u32));
    }
    if &input[0..4] != MAGIC_V2 {
        return Err(Error::new(ErrorCode::InvalidHeader, 0));
    }
    if input[4] != VERSION_V2 {
        return Err(Error::new(ErrorCode::UnsupportedVersion, 4));
    }
    let flags = input[5];
    if flags & !0x03 != 0 {
        return Err(Error::new(ErrorCode::InvalidHeader, 5));
    }
    let dict_flag = flags & 0x01 != 0;
    let extra_flag = flags & 0x02 != 0;
    let node_len = read_u32(input, 6) as u64;
    let mut header_len = HEADER_BASE;
    let mut dict_len = 0u64;
    let mut extra_len = 0u64;
    if dict_flag {
        if input.len() < header_len + 4 {
            return Err(Error::new(ErrorCode::Truncated, input.len() as u32));
        }
        dict_len = read_u32(input, header_len) as u64;
        if dict_len == 0 {
            return Err(Error::new(ErrorCode::InvalidHeader, header_len as u32));
        }
        header_len += 4;
    }
    if extra_flag {
        if input.len() < header_len + 4 {
            return Err(Error::new(ErrorCode::Truncated, input.len() as u32));
        }
        extra_len = read_u32(input, header_len) as u64;
        if extra_len == 0 {
            return Err(Error::new(ErrorCode::InvalidHeader, header_len as u32));
        }
        header_len += 4;
    }
    let sum = header_len as u64 + node_len + dict_len + extra_len;
    if sum > u32::MAX as u64 {
        return Err(Error::new(ErrorCode::InvalidHeader, 6));
    }
    if sum > input.len() as u64 {
        return Err(Error::new(ErrorCode::Truncated, input.len() as u32));
    }
    if sum < input.len() as u64 {
        return Err(Error::new(ErrorCode::InvalidStructure, sum as u32));
    }
    let node_start = header_len;
    let node_len_us = node_len as usize;
    let node_end = node_start
        .checked_add(node_len_us)
        .ok_or(Error::new(ErrorCode::InvalidHeader, 6))?;
    let dict_len_us = dict_len as usize;
    let dict_end = node_end
        .checked_add(dict_len_us)
        .ok_or(Error::new(ErrorCode::InvalidHeader, header_len as u32))?;
    let extra_len_us = extra_len as usize;
    let extra_end = dict_end
        .checked_add(extra_len_us)
        .ok_or(Error::new(ErrorCode::InvalidHeader, header_len as u32))?;
    if extra_end != input.len() {
        return Err(Error::new(ErrorCode::InvalidHeader, header_len as u32));
    }

    // Parse the key dictionary segment first (if present).
    let mut keys: Vec<KeyRef> = Vec::new();
    if dict_flag {
        let mut dpos = node_end;
        let entry_count_u64 = decode_varint(input, &mut dpos, dict_end)?;
        if entry_count_u64 > u32::MAX as u64 {
            return Err(Error::new(ErrorCode::LimitExceeded, dpos as u32));
        }
        let entry_count = entry_count_u64 as usize;
        if entry_count > dict_end - dpos {
            return Err(Error::new(ErrorCode::InvalidStructure, dpos as u32));
        }
        if LIMITED {
            if entry_count > limits.max_keys
                || entry_count.saturating_mul(8) > limits.max_alloc_bytes
            {
                return Err(Error::new(ErrorCode::LimitExceeded, dpos as u32));
            }
            keys.reserve_exact(entry_count);
        } else {
            keys.reserve(entry_count);
        }
        for _ in 0..entry_count {
            let len_u64 = decode_varint(input, &mut dpos, dict_end)?;
            if len_u64 > (dict_end - dpos) as u64 {
                return Err(Error::new(ErrorCode::Truncated, dpos as u32));
            }
            let len = len_u64 as usize;
            let off = dpos;
            dpos += len;
            keys.push(KeyRef::new(off as u32, len as u32));
        }
        if dpos != dict_end {
            return Err(Error::new(ErrorCode::InvalidStructure, dpos as u32));
        }
    }
    let dict_unique = if dict_flag && keys.len() > 1 {
        dict_entries_unique(input, &keys)
    } else {
        true
    };
    let fast_dict = dict_flag && dict_unique && keys.len() <= 64;

    if !LIMITED && !dict_flag && extra_len_us == 0 && node_len_us > 0 {
        if node_len_us <= 64 {
            if let Some(result) = try_decode_small_root_scalars(input, node_start, node_end)? {
                return Ok(result);
            }
        }
        if node_len_us <= 128 {
            if let Some(result) = try_decode_small_root_object(input, node_start, node_end)? {
                return Ok(result);
            }
        }
    }

    // Cheaply peek the root container's child count (without consuming the
    // stream) to tighten initial capacities for root-array/root-object docs.
    let (root_lower_nodes, root_object_children) = if node_len_us > 0 {
        let tag = input[node_start];
        if (TAG_SHORT_ARRAY_BASE..=0x48).contains(&tag) {
            let is_obj = tag >= TAG_SHORT_OBJECT_BASE;
            let cc = if is_obj {
                (tag - TAG_SHORT_OBJECT_BASE) as usize
            } else {
                (tag - TAG_SHORT_ARRAY_BASE) as usize
            };
            (cc.saturating_add(1), if is_obj { cc } else { 0 })
        } else if tag == TAG_LONG_ARRAY || tag == TAG_LONG_OBJECT {
            let mut p = node_start + 1;
            match decode_varint(input, &mut p, node_end) {
                // Never preallocate from a count that cannot fit even as
                // one-byte nodes in the remaining node stream: malformed input
                // must not trigger oversized up-front allocations.
                Ok(cc) if cc <= u32::MAX as u64 && cc <= (node_end - p) as u64 => {
                    let cc = cc as usize;
                    let lower = cc.saturating_add(1);
                    let obj = if tag == TAG_LONG_OBJECT { cc } else { 0 };
                    (lower, obj)
                }
                _ => (0, 0),
            }
        } else {
            (0, 0)
        }
    } else {
        (0, 0)
    };
    let base_cap = initial_decode_capacity(node_len_us);
    // Small node streams are often object-heavy (nested wide objects) where
    // the byte stream carries at least two bytes per keyed member. Sizing
    // from this cheap bound avoids repeated table growth while keeping
    // absolute preallocation bounded for <=4 KiB streams.
    let (initial_nodes, initial_keys) = if node_len_us <= 4096 {
        let nodes_est = (node_len_us / 8).saturating_add(8).clamp(32, 1 << 20);
        let keys_est = (node_len_us / 2).saturating_add(8).clamp(32, 1 << 20);
        let nodes = base_cap.max(root_lower_nodes).max(nodes_est).min(1 << 23);
        let keys = if root_object_children > 0 {
            root_object_children.max(keys_est).clamp(32, 1 << 20)
        } else {
            keys_est
        };
        (nodes, keys)
    } else {
        let nodes = base_cap.max(root_lower_nodes).min(1 << 23);
        let keys = if root_object_children > 0 {
            root_object_children.clamp(32, 1 << 20)
        } else {
            base_cap.min(1 << 20)
        };
        (nodes, keys)
    };
    let mut initial_nodes = initial_nodes;
    let mut initial_keys = initial_keys;
    if LIMITED {
        initial_nodes = initial_nodes.min(limits.max_nodes);
        initial_keys = initial_keys.min(limits.max_keys);
        let planned = initial_nodes
            .saturating_mul(core::mem::size_of::<Node>())
            .saturating_add(
                keys.capacity()
                    .saturating_mul(core::mem::size_of::<KeyRef>()),
            );
        if planned > limits.max_alloc_bytes {
            return Err(Error::simple(ErrorCode::LimitExceeded));
        }
    }
    let mut nodes: Vec<Node> = Vec::with_capacity(initial_nodes);
    let mut frames = [EMPTY_FRAME; 128];
    let mut sp = 0usize;
    let mut pos = node_start;
    let mut first = true;
    let mut has_wide_object = false;
    let mut has_nested_wide = false;

    loop {
        if !first {
            while sp > 0 && frames[sp - 1].remaining == 0 {
                let node_idx = frames[sp - 1].node_idx;
                sp -= 1;
                let sub = nodes.len() as u32 - node_idx;
                nodes[node_idx as usize].set_subtree_size(sub);
            }
            if sp == 0 {
                break;
            }
        }

        // Fast path for runs of scalar children of an array (no keys, no
        // frame bookkeeping beyond the direct parent count).
        if !first && sp > 0 && !frames[sp - 1].is_object {
            let mut processed = false;
            loop {
                if frames[sp - 1].remaining == 0 || pos >= node_end {
                    break;
                }
                let tag_pos = pos;
                let tag_byte = input[tag_pos];
                let mut next_pos = tag_pos + 1;
                let node = match tag_byte {
                    0x00 => Node::null(),
                    0x01 => Node::bool(false),
                    0x02 => Node::bool(true),
                    0x03 => {
                        let u = decode_varint(input, &mut next_pos, node_end)?;
                        let v = zigzag_decode(u);
                        if (-32..=127).contains(&v) {
                            return Err(Error::new(ErrorCode::InvalidStructure, tag_pos as u32));
                        }
                        Node::int(v)
                    }
                    0x04 => {
                        if node_end - next_pos < 8 {
                            return Err(Error::new(ErrorCode::UnexpectedEof, next_pos as u32));
                        }
                        let p = next_pos;
                        let bits = u64::from_le_bytes([
                            input[p],
                            input[p + 1],
                            input[p + 2],
                            input[p + 3],
                            input[p + 4],
                            input[p + 5],
                            input[p + 6],
                            input[p + 7],
                        ]);
                        next_pos = p + 8;
                        Node::new_scalar(ValueTag::Dec, bits, 0)
                    }
                    0x05 | 0x06 => {
                        let len_u64 = decode_varint(input, &mut next_pos, node_end)?;
                        if len_u64 <= 15 {
                            return Err(Error::new(ErrorCode::InvalidStructure, tag_pos as u32));
                        }
                        if len_u64 > (node_end - next_pos) as u64 {
                            return Err(Error::new(ErrorCode::Truncated, next_pos as u32));
                        }
                        let len = len_u64 as usize;
                        let off = next_pos;
                        next_pos += len;
                        let vt = if tag_byte == 0x05 {
                            ValueTag::Text
                        } else {
                            ValueTag::Bin
                        };
                        Node::bytes_node(vt, off as u32, len as u32, 0)
                    }
                    TAG_SHORT_TEXT_BASE..=0x18 => {
                        let len = (tag_byte - TAG_SHORT_TEXT_BASE) as usize;
                        if len > node_end - next_pos {
                            return Err(Error::new(ErrorCode::Truncated, next_pos as u32));
                        }
                        let off = next_pos;
                        next_pos += len;
                        Node::bytes_node(ValueTag::Text, off as u32, len as u32, 0)
                    }
                    TAG_SHORT_BIN_BASE..=0x28 => {
                        let len = (tag_byte - TAG_SHORT_BIN_BASE) as usize;
                        if len > node_end - next_pos {
                            return Err(Error::new(ErrorCode::Truncated, next_pos as u32));
                        }
                        let off = next_pos;
                        next_pos += len;
                        Node::bytes_node(ValueTag::Bin, off as u32, len as u32, 0)
                    }
                    TAG_FIXINT_BASE..=TAG_FIXINT_LAST => {
                        Node::int((tag_byte - TAG_FIXINT_BASE) as i64 - 32)
                    }
                    _ => break,
                };
                pos = next_pos;
                if LIMITED && nodes.len() >= limits.max_nodes {
                    return Err(Error::simple(ErrorCode::LimitExceeded));
                }
                if nodes.len() == nodes.capacity() {
                    grow_decode_table(
                        &mut nodes,
                        pos,
                        node_start,
                        node_len_us,
                        if LIMITED {
                            limits.max_nodes
                        } else {
                            usize::MAX
                        },
                        if LIMITED {
                            keys.capacity()
                                .saturating_mul(core::mem::size_of::<KeyRef>())
                        } else {
                            0
                        },
                        if LIMITED {
                            limits.max_alloc_bytes
                        } else {
                            usize::MAX
                        },
                    )?;
                }
                nodes.push(node);
                processed = true;
                frames[sp - 1].remaining -= 1;
                if frames[sp - 1].remaining == 0 {
                    let node_idx = frames[sp - 1].node_idx;
                    sp -= 1;
                    let sub = nodes.len() as u32 - node_idx;
                    nodes[node_idx as usize].set_subtree_size(sub);
                    break;
                }
            }
            if processed {
                continue;
            }
        }

        let mut parent_is_object = false;
        let mut key_idx_val: u32 = NO_KEY;
        if !first {
            let top_idx = sp - 1;
            parent_is_object = frames[top_idx].is_object;
            if parent_is_object {
                let (key_off, key_len) = if dict_flag {
                    let di = decode_varint(input, &mut pos, node_end)?;
                    if di >= keys.len() as u64 {
                        return Err(Error::new(ErrorCode::InvalidStructure, pos as u32));
                    }
                    key_idx_val = di as u32;
                    if fast_dict {
                        (0usize, 0usize)
                    } else {
                        let kr = keys[di as usize];
                        (kr.off as usize, kr.len as usize)
                    }
                } else {
                    let len_u64 = decode_varint(input, &mut pos, node_end)?;
                    if len_u64 > (node_end - pos) as u64 {
                        return Err(Error::new(ErrorCode::Truncated, pos as u32));
                    }
                    let len = len_u64 as usize;
                    let off = pos;
                    pos += len;
                    if keys.capacity() == 0 {
                        if LIMITED {
                            let want = initial_keys.min(limits.max_keys);
                            let planned = nodes
                                .capacity()
                                .saturating_mul(core::mem::size_of::<Node>())
                                .saturating_add(
                                    want.saturating_mul(core::mem::size_of::<KeyRef>()),
                                );
                            if planned > limits.max_alloc_bytes {
                                return Err(Error::simple(ErrorCode::LimitExceeded));
                            }
                            keys.reserve_exact(want);
                        } else {
                            keys.reserve(initial_keys);
                        }
                    }
                    if LIMITED && keys.len() >= limits.max_keys {
                        return Err(Error::simple(ErrorCode::LimitExceeded));
                    }
                    if keys.len() == keys.capacity() {
                        grow_decode_table(
                            &mut keys,
                            pos,
                            node_start,
                            node_len_us,
                            if LIMITED { limits.max_keys } else { usize::MAX },
                            if LIMITED {
                                nodes
                                    .capacity()
                                    .saturating_mul(core::mem::size_of::<Node>())
                            } else {
                                0
                            },
                            if LIMITED {
                                limits.max_alloc_bytes
                            } else {
                                usize::MAX
                            },
                        )?;
                    }
                    key_idx_val = keys.len() as u32;
                    keys.push(KeyRef::new(off as u32, len as u32));
                    (off, len)
                };
                if frames[top_idx].track_dup {
                    if fast_dict {
                        let bit = 1u64 << key_idx_val;
                        let frame = &mut frames[top_idx];
                        if frame.len_mask & bit != 0 {
                            return Err(Error::new(ErrorCode::DuplicateKey, key_off as u32));
                        }
                        frame.len_mask |= bit;
                    } else {
                        let bit = 1u64 << ((key_len as u32) & 63);
                        if frames[top_idx].len_mask & bit != 0 {
                            let cur = &input[key_off..key_off + key_len];
                            let obj_idx = frames[top_idx].node_idx as usize;
                            let mut c = obj_idx + 1;
                            while c < nodes.len() {
                                let child = nodes[c];
                                if child.key != NO_KEY {
                                    if let Some(&kr) = keys.get(child.key as usize) {
                                        if kr.len as usize == key_len
                                            && &input
                                                [kr.off as usize..kr.off as usize + kr.len as usize]
                                                == cur
                                        {
                                            return Err(Error::new(
                                                ErrorCode::DuplicateKey,
                                                key_off as u32,
                                            ));
                                        }
                                    }
                                }
                                c += child.subtree_size() as usize;
                            }
                        }
                        frames[top_idx].len_mask |= bit;
                    }
                }
            }
            frames[top_idx].remaining -= 1;
        }

        if pos >= node_end {
            return Err(Error::new(ErrorCode::UnexpectedEof, pos as u32));
        }
        let tag_pos = pos;
        let mut node = decode_v2_node(input, &mut pos, node_end)?;
        let mut push_cc: u32 = 0;
        let mut push_obj = false;
        let node_tag = node.tag();
        if node_tag.is_container() {
            if sp >= 128 {
                return Err(Error::new(ErrorCode::DepthLimit, tag_pos as u32));
            }
            let cc = node.child_count();
            if cc > 0 {
                push_cc = cc;
                push_obj = node_tag == ValueTag::Object;
                if push_obj && cc > 8 {
                    has_wide_object = true;
                    if !first {
                        has_nested_wide = true;
                    }
                }
            }
        }

        if first {
            node.key = NO_KEY;
        } else {
            node.key = if parent_is_object {
                key_idx_val
            } else {
                NO_KEY
            };
        }

        if LIMITED && nodes.len() >= limits.max_nodes {
            return Err(Error::simple(ErrorCode::LimitExceeded));
        }
        if nodes.len() == nodes.capacity() {
            grow_decode_table(
                &mut nodes,
                pos,
                node_start,
                node_len_us,
                if LIMITED {
                    limits.max_nodes
                } else {
                    usize::MAX
                },
                if LIMITED {
                    keys.capacity()
                        .saturating_mul(core::mem::size_of::<KeyRef>())
                } else {
                    0
                },
                if LIMITED {
                    limits.max_alloc_bytes
                } else {
                    usize::MAX
                },
            )?;
        }
        let node_idx = nodes.len() as u32;
        nodes.push(node);
        if push_cc > 0 {
            frames[sp].remaining = push_cc;
            frames[sp].is_object = push_obj;
            frames[sp].node_idx = node_idx;
            frames[sp].track_dup = push_obj && (2..=8).contains(&push_cc);
            frames[sp].len_mask = 0;
            sp += 1;
        }
        first = false;
    }

    if pos != node_end {
        return Err(Error::new(ErrorCode::InvalidStructure, pos as u32));
    }
    if nodes.is_empty() {
        return Err(Error::new(ErrorCode::InvalidStructure, node_start as u32));
    }

    // Small objects were checked incrementally while parsing; check wide
    // objects here in O(m log m).
    if has_wide_object {
        let max_scratch = if LIMITED {
            let base = nodes
                .capacity()
                .saturating_mul(core::mem::size_of::<Node>())
                .saturating_add(
                    keys.capacity()
                        .saturating_mul(core::mem::size_of::<KeyRef>()),
                );
            if base > limits.max_alloc_bytes {
                return Err(Error::simple(ErrorCode::LimitExceeded));
            }
            limits.max_alloc_bytes - base
        } else {
            usize::MAX
        };
        let view = View {
            nodes: &nodes,
            keys: &keys,
            primary: input,
            aux: &[],
        };
        if !dict_flag
            && root_object_children > 8
            && !has_nested_wide
            && keys.len() == root_object_children
        {
            validate_decoded_root_key_refs_unique(&keys, input, max_scratch)?;
        } else if root_object_children > 8 && !has_nested_wide {
            validate_decoded_root_wide_object_keys_unique(
                &view,
                root_object_children as u32,
                max_scratch,
            )?;
        } else {
            validate_decoded_wide_object_keys_unique(&view, max_scratch)?;
        }
    }

    Ok((nodes, keys))
}

fn dict_entries_unique(input: &[u8], keys: &[KeyRef]) -> bool {
    let k = keys.len();
    if k <= 32 {
        for i in 0..k {
            let a = keys[i];
            let sa = &input[a.off as usize..(a.off + a.len) as usize];
            for &b in &keys[i + 1..k] {
                if a.len == b.len {
                    let sb = &input[b.off as usize..(b.off + b.len) as usize];
                    if sa == sb {
                        return false;
                    }
                }
            }
        }
        return true;
    }
    let mut scratch: Vec<(u64, &[u8])> = Vec::with_capacity(k);
    for kr in keys {
        let s = &input[kr.off as usize..(kr.off + kr.len) as usize];
        let mut h = 0xcbf29ce484222325u64;
        for &b in s {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        scratch.push((h, s));
    }
    scratch.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    for w in scratch.windows(2) {
        if w[0].1.len() == w[1].1.len() && w[0].1 == w[1].1 {
            return false;
        }
    }
    true
}
