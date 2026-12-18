//! Structured error model for `fh_io` (FR-04).
//!
//! All public fallible APIs return [`IoError`], carrying a stable numeric
//! [`ErrorCode`], an [`ErrorKind`], the optional [`ChannelId`], the operation
//! name, an optional driver raw code and an optional cold-path detail string.

use std::fmt;
use std::sync::Arc;

/// Stable numeric error code (`u16`), one-to-one with [`ErrorKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ErrorCode(u16);

impl ErrorCode {
    /// Driver or channel was not found.
    pub const NOT_FOUND: ErrorCode = ErrorCode(0x1001);
    /// Insufficient permission to open the device.
    pub const PERMISSION: ErrorCode = ErrorCode(0x1002);
    /// Device is busy.
    pub const BUSY: ErrorCode = ErrorCode(0x1003);
    /// Operation timed out (including simulated timeouts and no due replay frame).
    pub const TIMEOUT: ErrorCode = ErrorCode(0x1004);
    /// Invalid argument, sample kind, value or duplicate registration.
    pub const INVALID_ARGUMENT: ErrorCode = ErrorCode(0x1005);
    /// Requested capability is not supported.
    pub const UNSUPPORTED_CAPABILITY: ErrorCode = ErrorCode(0x1006);
    /// Protocol or format error (replay/config wire format).
    pub const PROTOCOL: ErrorCode = ErrorCode(0x1007);
    /// Underlying system/file I/O failure.
    pub const IO: ErrorCode = ErrorCode(0x1008);
    /// Channel has been closed.
    pub const CLOSED: ErrorCode = ErrorCode(0x1009);
    /// Device disconnected.
    pub const DISCONNECTED: ErrorCode = ErrorCode(0x100A);
    /// Value out of configured range.
    pub const OUT_OF_RANGE: ErrorCode = ErrorCode(0x100B);
    /// Bus frame length/content is invalid.
    pub const INVALID_FRAME: ErrorCode = ErrorCode(0x100C);
    /// Resource limit exceeded.
    pub const RESOURCE_LIMIT: ErrorCode = ErrorCode(0x100D);
    /// Configuration missing, conflicting or malformed.
    pub const CONFIG: ErrorCode = ErrorCode(0x100E);
    /// Internal invariant violated (never caused by normal input).
    pub const INTERNAL: ErrorCode = ErrorCode(0x100F);

    /// Returns the numeric code value.
    #[inline]
    pub const fn as_u16(self) -> u16 {
        self.0
    }

    /// Returns the code matching `kind`.
    #[inline]
    pub const fn from_kind(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::NotFound => Self::NOT_FOUND,
            ErrorKind::Permission => Self::PERMISSION,
            ErrorKind::Busy => Self::BUSY,
            ErrorKind::Timeout => Self::TIMEOUT,
            ErrorKind::InvalidArgument => Self::INVALID_ARGUMENT,
            ErrorKind::UnsupportedCapability => Self::UNSUPPORTED_CAPABILITY,
            ErrorKind::Protocol => Self::PROTOCOL,
            ErrorKind::Io => Self::IO,
            ErrorKind::Closed => Self::CLOSED,
            ErrorKind::Disconnected => Self::DISCONNECTED,
            ErrorKind::OutOfRange => Self::OUT_OF_RANGE,
            ErrorKind::InvalidFrame => Self::INVALID_FRAME,
            ErrorKind::ResourceLimit => Self::RESOURCE_LIMIT,
            ErrorKind::Config => Self::CONFIG,
            ErrorKind::Internal => Self::INTERNAL,
        }
    }

    /// Returns the matching kind, or the kind of a known code.
    #[inline]
    pub const fn kind(self) -> ErrorKind {
        match self.0 {
            0x1001 => ErrorKind::NotFound,
            0x1002 => ErrorKind::Permission,
            0x1003 => ErrorKind::Busy,
            0x1004 => ErrorKind::Timeout,
            0x1005 => ErrorKind::InvalidArgument,
            0x1006 => ErrorKind::UnsupportedCapability,
            0x1007 => ErrorKind::Protocol,
            0x1008 => ErrorKind::Io,
            0x1009 => ErrorKind::Closed,
            0x100A => ErrorKind::Disconnected,
            0x100B => ErrorKind::OutOfRange,
            0x100C => ErrorKind::InvalidFrame,
            0x100D => ErrorKind::ResourceLimit,
            0x100E => ErrorKind::Config,
            _ => ErrorKind::Internal,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:04X}", self.0)
    }
}

/// Error classification shared by drivers and simulated backends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Driver, channel or replay data not found.
    NotFound,
    /// Insufficient permission.
    Permission,
    /// Resource busy.
    Busy,
    /// Timeout or no due frame.
    Timeout,
    /// Invalid argument/value/state.
    InvalidArgument,
    /// Capability mismatch or unsupported requirement.
    UnsupportedCapability,
    /// Protocol or wire format error.
    Protocol,
    /// System or file I/O error.
    Io,
    /// Channel already closed.
    Closed,
    /// Device disconnected.
    Disconnected,
    /// Value outside configured range.
    OutOfRange,
    /// Bus frame invalid.
    InvalidFrame,
    /// Resource limit exceeded.
    ResourceLimit,
    /// Configuration error.
    Config,
    /// Internal invariant violation.
    Internal,
}

impl ErrorKind {
    /// Stable lower-case snake_case name used in tracing fields.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorKind::NotFound => "not_found",
            ErrorKind::Permission => "permission",
            ErrorKind::Busy => "busy",
            ErrorKind::Timeout => "timeout",
            ErrorKind::InvalidArgument => "invalid_argument",
            ErrorKind::UnsupportedCapability => "unsupported_capability",
            ErrorKind::Protocol => "protocol",
            ErrorKind::Io => "io",
            ErrorKind::Closed => "closed",
            ErrorKind::Disconnected => "disconnected",
            ErrorKind::OutOfRange => "out_of_range",
            ErrorKind::InvalidFrame => "invalid_frame",
            ErrorKind::ResourceLimit => "resource_limit",
            ErrorKind::Config => "config",
            ErrorKind::Internal => "internal",
        }
    }

    /// Stable numeric code for this kind.
    #[inline]
    pub const fn code(self) -> ErrorCode {
        ErrorCode::from_kind(self)
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Logical channel identity carried by errors and tracing events.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ChannelId {
    /// Registered driver name.
    pub driver: Arc<str>,
    /// Logical channel name/address.
    pub channel: Arc<str>,
}

impl ChannelId {
    /// Creates a new channel identity.
    pub fn new(driver: impl Into<Arc<str>>, channel: impl Into<Arc<str>>) -> Self {
        ChannelId {
            driver: driver.into(),
            channel: channel.into(),
        }
    }

    /// Borrowed driver name.
    #[inline]
    pub fn driver(&self) -> &str {
        &self.driver
    }

    /// Borrowed channel name.
    #[inline]
    pub fn channel(&self) -> &str {
        &self.channel
    }
}

/// Cold-path extra fields boxed out of the `IoError` hot value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ErrorExtra {
    detail: Option<Arc<str>>,
    capability: Option<&'static str>,
    expected: Option<Arc<str>>,
    actual: Option<Arc<str>>,
}

/// Structured error returned by all fallible `fh_io` APIs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IoError {
    kind: ErrorKind,
    code: ErrorCode,
    channel: Option<ChannelId>,
    operation: &'static str,
    raw_code: Option<i32>,
    extra: Option<Box<ErrorExtra>>,
}

impl IoError {
    /// Creates an error with a kind and operation name.
    pub fn new(kind: ErrorKind, operation: &'static str) -> Self {
        IoError {
            kind,
            code: kind.code(),
            channel: None,
            operation,
            raw_code: None,
            extra: None,
        }
    }

    /// Attaches the channel identity.
    pub fn with_channel(mut self, channel: ChannelId) -> Self {
        self.channel = Some(channel);
        self
    }

    /// Attaches a driver/protocol raw code.
    pub fn with_raw_code(mut self, raw_code: i32) -> Self {
        self.raw_code = Some(raw_code);
        self
    }

    /// Attaches a cold-path diagnostic detail string.
    pub fn with_detail(mut self, detail: impl Into<Arc<str>>) -> Self {
        self.extra
            .get_or_insert_with(|| Box::new(ErrorExtra::default()))
            .detail = Some(detail.into());
        self
    }

    /// Attaches capability-mismatch fields (`capability`/`expected`/`actual`).
    pub fn with_capability(
        mut self,
        capability: &'static str,
        expected: impl Into<Arc<str>>,
        actual: impl Into<Arc<str>>,
    ) -> Self {
        let extra = self
            .extra
            .get_or_insert_with(|| Box::new(ErrorExtra::default()));
        extra.capability = Some(capability);
        extra.expected = Some(expected.into());
        extra.actual = Some(actual.into());
        self
    }

    /// Error kind.
    #[inline]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Stable numeric code.
    #[inline]
    pub fn code(&self) -> ErrorCode {
        self.code
    }

    /// Optional channel identity.
    #[inline]
    pub fn channel(&self) -> Option<&ChannelId> {
        self.channel.as_ref()
    }

    /// Optional driver/protocol raw code.
    #[inline]
    pub fn raw_code(&self) -> Option<i32> {
        self.raw_code
    }

    /// Operation that produced the error.
    #[inline]
    pub fn operation(&self) -> &'static str {
        self.operation
    }

    /// Optional cold-path detail text.
    #[inline]
    pub fn detail(&self) -> Option<&str> {
        self.extra
            .as_ref()
            .and_then(|extra| extra.detail.as_deref())
    }

    /// Optional capability name for `UnsupportedCapability` errors.
    #[inline]
    pub fn capability(&self) -> Option<&'static str> {
        self.extra.as_ref().and_then(|extra| extra.capability)
    }

    /// Optional expected value for capability mismatches.
    #[inline]
    pub fn expected(&self) -> Option<&str> {
        self.extra
            .as_ref()
            .and_then(|extra| extra.expected.as_deref())
    }

    /// Optional actual value for capability mismatches.
    #[inline]
    pub fn actual(&self) -> Option<&str> {
        self.extra
            .as_ref()
            .and_then(|extra| extra.actual.as_deref())
    }

    /// Convenience constructor for `UnsupportedCapability` with fields.
    pub fn unsupported(
        operation: &'static str,
        capability: &'static str,
        expected: impl Into<Arc<str>>,
        actual: impl Into<Arc<str>>,
    ) -> Self {
        Self::new(ErrorKind::UnsupportedCapability, operation)
            .with_capability(capability, expected, actual)
    }
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {} failed", self.code, self.kind, self.operation)?;
        if let Some(ch) = &self.channel {
            write!(f, " [{}:{}]", ch.driver, ch.channel)?;
        }
        if let Some(raw) = self.raw_code {
            write!(f, " (raw {raw})")?;
        }
        if let Some(extra) = &self.extra {
            if let Some(cap) = extra.capability {
                write!(f, " capability={cap}")?;
                if let Some(expected) = &extra.expected {
                    write!(f, " expected={expected}")?;
                }
                if let Some(actual) = &extra.actual {
                    write!(f, " actual={actual}")?;
                }
            }
            if let Some(detail) = &extra.detail {
                write!(f, ": {detail}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for IoError {}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn codes_map_one_to_one() {
        let kinds = [
            ErrorKind::NotFound,
            ErrorKind::Permission,
            ErrorKind::Busy,
            ErrorKind::Timeout,
            ErrorKind::InvalidArgument,
            ErrorKind::UnsupportedCapability,
            ErrorKind::Protocol,
            ErrorKind::Io,
            ErrorKind::Closed,
            ErrorKind::Disconnected,
            ErrorKind::OutOfRange,
            ErrorKind::InvalidFrame,
            ErrorKind::ResourceLimit,
            ErrorKind::Config,
            ErrorKind::Internal,
        ];
        for (i, kind) in kinds.iter().enumerate() {
            let code = kind.code();
            assert_eq!(code.as_u16(), 0x1001 + i as u16);
            assert_eq!(code.kind(), *kind);
            assert_eq!(ErrorCode::from_kind(*kind), code);
        }
    }

    #[test]
    fn display_is_stable_and_never_panics() {
        let err = IoError::new(ErrorKind::OutOfRange, "write")
            .with_channel(ChannelId::new("sim", "dac0"))
            .with_raw_code(-5)
            .with_detail("value 12.5 outside [-10, 10]");
        let text = err.to_string();
        assert!(text.contains("0x100B"), "{text}");
        assert!(text.contains("out_of_range"), "{text}");
        assert!(text.contains("sim:dac0"), "{text}");
        assert!(text.contains("raw -5"), "{text}");
        assert!(text.contains("12.5"), "{text}");
        let unsupported = IoError::unsupported("open", "range", "[0,1]", "none");
        let text = unsupported.to_string();
        assert!(text.contains("capability=range"), "{text}");
        assert!(text.contains("expected=[0,1]"), "{text}");
        assert!(text.contains("actual=none"), "{text}");
    }

    #[test]
    fn accessors_and_display_variants() {
        let simple = IoError::new(ErrorKind::Io, "read");
        assert!(simple.channel().is_none());
        assert!(simple.raw_code().is_none());
        assert!(simple.detail().is_none());
        assert!(simple.capability().is_none());
        assert!(simple.expected().is_none());
        assert!(simple.actual().is_none());
        assert_eq!(simple.to_string(), "0x1008 io: read failed");
        assert_eq!(ErrorCode::IO.to_string(), "0x1008");
        let with_channel =
            IoError::new(ErrorKind::Busy, "write").with_channel(ChannelId::new("sim", "dac0"));
        assert_eq!(
            with_channel.to_string(),
            "0x1003 busy: write failed [sim:dac0]"
        );
        let with_detail = IoError::new(ErrorKind::Config, "open").with_detail("bad config");
        assert_eq!(
            with_detail.to_string(),
            "0x100E config: open failed: bad config"
        );
        let cap = IoError::unsupported("open", "kind", "digital_out", "analog_in");
        assert_eq!(cap.capability(), Some("kind"));
        assert_eq!(cap.expected(), Some("digital_out"));
        assert_eq!(cap.actual(), Some("analog_in"));
        assert!(cap.to_string().contains("capability=kind"));
        let cap_plus = cap.with_detail("extra");
        assert_eq!(cap_plus.detail(), Some("extra"));
        assert!(cap_plus.to_string().contains(": extra"));
    }

    #[test]
    fn error_implements_std_error() {
        fn assert_error<T: std::error::Error + Send + Sync + 'static>() {}
        assert_error::<IoError>();
    }
}
