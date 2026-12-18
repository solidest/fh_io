//! Capability descriptors and compatibility validation (FR-02).

use crate::config::{validate_config, Limits};
use crate::error::{ErrorKind, IoError};
use crate::sample::TimestampSource;
use std::fmt;

/// Direction of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Input-only channel.
    In,
    /// Output-only channel.
    Out,
    /// Bidirectional channel (loopback/bus).
    InOut,
}

impl Direction {
    /// Stable lower-case name.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Direction::In => "in",
            Direction::Out => "out",
            Direction::InOut => "in_out",
        }
    }
}

/// Channel type covered by the abstraction (FR-01).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChannelType {
    /// Digital input.
    DigitalIn,
    /// Digital output.
    DigitalOut,
    /// Analog input.
    AnalogIn,
    /// Analog output.
    AnalogOut,
    /// Pulse counter.
    Counter,
    /// Fixed-length bus frames.
    Bus,
    /// Driver-defined custom channel type.
    Custom(String),
}

impl ChannelType {
    /// Stable name used in configuration and tracing.
    #[inline]
    pub fn name(&self) -> &'static str {
        match self {
            ChannelType::DigitalIn => "digital_in",
            ChannelType::DigitalOut => "digital_out",
            ChannelType::AnalogIn => "analog_in",
            ChannelType::AnalogOut => "analog_out",
            ChannelType::Counter => "counter",
            ChannelType::Bus => "bus",
            ChannelType::Custom(_) => "custom",
        }
    }

    /// Parses a built-in type name; `custom:<name>` yields a custom type.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(name) = text.strip_prefix("custom:") {
            if name.is_empty() {
                return None;
            }
            return Some(ChannelType::Custom(name.to_string()));
        }
        match text {
            "digital_in" => Some(ChannelType::DigitalIn),
            "digital_out" => Some(ChannelType::DigitalOut),
            "analog_in" => Some(ChannelType::AnalogIn),
            "analog_out" => Some(ChannelType::AnalogOut),
            "counter" => Some(ChannelType::Counter),
            "bus" => Some(ChannelType::Bus),
            _ => None,
        }
    }

    /// Equality used by capability validation (`Custom` matches by name).
    #[inline]
    pub fn matches(&self, other: &ChannelType) -> bool {
        self == other
    }
}

impl fmt::Display for ChannelType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChannelType::Custom(name) => write!(f, "custom:{name}"),
            other => f.write_str(other.name()),
        }
    }
}

/// Finite inclusive numeric range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    /// Minimum value.
    pub min: f64,
    /// Maximum value.
    pub max: f64,
}

impl Range {
    /// Creates a range; rejects NaN/Inf and `min >= max` with `InvalidArgument`.
    pub fn new(min: f64, max: f64) -> Result<Self, IoError> {
        if !min.is_finite() || !max.is_finite() || min >= max {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("range must be finite with min < max"));
        }
        Ok(Range { min, max })
    }

    /// Returns true when `v` is finite and within `[min, max]`.
    #[inline]
    pub fn contains(&self, v: f64) -> bool {
        v.is_finite() && v >= self.min && v <= self.max
    }

    /// Returns true when `other` lies completely within this range.
    #[inline]
    pub fn contains_range(&self, other: &Range) -> bool {
        self.min <= other.min && other.max <= self.max
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}, {}]", self.min, self.max)
    }
}

/// Bitmask of supported timestamp sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TimestampSourceMask(u8);

impl TimestampSourceMask {
    /// No sources.
    pub const NONE: Self = Self(0);
    /// Virtual clock source bit.
    pub const VIRTUAL: Self = Self(0b001);
    /// System clock source bit.
    pub const SYSTEM: Self = Self(0b010);
    /// Driver-reported source bit.
    pub const DRIVER: Self = Self(0b100);
    /// All hardware-timestamp sources (the source `None` is always allowed).
    pub const ALL: Self = Self(0b111);

    /// Raw bit value.
    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Builds a mask from raw bits (unknown bits are kept).
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Returns the bit for a single source (`None` maps to zero).
    #[inline]
    pub const fn bit_for(source: TimestampSource) -> Self {
        match source {
            TimestampSource::None => Self(0),
            TimestampSource::Virtual => Self::VIRTUAL,
            TimestampSource::System => Self::SYSTEM,
            TimestampSource::Driver => Self::DRIVER,
        }
    }

    /// Union of two masks.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns true when `source` is contained (`None` is always contained).
    #[inline]
    pub const fn contains(self, source: TimestampSource) -> bool {
        match source {
            TimestampSource::None => true,
            _ => (self.0 & Self::bit_for(source).0) != 0,
        }
    }
}

/// Timestamp capability descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimestampCaps {
    /// Whether timestamps are supported at all.
    pub supported: bool,
    /// Minimum timestamp resolution in nanoseconds (smaller is finer).
    pub resolution_ns: Option<u64>,
    /// Supported timestamp sources.
    pub sources: TimestampSourceMask,
}

impl TimestampCaps {
    /// No timestamp support.
    pub const NONE: Self = Self {
        supported: false,
        resolution_ns: None,
        sources: TimestampSourceMask::NONE,
    };

    /// Full support with 1 ns resolution.
    pub const FULL: Self = Self {
        supported: true,
        resolution_ns: Some(1),
        sources: TimestampSourceMask::ALL,
    };
}

/// Bitmask of platforms supported by a driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlatformMask(u8);

impl PlatformMask {
    /// Linux bit.
    pub const LINUX: Self = Self(0b0001);
    /// Windows bit.
    pub const WINDOWS: Self = Self(0b0010);
    /// macOS bit.
    pub const MACOS: Self = Self(0b0100);
    /// Any other platform bit.
    pub const OTHER: Self = Self(0b1000);
    /// All platforms.
    pub const ALL: Self = Self(0b1111);

    /// Raw bit value.
    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Builds a mask from raw bits.
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Union of two masks.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns true when `self` includes `other`.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Bit representing the current compilation target.
    #[inline]
    pub const fn current() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::LINUX
        }
        #[cfg(target_os = "windows")]
        {
            Self::WINDOWS
        }
        #[cfg(target_os = "macos")]
        {
            Self::MACOS
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        {
            Self::OTHER
        }
    }
}

/// Capabilities declared by a channel instance.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelCaps {
    /// Channel type.
    pub kind: ChannelType,
    /// Channel direction.
    pub direction: Direction,
    /// Resolution in bits (1..=64).
    pub resolution_bits: Option<u8>,
    /// Supported numeric range.
    pub range: Option<Range>,
    /// Maximum sample rate in Hz.
    pub max_sample_rate_hz: Option<u32>,
    /// Timestamp capabilities.
    pub timestamp: TimestampCaps,
    /// Fixed bus frame length in bytes.
    pub frame_len: Option<u16>,
    /// Whether write-to-read loopback is supported.
    pub loopback: bool,
    /// Whether hardware trigger is supported.
    pub hardware_trigger: bool,
    /// Whether a `SafeState` object is available.
    pub safe_state: bool,
    /// Maximum batch items per call (`None` = only memory-bounded).
    pub max_batch: Option<u32>,
    /// Whether native zero-copy bus slice paths are supported.
    pub zero_copy_slice: bool,
}

/// Capabilities declared by a driver.
#[derive(Clone, Debug, PartialEq)]
pub struct DriverCaps {
    /// Driver name (must match its registry name).
    pub driver_name: String,
    /// Driver protocol version; v0.1 uses `1`.
    pub protocol_version: u16,
    /// Channel types supported by the driver.
    pub supported_kinds: Vec<ChannelType>,
    /// Maximum number of concurrently open channels.
    pub max_channels: Option<u32>,
    /// Driver-level timestamp capabilities.
    pub timestamp: TimestampCaps,
    /// Whether the driver supports loopback.
    pub supports_loopback: bool,
    /// Whether the driver supports fault injection.
    pub supports_fault_injection: bool,
    /// Whether the driver supports recording.
    pub supports_recording: bool,
    /// Whether the driver supports safe state.
    pub supports_safe_state: bool,
    /// Platforms supported by the driver.
    pub platform: PlatformMask,
}

/// Expected direction for a channel type; `None` means unconstrained.
#[inline]
pub fn expected_direction(kind: &ChannelType) -> Option<Direction> {
    match kind {
        ChannelType::DigitalIn | ChannelType::AnalogIn | ChannelType::Counter => {
            Some(Direction::In)
        }
        ChannelType::DigitalOut | ChannelType::AnalogOut => Some(Direction::Out),
        ChannelType::Bus | ChannelType::Custom(_) => None,
    }
}

fn mismatch(
    operation: &'static str,
    capability: &'static str,
    expected: impl Into<std::sync::Arc<str>>,
    actual: impl Into<std::sync::Arc<str>>,
) -> IoError {
    IoError::unsupported(operation, capability, expected, actual)
}

/// Validates the driver-level compatibility of a configuration (configuration
/// structure, driver name, supported kinds, platform and protocol version).
pub fn validate_driver_compat(
    cfg: &crate::config::ChannelConfig,
    driver_caps: &DriverCaps,
) -> Result<(), IoError> {
    validate_config(cfg, &Limits::default())?;
    if driver_caps.protocol_version != 1 {
        return Err(mismatch(
            "open",
            "protocol_version",
            "1",
            driver_caps.protocol_version.to_string(),
        ));
    }
    if !driver_caps.platform.contains(PlatformMask::current()) {
        return Err(mismatch(
            "open",
            "platform",
            "current",
            format!("0x{:x}", PlatformMask::current().bits()),
        ));
    }
    if let Some(name) = &cfg.driver {
        if name != &driver_caps.driver_name {
            return Err(mismatch(
                "open",
                "driver",
                driver_caps.driver_name.clone(),
                name.clone(),
            ));
        }
    }
    let supported = driver_caps
        .supported_kinds
        .iter()
        .any(|kind| kind.matches(&cfg.kind));
    if !supported {
        return Err(mismatch(
            "open",
            "kind",
            format!("{:?}", driver_caps.supported_kinds),
            cfg.kind.to_string(),
        ));
    }
    if driver_caps.max_channels == Some(0) {
        return Err(mismatch("open", "max_channels", ">0", "0"));
    }
    if cfg.timestamp != TimestampSource::None
        && (!driver_caps.timestamp.supported
            || !driver_caps.timestamp.sources.contains(cfg.timestamp))
    {
        return Err(mismatch(
            "open",
            "timestamp",
            format!("source {}", cfg.timestamp),
            "unsupported",
        ));
    }
    if cfg.require_loopback && !driver_caps.supports_loopback {
        return Err(mismatch("open", "loopback", "true", "false"));
    }
    Ok(())
}

/// Validates configuration and channel capabilities according to DESIGN §4.3.
///
/// On any mismatch returns `UnsupportedCapability` carrying the
/// `capability`/`expected`/`actual` fields without modifying device state.
pub fn validate_compat(
    cfg: &crate::config::ChannelConfig,
    driver_caps: &DriverCaps,
    channel_caps: &ChannelCaps,
) -> Result<(), IoError> {
    validate_driver_compat(cfg, driver_caps)?;

    // Step 2: channel kind and direction.
    if !channel_caps.kind.matches(&cfg.kind) {
        return Err(mismatch(
            "open",
            "kind",
            cfg.kind.to_string(),
            channel_caps.kind.to_string(),
        ));
    }
    if let Some(expected) = expected_direction(&cfg.kind) {
        let loopback_ok = channel_caps.loopback && channel_caps.direction == Direction::InOut;
        if channel_caps.direction != expected && !loopback_ok {
            return Err(mismatch(
                "open",
                "direction",
                expected.as_str(),
                channel_caps.direction.as_str(),
            ));
        }
    }

    // Step 3: numeric specifications.
    if let Some(req) = cfg.range {
        match channel_caps.range {
            Some(caps_range) if caps_range.contains_range(&req) => {}
            other => {
                let actual = match other {
                    Some(r) => r.to_string(),
                    None => "none".to_string(),
                };
                return Err(mismatch("open", "range", req.to_string(), actual));
            }
        }
    }
    if let Some(req) = cfg.resolution_bits {
        match channel_caps.resolution_bits {
            Some(actual) if actual >= req => {}
            other => {
                let actual = match other {
                    Some(v) => v.to_string(),
                    None => "none".to_string(),
                };
                return Err(mismatch("open", "resolution_bits", req.to_string(), actual));
            }
        }
    }
    if let Some(req) = cfg.max_sample_rate_hz {
        match channel_caps.max_sample_rate_hz {
            Some(actual) if actual >= req => {}
            other => {
                let actual = match other {
                    Some(v) => v.to_string(),
                    None => "none".to_string(),
                };
                return Err(mismatch(
                    "open",
                    "max_sample_rate_hz",
                    req.to_string(),
                    actual,
                ));
            }
        }
    }
    if matches!(cfg.kind, ChannelType::Bus) && channel_caps.frame_len != cfg.frame_len {
        let expected = cfg
            .frame_len
            .map(|v| v.to_string())
            .unwrap_or_else(|| "none".to_string());
        let actual = channel_caps
            .frame_len
            .map(|v| v.to_string())
            .unwrap_or_else(|| "none".to_string());
        return Err(mismatch("open", "frame_len", expected, actual));
    }

    // Step 4: timestamps and features.
    if cfg.timestamp != TimestampSource::None
        && (!channel_caps.timestamp.supported
            || !channel_caps.timestamp.sources.contains(cfg.timestamp))
    {
        return Err(mismatch(
            "open",
            "timestamp",
            format!("source {}", cfg.timestamp),
            "unsupported",
        ));
    }
    if cfg.require_loopback && (!channel_caps.loopback || !driver_caps.supports_loopback) {
        return Err(mismatch(
            "open",
            "loopback",
            "true",
            channel_caps.loopback.to_string(),
        ));
    }
    if cfg.require_hardware_trigger && !channel_caps.hardware_trigger {
        return Err(mismatch("open", "hardware_trigger", "true", "false"));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn range_validation_and_contains() {
        assert!(Range::new(f64::NAN, 1.0).is_err());
        assert!(Range::new(0.0, f64::INFINITY).is_err());
        assert!(Range::new(1.0, 1.0).is_err());
        assert!(Range::new(2.0, 1.0).is_err());
        let r = Range::new(-1.0, 1.0).unwrap();
        assert!(r.contains(0.0));
        assert!(r.contains(-1.0));
        assert!(r.contains(1.0));
        assert!(!r.contains(1.0001));
        assert!(!r.contains(f64::NAN));
        assert!(r.contains_range(&Range::new(-0.5, 0.5).unwrap()));
        assert!(!r.contains_range(&Range::new(-2.0, 0.5).unwrap()));
        assert_eq!(r.to_string(), "[-1, 1]");
    }

    #[test]
    fn masks_and_parsing() {
        assert!(TimestampSourceMask::ALL.contains(TimestampSource::Virtual));
        assert!(TimestampSourceMask::ALL.contains(TimestampSource::None));
        assert!(!TimestampSourceMask::VIRTUAL.contains(TimestampSource::System));
        assert_eq!(
            TimestampSourceMask::VIRTUAL.union(TimestampSourceMask::SYSTEM),
            TimestampSourceMask::from_bits(0b011)
        );
        assert_eq!(
            PlatformMask::ALL.bits(),
            PlatformMask::LINUX.bits()
                | PlatformMask::WINDOWS.bits()
                | PlatformMask::MACOS.bits()
                | PlatformMask::OTHER.bits()
        );
        assert!(PlatformMask::ALL.contains(PlatformMask::current()));
        assert_eq!(
            ChannelType::parse("custom:foo"),
            Some(ChannelType::Custom("foo".into()))
        );
        assert_eq!(ChannelType::parse("custom:"), None);
        assert_eq!(ChannelType::parse("bus"), Some(ChannelType::Bus));
        assert_eq!(ChannelType::parse("nope"), None);
        assert_eq!(ChannelType::Custom("foo".into()).to_string(), "custom:foo");
        assert_eq!(ChannelType::AnalogIn.to_string(), "analog_in");
        assert_eq!(Direction::InOut.as_str(), "in_out");
    }
}
