use super::{check_input_len, check_output_len, io_write_error, primary_len, validate_unique};
use crate::builder::DocBuilder;
use crate::doc::{Doc, NodeView, Store};
use crate::error::{Error, ErrorCode, Result};
use crate::fhbin::DecodeLimits;
use crate::node::ValueTag;

impl<'a> Doc<'a> {
    /// Decodes a standard MessagePack value, borrowing str/bin payloads and
    /// map keys directly from `buf`.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_msgpack(&[0x81, 0xa1, b'a', 0x07]).unwrap();
    /// assert_eq!(doc.get_path("a").unwrap().as_i64(), Some(7));
    /// ```
    pub fn from_msgpack(buf: &'a [u8]) -> Result<Doc<'a>> {
        parse_msgpack_with_span(buf, DecodeLimits::unlimited())
    }

    /// Decodes a MessagePack value with explicit node/key/allocation limits.
    ///
    /// ```
    /// use fh_data::{DecodeLimits, Doc, ErrorCode};
    ///
    /// let limits = DecodeLimits { max_nodes: 2, max_keys: 8, max_alloc_bytes: 4096 };
    /// assert_eq!(
    ///     Doc::from_msgpack_with_limits(&[0x93, 1, 2, 3], limits)
    ///         .unwrap_err()
    ///         .code(),
    ///     ErrorCode::LimitExceeded
    /// );
    /// ```
    pub fn from_msgpack_with_limits(buf: &'a [u8], limits: DecodeLimits) -> Result<Doc<'a>> {
        parse_msgpack_with_span(buf, limits)
    }

    /// Decodes an owned MessagePack buffer, moving the `Vec` into the
    /// document without copying the input buffer.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let buf = vec![0x81, 0xa1, b'a', 0x07];
    /// let doc = Doc::from_msgpack_owned(buf).unwrap();
    /// assert_eq!(doc.get_path("a").unwrap().as_i64(), Some(7));
    /// ```
    pub fn from_msgpack_owned(buf: Vec<u8>) -> Result<Doc<'static>> {
        Self::from_msgpack_owned_with_limits(buf, DecodeLimits::unlimited())
    }

    /// Decodes an owned MessagePack buffer with explicit node/key/allocation limits.
    pub fn from_msgpack_owned_with_limits(
        buf: Vec<u8>,
        limits: DecodeLimits,
    ) -> Result<Doc<'static>> {
        let _span = crate::trace::span_from_msgpack();
        let len = buf.len();
        let parsed = parse_msgpack_doc(buf.as_slice(), limits);
        let res = match parsed {
            Ok(parsed) => {
                let Doc { store } = parsed;
                let Store {
                    nodes, keys, aux, ..
                } = store;
                Ok(Doc {
                    store: Store {
                        nodes,
                        keys,
                        owned: buf,
                        borrowed: &[],
                        aux,
                    },
                })
            }
            Err(e) => Err(e),
        };
        crate::trace::record_result("from_msgpack", "msgpack", Some(len), &res);
        res
    }

    /// Encodes the document into a newly allocated deterministic MessagePack
    /// buffer, preserving object member order.
    ///
    /// ```
    /// use fh_data::{DocBuilder, Doc};
    ///
    /// let mut b = DocBuilder::new();
    /// b.int(1).unwrap();
    /// let doc = b.finish().unwrap();
    /// assert_eq!(doc.to_msgpack_vec().unwrap(), [0x01]);
    /// ```
    pub fn to_msgpack_vec(&self) -> Result<Vec<u8>> {
        let _span = crate::trace::span_to_msgpack();
        let res = to_msgpack_vec_inner(self);
        crate::trace::record_result("to_msgpack", "msgpack", None, &res);
        res
    }

    /// Writes deterministic MessagePack to an `io::Write` sink.
    ///
    /// The document is validated before any output is written. I/O failures
    /// map to `ErrorCode::InvalidOperation`.
    ///
    /// ```
    /// use fh_data::DocBuilder;
    ///
    /// let mut b = DocBuilder::new();
    /// b.int(1).unwrap();
    /// let doc = b.finish().unwrap();
    /// let mut out = Vec::new();
    /// doc.write_msgpack(&mut out).unwrap();
    /// assert_eq!(out, [0x01]);
    /// ```
    pub fn write_msgpack(&self, out: &mut impl std::io::Write) -> Result<()> {
        let _span = crate::trace::span_to_msgpack();
        let res = write_msgpack_inner(self, out);
        crate::trace::record_result("to_msgpack", "msgpack", None, &res);
        res
    }
}

fn parse_msgpack_with_span(buf: &[u8], limits: DecodeLimits) -> Result<Doc<'_>> {
    let _span = crate::trace::span_from_msgpack();
    let res = parse_msgpack_doc(buf, limits);
    crate::trace::record_result("from_msgpack", "msgpack", Some(buf.len()), &res);
    res
}

fn to_msgpack_vec_inner(doc: &Doc<'_>) -> Result<Vec<u8>> {
    validate_msgpack_doc(doc)?;
    let cap = primary_len(doc)
        .saturating_add(doc.store.nodes.len().saturating_mul(4))
        .saturating_add(32);
    let mut out = VecOut {
        buf: Vec::with_capacity(cap),
    };
    write_mp_node(doc.root(), &mut out)?;
    check_output_len(out.buf.len())?;
    Ok(out.buf)
}

fn write_msgpack_inner(doc: &Doc<'_>, out: &mut impl std::io::Write) -> Result<()> {
    validate_msgpack_doc(doc)?;
    let mut sink = IoSink { out, written: 0 };
    write_mp_node(doc.root(), &mut sink)
}

fn parse_msgpack_doc(buf: &[u8], limits: DecodeLimits) -> Result<Doc<'_>> {
    check_input_len(buf.len())?;
    let mut p = Parser {
        buf,
        pos: 0,
        limits,
        limited: !limits.is_unlimited(),
        builder: DocBuilder::with_source(buf),
    };
    p.parse_value(0)?;
    p.check_limits()?;
    if p.pos != p.buf.len() {
        return Err(Error::new(ErrorCode::InvalidStructure, p.pos as u32));
    }
    let doc = p.builder.finish()?;
    validate_unique(&doc)?;
    Ok(doc)
}

struct Parser<'a> {
    buf: &'a [u8],
    pos: usize,
    limits: DecodeLimits,
    limited: bool,
    builder: DocBuilder<'a>,
}

impl<'a> Parser<'a> {
    #[inline]
    fn err(&self, code: ErrorCode) -> Error {
        Error::new(code, self.pos as u32)
    }

    #[inline]
    fn check_limits(&self) -> Result<()> {
        if !self.limited {
            return Ok(());
        }
        let nodes = self.builder.nodes.len();
        let keys = self.builder.keys.len();
        if nodes > self.limits.max_nodes || keys > self.limits.max_keys {
            return Err(Error::new(ErrorCode::LimitExceeded, self.pos as u32));
        }
        let logical = nodes
            .saturating_mul(core::mem::size_of::<crate::node::Node>())
            .saturating_add(keys.saturating_mul(8))
            .saturating_add(self.builder.aux.len());
        if logical > self.limits.max_alloc_bytes {
            return Err(Error::new(ErrorCode::LimitExceeded, self.pos as u32));
        }
        Ok(())
    }

    #[inline]
    fn read_u8(&mut self) -> Result<u8> {
        match self.buf.get(self.pos) {
            Some(&b) => {
                self.pos += 1;
                Ok(b)
            }
            None => Err(self.err(ErrorCode::Truncated)),
        }
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = match self.pos.checked_add(len) {
            Some(e) => e,
            None => return Err(self.err(ErrorCode::LengthOverflow)),
        };
        if end > self.buf.len() {
            return Err(self.err(ErrorCode::Truncated));
        }
        let buf = self.buf;
        let slice = &buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u16(&mut self) -> Result<u16> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn parse_value(&mut self, depth: usize) -> Result<()> {
        self.check_limits()?;
        let tag_pos = self.pos;
        let tag = self.read_u8()?;
        match tag {
            0x00..=0x7f => self.builder.int(tag as i64),
            0x80..=0x8f => self.parse_map((tag & 0x0f) as usize, depth, tag_pos),
            0x90..=0x9f => self.parse_array((tag & 0x0f) as usize, depth, tag_pos),
            0xa0..=0xbf => self.parse_str((tag & 0x1f) as usize),
            0xc0 => self.builder.null(),
            0xc1 => Err(Error::new(ErrorCode::InvalidTag, tag_pos as u32)),
            0xc2 => self.builder.bool(false),
            0xc3 => self.builder.bool(true),
            0xc4 => {
                let n = self.read_u8()? as usize;
                self.parse_bin(n)
            }
            0xc5 => {
                let n = self.read_u16()? as usize;
                self.parse_bin(n)
            }
            0xc6 => {
                let n = self.read_u32()?;
                self.parse_bin_len(n)
            }
            0xc7 | 0xc8 | 0xc9 | 0xd4..=0xd8 => {
                Err(Error::new(ErrorCode::UnsupportedType, tag_pos as u32))
            }
            0xca => {
                let bits = self.read_u32()?;
                let v = f32::from_bits(bits) as f64;
                self.builder.dec(v)
            }
            0xcb => {
                let bits = self.read_u64()?;
                self.builder.dec(f64::from_bits(bits))
            }
            0xcc => {
                let v = self.read_u8()? as i64;
                self.builder.int(v)
            }
            0xcd => {
                let v = self.read_u16()? as i64;
                self.builder.int(v)
            }
            0xce => {
                let v = self.read_u32()? as i64;
                self.builder.int(v)
            }
            0xcf => {
                let v = self.read_u64()?;
                if v > i64::MAX as u64 {
                    return Err(Error::new(ErrorCode::ValueOutOfRange, tag_pos as u32));
                }
                self.builder.int(v as i64)
            }
            0xd0 => {
                let v = self.read_u8()? as i8 as i64;
                self.builder.int(v)
            }
            0xd1 => {
                let v = self.read_u16()? as i16 as i64;
                self.builder.int(v)
            }
            0xd2 => {
                let v = self.read_u32()? as i32 as i64;
                self.builder.int(v)
            }
            0xd3 => {
                let v = self.read_u64()? as i64;
                self.builder.int(v)
            }
            0xd9 => {
                let n = self.read_u8()? as usize;
                self.parse_str(n)
            }
            0xda => {
                let n = self.read_u16()? as usize;
                self.parse_str(n)
            }
            0xdb => {
                let n = self.read_u32()?;
                self.parse_str_len(n)
            }
            0xdc => {
                let n = self.read_u16()? as usize;
                self.parse_array(n, depth, tag_pos)
            }
            0xdd => {
                let n = self.read_u32()?;
                self.parse_array_len(n, depth, tag_pos)
            }
            0xde => {
                let n = self.read_u16()? as usize;
                self.parse_map(n, depth, tag_pos)
            }
            0xdf => {
                let n = self.read_u32()?;
                self.parse_map_len(n, depth, tag_pos)
            }
            0xe0..=0xff => self.builder.int(tag as i8 as i64),
        }
    }

    fn parse_str(&mut self, len: usize) -> Result<()> {
        let start = self.pos;
        let bytes = self.read_bytes(len)?;
        if core::str::from_utf8(bytes).is_err() {
            return Err(Error::new(ErrorCode::InvalidUtf8, start as u32));
        }
        self.builder.str_borrowed(bytes)
    }

    fn parse_str_len(&mut self, len: u32) -> Result<()> {
        let len = usize::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        self.parse_str(len)
    }

    fn parse_bin(&mut self, len: usize) -> Result<()> {
        let bytes = self.read_bytes(len)?;
        self.builder.bytes_borrowed(bytes)
    }

    fn parse_bin_len(&mut self, len: u32) -> Result<()> {
        let len = usize::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        self.parse_bin(len)
    }

    fn parse_array(&mut self, count: usize, depth: usize, tag_pos: usize) -> Result<()> {
        if depth >= 128 {
            return Err(Error::new(ErrorCode::DepthLimit, tag_pos as u32));
        }
        self.builder.begin_array()?;
        for _ in 0..count {
            self.parse_value(depth + 1)?;
        }
        self.builder.end_array()
    }

    fn parse_array_len(&mut self, count: u32, depth: usize, tag_pos: usize) -> Result<()> {
        let count = usize::try_from(count).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        self.parse_array(count, depth, tag_pos)
    }

    fn parse_map(&mut self, count: usize, depth: usize, tag_pos: usize) -> Result<()> {
        if depth >= 128 {
            return Err(Error::new(ErrorCode::DepthLimit, tag_pos as u32));
        }
        self.builder.begin_object()?;
        for _ in 0..count {
            self.parse_map_key()?;
            self.parse_value(depth + 1)?;
        }
        self.builder.end_object()
    }

    fn parse_map_len(&mut self, count: u32, depth: usize, tag_pos: usize) -> Result<()> {
        let count = usize::try_from(count).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        self.parse_map(count, depth, tag_pos)
    }

    fn parse_map_key(&mut self) -> Result<()> {
        let tag_pos = self.pos;
        let tag = self.read_u8()?;
        match tag {
            0xa0..=0xbf => {
                let n = (tag & 0x1f) as usize;
                self.key_from_str(n)
            }
            0xd9 => {
                let n = self.read_u8()? as usize;
                self.key_from_str(n)
            }
            0xda => {
                let n = self.read_u16()? as usize;
                self.key_from_str(n)
            }
            0xdb => {
                let n = self.read_u32()?;
                let n = usize::try_from(n).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
                self.key_from_str(n)
            }
            0xc4 => {
                let n = self.read_u8()? as usize;
                self.key_from_bin(n)
            }
            0xc5 => {
                let n = self.read_u16()? as usize;
                self.key_from_bin(n)
            }
            0xc6 => {
                let n = self.read_u32()?;
                let n = usize::try_from(n).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
                self.key_from_bin(n)
            }
            _ => Err(Error::new(ErrorCode::InvalidKeyType, tag_pos as u32)),
        }
    }

    fn key_from_str(&mut self, len: usize) -> Result<()> {
        let start = self.pos;
        let bytes = self.read_bytes(len)?;
        if core::str::from_utf8(bytes).is_err() {
            return Err(Error::new(ErrorCode::InvalidUtf8, start as u32));
        }
        self.builder.key_borrowed(bytes)
    }

    fn key_from_bin(&mut self, len: usize) -> Result<()> {
        let bytes = self.read_bytes(len)?;
        self.builder.key_borrowed(bytes)
    }
}

fn validate_msgpack_doc(doc: &Doc<'_>) -> Result<()> {
    validate_unique(doc)?;
    check_mp_node(doc.root())
}

fn check_mp_node(node: NodeView<'_>) -> Result<()> {
    match node.tag() {
        ValueTag::Array => {
            for child in node.iter() {
                check_mp_node(child)?;
            }
            Ok(())
        }
        ValueTag::Object => {
            for (_key, value) in node.entries() {
                check_mp_node(value)?;
            }
            Ok(())
        }
        ValueTag::Text => node
            .as_str()
            .map(|_| ())
            .map_err(|_| Error::simple(ErrorCode::InvalidUtf8)),
        ValueTag::Null | ValueTag::Bool | ValueTag::Int | ValueTag::Dec | ValueTag::Bin => Ok(()),
    }
}

trait MsgOut {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<()>;
}

struct VecOut {
    buf: Vec<u8>,
}

impl MsgOut for VecOut {
    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.buf.extend_from_slice(bytes);
        Ok(())
    }
}

struct IoSink<'a, W: std::io::Write + ?Sized> {
    out: &'a mut W,
    written: usize,
}

impl<W: std::io::Write + ?Sized> MsgOut for IoSink<'_, W> {
    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let total = self
            .written
            .checked_add(bytes.len())
            .ok_or_else(|| Error::simple(ErrorCode::LengthOverflow))?;
        if total > u32::MAX as usize {
            return Err(Error::simple(ErrorCode::LengthOverflow));
        }
        self.written = total;
        self.out.write_all(bytes).map_err(|_| io_write_error())
    }
}

fn write_mp_node<O: MsgOut>(node: NodeView<'_>, out: &mut O) -> Result<()> {
    match node.tag() {
        ValueTag::Null => out.write_bytes(&[0xc0]),
        ValueTag::Bool => out.write_bytes(&[if node.as_bool() == Some(true) {
            0xc3
        } else {
            0xc2
        }]),
        ValueTag::Int => write_mp_int(node.as_i64().unwrap_or(0), out),
        ValueTag::Dec => {
            let mut buf = [0u8; 9];
            buf[0] = 0xcb;
            buf[1..].copy_from_slice(&node.as_f64().unwrap_or(0.0).to_bits().to_be_bytes());
            out.write_bytes(&buf)
        }
        ValueTag::Text => {
            let s = node
                .as_str()
                .map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
            write_mp_str(s.as_bytes(), out)
        }
        ValueTag::Bin => write_mp_bin(node.as_bytes().unwrap_or(&[]), out),
        ValueTag::Array => {
            let len = node.len();
            write_mp_array_header(len, out)?;
            for child in node.iter() {
                write_mp_node(child, out)?;
            }
            Ok(())
        }
        ValueTag::Object => {
            let len = node.len();
            write_mp_map_header(len, out)?;
            for (key, value) in node.entries() {
                match core::str::from_utf8(key) {
                    Ok(s) => write_mp_str(s.as_bytes(), out)?,
                    Err(_) => write_mp_bin(key, out)?,
                }
                write_mp_node(value, out)?;
            }
            Ok(())
        }
    }
}

fn write_mp_int(v: i64, out: &mut impl MsgOut) -> Result<()> {
    if v >= 0 {
        if v <= 0x7f {
            out.write_bytes(&[v as u8])
        } else if v <= 0xff {
            out.write_bytes(&[0xcc, v as u8])
        } else if v <= 0xffff {
            let b = (v as u16).to_be_bytes();
            out.write_bytes(&[0xcd, b[0], b[1]])
        } else if v <= 0xffff_ffff {
            let b = (v as u32).to_be_bytes();
            out.write_bytes(&[0xce, b[0], b[1], b[2], b[3]])
        } else {
            let b = (v as u64).to_be_bytes();
            let mut buf = [0u8; 9];
            buf[0] = 0xcf;
            buf[1..].copy_from_slice(&b);
            out.write_bytes(&buf)
        }
    } else if v >= -32 {
        out.write_bytes(&[v as i8 as u8])
    } else if v >= i8::MIN as i64 {
        out.write_bytes(&[0xd0, v as i8 as u8])
    } else if v >= i16::MIN as i64 {
        let b = (v as i16).to_be_bytes();
        out.write_bytes(&[0xd1, b[0], b[1]])
    } else if v >= i32::MIN as i64 {
        let b = (v as i32).to_be_bytes();
        out.write_bytes(&[0xd2, b[0], b[1], b[2], b[3]])
    } else {
        let b = v.to_be_bytes();
        let mut buf = [0u8; 9];
        buf[0] = 0xd3;
        buf[1..].copy_from_slice(&b);
        out.write_bytes(&buf)
    }
}

fn write_mp_str(bytes: &[u8], out: &mut impl MsgOut) -> Result<()> {
    let len = bytes.len();
    if len <= 31 {
        out.write_bytes(&[0xa0 | len as u8])?;
    } else if len <= 0xff {
        out.write_bytes(&[0xd9, len as u8])?;
    } else if len <= 0xffff {
        let b = (len as u16).to_be_bytes();
        out.write_bytes(&[0xda, b[0], b[1]])?;
    } else {
        let n = u32::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        let b = n.to_be_bytes();
        out.write_bytes(&[0xdb, b[0], b[1], b[2], b[3]])?;
    }
    out.write_bytes(bytes)
}

fn write_mp_bin(bytes: &[u8], out: &mut impl MsgOut) -> Result<()> {
    let len = bytes.len();
    if len <= 0xff {
        out.write_bytes(&[0xc4, len as u8])?;
    } else if len <= 0xffff {
        let b = (len as u16).to_be_bytes();
        out.write_bytes(&[0xc5, b[0], b[1]])?;
    } else {
        let n = u32::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        let b = n.to_be_bytes();
        out.write_bytes(&[0xc6, b[0], b[1], b[2], b[3]])?;
    }
    out.write_bytes(bytes)
}

fn write_mp_array_header(len: usize, out: &mut impl MsgOut) -> Result<()> {
    if len <= 15 {
        out.write_bytes(&[0x90 | len as u8])
    } else if len <= 0xffff {
        let b = (len as u16).to_be_bytes();
        out.write_bytes(&[0xdc, b[0], b[1]])
    } else {
        let n = u32::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        let b = n.to_be_bytes();
        out.write_bytes(&[0xdd, b[0], b[1], b[2], b[3]])
    }
}

fn write_mp_map_header(len: usize, out: &mut impl MsgOut) -> Result<()> {
    if len <= 15 {
        out.write_bytes(&[0x80 | len as u8])
    } else if len <= 0xffff {
        let b = (len as u16).to_be_bytes();
        out.write_bytes(&[0xde, b[0], b[1]])
    } else {
        let n = u32::try_from(len).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
        let b = n.to_be_bytes();
        out.write_bytes(&[0xdf, b[0], b[1], b[2], b[3]])
    }
}
