use crate::error::{Error, ErrorCode, Result};

/// Encodes an unsigned LEB128 varint in shortest form.
#[inline(always)]
pub(crate) fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Decodes a canonical (shortest-form) unsigned LEB128 varint bounded by `end`.
#[inline(always)]
pub(crate) fn decode_varint(input: &[u8], pos: &mut usize, end: usize) -> Result<u64> {
    let p = *pos;
    if p >= end {
        return Err(Error::new(ErrorCode::Truncated, p as u32));
    }
    let first = input[p];
    if first < 0x80 {
        *pos = p + 1;
        return Ok(first as u64);
    }
    let mut result: u64 = (first & 0x7f) as u64;
    let mut shift: u32 = 7;
    *pos = p + 1;
    for i in 1..10 {
        if *pos >= end {
            return Err(Error::new(ErrorCode::Truncated, *pos as u32));
        }
        let b = input[*pos];
        *pos += 1;
        if i == 9 {
            if b != 1 {
                return Err(Error::new(ErrorCode::InvalidVarint, (*pos - 1) as u32));
            }
            result |= 1u64 << 63;
            return Ok(result);
        }
        result |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            if (b & 0x7f) == 0 {
                return Err(Error::new(ErrorCode::InvalidVarint, (*pos - 1) as u32));
            }
            return Ok(result);
        }
        shift += 7;
    }
    Err(Error::new(ErrorCode::InvalidVarint, *pos as u32))
}

#[inline(always)]
pub(crate) fn zigzag_encode(v: i64) -> u64 {
    (v.wrapping_shl(1) ^ (v >> 63)) as u64
}

#[inline(always)]
pub(crate) fn zigzag_decode(u: u64) -> i64 {
    ((u >> 1) as i64) ^ -((u & 1) as i64)
}
