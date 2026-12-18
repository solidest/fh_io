use crate::doc::View;
use crate::node::{NodeId, ValueTag};

/// Resolves a dot/bracket path such as `a.b[2]` without allocating.
pub(crate) fn resolve<'d>(view: &View<'d>, start: NodeId, path: &str) -> Option<NodeId> {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return Some(start);
    }
    let mut cur = start;
    let mut i = 0usize;
    loop {
        // Key segment: literal bytes up to '.' or '['; must be non-empty.
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
            i += 1;
        }
        if i == key_start {
            return None;
        }
        let key = &bytes[key_start..i];
        cur = view.find_key(cur, key)?;

        // Zero or more `[index]` segments.
        while i < bytes.len() && bytes[i] == b'[' {
            i += 1;
            let digits_start = i;
            let mut index: usize = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                index = index
                    .checked_mul(10)?
                    .checked_add((bytes[i] - b'0') as usize)?;
                i += 1;
            }
            if i == digits_start || i >= bytes.len() || bytes[i] != b']' {
                return None;
            }
            i += 1;
            cur = view.get_index(cur, index)?;
        }

        if i == bytes.len() {
            return Some(cur);
        }
        if bytes[i] == b'.' {
            i += 1;
            if i == bytes.len() {
                return None;
            }
        } else {
            return None;
        }
    }
}

/// Resolves an RFC 6901-style JSON pointer without allocating.
pub(crate) fn resolve_pointer<'d>(view: &View<'d>, start: NodeId, pointer: &str) -> Option<NodeId> {
    let bytes = pointer.as_bytes();
    if bytes.is_empty() {
        return Some(start);
    }
    if bytes[0] != b'/' {
        return None;
    }
    let mut cur = start;
    let mut i = 1usize;
    loop {
        let seg_start = i;
        while i < bytes.len() && bytes[i] != b'/' {
            i += 1;
        }
        let seg = &bytes[seg_start..i];
        if seg.contains(&b'~') {
            if !escapes_valid(seg) {
                return None;
            }
            cur = match view.tag(cur) {
                ValueTag::Object => find_key_unescaped(view, cur, seg)?,
                _ => return None,
            };
        } else {
            cur = match view.tag(cur) {
                ValueTag::Array => {
                    let index = parse_pointer_index(seg)?;
                    view.get_index(cur, index)?
                }
                ValueTag::Object => view.find_key(cur, seg)?,
                _ => return None,
            };
        }
        if i == bytes.len() {
            return Some(cur);
        }
        i += 1; // consume '/'
    }
}

fn parse_pointer_index(seg: &[u8]) -> Option<usize> {
    if seg.is_empty() {
        return None;
    }
    if seg.len() > 1 && seg[0] == b'0' {
        return None;
    }
    let mut value: usize = 0;
    for &b in seg {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((b - b'0') as usize)?;
    }
    Some(value)
}

fn escapes_valid(seg: &[u8]) -> bool {
    let mut i = 0;
    while i < seg.len() {
        if seg[i] == b'~' {
            if i + 1 >= seg.len() {
                return false;
            }
            match seg[i + 1] {
                b'0' | b'1' => i += 2,
                b'8'..=b'9' | b'a'..=b'f' | b'A'..=b'F' => {
                    if i + 2 >= seg.len() || hex_digit(seg[i + 2]).is_none() {
                        return false;
                    }
                    i += 3;
                }
                _ => return false,
            }
        } else {
            i += 1;
        }
    }
    true
}

fn key_matches_unescaped(key: &[u8], seg: &[u8]) -> bool {
    let mut ki = 0usize;
    let mut si = 0usize;
    while si < seg.len() {
        let expected = if seg[si] == b'~' {
            if si + 1 >= seg.len() {
                return false;
            }
            let ch = match seg[si + 1] {
                b'0' => {
                    si += 2;
                    b'~'
                }
                b'1' => {
                    si += 2;
                    b'/'
                }
                h @ (b'8'..=b'9' | b'a'..=b'f' | b'A'..=b'F') => {
                    let Some(l) = seg.get(si + 2).copied() else {
                        return false;
                    };
                    let (Some(hi), Some(lo)) = (hex_digit(h), hex_digit(l)) else {
                        return false;
                    };
                    si += 3;
                    (hi << 4) | lo
                }
                _ => return false,
            };
            ch
        } else {
            let ch = seg[si];
            si += 1;
            ch
        };
        if ki >= key.len() || key[ki] != expected {
            return false;
        }
        ki += 1;
    }
    ki == key.len()
}

#[inline]
fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn find_key_unescaped(view: &View<'_>, object_id: NodeId, seg: &[u8]) -> Option<NodeId> {
    let object = *view.get_node(object_id)?;
    if object.tag() != ValueTag::Object {
        return None;
    }
    let nodes = view.nodes;
    let mut c = object_id.checked_add(1)?;
    let mut remaining = object.child_count();
    while remaining > 0 {
        let node = *nodes.get(c as usize)?;
        if let Some(k) = view.node_key_bytes(node) {
            if key_matches_unescaped(k, seg) {
                return Some(c);
            }
        }
        c = c.checked_add(node.subtree_size())?;
        remaining -= 1;
    }
    None
}
