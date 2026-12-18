//! Example `fh_io` driver in the style of a vendor CAN/IO crate with no
//! hardware register model (WP2-2).
//!
//! The driver stores written samples in memory and returns them on read so the
//! same configuration can switch between the built-in `sim` driver and this
//! external-style driver by changing only the `driver` field.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use fh_io::caps::{
    expected_direction, validate_compat, validate_driver_compat, ChannelCaps, ChannelType,
    Direction, DriverCaps, PlatformMask, Range, TimestampCaps, TimestampSourceMask,
};
use fh_io::config::{validate_config, ChannelConfig, Limits};
use fh_io::error::{ChannelId, ErrorKind, IoError};
use fh_io::sample::{BusFrame, Sample, SampleValue, Timestamp, TimestampSource};
use fh_io::{BusRead, Channel, Clock, Driver, SafeState, SystemClock, VirtualClock};
use std::sync::Arc;

const DRIVER_NAME: &str = "vendor_can";

/// Example driver implementing [`fh_io::Driver`].
pub struct VendorCanDriver {
    clock: Arc<dyn Clock>,
}

impl VendorCanDriver {
    /// Creates a driver with a deterministic zero-origin virtual clock.
    pub fn new() -> Self {
        VendorCanDriver {
            clock: Arc::new(VirtualClock::new(0)),
        }
    }

    /// Injects a shared clock.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    fn driver_caps(&self) -> DriverCaps {
        DriverCaps {
            driver_name: DRIVER_NAME.to_string(),
            protocol_version: 1,
            supported_kinds: vec![
                ChannelType::DigitalIn,
                ChannelType::DigitalOut,
                ChannelType::AnalogIn,
                ChannelType::AnalogOut,
                ChannelType::Counter,
                ChannelType::Bus,
            ],
            max_channels: None,
            timestamp: TimestampCaps {
                supported: true,
                resolution_ns: Some(1),
                sources: TimestampSourceMask::ALL,
            },
            supports_loopback: true,
            supports_fault_injection: false,
            supports_recording: true,
            supports_safe_state: true,
            platform: PlatformMask::current(),
        }
    }
}

impl Default for VendorCanDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl Driver for VendorCanDriver {
    fn driver_name(&self) -> &str {
        DRIVER_NAME
    }

    fn capabilities(&self) -> DriverCaps {
        self.driver_caps()
    }

    fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError> {
        let _driver_span = fh_io::tracing::driver_span(DRIVER_NAME, "open");
        let _channel_span = fh_io::tracing::channel_lifecycle_span(
            DRIVER_NAME,
            &cfg.channel,
            cfg.kind.name(),
            "open",
        );
        match self.open_inner(cfg) {
            Ok(channel) => {
                fh_io::tracing::emit_channel_open(DRIVER_NAME, &cfg.channel, cfg.kind.name());
                Ok(Box::new(channel))
            }
            Err(err) => {
                let err = if err.channel().is_some() {
                    err
                } else {
                    err.with_channel(ChannelId::new(DRIVER_NAME, cfg.channel.clone()))
                };
                if err.kind() == ErrorKind::UnsupportedCapability {
                    if let Some(capability) = err.capability() {
                        fh_io::tracing::emit_capability_mismatch(
                            DRIVER_NAME,
                            &cfg.channel,
                            capability,
                            err.expected().unwrap_or(""),
                            err.actual().unwrap_or(""),
                        );
                    }
                }
                fh_io::tracing::emit_channel_error(DRIVER_NAME, &cfg.channel, &err);
                Err(err)
            }
        }
    }
}

impl VendorCanDriver {
    fn open_inner(&self, cfg: &ChannelConfig) -> Result<VendorCanChannel, IoError> {
        validate_config(cfg, &Limits::default())?;
        let driver_caps = self.driver_caps();
        validate_driver_compat(cfg, &driver_caps)?;
        let direction = crate::direction_or_inout(&cfg.kind);
        let caps = crate::build_caps(cfg, direction);
        validate_compat(cfg, &driver_caps, &caps)?;
        let initial = crate::initial_value(cfg, &caps);
        let safe_sample = crate::safe_sample(&cfg.kind, caps.range, caps.frame_len);
        Ok(VendorCanChannel {
            driver: Arc::from(DRIVER_NAME),
            channel: Arc::from(cfg.channel.as_str()),
            kind: cfg.kind.clone(),
            kind_name: cfg.kind.name(),
            caps,
            direction,
            timestamp: cfg.timestamp,
            clock: self.clock.clone(),
            system_clock: SystemClock::new(),
            initial,
            last: None,
            safe_sample,
            closed: false,
        })
    }
}

fn direction_or_inout(kind: &ChannelType) -> Direction {
    expected_direction(kind).unwrap_or(Direction::InOut)
}

fn build_caps(cfg: &ChannelConfig, direction: Direction) -> ChannelCaps {
    let resolution_bits = match cfg.kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => Some(1),
        ChannelType::AnalogIn | ChannelType::AnalogOut => Some(64),
        ChannelType::Counter => Some(64),
        ChannelType::Bus => Some(8),
        ChannelType::Custom(_) => None,
    };
    ChannelCaps {
        kind: cfg.kind.clone(),
        direction,
        resolution_bits,
        range: match cfg.kind {
            ChannelType::AnalogIn | ChannelType::AnalogOut => cfg.range,
            _ => None,
        },
        max_sample_rate_hz: Some(u32::MAX),
        timestamp: TimestampCaps {
            supported: true,
            resolution_ns: Some(1),
            sources: TimestampSourceMask::ALL,
        },
        frame_len: match cfg.kind {
            ChannelType::Bus => cfg.frame_len,
            _ => None,
        },
        loopback: direction != Direction::In,
        hardware_trigger: false,
        safe_state: true,
        max_batch: None,
        zero_copy_slice: matches!(cfg.kind, ChannelType::Bus),
    }
}

fn initial_value(cfg: &ChannelConfig, caps: &ChannelCaps) -> SampleValue {
    match &cfg.kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => SampleValue::Digital(false),
        ChannelType::AnalogIn | ChannelType::AnalogOut => {
            let value = match caps.range {
                Some(range) => range.min + (range.max - range.min) / 2.0,
                None => 0.0,
            };
            SampleValue::Analog(value)
        }
        ChannelType::Counter => SampleValue::Counter(0),
        ChannelType::Bus => {
            let len = caps.frame_len.unwrap_or(0) as usize;
            SampleValue::Bus(BusFrame::new(0, vec![0u8; len]))
        }
        ChannelType::Custom(name) => SampleValue::Custom(fh_io::CustomSample {
            type_name: name.clone(),
            data: Box::new([]),
        }),
    }
}

fn safe_sample(kind: &ChannelType, range: Option<Range>, frame_len: Option<u16>) -> Sample {
    let value = match kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => SampleValue::Digital(false),
        ChannelType::AnalogIn | ChannelType::AnalogOut => {
            let value = match range {
                Some(r) => r.min + (r.max - r.min) / 2.0,
                None => 0.0,
            };
            SampleValue::Analog(value)
        }
        ChannelType::Counter => SampleValue::Counter(0),
        ChannelType::Bus => {
            SampleValue::Bus(BusFrame::new(0, vec![0u8; frame_len.unwrap_or(0) as usize]))
        }
        ChannelType::Custom(name) => SampleValue::Custom(fh_io::CustomSample {
            type_name: name.clone(),
            data: Box::new([]),
        }),
    };
    Sample::new(value)
}

struct VendorCanChannel {
    driver: Arc<str>,
    channel: Arc<str>,
    kind: ChannelType,
    kind_name: &'static str,
    caps: ChannelCaps,
    direction: Direction,
    timestamp: TimestampSource,
    clock: Arc<dyn Clock>,
    system_clock: SystemClock,
    initial: SampleValue,
    last: Option<SampleValue>,
    safe_sample: Sample,
    closed: bool,
}

impl VendorCanChannel {
    fn trace(&self, operation: &'static str) -> Option<fh_io::tracing::SpanGuard> {
        fh_io::tracing::channel_trace_span(&self.driver, &self.channel, self.kind_name, operation)
    }

    fn fail(&self, err: IoError) -> IoError {
        let err = if err.channel().is_some() {
            err
        } else {
            err.with_channel(ChannelId::new(self.driver.clone(), self.channel.clone()))
        };
        fh_io::tracing::emit_channel_error(&self.driver, &self.channel, &err);
        err
    }

    fn timestamp_now(&self) -> Option<Timestamp> {
        match self.timestamp {
            TimestampSource::None => None,
            TimestampSource::Virtual => Some(Timestamp {
                ns: self.clock.now_ns(),
                source: TimestampSource::Virtual,
            }),
            TimestampSource::System => Some(Timestamp {
                ns: self.system_clock.now_ns(),
                source: TimestampSource::System,
            }),
            TimestampSource::Driver => Some(Timestamp {
                ns: self.clock.now_ns(),
                source: TimestampSource::Driver,
            }),
        }
    }

    fn validate(&self, value: &SampleValue, operation: &'static str) -> Result<(), IoError> {
        match (&self.kind, value) {
            (ChannelType::DigitalIn | ChannelType::DigitalOut, SampleValue::Digital(_)) => Ok(()),
            (ChannelType::Counter, SampleValue::Counter(_)) => Ok(()),
            (ChannelType::AnalogIn | ChannelType::AnalogOut, SampleValue::Analog(v)) => {
                if !v.is_finite() {
                    return Err(IoError::new(ErrorKind::InvalidArgument, operation)
                        .with_detail("analog sample must be finite"));
                }
                if let Some(r) = self.caps.range {
                    if !r.contains(*v) {
                        return Err(IoError::new(ErrorKind::OutOfRange, operation)
                            .with_detail("analog sample outside range"));
                    }
                }
                Ok(())
            }
            (ChannelType::Bus, SampleValue::Bus(frame)) => {
                if Some(frame.data.len()) != self.caps.frame_len.map(|v| v as usize) {
                    return Err(IoError::new(ErrorKind::InvalidFrame, operation)
                        .with_detail("bus frame length mismatch"));
                }
                Ok(())
            }
            _ => Err(IoError::new(ErrorKind::InvalidArgument, operation)
                .with_detail("sample type does not match channel kind")),
        }
    }

    fn read_inner(&mut self, operation: &'static str) -> Result<Sample, IoError> {
        if self.closed {
            return Err(IoError::new(ErrorKind::Closed, operation));
        }
        let value = if self.direction == Direction::In {
            self.initial.clone()
        } else {
            match &self.last {
                Some(last) => last.clone(),
                None => self.initial.clone(),
            }
        };
        let mut sample = Sample::new(value);
        sample.timestamp = self.timestamp_now();
        Ok(sample)
    }

    fn write_inner(&mut self, sample: &Sample, operation: &'static str) -> Result<(), IoError> {
        if self.closed {
            return Err(IoError::new(ErrorKind::Closed, operation));
        }
        if self.direction == Direction::In {
            return Err(IoError::unsupported(
                operation,
                "write",
                "output channel",
                "input",
            ));
        }
        self.validate(&sample.value, operation)?;
        self.last = Some(sample.value.clone());
        Ok(())
    }
}

impl Channel for VendorCanChannel {
    fn caps(&self) -> ChannelCaps {
        self.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        let operation = "read";
        let _span = self.trace(operation);
        match self.read_inner(operation) {
            Ok(sample) => Ok(sample),
            Err(err) => Err(self.fail(err)),
        }
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        let operation = "write";
        let _span = self.trace(operation);
        match self.write_inner(sample, operation) {
            Ok(()) => Ok(()),
            Err(err) => Err(self.fail(err)),
        }
    }

    fn read_batch(&mut self, out: &mut [Sample]) -> Result<usize, IoError> {
        let operation = "read_batch";
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        if out.len() > fh_io::limits::MAX_BATCH_ITEMS {
            return Err(self.fail(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("batch exceeds MAX_BATCH_ITEMS"),
            ));
        }
        let _span = self.trace(operation);
        let mut count = 0usize;
        for slot in out.iter_mut() {
            match self.read_inner(operation) {
                Ok(sample) => {
                    *slot = sample;
                    count += 1;
                }
                Err(err) => return Err(self.fail(err)),
            }
        }
        Ok(count)
    }

    fn write_batch(&mut self, samples: &[Sample]) -> Result<usize, IoError> {
        let operation = "write_batch";
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        if samples.len() > fh_io::limits::MAX_BATCH_ITEMS {
            return Err(self.fail(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("batch exceeds MAX_BATCH_ITEMS"),
            ));
        }
        let _span = self.trace(operation);
        let mut count = 0usize;
        for sample in samples {
            match self.write_inner(sample, operation) {
                Ok(()) => count += 1,
                Err(err) => return Err(self.fail(err)),
            }
        }
        Ok(count)
    }

    fn write_bus(&mut self, id: u32, payload: &[u8]) -> Result<(), IoError> {
        let operation = "write_bus";
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        if !matches!(self.kind, ChannelType::Bus) {
            return Err(self.fail(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.kind_name,
            )));
        }
        let _span = self.trace(operation);
        let sample = Sample::new(SampleValue::Bus(BusFrame::new(id, payload.to_vec())));
        match self.write_inner(&sample, operation) {
            Ok(()) => Ok(()),
            Err(err) => Err(self.fail(err)),
        }
    }

    fn read_bus_into(&mut self, out: &mut [u8]) -> Result<BusRead, IoError> {
        let operation = "read_bus_into";
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        if !matches!(self.kind, ChannelType::Bus) {
            return Err(self.fail(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.kind_name,
            )));
        }
        let _span = self.trace(operation);
        let sample = match self.read_inner(operation) {
            Ok(sample) => sample,
            Err(err) => return Err(self.fail(err)),
        };
        match sample.value {
            SampleValue::Bus(frame) => {
                if out.len() < frame.data.len() {
                    return Err(self.fail(
                        IoError::new(ErrorKind::InvalidArgument, operation)
                            .with_detail("buffer smaller than frame_len"),
                    ));
                }
                let len = frame.data.len();
                out[..len].copy_from_slice(&frame.data);
                Ok(BusRead {
                    frame_id: frame.id,
                    len,
                    timestamp: sample.timestamp,
                })
            }
            _ => Err(self.fail(IoError::unsupported(operation, "bus", "bus frame", "other"))),
        }
    }

    fn safe_state(&mut self) -> Option<&mut dyn SafeState> {
        if self.caps.safe_state {
            Some(self)
        } else {
            None
        }
    }

    fn close(&mut self) -> Result<(), IoError> {
        if !self.closed {
            let _span = fh_io::tracing::channel_lifecycle_span(
                &self.driver,
                &self.channel,
                self.kind_name,
                "close",
            );
            self.closed = true;
            fh_io::tracing::emit_channel_close(&self.driver, &self.channel, self.kind_name);
        }
        Ok(())
    }
}

impl Drop for VendorCanChannel {
    fn drop(&mut self) {
        self.closed = true;
    }
}

impl SafeState for VendorCanChannel {
    fn safe_output(&self) -> Option<&Sample> {
        if self.direction == Direction::In {
            None
        } else {
            Some(&self.safe_sample)
        }
    }

    fn enter_safe_state(&mut self) -> Result<(), IoError> {
        let operation = "safe_state";
        let _span = fh_io::tracing::channel_lifecycle_span(
            &self.driver,
            &self.channel,
            self.kind_name,
            operation,
        );
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        if self.direction == Direction::In {
            return Err(self.fail(IoError::unsupported(
                operation,
                "safe_state",
                "output channel",
                "input",
            )));
        }
        self.last = Some(self.safe_sample.value.clone());
        fh_io::tracing::emit_safe_state_applied(&self.driver, &self.channel);
        Ok(())
    }
}
