//! Internal helpers for lossless RFC 6901 JSON Pointer encoding of raw key
//! bytes. Valid UTF-8 keys use standard `~0`/`~1` escaping; invalid UTF-8
//! bytes (always >= 0x80) are encoded as `~xx` (lowercase hex), which cannot
//! collide with standard pointers because literal `~` is always `~0`.

#[derive(Clone)]
pub(crate) enum OwnedSeg {
    Key(Vec<u8>),
    Index(u32),
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Returns the byte length of a valid UTF-8 scalar starting at `bytes[i]`,
/// or `None` when the byte sequence is invalid/truncated.
pub(crate) fn valid_utf8_char_len(bytes: &[u8], i: usize) -> Option<usize> {
    let b0 = *bytes.get(i)?;
    if b0 < 0x80 {
        return Some(1);
    }
    let (len, min, max) = if (0xC2..=0xDF).contains(&b0) {
        (2usize, 0x80u32, 0x7FFu32)
    } else if (0xE0..=0xEF).contains(&b0) {
        (3usize, 0x800u32, 0xFFFFu32)
    } else if (0xF0..=0xF4).contains(&b0) {
        (4usize, 0x10000u32, 0x10FFFFu32)
    } else {
        return None;
    };
    let bytes = bytes.get(i..i + len)?;
    let mut cp: u32 = match len {
        2 => (b0 & 0x1F) as u32,
        3 => (b0 & 0x0F) as u32,
        _ => (b0 & 0x07) as u32,
    };
    for &b in &bytes[1..] {
        if b & 0xC0 != 0x80 {
            return None;
        }
        cp = (cp << 6) | (b & 0x3F) as u32;
    }
    if cp < min || cp > max || (0xD800..=0xDFFF).contains(&cp) {
        return None;
    }
    Some(len)
}

/// Appends the lossless pointer escaping of raw key bytes to `emit`.
pub(crate) fn visit_escaped_key(key: &[u8], mut emit: impl FnMut(u8)) {
    let mut i = 0usize;
    while i < key.len() {
        let b = key[i];
        if b == b'~' {
            emit(b'~');
            emit(b'0');
            i += 1;
        } else if b == b'/' {
            emit(b'~');
            emit(b'1');
            i += 1;
        } else if let Some(n) = valid_utf8_char_len(key, i) {
            for &raw in &key[i..i + n] {
                emit(raw);
            }
            i += n;
        } else {
            emit(b'~');
            emit(HEX[(b >> 4) as usize]);
            emit(HEX[(b & 0x0F) as usize]);
            i += 1;
        }
    }
}

/// Length in bytes of the lossless pointer escaping of a raw key.
pub(crate) fn escaped_key_len(key: &[u8]) -> usize {
    let mut len = 0usize;
    let mut i = 0usize;
    while i < key.len() {
        let b = key[i];
        if b == b'~' || b == b'/' {
            len += 2;
            i += 1;
        } else if let Some(n) = valid_utf8_char_len(key, i) {
            len += n;
            i += n;
        } else {
            len += 3;
            i += 1;
        }
    }
    len
}

/// Decodes a hex digit (lowercase or uppercase).
pub(crate) fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn write_owned_pointer(segs: &[OwnedSeg], out: &mut Vec<u8>) {
    for seg in segs {
        out.push(b'/');
        match seg {
            OwnedSeg::Key(key) => visit_escaped_key(key, |b| out.push(b)),
            OwnedSeg::Index(i) => {
                let mut buf = [0u8; 10];
                let mut n = 0usize;
                let mut v = *i;
                if v == 0 {
                    buf[0] = b'0';
                    n = 1;
                } else {
                    let mut tmp = [0u8; 10];
                    let mut k = 0usize;
                    while v > 0 {
                        tmp[k] = b'0' + (v % 10) as u8;
                        v /= 10;
                        k += 1;
                    }
                    while k > 0 {
                        k -= 1;
                        buf[n] = tmp[k];
                        n += 1;
                    }
                }
                out.extend_from_slice(&buf[..n]);
            }
        }
    }
}

pub(crate) fn owned_pointer(segs: &[OwnedSeg]) -> String {
    let mut bytes = Vec::new();
    write_owned_pointer(segs, &mut bytes);
    String::from_utf8(bytes).unwrap_or_default()
}
