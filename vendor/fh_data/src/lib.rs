//! `fh_data` — a high-performance flat-DOM document tree library with the
//! custom compact binary format **FhBin**.
//!
//! # Examples
//!
//! ```
//! use fh_data::{decode, DocBuilder};
//!
//! let mut b = DocBuilder::new();
//! b.begin_object().unwrap();
//! b.key(b"name").unwrap();
//! b.str("sensor-1").unwrap();
//! b.key(b"values").unwrap();
//! b.begin_array().unwrap();
//! b.int(1).unwrap();
//! b.dec(2.5).unwrap();
//! b.end_array().unwrap();
//! b.end_object().unwrap();
//! let doc = b.finish().unwrap();
//!
//! let bytes = doc.encode_fhbin().unwrap();
//! let decoded = decode(&bytes).unwrap();
//! assert_eq!(decoded.get_path("values[1]").unwrap().as_f64(), Some(2.5));
//! ```
//!
//! `Doc` borrows its input buffer when decoded or parsed without copying:
//!
//! ```compile_fail
//! use fh_data::decode;
//!
//! fn main() {
//!     let doc;
//!     {
//!         let bytes = Vec::<u8>::new();
//!         doc = decode(&bytes);
//!     }
//!     let _ = doc;
//! }
//! ```
//!
//! `Doc` is intentionally not `Clone` (use [`Doc::to_owned`] or `Arc<Doc>`):
//!
//! ```compile_fail
//! use fh_data::decode;
//!
//! fn main() {
//!     let bytes = Vec::<u8>::new();
//!     if let Ok(doc) = decode(&bytes) {
//!         let _copy = doc.clone();
//!     }
//! }
//! ```
//!
//! [`DocMut`] is `Send` but not `Sync`:
//!
//! ```compile_fail
//! fn assert_sync<T: Sync>() {}
//!
//! fn main() {
//!     assert_sync::<fh_data::DocMut>();
//! }
//! ```

#[cfg(target_endian = "big")]
compile_error!("fh_data requires a little-endian target");

mod builder;
mod canonical;
mod diag_path;
mod diagnostic;
mod diff;
mod doc;
mod doc_mut;
mod error;
pub mod fhbin;
#[cfg(any(feature = "json", feature = "toml", feature = "msgpack"))]
mod format;
mod index;
mod merge;
mod node;
mod num;
mod path;
#[cfg(feature = "schema")]
pub mod schema;
#[cfg(feature = "serde")]
mod serde_impl;
mod source;
mod stream;
mod trace;
mod validate;
mod value;

pub use builder::DocBuilder;
pub use canonical::{
    canonical_bytes, stable_hash, write_canonical, write_canonical_node, CanonicalSink, Sha256,
    StableHasher, CANONICAL_PREFIX,
};
pub use diagnostic::{Diagnostic, ErrorDetail, PathSegment, PathStack};
pub use diff::{apply_patch, diff, Diff, DiffEntry, DiffKind, Patch, PatchOp};
pub use doc::{ArrayView, Children, Doc, DocIter, DocView, Entries, NodeView, ObjectView};
pub use doc_mut::DocMut;
pub use error::{Error, ErrorCode, Result};
pub use fhbin::{
    decode, decode_owned, decode_owned_with_limits, decode_with_limits, encode, DecodeLimits,
};
pub use index::{ObjectIndex, ObjectIndexes};
pub use merge::{
    merge, merge_with_origin, merge_with_policy, merge_with_strategy, Conflict, ConflictAction,
    MergeInput, MergePolicy, MergeResult, MergeStrategy, Origin, OriginMap,
};
pub use node::{NodeId, ValueTag};
pub use num::{
    format_f64, format_i64, parse_f64, parse_f64_bytes, parse_i64, parse_i64_bytes, write_f64,
    write_i64,
};
#[cfg(feature = "schema")]
pub use schema::{validate_schema, JsonSchemaMapping, Schema, SchemaKind};
pub use source::{LineCol, SourceMap, SourceSpan};
pub use stream::{
    walk_doc, walk_view, CursorEvent, CursorItem, DocCursor, DocMemory, DocVisitor, VisitControl,
};
pub use trace::{
    format_span_id, format_trace_id, random_span_id, random_trace_id, with_trace_context,
    TraceContext,
};
pub use value::Value;
