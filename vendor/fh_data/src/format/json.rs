use super::{check_input_len, check_output_len, io_write_error, primary_len, validate_unique};
use crate::builder::DocBuilder;
use crate::doc::{Doc, NodeView, Store};
use crate::error::{Error, ErrorCode, Result};
use crate::fhbin::DecodeLimits;
use crate::node::ValueTag;
use crate::num::{parse_f64_bytes, parse_i64_bytes, write_f64};
use crate::source::{SourceMap, SourceMapBuilder};

impl<'a> Doc<'a> {
    /// Strict RFC 8259 JSON parser. Unescaped strings and object keys borrow
    /// `src`; escaped results are copied into the document's auxiliary buffer.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let src = r#"{"a":1,"b":"text"}"#;
    /// let doc = Doc::from_json(src).unwrap();
    /// assert_eq!(doc.root().get_key(b"a").unwrap().as_i64(), Some(1));
    /// assert_eq!(doc.root().get_key(b"b").unwrap().as_str().unwrap(), "text");
    /// ```
    pub fn from_json(src: &'a str) -> Result<Doc<'a>> {
        parse_json_with_span(src, DecodeLimits::unlimited())
    }

    /// Strict JSON parser with explicit node/key/allocation limits.
    ///
    /// ```
    /// use fh_data::{DecodeLimits, Doc, ErrorCode};
    ///
    /// let limits = DecodeLimits { max_nodes: 2, max_keys: 8, max_alloc_bytes: 4096 };
    /// assert_eq!(
    ///     Doc::from_json_with_limits("[1,2,3]", limits).unwrap_err().code(),
    ///     ErrorCode::LimitExceeded
    /// );
    /// ```
    pub fn from_json_with_limits(src: &'a str, limits: DecodeLimits) -> Result<Doc<'a>> {
        parse_json_with_span(src, limits)
    }

    /// Parses a UTF-8 JSON byte slice, borrowing unescaped data from `src`.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_json_slice(br#"[1,2,3]"#).unwrap();
    /// assert_eq!(doc.root().len(), 3);
    /// ```
    pub fn from_json_slice(src: &'a [u8]) -> Result<Doc<'a>> {
        parse_json_slice_with_span(src, DecodeLimits::unlimited())
    }

    /// Parses a UTF-8 JSON byte slice with explicit node/key/allocation limits.
    pub fn from_json_slice_with_limits(src: &'a [u8], limits: DecodeLimits) -> Result<Doc<'a>> {
        parse_json_slice_with_span(src, limits)
    }

    /// Parses owned JSON text, moving the `String` buffer into the document
    /// without copying it.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_json_owned(String::from("{\"a\":1}")).unwrap();
    /// assert_eq!(doc.get_path("a").unwrap().as_i64(), Some(1));
    /// ```
    pub fn from_json_owned(src: String) -> Result<Doc<'static>> {
        Self::from_json_owned_with_limits(src, DecodeLimits::unlimited())
    }

    /// Parses owned JSON text with explicit node/key/allocation limits.
    pub fn from_json_owned_with_limits(src: String, limits: DecodeLimits) -> Result<Doc<'static>> {
        let _span = crate::trace::span_from_json();
        let len = src.len();
        let parsed = parse_json_doc(src.as_str(), limits);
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
                        owned: src.into_bytes(),
                        borrowed: &[],
                        aux,
                    },
                })
            }
            Err(e) => Err(e),
        };
        crate::trace::record_result("from_json", "json", Some(len), &res);
        res
    }

    /// Strict JSON parser with a source map keyed by document node id.
    ///
    /// Unescaped strings/keys still borrow `src`; the returned map records
    /// byte/line/column spans without retaining a second copy of the input.
    pub fn from_json_with_source(src: &'a str) -> Result<(Doc<'a>, SourceMap)> {
        parse_json_source_with_span(src)
    }

    /// Parses a UTF-8 JSON byte slice and returns its source map.
    pub fn from_json_slice_with_source(src: &'a [u8]) -> Result<(Doc<'a>, SourceMap)> {
        parse_json_slice_source_with_span(src)
    }

    /// Parses owned JSON text and returns a source map; the input `String`
    /// buffer is moved into the document without copying.
    pub fn from_json_owned_with_source(src: String) -> Result<(Doc<'static>, SourceMap)> {
        let _span = crate::trace::span_from_json();
        let len = src.len();
        let parsed = parse_json_doc_impl::<true>(src.as_str(), DecodeLimits::unlimited());
        let res = match parsed {
            Ok((parsed, map)) => {
                let Doc { store } = parsed;
                let Store {
                    nodes, keys, aux, ..
                } = store;
                Ok((
                    Doc {
                        store: Store {
                            nodes,
                            keys,
                            owned: src.into_bytes(),
                            borrowed: &[],
                            aux,
                        },
                    },
                    map.unwrap_or_default(),
                ))
            }
            Err(e) => Err(e),
        };
        crate::trace::record_result("from_json", "json", Some(len), &res);
        res
    }

    /// Writes compact deterministic JSON into a newly allocated `String`.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_json(r#"{"a":[1,true]}"#).unwrap();
    /// assert_eq!(doc.to_json_string().unwrap(), r#"{"a":[1,true]}"#);
    /// ```
    pub fn to_json_string(&self) -> Result<String> {
        let _span = crate::trace::span_to_json();
        let res = to_json_vec_inner(self).and_then(|vec| {
            String::from_utf8(vec).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))
        });
        crate::trace::record_result("to_json", "json", None, &res);
        res
    }

    /// Writes compact deterministic JSON into a newly allocated byte buffer.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_json(r#"{"a":1}"#).unwrap();
    /// assert_eq!(doc.to_json_vec().unwrap(), br#"{"a":1}"#);
    /// ```
    pub fn to_json_vec(&self) -> Result<Vec<u8>> {
        let _span = crate::trace::span_to_json();
        let res = to_json_vec_inner(self);
        crate::trace::record_result("to_json", "json", None, &res);
        res
    }

    /// Writes compact deterministic JSON to an `io::Write` sink.
    ///
    /// The document is validated before any output is written. I/O failures
    /// map to `ErrorCode::InvalidOperation`.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_json(r#"{"a":1}"#).unwrap();
    /// let mut out = Vec::new();
    /// doc.write_json(&mut out).unwrap();
    /// assert_eq!(out, br#"{"a":1}"#);
    /// ```
    pub fn write_json(&self, out: &mut impl std::io::Write) -> Result<()> {
        let _span = crate::trace::span_to_json();
        let res = write_json_inner(self, out);
        crate::trace::record_result("to_json", "json", None, &res);
        res
    }
}

fn parse_json_with_span(src: &str, limits: DecodeLimits) -> Result<Doc<'_>> {
    let _span = crate::trace::span_from_json();
    let res = parse_json_doc(src, limits);
    crate::trace::record_result("from_json", "json", Some(src.len()), &res);
    res
}

fn parse_json_slice_with_span(src: &[u8], limits: DecodeLimits) -> Result<Doc<'_>> {
    let _span = crate::trace::span_from_json();
    let res = match core::str::from_utf8(src) {
        Ok(s) => parse_json_doc(s, limits),
        Err(e) => Err(Error::new(ErrorCode::InvalidUtf8, e.valid_up_to() as u32)),
    };
    crate::trace::record_result("from_json", "json", Some(src.len()), &res);
    res
}

fn parse_json_source_with_span(src: &str) -> Result<(Doc<'_>, SourceMap)> {
    let _span = crate::trace::span_from_json();
    let res = parse_json_doc_impl::<true>(src, DecodeLimits::unlimited());
    let res = res.map(|(doc, map)| (doc, map.unwrap_or_default()));
    crate::trace::record_result("from_json", "json", Some(src.len()), &res);
    res
}

fn parse_json_slice_source_with_span(src: &[u8]) -> Result<(Doc<'_>, SourceMap)> {
    let _span = crate::trace::span_from_json();
    let res = match core::str::from_utf8(src) {
        Ok(s) => match parse_json_doc_impl::<true>(s, DecodeLimits::unlimited()) {
            Ok((doc, map)) => Ok((doc, map.unwrap_or_default())),
            Err(e) => Err(e),
        },
        Err(e) => Err(Error::new(ErrorCode::InvalidUtf8, e.valid_up_to() as u32)),
    };
    crate::trace::record_result("from_json", "json", Some(src.len()), &res);
    res
}

fn to_json_vec_inner(doc: &Doc<'_>) -> Result<Vec<u8>> {
    validate_json_doc(doc)?;
    let cap = primary_len(doc)
        .saturating_add(doc.store.nodes.len().saturating_mul(8))
        .saturating_add(32);
    let mut out = VecOut {
        buf: Vec::with_capacity(cap),
    };
    write_json_node(doc.root(), &mut out)?;
    check_output_len(out.buf.len())?;
    Ok(out.buf)
}

fn write_json_inner(doc: &Doc<'_>, out: &mut impl std::io::Write) -> Result<()> {
    validate_json_doc(doc)?;
    let mut sink = IoSink { out, written: 0 };
    write_json_node(doc.root(), &mut sink)
}

fn parse_json_doc(src: &str, limits: DecodeLimits) -> Result<Doc<'_>> {
    parse_json_doc_impl::<false>(src, limits).map(|(doc, _)| doc)
}

fn parse_json_doc_impl<const TRACK: bool>(
    src: &str,
    limits: DecodeLimits,
) -> Result<(Doc<'_>, Option<SourceMap>)> {
    check_input_len(src.len())?;
    let mut p = Parser::<TRACK> {
        src,
        bytes: src.as_bytes(),
        pos: 0,
        depth: 0,
        scratch: String::new(),
        limits,
        limited: !limits.is_unlimited(),
        map: if TRACK {
            Some(SourceMapBuilder::new(src))
        } else {
            None
        },
        builder: DocBuilder::with_source(src.as_bytes()),
    };
    p.skip_ws();
    p.parse_value()?;
    p.skip_ws();
    p.check_limits()?;
    if p.pos != p.bytes.len() {
        return Err(Error::new(ErrorCode::InvalidSyntax, p.pos as u32));
    }
    let doc = p.builder.finish()?;
    validate_unique(&doc)?;
    let map = p.map.map(SourceMapBuilder::finish);
    Ok((doc, map))
}

enum JsonStr<'a> {
    Borrowed(&'a str),
    Escaped,
}

struct Parser<'a, const TRACK: bool> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
    scratch: String,
    limits: DecodeLimits,
    limited: bool,
    map: Option<SourceMapBuilder>,
    builder: DocBuilder<'a>,
}

impl<'a, const TRACK: bool> Parser<'a, TRACK> {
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
            .saturating_add(self.builder.aux.len())
            .saturating_add(self.scratch.len());
        if logical > self.limits.max_alloc_bytes {
            return Err(Error::new(ErrorCode::LimitExceeded, self.pos as u32));
        }
        Ok(())
    }

    #[inline]
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            match b {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn parse_value(&mut self) -> Result<()> {
        self.check_limits()?;
        let start = self.pos;
        let node_id = self.builder.nodes.len() as u32;
        let b = match self.bytes.get(self.pos) {
            Some(&b) => b,
            None => return Err(self.err(ErrorCode::InvalidSyntax)),
        };
        let res = match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => {
                let s = self.parse_string()?;
                if self.limited && self.scratch.len() > self.limits.max_alloc_bytes {
                    return Err(Error::new(ErrorCode::LimitExceeded, self.pos as u32));
                }
                match s {
                    JsonStr::Borrowed(s) => self.builder.str_borrowed(s.as_bytes()),
                    JsonStr::Escaped => {
                        let res = self.builder.str(self.scratch.as_str());
                        self.scratch.clear();
                        res
                    }
                }
            }
            b't' => {
                self.expect_literal(b"true")?;
                self.builder.bool(true)
            }
            b'f' => {
                self.expect_literal(b"false")?;
                self.builder.bool(false)
            }
            b'n' => {
                self.expect_literal(b"null")?;
                self.builder.null()
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(self.err(ErrorCode::InvalidSyntax)),
        };
        if res.is_ok() && TRACK {
            if let Some(map) = self.map.as_mut() {
                map.record(node_id, start, self.pos);
            }
        }
        res
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<()> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(self.err(ErrorCode::InvalidSyntax))
        }
    }

    fn enter_container(&mut self) -> Result<()> {
        if self.depth >= 128 {
            return Err(self.err(ErrorCode::DepthLimit));
        }
        self.depth += 1;
        Ok(())
    }

    fn parse_object(&mut self) -> Result<()> {
        self.enter_container()?;
        self.pos += 1; // '{'
        self.builder.begin_object()?;
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            self.builder.end_object()?;
            self.depth -= 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(self.err(ErrorCode::InvalidSyntax));
            }
            let key = self.parse_string()?;
            if self.limited && self.scratch.len() > self.limits.max_alloc_bytes {
                return Err(Error::new(ErrorCode::LimitExceeded, self.pos as u32));
            }
            match key {
                JsonStr::Borrowed(k) => self.builder.key_borrowed(k.as_bytes())?,
                JsonStr::Escaped => {
                    let res = self.builder.key(self.scratch.as_bytes());
                    self.scratch.clear();
                    res?
                }
            }
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(self.err(ErrorCode::InvalidSyntax));
            }
            self.pos += 1;
            self.skip_ws();
            self.parse_value()?;
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.bytes.get(self.pos) == Some(&b'}') {
                        return Err(self.err(ErrorCode::InvalidSyntax));
                    }
                }
                Some(&b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.err(ErrorCode::InvalidSyntax)),
            }
        }
        self.builder.end_object()?;
        self.depth -= 1;
        Ok(())
    }

    fn parse_array(&mut self) -> Result<()> {
        self.enter_container()?;
        self.pos += 1; // '['
        self.builder.begin_array()?;
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            self.builder.end_array()?;
            self.depth -= 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            self.parse_value()?;
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.bytes.get(self.pos) == Some(&b']') {
                        return Err(self.err(ErrorCode::InvalidSyntax));
                    }
                }
                Some(&b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.err(ErrorCode::InvalidSyntax)),
            }
        }
        self.builder.end_array()?;
        self.depth -= 1;
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16> {
        let mut v: u16 = 0;
        for _ in 0..4 {
            let b = match self.bytes.get(self.pos) {
                Some(&b) => b,
                None => return Err(self.err(ErrorCode::InvalidSyntax)),
            };
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(self.err(ErrorCode::InvalidSyntax)),
            };
            v = (v << 4) | d as u16;
            self.pos += 1;
        }
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<JsonStr<'a>> {
        debug_assert_eq!(self.bytes.get(self.pos), Some(&b'"'));
        self.pos += 1;
        let start = self.pos;
        let mut chunk_start = start;
        let mut escaped = false;
        self.scratch.clear();
        loop {
            let b = match self.bytes.get(self.pos) {
                Some(&b) => b,
                None => return Err(self.err(ErrorCode::InvalidSyntax)),
            };
            match b {
                b'"' => {
                    if escaped {
                        self.scratch.push_str(&self.src[chunk_start..self.pos]);
                        self.pos += 1;
                        return Ok(JsonStr::Escaped);
                    }
                    let s = &self.src[start..self.pos];
                    self.pos += 1;
                    return Ok(JsonStr::Borrowed(s));
                }
                b'\\' => {
                    escaped = true;
                    self.scratch.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    let esc = match self.bytes.get(self.pos) {
                        Some(&e) => e,
                        None => return Err(self.err(ErrorCode::InvalidSyntax)),
                    };
                    self.pos += 1;
                    let ch: char = match esc {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let u = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&u) {
                                if self.bytes.get(self.pos) != Some(&b'\\')
                                    || self.bytes.get(self.pos + 1) != Some(&b'u')
                                {
                                    return Err(self.err(ErrorCode::InvalidSyntax));
                                }
                                self.pos += 2;
                                let lo = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&lo) {
                                    return Err(self.err(ErrorCode::InvalidSyntax));
                                }
                                let cp =
                                    0x10000 + (((u - 0xD800) as u32) << 10) + (lo - 0xDC00) as u32;
                                char::from_u32(cp)
                                    .ok_or_else(|| self.err(ErrorCode::InvalidSyntax))?
                            } else if (0xDC00..=0xDFFF).contains(&u) {
                                return Err(self.err(ErrorCode::InvalidSyntax));
                            } else {
                                char::from_u32(u as u32)
                                    .ok_or_else(|| self.err(ErrorCode::InvalidSyntax))?
                            }
                        }
                        _ => return Err(self.err(ErrorCode::InvalidSyntax)),
                    };
                    chunk_start = self.pos;
                    self.scratch.push(ch);
                }
                0x00..=0x1F => return Err(self.err(ErrorCode::InvalidSyntax)),
                _ => self.pos += 1,
            }
        }
    }

    fn parse_number(&mut self) -> Result<()> {
        let start = self.pos;
        let mut is_float = false;
        if self.bytes[self.pos] == b'-' {
            self.pos += 1;
        }
        match self.bytes.get(self.pos) {
            Some(&b'0') => {
                self.pos += 1;
                if matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return Err(self.err(ErrorCode::InvalidSyntax));
                }
            }
            Some(&(b'1'..=b'9')) => {
                self.pos += 1;
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err(ErrorCode::InvalidSyntax)),
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(self.err(ErrorCode::InvalidSyntax));
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(self.err(ErrorCode::InvalidSyntax));
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = &self.bytes[start..self.pos];
        if is_float {
            let v = parse_f64_bytes(text).map_err(|e| {
                let code = if e.code() == ErrorCode::InvalidNumber {
                    ErrorCode::InvalidSyntax
                } else {
                    e.code()
                };
                Error::new(code, start as u32)
            })?;
            self.builder.dec(v)
        } else {
            let v = parse_i64_bytes(text).map_err(|e| Error::new(e.code(), start as u32))?;
            self.builder.int(v)
        }
    }
}

fn validate_json_doc(doc: &Doc<'_>) -> Result<()> {
    validate_unique(doc)?;
    check_json_node(doc.root())
}

fn check_json_node(node: NodeView<'_>) -> Result<()> {
    match node.tag() {
        ValueTag::Null | ValueTag::Bool | ValueTag::Int => Ok(()),
        ValueTag::Dec => match node.as_f64() {
            Some(v) if v.is_finite() => Ok(()),
            _ => Err(Error::simple(ErrorCode::UnsupportedValue)),
        },
        ValueTag::Text => node
            .as_str()
            .map(|_| ())
            .map_err(|_| Error::simple(ErrorCode::InvalidUtf8)),
        ValueTag::Bin => Err(Error::simple(ErrorCode::UnsupportedValue)),
        ValueTag::Array => {
            for child in node.iter() {
                check_json_node(child)?;
            }
            Ok(())
        }
        ValueTag::Object => {
            for (key, value) in node.entries() {
                core::str::from_utf8(key).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
                check_json_node(value)?;
            }
            Ok(())
        }
    }
}

trait JsonOut {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<()>;
}

struct VecOut {
    buf: Vec<u8>,
}

impl JsonOut for VecOut {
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

impl<W: std::io::Write + ?Sized> JsonOut for IoSink<'_, W> {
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

fn write_json_node<O: JsonOut>(node: NodeView<'_>, out: &mut O) -> Result<()> {
    match node.tag() {
        ValueTag::Null => out.write_bytes(b"null"),
        ValueTag::Bool => out.write_bytes(if node.as_bool() == Some(true) {
            b"true"
        } else {
            b"false"
        }),
        ValueTag::Int => write_i64_json(node.as_i64().unwrap_or(0), out),
        ValueTag::Dec => {
            let mut sf = super::StackFmt::new();
            write_f64(node.as_f64().unwrap_or(0.0), &mut sf)
                .map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
            let bytes = sf.as_bytes();
            out.write_bytes(bytes)?;
            if !bytes.iter().any(|&b| matches!(b, b'.' | b'e' | b'E')) {
                out.write_bytes(b".0")?;
            }
            Ok(())
        }
        ValueTag::Bin => Err(Error::simple(ErrorCode::UnsupportedValue)),
        ValueTag::Text => {
            let s = node
                .as_str()
                .map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
            write_json_string(s.as_bytes(), out)
        }
        ValueTag::Array => {
            out.write_bytes(b"[")?;
            let mut first = true;
            for child in node.iter() {
                if !first {
                    out.write_bytes(b",")?;
                }
                first = false;
                write_json_node(child, out)?;
            }
            out.write_bytes(b"]")
        }
        ValueTag::Object => {
            out.write_bytes(b"{")?;
            let mut first = true;
            for (key, value) in node.entries() {
                let key =
                    core::str::from_utf8(key).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
                if !first {
                    out.write_bytes(b",")?;
                }
                first = false;
                write_json_string(key.as_bytes(), out)?;
                out.write_bytes(b":")?;
                write_json_node(value, out)?;
            }
            out.write_bytes(b"}")
        }
    }
}

fn write_i64_json<O: JsonOut>(v: i64, out: &mut O) -> Result<()> {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut mag = v.unsigned_abs();
    loop {
        i -= 1;
        buf[i] = b'0' + (mag % 10) as u8;
        mag /= 10;
        if mag == 0 {
            break;
        }
    }
    if v < 0 {
        i -= 1;
        buf[i] = b'-';
    }
    out.write_bytes(&buf[i..])
}

fn write_json_string<O: JsonOut>(s: &[u8], out: &mut O) -> Result<()> {
    out.write_bytes(b"\"")?;
    let mut chunk_start = 0usize;
    let mut i = 0usize;
    while i < s.len() {
        let b = s[i];
        if b == b'"' || b == b'\\' || b < 0x20 {
            if i > chunk_start {
                out.write_bytes(&s[chunk_start..i])?;
            }
            match b {
                b'"' => out.write_bytes(b"\\\"")?,
                b'\\' => out.write_bytes(b"\\\\")?,
                0x08 => out.write_bytes(b"\\b")?,
                0x0c => out.write_bytes(b"\\f")?,
                b'\n' => out.write_bytes(b"\\n")?,
                b'\r' => out.write_bytes(b"\\r")?,
                b'\t' => out.write_bytes(b"\\t")?,
                _ => {
                    let hex = b"0123456789abcdef";
                    let seq = [
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        hex[(b >> 4) as usize],
                        hex[(b & 0x0f) as usize],
                    ];
                    out.write_bytes(&seq)?;
                }
            }
            chunk_start = i + 1;
        }
        i += 1;
    }
    if chunk_start < s.len() {
        out.write_bytes(&s[chunk_start..])?;
    }
    out.write_bytes(b"\"")
}
