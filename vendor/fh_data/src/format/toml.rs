use super::{check_input_len, check_output_len, validate_unique, StackFmt};
use crate::builder::DocBuilder;
use crate::doc::{Doc, NodeView};
use crate::error::{Error, ErrorCode, Result};
use crate::fhbin::DecodeLimits;
use crate::node::ValueTag;
use crate::num::write_f64;
use crate::source::{SourceMap, SourceMapBuilder};
use core::fmt::Write as _;

impl Doc<'static> {
    /// Parses TOML text into an owned document. The root is always an
    /// `Object` table; an empty document yields an empty `Object`.
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_toml("a = 1\n[t]\nb = \"x\"\n").unwrap();
    /// assert_eq!(doc.get_path("a").unwrap().as_i64(), Some(1));
    /// assert_eq!(doc.get_path("t.b").unwrap().as_str().unwrap(), "x");
    /// ```
    pub fn from_toml(src: &str) -> Result<Doc<'static>> {
        Self::from_toml_with_limits(src, DecodeLimits::unlimited())
    }

    /// Parses TOML text with explicit node/key/allocation limits.
    ///
    /// ```
    /// use fh_data::{DecodeLimits, Doc, ErrorCode};
    ///
    /// let limits = DecodeLimits { max_nodes: 2, max_keys: 8, max_alloc_bytes: 4096 };
    /// assert_eq!(
    ///     Doc::from_toml_with_limits("a = 1\nb = 2\n", limits)
    ///         .unwrap_err()
    ///         .code(),
    ///     ErrorCode::LimitExceeded
    /// );
    /// ```
    pub fn from_toml_with_limits(src: &str, limits: DecodeLimits) -> Result<Doc<'static>> {
        let _span = crate::trace::span_from_toml();
        let res = from_toml_impl::<false>(src, limits).map(|(doc, _)| doc);
        crate::trace::record_result("from_toml", "toml", Some(src.len()), &res);
        res
    }

    /// Parses TOML text and returns a source map keyed by document node id.
    pub fn from_toml_with_source(src: &str) -> Result<(Doc<'static>, SourceMap)> {
        let _span = crate::trace::span_from_toml();
        let res = from_toml_impl::<true>(src, DecodeLimits::unlimited())
            .map(|(doc, map)| (doc, map.unwrap_or_default()));
        crate::trace::record_result("from_toml", "toml", Some(src.len()), &res);
        res
    }

    /// Parses UTF-8 TOML bytes and returns a source map.
    pub fn from_toml_slice_with_source(src: &[u8]) -> Result<(Doc<'static>, SourceMap)> {
        let _span = crate::trace::span_from_toml();
        let res = match core::str::from_utf8(src) {
            Ok(s) => from_toml_impl::<true>(s, DecodeLimits::unlimited())
                .map(|(doc, map)| (doc, map.unwrap_or_default())),
            Err(e) => Err(Error::new(ErrorCode::InvalidUtf8, e.valid_up_to() as u32)),
        };
        crate::trace::record_result("from_toml", "toml", Some(src.len()), &res);
        res
    }

    /// Parses owned TOML text and returns a source map.
    pub fn from_toml_owned_with_source(src: String) -> Result<(Doc<'static>, SourceMap)> {
        Self::from_toml_with_source(src.as_str())
    }
}

/// Nesting depth above which TOML parsing runs on a dedicated large stack.
const DEEP_PARSE_THRESHOLD: usize = 16;

fn from_toml_impl<const TRACK: bool>(
    src: &str,
    limits: DecodeLimits,
) -> Result<(Doc<'static>, Option<SourceMap>)> {
    check_input_len(src.len())?;
    let max_depth = check_toml_depth(src)?;
    if max_depth > DEEP_PARSE_THRESHOLD {
        std::thread::scope(|scope| {
            let handle = std::thread::Builder::new()
                .stack_size(16 * 1024 * 1024)
                .spawn_scoped(scope, move || parse_toml_owned::<TRACK>(src, limits))
                .map_err(|_| Error::simple(ErrorCode::InvalidOperation))?;
            handle
                .join()
                .map_err(|_| Error::simple(ErrorCode::InvalidOperation))?
        })
    } else {
        parse_toml_owned::<TRACK>(src, limits)
    }
}

fn parse_toml_owned<const TRACK: bool>(
    src: &str,
    limits: DecodeLimits,
) -> Result<(Doc<'static>, Option<SourceMap>)> {
    let document = toml_edit::ImDocument::parse(src).map_err(map_toml_error)?;
    let mut builder = DocBuilder::new();
    let mut map = if TRACK {
        Some(SourceMapBuilder::new(src))
    } else {
        None
    };
    let limited = !limits.is_unlimited();
    convert_toml_table(
        document.as_table(),
        &mut builder,
        0,
        limits,
        limited,
        Some(0..src.len()),
        None,
        &mut map,
        TRACK,
    )?;
    check_toml_limits(&builder, limits, limited)?;
    let doc = builder.finish()?;
    validate_unique(&doc)?;
    Ok((doc, map.map(SourceMapBuilder::finish)))
}

#[inline]
fn check_toml_limits(
    builder: &DocBuilder<'static>,
    limits: DecodeLimits,
    limited: bool,
) -> Result<()> {
    if !limited {
        return Ok(());
    }
    let nodes = builder.nodes.len();
    let keys = builder.keys.len();
    if nodes > limits.max_nodes || keys > limits.max_keys {
        return Err(Error::simple(ErrorCode::LimitExceeded));
    }
    let logical = nodes
        .saturating_mul(core::mem::size_of::<crate::node::Node>())
        .saturating_add(keys.saturating_mul(8))
        .saturating_add(builder.aux.len());
    if logical > limits.max_alloc_bytes {
        return Err(Error::simple(ErrorCode::LimitExceeded));
    }
    Ok(())
}

impl Doc<'_> {
    /// Serializes the document (which must have an `Object` root) to TOML.
    ///
    /// Objects inside arrays are emitted with TOML array-of-tables syntax.
    /// Datetime values parsed from TOML are ordinary `Text` and are written
    /// back as quoted strings (the mapping is not reversible).
    ///
    /// ```
    /// use fh_data::Doc;
    ///
    /// let doc = Doc::from_toml("a = 1\n").unwrap();
    /// assert_eq!(doc.to_toml_string().unwrap(), "a = 1\n");
    /// ```
    pub fn to_toml_string(&self) -> Result<String> {
        let _span = crate::trace::span_to_toml();
        let res = (|| {
            validate_unique(self)?;
            let root = self.root();
            if root.tag() != ValueTag::Object {
                return Err(Error::simple(ErrorCode::UnsupportedType));
            }
            let mut out = String::new();
            let mut path: Vec<&[u8]> = Vec::new();
            write_table_body(root, &mut path, &mut out)?;
            check_output_len(out.len())?;
            Ok(out)
        })();
        crate::trace::record_result("to_toml", "toml", None, &res);
        res
    }
}

/// The `toml` crate's parser is compiled with its recursion guard disabled so
/// that valid documents up to our 128-container limit are accepted (its
/// default limit is 80). This lightweight lexical pre-scan enforces the same
/// 128-container limit before handing the input to the parser, preventing
/// stack exhaustion from maliciously deep arrays, inline tables, dotted keys
/// or table headers while avoiding false positives from brackets inside
/// strings or comments.
const MAX_CONTAINERS: usize = 128;

struct Frame {
    kind: u8, // b'[' array, b'{' inline table
    in_key: bool,
    base_extra: usize,
    value_extra: usize,
    extra: usize,
}

fn skip_toml_string(b: &[u8], i: &mut usize) {
    let q = b[*i];
    let triple = b.get(*i + 1) == Some(&q) && b.get(*i + 2) == Some(&q);
    if triple {
        *i += 3;
        while *i < b.len() {
            let c = b[*i];
            if c == b'\\' && q == b'"' {
                *i = (*i + 2).min(b.len());
                continue;
            }
            if c == q && b.get(*i + 1) == Some(&q) && b.get(*i + 2) == Some(&q) {
                while *i < b.len() && b[*i] == q {
                    *i += 1;
                }
                return;
            }
            *i += 1;
        }
    } else {
        *i += 1;
        while *i < b.len() {
            let c = b[*i];
            if c == b'\\' && q == b'"' {
                *i += 1;
                if *i < b.len() {
                    *i += 1;
                }
                continue;
            }
            if c == q {
                *i += 1;
                return;
            }
            if c == b'\n' {
                return;
            }
            *i += 1;
        }
    }
}

fn check_toml_depth(src: &str) -> Result<usize> {
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<Frame> = Vec::new();
    let mut baseline: usize = 1; // root table
    let mut top_value = false;
    let mut top_extra: usize = 0;
    let mut line_start = true;
    let mut dots: usize = 0;
    let mut max_depth: usize = 0;

    while i < b.len() {
        let c = b[i];
        if c == b'#' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'"' || c == b'\'' {
            skip_toml_string(b, &mut i);
            if stack.is_empty() && !top_value {
                line_start = false;
            }
            continue;
        }

        if stack.is_empty() && !top_value {
            if c == b'[' && line_start {
                let array = b.get(i + 1) == Some(&b'[');
                let mut j = i + if array { 2 } else { 1 };
                let mut dots_h = 0usize;
                while j < b.len() {
                    let d = b[j];
                    if d == b'\n' || d == b'\r' {
                        break;
                    }
                    if d == b'"' || d == b'\'' {
                        let mut k = j;
                        skip_toml_string(b, &mut k);
                        j = k;
                        continue;
                    }
                    if array {
                        if d == b']' && b.get(j + 1) == Some(&b']') {
                            j += 2;
                            break;
                        }
                        if d == b']' {
                            j += 1;
                            break;
                        }
                    } else if d == b']' {
                        j += 1;
                        break;
                    }
                    if d == b'.' {
                        dots_h += 1;
                    }
                    j += 1;
                }
                let segments = dots_h + 1;
                baseline = 1 + segments + usize::from(array);
                if baseline > MAX_CONTAINERS {
                    return Err(Error::simple(ErrorCode::DepthLimit));
                }
                max_depth = max_depth.max(baseline);
                top_value = false;
                top_extra = 0;
                dots = 0;
                while j < b.len() && b[j] != b'\n' {
                    j += 1;
                }
                if j < b.len() {
                    j += 1;
                }
                i = j;
                line_start = true;
                continue;
            }
            if c == b'\n' {
                i += 1;
                line_start = true;
                top_value = false;
                top_extra = 0;
                dots = 0;
                continue;
            }
            if c == b' ' || c == b'\t' || c == b'\r' {
                i += 1;
                continue;
            }
            if c == b'=' {
                if baseline + dots > MAX_CONTAINERS {
                    return Err(Error::simple(ErrorCode::DepthLimit));
                }
                max_depth = max_depth.max(baseline + dots);
                top_value = true;
                top_extra = dots;
                dots = 0;
                i += 1;
                line_start = false;
                continue;
            }
            if c == b'.' {
                dots += 1;
                i += 1;
                line_start = false;
                continue;
            }
            i += 1;
            line_start = false;
            continue;
        }

        let in_key = match stack.last() {
            Some(f) => f.kind == b'{' && f.in_key,
            None => false,
        };

        if in_key {
            match c {
                b'=' => {
                    let f = stack.last().unwrap();
                    let depth = baseline + stack.len() + f.base_extra + dots;
                    if depth > MAX_CONTAINERS {
                        return Err(Error::simple(ErrorCode::DepthLimit));
                    }
                    max_depth = max_depth.max(depth);
                    let f = stack.last_mut().unwrap();
                    f.in_key = false;
                    f.value_extra = dots;
                    dots = 0;
                    i += 1;
                }
                b'.' => {
                    dots += 1;
                    i += 1;
                }
                b',' => {
                    dots = 0;
                    i += 1;
                }
                b'}' => {
                    stack.pop();
                    dots = 0;
                    i += 1;
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }

        let parent_extra = match stack.last() {
            Some(f) if f.kind == b'[' => f.extra,
            Some(f) => f.base_extra + f.value_extra,
            None => top_extra,
        };

        match c {
            b'[' => {
                let depth = baseline + stack.len() + 1 + parent_extra;
                if depth > MAX_CONTAINERS {
                    return Err(Error::simple(ErrorCode::DepthLimit));
                }
                max_depth = max_depth.max(depth);
                stack.push(Frame {
                    kind: b'[',
                    in_key: false,
                    base_extra: parent_extra,
                    value_extra: 0,
                    extra: parent_extra,
                });
                i += 1;
            }
            b'{' => {
                let depth = baseline + stack.len() + 1 + parent_extra;
                if depth > MAX_CONTAINERS {
                    return Err(Error::simple(ErrorCode::DepthLimit));
                }
                max_depth = max_depth.max(depth);
                stack.push(Frame {
                    kind: b'{',
                    in_key: true,
                    base_extra: parent_extra,
                    value_extra: 0,
                    extra: parent_extra,
                });
                dots = 0;
                i += 1;
            }
            b']' => {
                if matches!(stack.last(), Some(f) if f.kind == b'[') {
                    stack.pop();
                }
                i += 1;
            }
            b'}' => {
                if matches!(stack.last(), Some(f) if f.kind == b'{') {
                    stack.pop();
                }
                dots = 0;
                i += 1;
            }
            b',' => {
                if let Some(f) = stack.last_mut() {
                    if f.kind == b'{' {
                        f.in_key = true;
                        f.value_extra = 0;
                    }
                }
                dots = 0;
                i += 1;
            }
            b'\n' => {
                if stack.is_empty() {
                    top_value = false;
                    top_extra = 0;
                    line_start = true;
                    dots = 0;
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    Ok(max_depth)
}

fn map_toml_error(e: toml_edit::TomlError) -> Error {
    let msg = e.message();
    let code = if msg.contains("duplicate key") || msg.contains("duplicate table") {
        ErrorCode::DuplicateKey
    } else {
        ErrorCode::InvalidSyntax
    };
    let pos = e
        .span()
        .map(|r| r.start)
        .unwrap_or(0)
        .min(u32::MAX as usize) as u32;
    Error::new(code, pos)
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn record_toml_span(
    map: &mut Option<SourceMapBuilder>,
    track: bool,
    node_id: u32,
    span: Option<core::ops::Range<usize>>,
    fallback: Option<core::ops::Range<usize>>,
) {
    if track {
        if let Some(map) = map.as_mut() {
            if let Some(range) = span.or(fallback) {
                map.record(node_id, range.start, range.end);
            }
        }
    }
}

type TomlSpan = core::ops::Range<usize>;

#[inline]
fn non_empty_span(span: Option<TomlSpan>) -> Option<TomlSpan> {
    span.filter(|r| r.start < r.end)
}

#[inline]
fn extend_span(acc: &mut Option<TomlSpan>, span: Option<TomlSpan>) {
    if let Some(r) = non_empty_span(span) {
        match acc {
            Some(cur) => {
                if r.start < cur.start {
                    cur.start = r.start;
                }
                if r.end > cur.end {
                    cur.end = r.end;
                }
            }
            None => *acc = Some(r),
        }
    }
}

/// Synthesizes a covering range for implicit/dotted-key tables whose own
/// spans are absent, using member key/value spans recursively.
fn toml_table_range(table: &toml_edit::Table) -> Option<TomlSpan> {
    let mut range: Option<TomlSpan> = None;
    extend_span(&mut range, table.span());
    for (key, item) in table.iter() {
        if let Some((k, _)) = table.get_key_value(key) {
            extend_span(&mut range, k.span());
        }
        extend_span(&mut range, toml_item_range(item));
    }
    range
}

fn toml_item_range(item: &toml_edit::Item) -> Option<TomlSpan> {
    match item {
        toml_edit::Item::None => None,
        toml_edit::Item::Value(v) => v.span(),
        toml_edit::Item::Table(t) => toml_table_range(t),
        toml_edit::Item::ArrayOfTables(aot) => {
            let mut range = aot.span();
            for table in aot.iter() {
                extend_span(&mut range, toml_table_range(table));
            }
            range
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn convert_toml_table(
    table: &toml_edit::Table,
    builder: &mut DocBuilder<'static>,
    depth: usize,
    limits: DecodeLimits,
    limited: bool,
    span: Option<TomlSpan>,
    key_hint: Option<TomlSpan>,
    map: &mut Option<SourceMapBuilder>,
    track: bool,
) -> Result<()> {
    if depth >= 128 {
        return Err(Error::simple(ErrorCode::DepthLimit));
    }
    let node_id = builder.nodes.len() as u32;
    builder.begin_object()?;
    check_toml_limits(builder, limits, limited)?;
    for (key, item) in table.iter() {
        builder.key(key.as_bytes())?;
        check_toml_limits(builder, limits, limited)?;
        let key_span = table
            .get_key_value(key)
            .and_then(|(k, _)| non_empty_span(k.span()));
        convert_toml_item(
            item,
            builder,
            depth + 1,
            limits,
            limited,
            key_span,
            map,
            track,
        )?;
    }
    builder.end_object()?;
    let range = if !track {
        None
    } else if depth == 0 {
        // Root table spans from toml_edit may be Some(0..0); the root node
        // always covers the entire source document.
        span.or_else(|| toml_table_range(table))
    } else {
        let mut range = toml_table_range(table);
        extend_span(&mut range, span.clone());
        extend_span(&mut range, key_hint);
        range
    };
    record_toml_span(map, track, node_id, range, None);
    check_toml_limits(builder, limits, limited)
}

#[allow(clippy::too_many_arguments)]
fn convert_toml_item(
    item: &toml_edit::Item,
    builder: &mut DocBuilder<'static>,
    depth: usize,
    limits: DecodeLimits,
    limited: bool,
    key_hint: Option<TomlSpan>,
    map: &mut Option<SourceMapBuilder>,
    track: bool,
) -> Result<()> {
    let item_span = item.span();
    match item {
        toml_edit::Item::None => Ok(()),
        toml_edit::Item::Value(v) => {
            convert_toml_value(v, builder, depth, limits, limited, map, track)
        }
        toml_edit::Item::Table(t) => {
            let fallback = if track {
                non_empty_span(item_span)
                    .or_else(|| non_empty_span(t.span()))
                    .or_else(|| key_hint.clone())
            } else {
                None
            };
            convert_toml_table(
                t, builder, depth, limits, limited, fallback, key_hint, map, track,
            )
        }
        toml_edit::Item::ArrayOfTables(aot) => {
            if depth >= 128 {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            let node_id = builder.nodes.len() as u32;
            builder.begin_array()?;
            check_toml_limits(builder, limits, limited)?;
            for table in aot.iter() {
                let fallback = if track {
                    non_empty_span(table.span())
                        .or_else(|| non_empty_span(item_span.clone()))
                        .or_else(|| key_hint.clone())
                } else {
                    None
                };
                convert_toml_table(
                    table,
                    builder,
                    depth + 1,
                    limits,
                    limited,
                    fallback,
                    None,
                    map,
                    track,
                )?;
            }
            builder.end_array()?;
            let aot_range = if track {
                non_empty_span(aot.span())
                    .or_else(|| toml_item_range(item))
                    .or(key_hint)
            } else {
                None
            };
            record_toml_span(map, track, node_id, aot_range, None);
            check_toml_limits(builder, limits, limited)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn convert_toml_value(
    value: &toml_edit::Value,
    builder: &mut DocBuilder<'static>,
    depth: usize,
    limits: DecodeLimits,
    limited: bool,
    map: &mut Option<SourceMapBuilder>,
    track: bool,
) -> Result<()> {
    let node_id = builder.nodes.len() as u32;
    let span = value.span();
    match value {
        toml_edit::Value::String(s) => builder.str(s.value())?,
        toml_edit::Value::Integer(v) => builder.int(*v.value())?,
        toml_edit::Value::Float(v) => builder.dec(*v.value())?,
        toml_edit::Value::Boolean(v) => builder.bool(*v.value())?,
        toml_edit::Value::Datetime(dt) => {
            let text = dt.value().to_string();
            builder.str(&text)?;
        }
        toml_edit::Value::Array(arr) => {
            if depth >= 128 {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            builder.begin_array()?;
            check_toml_limits(builder, limits, limited)?;
            for item in arr.iter() {
                convert_toml_value(item, builder, depth + 1, limits, limited, map, track)?;
            }
            builder.end_array()?;
            record_toml_span(map, track, node_id, arr.span().or(span.clone()), span);
            return check_toml_limits(builder, limits, limited);
        }
        toml_edit::Value::InlineTable(inline) => {
            if depth >= 128 {
                return Err(Error::simple(ErrorCode::DepthLimit));
            }
            builder.begin_object()?;
            check_toml_limits(builder, limits, limited)?;
            for (key, child) in inline.iter() {
                builder.key(key.as_bytes())?;
                check_toml_limits(builder, limits, limited)?;
                convert_toml_value(child, builder, depth + 1, limits, limited, map, track)?;
            }
            builder.end_object()?;
            record_toml_span(map, track, node_id, inline.span().or(span.clone()), span);
            return check_toml_limits(builder, limits, limited);
        }
    }
    record_toml_span(map, track, node_id, span, None);
    check_toml_limits(builder, limits, limited)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrayKind {
    Inline,
    TableArray,
}

fn array_kind(node: NodeView<'_>) -> Result<ArrayKind> {
    let mut saw_object = false;
    let mut saw_non_object = false;
    for child in node.iter() {
        if child.tag() == ValueTag::Object {
            saw_object = true;
        } else {
            saw_non_object = true;
        }
    }
    match (saw_object, saw_non_object) {
        (false, _) => Ok(ArrayKind::Inline),
        (true, false) => Ok(ArrayKind::TableArray),
        (true, true) => Err(Error::simple(ErrorCode::UnsupportedValue)),
    }
}

fn write_table_body<'d>(
    obj: NodeView<'d>,
    path: &mut Vec<&'d [u8]>,
    out: &mut String,
) -> Result<()> {
    // First pass: plain key/value entries preserve their relative order.
    for (key, value) in obj.entries() {
        match value.tag() {
            ValueTag::Object => continue,
            ValueTag::Array if array_kind(value)? == ArrayKind::TableArray => continue,
            _ => {}
        }
        write_toml_key(key, out)?;
        out.push_str(" = ");
        write_inline_value(value, out)?;
        out.push('\n');
    }
    // Second pass: nested tables and arrays of tables.
    for (key, value) in obj.entries() {
        match value.tag() {
            ValueTag::Object => {
                path.push(key);
                write_table_header(path, false, out)?;
                write_table_body(value, path, out)?;
                path.pop();
            }
            ValueTag::Array if array_kind(value)? == ArrayKind::TableArray => {
                path.push(key);
                for elem in value.iter() {
                    write_table_header(path, true, out)?;
                    write_table_body(elem, path, out)?;
                }
                path.pop();
            }
            _ => {}
        }
    }
    Ok(())
}

fn write_table_header(path: &[&[u8]], array: bool, out: &mut String) -> Result<()> {
    out.push_str(if array { "[[" } else { "[" });
    for (i, key) in path.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        write_toml_key(key, out)?;
    }
    out.push_str(if array { "]]\n" } else { "]\n" });
    Ok(())
}

fn is_bare_key(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn write_toml_key(key: &[u8], out: &mut String) -> Result<()> {
    let s = core::str::from_utf8(key).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
    if is_bare_key(s) {
        out.push_str(s);
        Ok(())
    } else {
        write_toml_string(s.as_bytes(), out);
        Ok(())
    }
}

fn write_toml_string(s: &[u8], out: &mut String) {
    out.push('"');
    let mut chunk_start = 0usize;
    for (i, &b) in s.iter().enumerate() {
        let esc: Option<&[u8]> = match b {
            b'"' => Some(b"\\\""),
            b'\\' => Some(b"\\\\"),
            0x08 => Some(b"\\b"),
            0x0c => Some(b"\\f"),
            b'\n' => Some(b"\\n"),
            b'\r' => Some(b"\\r"),
            b'\t' => Some(b"\\t"),
            0x00..=0x1f | 0x7f => {
                if i > chunk_start {
                    push_bytes_str(out, &s[chunk_start..i]);
                }
                let hex = b"0123456789abcdef";
                let seq = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    hex[(b >> 4) as usize],
                    hex[(b & 0x0f) as usize],
                ];
                push_bytes_str(out, &seq);
                chunk_start = i + 1;
                continue;
            }
            _ => None,
        };
        if let Some(seq) = esc {
            if i > chunk_start {
                push_bytes_str(out, &s[chunk_start..i]);
            }
            push_bytes_str(out, seq);
            chunk_start = i + 1;
        }
    }
    if chunk_start < s.len() {
        push_bytes_str(out, &s[chunk_start..]);
    }
    out.push('"');
}

#[inline]
fn push_bytes_str(out: &mut String, bytes: &[u8]) {
    // Callers only pass slices of valid UTF-8 input strings or ASCII escape
    // sequences, so UTF-8 validation succeeds.
    if let Ok(s) = core::str::from_utf8(bytes) {
        out.push_str(s);
    }
}

fn write_toml_float(v: f64, out: &mut String) -> Result<()> {
    if v.is_nan() {
        out.push_str("nan");
        return Ok(());
    }
    if v == f64::INFINITY {
        out.push_str("inf");
        return Ok(());
    }
    if v == f64::NEG_INFINITY {
        out.push_str("-inf");
        return Ok(());
    }
    let mut sf = StackFmt::new();
    write_f64(v, &mut sf).map_err(|_| Error::simple(ErrorCode::LengthOverflow))?;
    let bytes = sf.as_bytes();
    let text = core::str::from_utf8(bytes).map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
    out.push_str(text);
    if !bytes.iter().any(|&b| matches!(b, b'.' | b'e' | b'E')) {
        out.push_str(".0");
    }
    Ok(())
}

fn write_inline_value(node: NodeView<'_>, out: &mut String) -> Result<()> {
    match node.tag() {
        ValueTag::Null | ValueTag::Bin => Err(Error::simple(ErrorCode::UnsupportedValue)),
        ValueTag::Bool => {
            out.push_str(if node.as_bool() == Some(true) {
                "true"
            } else {
                "false"
            });
            Ok(())
        }
        ValueTag::Int => {
            let v = node.as_i64().unwrap_or(0);
            write!(out, "{v}").map_err(|_| Error::simple(ErrorCode::LengthOverflow))
        }
        ValueTag::Dec => write_toml_float(node.as_f64().unwrap_or(0.0), out),
        ValueTag::Text => {
            let s = node
                .as_str()
                .map_err(|_| Error::simple(ErrorCode::InvalidUtf8))?;
            write_toml_string(s.as_bytes(), out);
            Ok(())
        }
        ValueTag::Array => {
            out.push('[');
            let mut first = true;
            for child in node.iter() {
                if !first {
                    out.push_str(", ");
                }
                first = false;
                write_inline_value(child, out)?;
            }
            out.push(']');
            Ok(())
        }
        ValueTag::Object => Err(Error::simple(ErrorCode::UnsupportedValue)),
    }
}
