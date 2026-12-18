//! Sample values, timestamps, bus frames and custom samples (FR-01/FR-05).

use crate::caps::ChannelType;
use std::fmt;

/// Source of a read timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimestampSource {
    /// No timestamps are produced.
    None,
    /// Injected virtual clock (`Clock`).
    Virtual,
    /// System monotonic clock.
    System,
    /// Timestamp reported by the driver.
    Driver,
}

impl TimestampSource {
    /// Stable lower-case name used in configuration and tracing.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            TimestampSource::None => "none",
            TimestampSource::Virtual => "virtual",
            TimestampSource::System => "system",
            TimestampSource::Driver => "driver",
        }
    }

    /// Parses a timestamp source name.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(TimestampSource::None),
            "virtual" => Some(TimestampSource::Virtual),
            "system" => Some(TimestampSource::System),
            "driver" => Some(TimestampSource::Driver),
            _ => None,
        }
    }
}

impl fmt::Display for TimestampSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Monotonic timestamp in nanoseconds plus its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Timestamp {
    /// Nanoseconds according to `source`.
    pub ns: u64,
    /// Timestamp source.
    pub source: TimestampSource,
}

/// Fixed-length bus frame.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BusFrame {
    /// Frame identifier.
    pub id: u32,
    /// Frame payload; length must equal the channel `frame_len`.
    pub data: Box<[u8]>,
}

impl BusFrame {
    /// Creates a bus frame from any byte source.
    pub fn new(id: u32, data: impl Into<Box<[u8]>>) -> Self {
        BusFrame {
            id,
            data: data.into(),
        }
    }
}

/// Driver-defined custom sample payload.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CustomSample {
    /// Custom channel type name.
    pub type_name: String,
    /// Opaque payload bytes.
    pub data: Box<[u8]>,
}

/// Typed sample value.
#[derive(Clone, Debug, PartialEq)]
pub enum SampleValue {
    /// Digital level.
    Digital(bool),
    /// Analog value (must be finite and within the channel range).
    Analog(f64),
    /// Counter value.
    Counter(u64),
    /// Bus frame.
    Bus(BusFrame),
    /// Custom payload.
    Custom(CustomSample),
}

impl SampleValue {
    /// Stable name of the value variant.
    #[inline]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            SampleValue::Digital(_) => "digital",
            SampleValue::Analog(_) => "analog",
            SampleValue::Counter(_) => "counter",
            SampleValue::Bus(_) => "bus",
            SampleValue::Custom(_) => "custom",
        }
    }

    /// Default zero value for a channel type.
    pub fn default_for(kind: &ChannelType) -> Self {
        match kind {
            ChannelType::DigitalIn | ChannelType::DigitalOut => SampleValue::Digital(false),
            ChannelType::AnalogIn | ChannelType::AnalogOut => SampleValue::Analog(0.0),
            ChannelType::Counter => SampleValue::Counter(0),
            ChannelType::Bus => SampleValue::Bus(BusFrame::new(0, Vec::new())),
            ChannelType::Custom(name) => SampleValue::Custom(CustomSample {
                type_name: name.clone(),
                data: Box::new([]),
            }),
        }
    }
}

impl From<bool> for SampleValue {
    fn from(value: bool) -> Self {
        SampleValue::Digital(value)
    }
}

impl From<f64> for SampleValue {
    fn from(value: f64) -> Self {
        SampleValue::Analog(value)
    }
}

impl From<u64> for SampleValue {
    fn from(value: u64) -> Self {
        SampleValue::Counter(value)
    }
}

impl From<BusFrame> for SampleValue {
    fn from(value: BusFrame) -> Self {
        SampleValue::Bus(value)
    }
}

impl From<CustomSample> for SampleValue {
    fn from(value: CustomSample) -> Self {
        SampleValue::Custom(value)
    }
}

/// Sample value plus optional read timestamp.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// Value read or written.
    pub value: SampleValue,
    /// Optional timestamp; assigned on read according to the channel config.
    pub timestamp: Option<Timestamp>,
}

impl Sample {
    /// Creates a sample without a timestamp.
    pub fn new(value: SampleValue) -> Self {
        Sample {
            value,
            timestamp: None,
        }
    }

    /// Creates a sample with a timestamp.
    pub fn with_timestamp(value: SampleValue, timestamp: Timestamp) -> Self {
        Sample {
            value,
            timestamp: Some(timestamp),
        }
    }

    /// Convenience constructor returning the zero value for `kind`.
    pub fn default_for(kind: &ChannelType) -> Self {
        Sample::new(SampleValue::default_for(kind))
    }
}

impl From<SampleValue> for Sample {
    fn from(value: SampleValue) -> Self {
        Sample::new(value)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_source_roundtrip() {
        for source in [
            TimestampSource::None,
            TimestampSource::Virtual,
            TimestampSource::System,
            TimestampSource::Driver,
        ] {
            assert_eq!(TimestampSource::parse(source.as_str()), Some(source));
            assert_eq!(source.to_string(), source.as_str());
        }
        assert_eq!(TimestampSource::parse("other"), None);
    }

    #[test]
    fn default_samples_match_kinds() {
        assert_eq!(
            SampleValue::default_for(&ChannelType::DigitalIn),
            SampleValue::Digital(false)
        );
        assert_eq!(
            SampleValue::default_for(&ChannelType::AnalogOut),
            SampleValue::Analog(0.0)
        );
        assert_eq!(
            SampleValue::default_for(&ChannelType::Counter),
            SampleValue::Counter(0)
        );
        assert_eq!(
            SampleValue::default_for(&ChannelType::Bus),
            SampleValue::Bus(BusFrame::new(0, Vec::new()))
        );
    }

    #[test]
    fn value_conversions_and_kind_names() {
        assert_eq!(SampleValue::from(true).kind_name(), "digital");
        assert_eq!(SampleValue::from(1.5).kind_name(), "analog");
        assert_eq!(SampleValue::from(7u64).kind_name(), "counter");
        assert_eq!(
            SampleValue::from(BusFrame::new(1, vec![1])).kind_name(),
            "bus"
        );
        let custom = CustomSample {
            type_name: "x".into(),
            data: vec![1, 2].into_boxed_slice(),
        };
        assert_eq!(SampleValue::from(custom).kind_name(), "custom");
        let sample = Sample::with_timestamp(
            SampleValue::Digital(true),
            Timestamp {
                ns: 5,
                source: TimestampSource::Virtual,
            },
        );
        assert_eq!(sample.clone(), sample);
        assert!(sample.timestamp.is_some());
    }
}
