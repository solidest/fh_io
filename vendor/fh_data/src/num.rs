use crate::error::{Error, ErrorCode, Result};
use core::fmt;
use core::fmt::Write as _;

/// Parses an `i64` from decimal text without allocating.
pub fn parse_i64(s: &str) -> Result<i64> {
    parse_i64_bytes(s.as_bytes())
}

/// Parses an `i64` from decimal ASCII bytes without allocating.
pub fn parse_i64_bytes(bytes: &[u8]) -> Result<i64> {
    if bytes.is_empty() {
        return Err(Error::new(ErrorCode::InvalidNumber, 0));
    }
    let mut i = 0usize;
    let neg = match bytes[0] {
        b'-' => {
            i = 1;
            true
        }
        b'+' => {
            i = 1;
            false
        }
        _ => false,
    };
    if i >= bytes.len() {
        return Err(Error::new(ErrorCode::InvalidNumber, i as u32));
    }
    let mut acc: i64 = 0;
    let mut saw_digit = false;
    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii_digit() {
            return Err(Error::new(ErrorCode::InvalidNumber, i as u32));
        }
        saw_digit = true;
        let d = (b - b'0') as i64;
        acc = acc
            .checked_mul(10)
            .and_then(|v| {
                if neg {
                    v.checked_sub(d)
                } else {
                    v.checked_add(d)
                }
            })
            .ok_or(Error::new(ErrorCode::ParseIntOverflow, i as u32))?;
        i += 1;
    }
    if !saw_digit {
        return Err(Error::new(ErrorCode::InvalidNumber, 0));
    }
    Ok(acc)
}

fn looks_non_finite(bytes: &[u8]) -> bool {
    let rest = match bytes.first() {
        Some(b'+') | Some(b'-') => &bytes[1..],
        _ => bytes,
    };
    let mut lower_buf = [0u8; 8];
    if rest.len() > lower_buf.len() {
        return false;
    }
    for (i, &b) in rest.iter().enumerate() {
        lower_buf[i] = b.to_ascii_lowercase();
    }
    let lower = &lower_buf[..rest.len()];
    lower == b"nan" || lower == b"inf" || lower == b"infinity"
}

fn has_nonzero_significand(bytes: &[u8]) -> bool {
    for &b in bytes {
        if b == b'e' || b == b'E' {
            break;
        }
        if (b'1'..=b'9').contains(&b) {
            return true;
        }
    }
    false
}

/// Parses a finite `f64` from decimal text. Non-finite results and
/// underflow-to-zero with a nonzero significand are rejected.
pub fn parse_f64(s: &str) -> Result<f64> {
    parse_f64_bytes(s.as_bytes())
}

/// Parses a finite `f64` from decimal ASCII bytes.
pub fn parse_f64_bytes(bytes: &[u8]) -> Result<f64> {
    let s = core::str::from_utf8(bytes).map_err(|_| Error::simple(ErrorCode::InvalidNumber))?;
    if s.is_empty() || looks_non_finite(bytes) {
        return Err(if s.is_empty() {
            Error::simple(ErrorCode::InvalidNumber)
        } else {
            Error::simple(ErrorCode::NumberOutOfRange)
        });
    }
    let v: f64 = s
        .parse()
        .map_err(|_| Error::simple(ErrorCode::InvalidNumber))?;
    if !v.is_finite() {
        return Err(Error::simple(ErrorCode::NumberOutOfRange));
    }
    if v == 0.0 && has_nonzero_significand(bytes) {
        // Underflowed to zero while the significand was non-zero: precision lost.
        return Err(Error::simple(ErrorCode::NumberOutOfRange));
    }
    Ok(v)
}

/// Writes an integer using decimal notation.
pub fn write_i64<W: fmt::Write>(v: i64, out: &mut W) -> fmt::Result {
    write!(out, "{v}")
}

/// Formats an integer as decimal text.
pub fn format_i64(v: i64) -> String {
    let mut s = String::with_capacity(20);
    let _ = write_i64(v, &mut s);
    s
}

/// Writes a float using shortest round-trip decimal notation. Non-finite
struct StackBuf {
    buf: [u8; 64],
    len: usize,
}

impl fmt::Write for StackBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

/// Writes a float using shortest round-trip decimal notation. The shorter of
/// positional and scientific notation is chosen; non-finite values use the
/// conventional names `NaN`, `inf` and `-inf`.
pub fn write_f64<W: fmt::Write>(v: f64, out: &mut W) -> fmt::Result {
    if v.is_nan() {
        return out.write_str("NaN");
    }
    if v == f64::INFINITY {
        return out.write_str("inf");
    }
    if v == f64::NEG_INFINITY {
        return out.write_str("-inf");
    }
    if v == 0.0 {
        return out.write_str(if v.is_sign_negative() { "-0" } else { "0" });
    }

    // Core's LowerExp emits the shortest round-trip significand and exponent.
    let mut tmp = StackBuf {
        buf: [0u8; 64],
        len: 0,
    };
    write!(tmp, "{v:e}")?;
    let s = core::str::from_utf8(&tmp.buf[..tmp.len]).map_err(|_| fmt::Error)?;
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else {
        (false, s)
    };
    let epos = rest.find('e').ok_or(fmt::Error)?;
    let mantissa = &rest[..epos];
    let exp: i32 = rest[epos + 1..].parse().map_err(|_| fmt::Error)?;

    // Build digit sequence without the decimal point.
    let mut digits = [0u8; 32];
    let mut dlen = 0usize;
    for b in mantissa.bytes() {
        if b != b'.' {
            if dlen >= digits.len() {
                return Err(fmt::Error);
            }
            digits[dlen] = b;
            dlen += 1;
        }
    }
    if dlen == 0 {
        return Err(fmt::Error);
    }
    // Shortest representation should not end in a redundant zero, but trim
    // defensively while preserving the exponent position.
    while dlen > 1 && digits[dlen - 1] == b'0' {
        dlen -= 1;
    }
    let digits = &digits[..dlen];

    // Render scientific form.
    let mut sci = [0u8; 64];
    let mut slen = 0usize;
    if neg {
        sci[slen] = b'-';
        slen += 1;
    }
    sci[slen] = digits[0];
    slen += 1;
    if dlen > 1 {
        sci[slen] = b'.';
        slen += 1;
        sci[slen..slen + dlen - 1].copy_from_slice(&digits[1..]);
        slen += dlen - 1;
    }
    sci[slen] = b'e';
    slen += 1;
    let exp_str = {
        let mut eb = StackBuf {
            buf: [0u8; 64],
            len: 0,
        };
        let _ = write!(eb, "{exp}");
        eb
    };
    let exp_bytes = &exp_str.buf[..exp_str.len];
    if slen + exp_bytes.len() > sci.len() {
        return Err(fmt::Error);
    }
    sci[slen..slen + exp_bytes.len()].copy_from_slice(exp_bytes);
    slen += exp_bytes.len();

    // Render positional form when needed/likely shorter.
    // Positional digit count: if exp >= 0: max(exp+1, dlen) plus optional '.';
    // if exp < 0: 2 + (-exp-1) + dlen.
    let pos_len = if exp >= 0 {
        let int_len = (exp as usize) + 1;
        if int_len >= dlen {
            int_len
        } else {
            int_len + 1 + (dlen - int_len)
        }
    } else {
        let zeros = (-exp - 1) as usize;
        2 + zeros + dlen
    };
    let sci_body_len = slen - if neg { 1 } else { 0 };
    let use_sci = sci_body_len < pos_len;

    if use_sci {
        let txt = core::str::from_utf8(&sci[..slen]).map_err(|_| fmt::Error)?;
        out.write_str(txt)
    } else {
        let mut pos = [0u8; 400];
        let mut plen = 0usize;
        if neg {
            pos[plen] = b'-';
            plen += 1;
        }
        if exp >= 0 {
            let int_len = (exp as usize) + 1;
            if dlen <= int_len {
                pos[plen..plen + dlen].copy_from_slice(digits);
                plen += dlen;
                let zeros = int_len - dlen;
                if plen + zeros > pos.len() {
                    return Err(fmt::Error);
                }
                for b in &mut pos[plen..plen + zeros] {
                    *b = b'0';
                }
                plen += zeros;
            } else {
                pos[plen..plen + int_len].copy_from_slice(&digits[..int_len]);
                plen += int_len;
                pos[plen] = b'.';
                plen += 1;
                pos[plen..plen + (dlen - int_len)].copy_from_slice(&digits[int_len..]);
                plen += dlen - int_len;
            }
        } else {
            pos[plen] = b'0';
            pos[plen + 1] = b'.';
            plen += 2;
            let zeros = (-exp - 1) as usize;
            if plen + zeros + dlen > pos.len() {
                return Err(fmt::Error);
            }
            for b in &mut pos[plen..plen + zeros] {
                *b = b'0';
            }
            plen += zeros;
            pos[plen..plen + dlen].copy_from_slice(digits);
            plen += dlen;
        }
        let txt = core::str::from_utf8(&pos[..plen]).map_err(|_| fmt::Error)?;
        out.write_str(txt)
    }
}

/// Formats a float using shortest round-trip decimal notation.
pub fn format_f64(v: f64) -> String {
    let mut s = String::with_capacity(24);
    let _ = write_f64(v, &mut s);
    s
}
