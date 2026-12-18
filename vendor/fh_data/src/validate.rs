use crate::doc::View;
use crate::error::{Error, ErrorCode, Result};
use crate::node::{
    KeyRef, Node, ValueTag, DATA_AUX, KEY_AUX, NO_KEY, RESERVED_FLAGS, TEXT_VALIDATED,
};

#[derive(Clone, Copy)]
struct Frame {
    end: usize,
    remaining: u32,
    is_object: bool,
}

const EMPTY_FRAME: Frame = Frame {
    end: 0,
    remaining: 0,
    is_object: false,
};

pub(crate) fn validate_view(view: &View<'_>, strict: bool) -> Result<()> {
    let nodes = view.nodes;
    let len = nodes.len();
    if len == 0 {
        return Err(Error::new(ErrorCode::InvalidStructure, 0));
    }
    if len > u32::MAX as usize {
        return Err(Error::new(ErrorCode::LimitExceeded, 0));
    }

    let mut stack = [EMPTY_FRAME; 128];
    let mut sp = 0usize;
    let mut root_end = 0usize;

    for (i, &node) in nodes.iter().enumerate() {
        // Pop frames whose subtree ends here.
        while sp > 0 && stack[sp - 1].end == i {
            if stack[sp - 1].remaining != 0 {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            sp -= 1;
        }
        if sp > 0 && i > stack[sp - 1].end {
            return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
        }

        let is_root = i == 0;
        let mut parent_is_object = false;
        if is_root {
            if sp != 0 {
                return Err(Error::new(ErrorCode::InvalidStructure, 0));
            }
        } else {
            if sp == 0 {
                // More than one root / trailing orphan nodes.
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            let parent = &mut stack[sp - 1];
            if parent.remaining == 0 || i >= parent.end {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            parent.remaining -= 1;
            parent_is_object = parent.is_object;
        }

        let tag = validate_node_fields(view, &node, i as u32)?;

        // Key presence rules.
        if is_root {
            if node.key != NO_KEY {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
        } else if parent_is_object {
            if node.key == NO_KEY {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
        } else if node.key != NO_KEY {
            return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
        }

        // Key index and bytes bounds.
        if node.key != NO_KEY {
            if (node.key as usize) >= view.keys.len() {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            if view.node_key_bytes(node).is_none() {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
        }

        if tag.is_container() {
            if sp >= 128 {
                return Err(Error::new(ErrorCode::DepthLimit, i as u32));
            }
            let sub = node.subtree_size() as usize;
            if sub == 0 {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            let end = i
                .checked_add(sub)
                .ok_or(Error::new(ErrorCode::InvalidStructure, i as u32))?;
            if end > len {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            if sp > 0 && end > stack[sp - 1].end {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            }
            if is_root {
                if end != len {
                    return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
                }
                root_end = end;
            }
            let cc = node.child_count();
            if cc == 0 {
                if sub != 1 {
                    return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
                }
            } else {
                if (cc as usize) + 1 > sub {
                    return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
                }
                stack[sp] = Frame {
                    end,
                    remaining: cc,
                    is_object: tag == ValueTag::Object,
                };
                sp += 1;
            }
        } else if is_root {
            if len != 1 {
                return Err(Error::new(ErrorCode::InvalidStructure, 1));
            }
            root_end = 1;
        }
    }

    while sp > 0 {
        let f = stack[sp - 1];
        if f.end != len || f.remaining != 0 {
            return Err(Error::new(ErrorCode::InvalidStructure, len as u32));
        }
        sp -= 1;
    }
    if root_end != len {
        return Err(Error::new(ErrorCode::InvalidStructure, 0));
    }

    if strict {
        validate_text_utf8(view)?;
        validate_object_keys_unique(view)?;
    }
    Ok(())
}

fn validate_node_fields(view: &View<'_>, node: &Node, pos: u32) -> Result<ValueTag> {
    let tag = ValueTag::from_u8(node.tag).ok_or(Error::new(ErrorCode::InvalidTag, pos))?;
    if node.flags & RESERVED_FLAGS != 0 || node._pad != 0 {
        return Err(Error::new(ErrorCode::InvalidStructure, pos));
    }
    if tag != ValueTag::Text && node.flags & TEXT_VALIDATED != 0 {
        return Err(Error::new(ErrorCode::InvalidStructure, pos));
    }
    if node.flags & DATA_AUX != 0 && !matches!(tag, ValueTag::Text | ValueTag::Bin) {
        return Err(Error::new(ErrorCode::InvalidStructure, pos));
    }
    if node.flags & KEY_AUX != 0 && node.key == NO_KEY {
        return Err(Error::new(ErrorCode::InvalidStructure, pos));
    }
    match tag {
        ValueTag::Null => {
            if node.data != 0 {
                return Err(Error::new(ErrorCode::InvalidStructure, pos));
            }
        }
        ValueTag::Bool => {
            if node.data > 1 {
                return Err(Error::new(ErrorCode::InvalidStructure, pos));
            }
        }
        ValueTag::Int | ValueTag::Dec => {}
        ValueTag::Text | ValueTag::Bin => {
            if view.node_data_bytes(*node).is_none() {
                return Err(Error::new(ErrorCode::InvalidStructure, pos));
            }
        }
        ValueTag::Array | ValueTag::Object => {}
    }
    Ok(tag)
}

fn validate_text_utf8(view: &View<'_>) -> Result<()> {
    for (i, &node) in view.nodes.iter().enumerate() {
        if node.tag() == ValueTag::Text {
            let bytes = view
                .node_data_bytes(node)
                .ok_or(Error::new(ErrorCode::InvalidStructure, i as u32))?;
            if core::str::from_utf8(bytes).is_err() {
                return Err(Error::new(ErrorCode::InvalidUtf8, i as u32));
            }
        }
    }
    Ok(())
}

#[inline]
pub(crate) fn fnv_key(bytes: &[u8]) -> u64 {
    // Fast deterministic 64-bit key hash (not part of any serialized format).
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

/// Reusable open-addressing set for wide-object key uniqueness validation.
/// Stores a 32-bit hash and the member node id; exact bytes are compared on
/// hash hits so collisions never weaken correctness.
struct KeySet {
    slots: Vec<u64>,
    mask: usize,
}

impl KeySet {
    fn new() -> KeySet {
        KeySet {
            slots: Vec::new(),
            mask: 0,
        }
    }

    fn reset(&mut self, members: u32) {
        let cap = (members as usize)
            .saturating_mul(3)
            .saturating_div(2)
            .next_power_of_two()
            .max(8);
        if self.slots.len() < cap {
            let old_len = self.slots.len();
            self.slots.resize(cap, u64::MAX);
            // New slots are initialized by resize; clear previously reused
            // slots so entries from a prior object can never leak into a
            // larger table's probe sequence.
            self.slots[..old_len].fill(u64::MAX);
        } else {
            self.slots[..cap].fill(u64::MAX);
        }
        self.mask = cap - 1;
    }

    #[inline]
    fn insert_or_duplicate(
        &mut self,
        view: &View<'_>,
        node_id: u32,
        key: &[u8],
        hash32: u32,
    ) -> bool {
        let mut pos = (hash32 as usize) & self.mask;
        loop {
            let slot = self.slots[pos];
            let existing_id = slot as u32;
            if existing_id == u32::MAX {
                self.slots[pos] = ((hash32 as u64) << 32) | node_id as u64;
                return false;
            }
            if ((slot >> 32) as u32) == hash32 {
                if let Some(existing) = view.nodes.get(existing_id as usize) {
                    if let Some(ek) = view.node_key_bytes(*existing) {
                        if ek.len() == key.len() && ek == key {
                            return true;
                        }
                    }
                }
            }
            pos = (pos + 1) & self.mask;
        }
    }
}

fn validate_objects_unique(view: &View<'_>, min_members: u32) -> Result<()> {
    let nodes = view.nodes;
    let mut keyset = KeySet::new();
    for (i, &node) in nodes.iter().enumerate() {
        if node.tag() != ValueTag::Object {
            continue;
        }
        let m = node.child_count();
        if m < min_members || m <= 1 {
            continue;
        }
        if m <= 32 {
            let mut keys: [&[u8]; 32] = [&[]; 32];
            let mut c = i + 1;
            for slot in keys.iter_mut().take(m as usize) {
                let nc = *nodes
                    .get(c)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c as u32))?;
                *slot = view.node_key_bytes(nc).unwrap_or(&[]);
                c += nc.subtree_size() as usize;
            }
            let m = m as usize;
            for (a, &ka) in keys.iter().enumerate().take(m) {
                for &kb in &keys[a + 1..m] {
                    if ka.len() == kb.len() && ka == kb {
                        return Err(Error::new(ErrorCode::DuplicateKey, i as u32));
                    }
                }
            }
        } else {
            keyset.reset(m);
            let mut c = i + 1;
            for _ in 0..m {
                let nc = *nodes
                    .get(c)
                    .ok_or(Error::new(ErrorCode::InvalidStructure, c as u32))?;
                let key = view.node_key_bytes(nc).unwrap_or(&[]);
                let hash32 = fnv_key(key) as u32;
                if keyset.insert_or_duplicate(view, c as u32, key, hash32) {
                    return Err(Error::new(ErrorCode::DuplicateKey, i as u32));
                }
                c += nc.subtree_size() as usize;
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_object_keys_unique(view: &View<'_>) -> Result<()> {
    validate_objects_unique(view, 2)
}

/// Fast deterministic 32-bit key hash for validation. Collisions are always
/// resolved by exact byte comparison, so this only affects probe counts.
#[inline(always)]
fn fast_key_hash32(bytes: &[u8]) -> u32 {
    let len = bytes.len();
    let mut h = 0x9e3779b97f4a7c15u64 ^ (len as u64);
    const C1: u64 = 0xbf58476d1ce4e5b9;
    const C2: u64 = 0x94d049bb133111eb;
    let pack_tail = |slice: &[u8]| -> u64 {
        let mut v = 0u64;
        for (i, &b) in slice.iter().enumerate() {
            v |= (b as u64) << (i * 8);
        }
        v
    };
    if len >= 8 {
        let first = u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        h = (h ^ first).wrapping_mul(C1);
        let mut i = 8usize;
        while i + 8 <= len {
            let v = u64::from_le_bytes([
                bytes[i],
                bytes[i + 1],
                bytes[i + 2],
                bytes[i + 3],
                bytes[i + 4],
                bytes[i + 5],
                bytes[i + 6],
                bytes[i + 7],
            ]);
            h = (h ^ v).rotate_left(27).wrapping_mul(C2);
            i += 8;
        }
        if i < len {
            let tail = pack_tail(&bytes[i..]);
            h = (h ^ tail.wrapping_mul(C1)).rotate_left(23).wrapping_mul(C2);
        }
    } else if len >= 4 {
        let first = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as u64;
        let last = u32::from_le_bytes([
            bytes[len - 4],
            bytes[len - 3],
            bytes[len - 2],
            bytes[len - 1],
        ]) as u64;
        h ^= first | (last << 32);
        h = h.wrapping_mul(C1);
    } else if len > 0 {
        let packed = match len {
            1 => bytes[0] as u64,
            2 => u16::from_le_bytes([bytes[0], bytes[1]]) as u64,
            _ => (bytes[0] as u64) | ((bytes[1] as u64) << 8) | ((bytes[2] as u64) << 16),
        };
        h = (h ^ packed).wrapping_mul(C1);
    }
    h ^= h >> 32;
    h = h.wrapping_mul(C2);
    (h ^ (h >> 32)) as u32
}

/// Decoder fast path for wide object key uniqueness. Decoded keys always live
/// in `view.primary` (inline or dictionary segment), so keys are read directly
/// from the key table while stepping the node table with raw tags.
pub(crate) fn validate_decoded_wide_object_keys_unique(
    view: &View<'_>,
    max_scratch_bytes: usize,
) -> Result<()> {
    let nodes = view.nodes;
    let mut slots: Vec<u64> = Vec::new();
    for (i, &node) in nodes.iter().enumerate() {
        if node.tag != ValueTag::Object as u8 {
            continue;
        }
        let m = node.data as u32;
        if m < 9 {
            continue;
        }
        validate_decoded_wide_object_at(view, i, m, &mut slots, max_scratch_bytes)?;
    }
    Ok(())
}

/// Root-object-only shortcut for documents whose entire key table belongs to
/// the root wide inline object (`keys.len() == root_child_count`): validates
/// the key table directly with no node traversal or key-index indirection.
pub(crate) fn validate_decoded_root_key_refs_unique(
    keys: &[KeyRef],
    primary: &[u8],
    max_scratch_bytes: usize,
) -> Result<()> {
    let m = keys.len();
    if m <= 8 {
        return Ok(());
    }
    let mut slots: Vec<u64> = Vec::new();
    if m <= 32 {
        let mut key_slices = [&[][..]; 32];
        for (slot, kr) in key_slices.iter_mut().zip(keys.iter()) {
            let off = kr.off as usize;
            let len = kr.len as usize;
            let Some(end) = off.checked_add(len) else {
                return Err(Error::new(ErrorCode::InvalidStructure, 0));
            };
            let Some(k) = primary.get(off..end) else {
                return Err(Error::new(ErrorCode::InvalidStructure, 0));
            };
            *slot = k;
        }
        for a in 0..m {
            let ka = key_slices[a];
            for &kb in &key_slices[a + 1..m] {
                if ka.len() == kb.len() && ka == kb {
                    return Err(Error::new(ErrorCode::DuplicateKey, 0));
                }
            }
        }
        return Ok(());
    }
    let cap = m.saturating_add(m / 2).max(8);
    if cap.saturating_mul(8) > max_scratch_bytes {
        return Err(Error::simple(ErrorCode::LimitExceeded));
    }
    slots.resize(cap, 0u64);
    let table = &mut slots[..cap];
    for (key_idx, kr) in keys.iter().enumerate() {
        let off = kr.off as usize;
        let len = kr.len as usize;
        let Some(end) = off.checked_add(len) else {
            return Err(Error::new(ErrorCode::InvalidStructure, 0));
        };
        let Some(key) = primary.get(off..end) else {
            return Err(Error::new(ErrorCode::InvalidStructure, 0));
        };
        let hash = fast_key_hash32(key);
        let mut probe = ((hash as u64 * cap as u64) >> 32) as usize;
        loop {
            let slot = table[probe];
            if slot == 0 {
                table[probe] = ((hash as u64) << 32) | (key_idx as u64 + 1);
                break;
            }
            if ((slot >> 32) as u32) == hash {
                let existing = slot as u32 - 1;
                let ekr = keys[existing as usize];
                let eoff = ekr.off as usize;
                let elen = ekr.len as usize;
                let Some(eend) = eoff.checked_add(elen) else {
                    return Err(Error::new(ErrorCode::InvalidStructure, 0));
                };
                let Some(ek) = primary.get(eoff..eend) else {
                    return Err(Error::new(ErrorCode::InvalidStructure, 0));
                };
                if ek.len() == key.len() && ek == key {
                    return Err(Error::new(ErrorCode::DuplicateKey, 0));
                }
            }
            probe += 1;
            if probe == cap {
                probe = 0;
            }
        }
    }
    Ok(())
}

/// Root-object-only variant used when the decoder knows no nested wide
/// objects exist, avoiding a full node-table scan.
pub(crate) fn validate_decoded_root_wide_object_keys_unique(
    view: &View<'_>,
    m: u32,
    max_scratch_bytes: usize,
) -> Result<()> {
    let mut slots: Vec<u64> = Vec::new();
    validate_decoded_wide_object_at(view, 0, m, &mut slots, max_scratch_bytes)
}

#[inline]
fn validate_decoded_wide_object_at(
    view: &View<'_>,
    i: usize,
    m: u32,
    slots: &mut Vec<u64>,
    max_scratch_bytes: usize,
) -> Result<()> {
    let nodes = view.nodes;
    let keys = view.keys;
    let primary = view.primary;
    if m <= 32 {
        let mut indices = [0u32; 32];
        let mut c = i + 1;
        for slot in indices.iter_mut().take(m as usize) {
            let Some(&nc) = nodes.get(c) else {
                return Err(Error::new(ErrorCode::InvalidStructure, c as u32));
            };
            *slot = nc.key;
            let step = if nc.tag >= ValueTag::Array as u8 {
                (nc.data >> 32) as usize
            } else {
                1
            };
            c = c.saturating_add(step);
        }
        for a in 0..m as usize {
            let Some(ka) = key_bytes_decoded(keys, primary, indices[a]) else {
                return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
            };
            for &bi in &indices[a + 1..m as usize] {
                let Some(kb) = key_bytes_decoded(keys, primary, bi) else {
                    return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
                };
                if ka.len() == kb.len() && ka == kb {
                    return Err(Error::new(ErrorCode::DuplicateKey, i as u32));
                }
            }
        }
        return Ok(());
    }
    let m_usize = m as usize;
    let cap = m_usize.saturating_add(m_usize / 2).max(8);
    if slots.len() < cap {
        if cap.saturating_mul(8) > max_scratch_bytes {
            return Err(Error::simple(ErrorCode::LimitExceeded));
        }
        let old_len = slots.len();
        slots.resize(cap, 0u64);
        slots[..old_len].fill(0);
    } else {
        slots[..cap].fill(0);
    }
    let table = &mut slots[..cap];
    let mut c = i + 1;
    for _ in 0..m {
        let Some(&nc) = nodes.get(c) else {
            return Err(Error::new(ErrorCode::InvalidStructure, c as u32));
        };
        let kidx = nc.key;
        let Some(key) = key_bytes_decoded(keys, primary, kidx) else {
            return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
        };
        let hash = fast_key_hash32(key);
        let mut probe = ((hash as u64 * cap as u64) >> 32) as usize;
        loop {
            let slot = table[probe];
            if slot == 0 {
                table[probe] = ((hash as u64) << 32) | (kidx as u64 + 1);
                break;
            }
            if ((slot >> 32) as u32) == hash {
                let existing = slot as u32 - 1;
                let Some(ek) = key_bytes_decoded(keys, primary, existing) else {
                    return Err(Error::new(ErrorCode::InvalidStructure, i as u32));
                };
                if ek.len() == key.len() && ek == key {
                    return Err(Error::new(ErrorCode::DuplicateKey, i as u32));
                }
            }
            probe += 1;
            if probe == cap {
                probe = 0;
            }
        }
        let step = if nc.tag >= ValueTag::Array as u8 {
            (nc.data >> 32) as usize
        } else {
            1
        };
        c = c.saturating_add(step);
    }
    Ok(())
}

#[inline]
fn key_bytes_decoded<'a>(keys: &[KeyRef], primary: &'a [u8], key_idx: u32) -> Option<&'a [u8]> {
    let kr = *keys.get(key_idx as usize)?;
    let off = kr.off as usize;
    let len = kr.len as usize;
    primary.get(off..off.checked_add(len)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::View;
    use crate::node::TEXT_VALIDATED;

    #[test]
    fn text_validated_flag_only_allowed_on_text() {
        let nodes = [Node::bytes_node(ValueTag::Bin, 0, 0, TEXT_VALIDATED)];
        let view = View {
            nodes: &nodes,
            keys: &[],
            primary: &[],
            aux: &[],
        };
        assert_eq!(
            validate_view(&view, false).unwrap_err().code(),
            ErrorCode::InvalidStructure
        );
        assert_eq!(
            validate_view(&view, true).unwrap_err().code(),
            ErrorCode::InvalidStructure
        );

        let ok_nodes = [Node::bytes_node(ValueTag::Text, 0, 0, TEXT_VALIDATED)];
        let ok = View {
            nodes: &ok_nodes,
            keys: &[],
            primary: &[],
            aux: &[],
        };
        validate_view(&ok, true).unwrap();
    }

    #[test]
    fn fast_hash_covers_gap_bytes() {
        // Length 8k+r (r=1..7) must not ignore the bytes between the last
        // full 8-byte chunk and the end. These two keys differ only in bytes
        // 16..18 of a 26-byte key.
        let a = b"aaaaaaaaaaaaaaaa\x00\x00zzzzzzzz";
        let b = b"aaaaaaaaaaaaaaaa\xff\xffzzzzzzzz";
        assert_eq!(a.len(), 26);
        assert_eq!(b.len(), 26);
        assert_ne!(fast_key_hash32(a), fast_key_hash32(b));
    }
}
