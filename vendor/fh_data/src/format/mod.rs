//! External format adapters (JSON / TOML / MessagePack).
//!
//! Each adapter is compiled only when its feature is enabled and is isolated
//! from the core FhBin / access / construction hot paths.

#[cfg(feature = "json")]
pub(crate) mod json;
#[cfg(feature = "msgpack")]
pub(crate) mod msgpack;
#[cfg(feature = "toml")]
pub(crate) mod toml;

use crate::doc::Doc;
use crate::error::{Error, ErrorCode, Result};
use crate::validate;

/// Rejects inputs larger than the single-document 4 GiB limit.
#[inline]
pub(crate) fn check_input_len(len: usize) -> Result<()> {
    if len > u32::MAX as usize {
        Err(Error::simple(ErrorCode::LengthOverflow))
    } else {
        Ok(())
    }
}

/// Rejects generated outputs larger than the single-document 4 GiB limit.
#[inline]
pub(crate) fn check_output_len(len: usize) -> Result<()> {
    check_input_len(len)
}

/// Validates object key uniqueness after parsing a document.
#[inline]
pub(crate) fn validate_unique(doc: &Doc<'_>) -> Result<()> {
    let view = doc.view();
    validate::validate_object_keys_unique(&view)
}

/// Length of the document's primary byte buffer (owned or borrowed).
#[cfg(any(feature = "json", feature = "msgpack"))]
#[inline]
pub(crate) fn primary_len(doc: &Doc<'_>) -> usize {
    if doc.store.owned.is_empty() {
        doc.store.borrowed.len()
    } else {
        doc.store.owned.len()
    }
}

#[cfg(any(feature = "json", feature = "msgpack"))]
#[inline]
pub(crate) fn io_write_error() -> Error {
    Error::simple(ErrorCode::InvalidOperation)
}

/// Small stack buffer implementing `fmt::Write` for formatting numeric values
/// without heap allocation.
#[cfg(any(feature = "json", feature = "toml"))]
pub(crate) struct StackFmt {
    pub(crate) buf: [u8; 64],
    pub(crate) len: usize,
}

#[cfg(any(feature = "json", feature = "toml"))]
impl StackFmt {
    #[inline]
    pub(crate) fn new() -> Self {
        StackFmt {
            buf: [0u8; 64],
            len: 0,
        }
    }

    #[inline]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

#[cfg(any(feature = "json", feature = "toml"))]
impl core::fmt::Write for StackFmt {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() > self.buf.len() {
            return Err(core::fmt::Error);
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}
