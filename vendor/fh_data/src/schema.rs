//! Lightweight schema descriptors and batch validation primitives (optional
//! `schema` feature). This module is domain-neutral and has no dependencies
//! beyond the core library; FH-specific semantics live in `fh_spec`.

use crate::diag_path::valid_utf8_char_len;
use crate::diagnostic::{Diagnostic, PathStack};
use crate::diff::{node_to_value, value_eq};
use crate::doc::{Doc, NodeView};
use crate::error::{ErrorCode, Result};
use crate::node::ValueTag;
use crate::source::SourceMap;
use crate::value::Value;
use core::fmt::Write as _;

/// Schema descriptor kind.
#[derive(Clone, Debug, PartialEq)]
pub enum SchemaKind {
    Any,
    Null,
    Bool,
    Int {
        min: Option<i64>,
        max: Option<i64>,
    },
    Dec {
        min: Option<f64>,
        max: Option<f64>,
    },
    Text {
        min_len: Option<usize>,
        max_len: Option<usize>,
    },
    Bin {
        min_len: Option<usize>,
        max_len: Option<usize>,
    },
    Enum(Vec<Value>),
    Array {
        items: Option<Box<Schema>>,
        min_items: Option<usize>,
        max_items: Option<usize>,
    },
    Object {
        properties: Vec<(Vec<u8>, Schema)>,
        required: Vec<Vec<u8>>,
        allow_additional: bool,
    },
}

/// Schema descriptor with optional default value.
#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    pub kind: SchemaKind,
    pub default: Option<Value>,
}

impl Schema {
    pub fn any() -> Self {
        Schema {
            kind: SchemaKind::Any,
            default: None,
        }
    }
    pub fn null() -> Self {
        Schema {
            kind: SchemaKind::Null,
            default: None,
        }
    }
    pub fn boolean() -> Self {
        Schema {
            kind: SchemaKind::Bool,
            default: None,
        }
    }
    pub fn int(min: Option<i64>, max: Option<i64>) -> Self {
        Schema {
            kind: SchemaKind::Int { min, max },
            default: None,
        }
    }
    pub fn dec(min: Option<f64>, max: Option<f64>) -> Self {
        Schema {
            kind: SchemaKind::Dec { min, max },
            default: None,
        }
    }
    pub fn text(min_len: Option<usize>, max_len: Option<usize>) -> Self {
        Schema {
            kind: SchemaKind::Text { min_len, max_len },
            default: None,
        }
    }
    pub fn bin(min_len: Option<usize>, max_len: Option<usize>) -> Self {
        Schema {
            kind: SchemaKind::Bin { min_len, max_len },
            default: None,
        }
    }
    pub fn enum_values(values: Vec<Value>) -> Self {
        Schema {
            kind: SchemaKind::Enum(values),
            default: None,
        }
    }
    pub fn array(
        items: Option<Schema>,
        min_items: Option<usize>,
        max_items: Option<usize>,
    ) -> Self {
        Schema {
            kind: SchemaKind::Array {
                items: items.map(Box::new),
                min_items,
                max_items,
            },
            default: None,
        }
    }
    pub fn object(
        properties: Vec<(Vec<u8>, Schema)>,
        required: Vec<Vec<u8>>,
        allow_additional: bool,
    ) -> Self {
        Schema {
            kind: SchemaKind::Object {
                properties,
                required,
                allow_additional,
            },
            default: None,
        }
    }
    pub fn with_default(mut self, value: Value) -> Self {
        self.default = Some(value);
        self
    }
    pub fn default_value(&self) -> Option<&Value> {
        self.default.as_ref()
    }
    pub fn expected_tag(&self) -> Option<ValueTag> {
        match &self.kind {
            SchemaKind::Any | SchemaKind::Enum(_) => None,
            SchemaKind::Null => Some(ValueTag::Null),
            SchemaKind::Bool => Some(ValueTag::Bool),
            SchemaKind::Int { .. } => Some(ValueTag::Int),
            SchemaKind::Dec { .. } => Some(ValueTag::Dec),
            SchemaKind::Text { .. } => Some(ValueTag::Text),
            SchemaKind::Bin { .. } => Some(ValueTag::Bin),
            SchemaKind::Array { .. } => Some(ValueTag::Array),
            SchemaKind::Object { .. } => Some(ValueTag::Object),
        }
    }

    /// Validates `doc` against this schema and appends every error to `errors`
    /// (one pass; no early exit). Paths borrow keys from `doc`; source map
    /// positions are attached when `source_map` is provided.
    pub fn validate<'a>(
        &'a self,
        doc: &'a Doc<'_>,
        source_map: Option<&SourceMap>,
        errors: &mut Vec<Diagnostic<'a>>,
    ) {
        let mut path = PathStack::new();
        validate_node(self, doc.root(), None, &mut path, source_map, errors);
    }
}

fn value_to_builder(value: &Value, b: &mut crate::DocBuilder<'static>) -> Result<()> {
    match value {
        Value::Null => b.null(),
        Value::Bool(v) => b.bool(*v),
        Value::Int(v) => b.int(*v),
        Value::Dec(v) => b.dec(*v),
        Value::Text(v) => b.str(v),
        Value::TextBytes(v) => b.text_bytes(v),
        Value::Bytes(v) => b.bytes(v),
        Value::Array(items) => {
            b.begin_array()?;
            for item in items {
                value_to_builder(item, b)?;
            }
            b.end_array()
        }
        Value::Object(entries) => {
            b.begin_object()?;
            for (k, v) in entries {
                b.key(k)?;
                value_to_builder(v, b)?;
            }
            b.end_object()
        }
    }
}

impl Schema {
    /// Returns a copy of `doc` with schema defaults inserted for missing
    /// object properties (existing values are preserved; schema property order
    /// is used for appended defaults).
    pub fn apply_defaults(&self, doc: &Doc<'_>) -> Result<Doc<'static>> {
        let mut root = node_to_value(doc.root());
        apply_defaults_value(self, &mut root);
        let mut b = crate::DocBuilder::new();
        value_to_builder(&root, &mut b)?;
        b.finish()
    }
}

fn apply_defaults_value(schema: &Schema, value: &mut Value) {
    match (&schema.kind, value) {
        (
            SchemaKind::Object {
                properties,
                allow_additional: _,
                ..
            },
            Value::Object(entries),
        ) => {
            for (key, prop) in properties {
                if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
                    apply_defaults_value(prop, existing);
                } else if let Some(default) = prop.default_value() {
                    let mut value = default.clone();
                    apply_defaults_value(prop, &mut value);
                    entries.push((key.clone(), value));
                }
            }
        }
        (
            SchemaKind::Array {
                items: Some(items), ..
            },
            Value::Array(elements),
        ) => {
            for element in elements {
                apply_defaults_value(items, element);
            }
        }
        _ => {}
    }
}

fn make_diag<'a>(
    code: ErrorCode,
    path: &PathStack<'a>,
    expected: Option<ValueTag>,
    actual: Option<ValueTag>,
    node: Option<NodeView<'_>>,
    source_map: Option<&SourceMap>,
) -> Diagnostic<'a> {
    let mut diag = Diagnostic::new(code)
        .with_path(path.clone())
        .with_types(expected, actual);
    if let Some(map) = source_map {
        if let Some(node) = node {
            if let Some(span) = map.span(node.id()) {
                diag = diag
                    .with_byte_range(span.byte_start as usize, span.byte_end as usize)
                    .with_line_col(span.start(), span.end());
            }
        }
    }
    diag
}

fn push_diag<'a>(
    errors: &mut Vec<Diagnostic<'a>>,
    code: ErrorCode,
    path: &PathStack<'a>,
    expected: Option<ValueTag>,
    actual: Option<ValueTag>,
    node: Option<NodeView<'_>>,
    source_map: Option<&SourceMap>,
) {
    errors.push(make_diag(code, path, expected, actual, node, source_map));
}

fn validate_node<'a>(
    schema: &'a Schema,
    node: NodeView<'a>,
    key_node: Option<&'a [u8]>,
    path: &mut PathStack<'a>,
    source_map: Option<&SourceMap>,
    errors: &mut Vec<Diagnostic<'a>>,
) {
    let _ = key_node;
    let actual_tag = node.tag();
    match &schema.kind {
        SchemaKind::Any => {}
        SchemaKind::Null => {
            if actual_tag != ValueTag::Null {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Null),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            }
        }
        SchemaKind::Bool => {
            if actual_tag != ValueTag::Bool {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Bool),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            }
        }
        SchemaKind::Int { min, max } => {
            if actual_tag != ValueTag::Int {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Int),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            } else {
                let v = node.as_i64().unwrap_or(0);
                if min.map(|m| v < m).unwrap_or(false) || max.map(|m| v > m).unwrap_or(false) {
                    push_diag(
                        errors,
                        ErrorCode::ValueOutOfRange,
                        path,
                        Some(ValueTag::Int),
                        Some(actual_tag),
                        Some(node),
                        source_map,
                    );
                }
            }
        }
        SchemaKind::Dec { min, max } => {
            if actual_tag != ValueTag::Dec {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Dec),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            } else {
                let v = node.as_f64().unwrap_or(0.0);
                let bad = v.is_nan()
                    || min.map(|m| v < m).unwrap_or(false)
                    || max.map(|m| v > m).unwrap_or(false);
                if bad {
                    push_diag(
                        errors,
                        ErrorCode::ValueOutOfRange,
                        path,
                        Some(ValueTag::Dec),
                        Some(actual_tag),
                        Some(node),
                        source_map,
                    );
                }
            }
        }
        SchemaKind::Text { min_len, max_len } => {
            if actual_tag != ValueTag::Text {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Text),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            } else {
                match node.as_str() {
                    Ok(s) => {
                        let len = s.chars().count();
                        if min_len.map(|m| len < m).unwrap_or(false)
                            || max_len.map(|m| len > m).unwrap_or(false)
                        {
                            push_diag(
                                errors,
                                ErrorCode::ValueOutOfRange,
                                path,
                                Some(ValueTag::Text),
                                Some(actual_tag),
                                Some(node),
                                source_map,
                            );
                        }
                    }
                    Err(_) => push_diag(
                        errors,
                        ErrorCode::InvalidUtf8,
                        path,
                        Some(ValueTag::Text),
                        Some(actual_tag),
                        Some(node),
                        source_map,
                    ),
                }
            }
        }
        SchemaKind::Bin { min_len, max_len } => {
            if actual_tag != ValueTag::Bin {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Bin),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            } else {
                let len = node.as_bytes().map(|b| b.len()).unwrap_or(0);
                if min_len.map(|m| len < m).unwrap_or(false)
                    || max_len.map(|m| len > m).unwrap_or(false)
                {
                    push_diag(
                        errors,
                        ErrorCode::ValueOutOfRange,
                        path,
                        Some(ValueTag::Bin),
                        Some(actual_tag),
                        Some(node),
                        source_map,
                    );
                }
            }
        }
        SchemaKind::Enum(values) => {
            let actual = node_to_value(node);
            if !values.iter().any(|v| value_eq(v, &actual)) {
                push_diag(
                    errors,
                    ErrorCode::UnsupportedValue,
                    path,
                    None,
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            }
        }
        SchemaKind::Array {
            items,
            min_items,
            max_items,
        } => {
            if actual_tag != ValueTag::Array {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Array),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            } else {
                let len = node.len();
                if min_items.map(|m| len < m).unwrap_or(false)
                    || max_items.map(|m| len > m).unwrap_or(false)
                {
                    push_diag(
                        errors,
                        ErrorCode::ValueOutOfRange,
                        path,
                        Some(ValueTag::Array),
                        Some(actual_tag),
                        Some(node),
                        source_map,
                    );
                }
                if let Some(item_schema) = items {
                    for (idx, child) in node.iter().enumerate() {
                        if path.push_index(idx as u32) {
                            validate_node(item_schema, child, None, path, source_map, errors);
                            path.pop();
                        }
                    }
                }
            }
        }
        SchemaKind::Object {
            properties,
            required,
            allow_additional,
        } => {
            if actual_tag != ValueTag::Object {
                push_diag(
                    errors,
                    ErrorCode::TypeMismatch,
                    path,
                    Some(ValueTag::Object),
                    Some(actual_tag),
                    Some(node),
                    source_map,
                );
            } else {
                for key in required {
                    if node.get_key(key).is_none() && path.push_key(key.as_slice()) {
                        let expected = properties
                            .iter()
                            .find(|(k, _)| k == key)
                            .and_then(|(_, s)| s.expected_tag());
                        push_diag(
                            errors,
                            ErrorCode::KeyNotFound,
                            path,
                            expected,
                            None,
                            Some(node),
                            source_map,
                        );
                        path.pop();
                    }
                }
                for (key, child) in node.entries() {
                    match properties.iter().find(|(k, _)| k.as_slice() == key) {
                        Some((_, prop)) if path.push_key(key) => {
                            validate_node(prop, child, Some(key), path, source_map, errors);
                            path.pop();
                        }
                        None if !allow_additional && path.push_key(key) => {
                            push_diag(
                                errors,
                                ErrorCode::UnsupportedType,
                                path,
                                None,
                                Some(child.tag()),
                                Some(child),
                                source_map,
                            );
                            path.pop();
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Convenience wrapper returning all errors in a new vector.
pub fn validate_schema<'a>(
    doc: &'a Doc<'_>,
    schema: &'a Schema,
    source_map: Option<&SourceMap>,
) -> Vec<Diagnostic<'a>> {
    let mut errors = Vec::new();
    schema.validate(doc, source_map, &mut errors);
    errors
}

/// Extension point for mapping a schema descriptor to JSON Schema text.
pub trait JsonSchemaMapping {
    fn to_json_schema(&self) -> String;
}

impl JsonSchemaMapping for Schema {
    fn to_json_schema(&self) -> String {
        let mut out = String::new();
        write_json_schema(self, &mut out);
        out
    }
}

impl Schema {
    pub fn to_json_schema(&self) -> String {
        self.to_json_schema_impl()
    }
    fn to_json_schema_impl(&self) -> String {
        JsonSchemaMapping::to_json_schema(self)
    }
}

fn json_escape(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Encodes arbitrary bytes as a deterministic, lossless UTF-8 string for JSON
/// output: valid UTF-8 scalar values are preserved, literal `~` becomes `~0`,
/// and invalid UTF-8 bytes become lowercase `~xx` (injective on raw bytes).
fn encode_bytes_lossless(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'~' {
            out.push_str("~0");
            i += 1;
        } else if let Some(n) = valid_utf8_char_len(bytes, i) {
            if let Ok(s) = core::str::from_utf8(&bytes[i..i + n]) {
                out.push_str(s);
            }
            i += n;
        } else {
            out.push('~');
            out.push(char::from(HEX[(b >> 4) as usize]));
            out.push(char::from(HEX[(b & 0x0f) as usize]));
            i += 1;
        }
    }
    out
}

fn write_json_bytes(bytes: &[u8], out: &mut String) {
    let s = encode_bytes_lossless(bytes);
    json_escape(&s, out);
}

fn dec_literal(v: f64) -> Option<&'static str> {
    if v.is_nan() {
        Some("NaN")
    } else if v == f64::INFINITY {
        Some("inf")
    } else if v == f64::NEG_INFINITY {
        Some("-inf")
    } else {
        None
    }
}

fn write_dec_number_or_label(v: f64, out: &mut String) {
    if let Some(label) = dec_literal(v) {
        json_escape(label, out);
    } else {
        let _ = write!(out, "{v}");
    }
}

fn write_json_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Dec(f) => write_dec_number_or_label(*f, out),
        Value::Text(s) => write_json_bytes(s.as_bytes(), out),
        Value::TextBytes(b) | Value::Bytes(b) => write_json_bytes(b, out),
        Value::Array(items) => {
            out.push('[');
            for (j, item) in items.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                write_json_value(item, out);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            for (j, (k, val)) in entries.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                write_json_bytes(k, out);
                out.push(':');
                write_json_value(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_schema(schema: &Schema, out: &mut String) {
    match &schema.kind {
        SchemaKind::Any => out.push_str("{}"),
        SchemaKind::Null => out.push_str("{\"type\":\"null\"}"),
        SchemaKind::Bool => out.push_str("{\"type\":\"boolean\"}"),
        SchemaKind::Int { min, max } => {
            out.push_str("{\"type\":\"integer\"");
            if let Some(m) = min {
                let _ = write!(out, ",\"minimum\":{m}");
            }
            if let Some(m) = max {
                let _ = write!(out, ",\"maximum\":{m}");
            }
            out.push('}');
        }
        SchemaKind::Dec { min, max } => {
            out.push_str("{\"type\":\"number\"");
            if let Some(m) = min {
                out.push_str(",\"minimum\":");
                write_dec_number_or_label(*m, out);
            }
            if let Some(m) = max {
                out.push_str(",\"maximum\":");
                write_dec_number_or_label(*m, out);
            }
            out.push('}');
        }
        SchemaKind::Text { min_len, max_len } => {
            out.push_str("{\"type\":\"string\"");
            if let Some(m) = min_len {
                let _ = write!(out, ",\"minLength\":{m}");
            }
            if let Some(m) = max_len {
                let _ = write!(out, ",\"maxLength\":{m}");
            }
            out.push('}');
        }
        SchemaKind::Bin { min_len, max_len } => {
            out.push_str("{\"type\":\"string\",\"contentEncoding\":\"binary\"");
            if let Some(m) = min_len {
                let _ = write!(out, ",\"minLength\":{m}");
            }
            if let Some(m) = max_len {
                let _ = write!(out, ",\"maxLength\":{m}");
            }
            out.push('}');
        }
        SchemaKind::Enum(values) => {
            out.push_str("{\"enum\":[");
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_value(v, out);
            }
            out.push_str("]}");
        }
        SchemaKind::Array {
            items,
            min_items,
            max_items,
        } => {
            out.push_str("{\"type\":\"array\"");
            if let Some(items) = items {
                out.push_str(",\"items\":");
                write_json_schema(items, out);
            }
            if let Some(m) = min_items {
                let _ = write!(out, ",\"minItems\":{m}");
            }
            if let Some(m) = max_items {
                let _ = write!(out, ",\"maxItems\":{m}");
            }
            out.push('}');
        }
        SchemaKind::Object {
            properties,
            required,
            allow_additional,
        } => {
            out.push_str("{\"type\":\"object\",\"properties\":{");
            for (i, (key, prop)) in properties.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_bytes(key, out);
                out.push(':');
                write_json_schema(prop, out);
            }
            out.push('}');
            if !required.is_empty() {
                out.push_str(",\"required\":[");
                for (i, key) in required.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json_bytes(key, out);
                }
                out.push(']');
            }
            if !allow_additional {
                out.push_str(",\"additionalProperties\":false");
            }
            out.push('}');
        }
    }
}
