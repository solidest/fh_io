//! Built-in simulated backends: Loopback, Virtual, Replay plus recording and
//! scripted stimuli (FR-06, FR-07).

pub mod loopback;
pub mod record;
pub mod replay;
pub mod script;
pub mod r#virtual;

use crate::caps::{
    expected_direction, validate_compat, ChannelCaps, ChannelType, Direction, DriverCaps,
    PlatformMask, Range, TimestampCaps,
};
use crate::channel::Channel;
use crate::clock::{Clock, SystemClock, VirtualClock};
use crate::config::{limits::MAX_FRAME_LEN, validate_config, ChannelConfig, Limits};
use crate::driver::Driver;
use crate::error::{ChannelId, ErrorKind, IoError};
use crate::sample::{SampleValue, Timestamp, TimestampSource};
use crate::tracing::{channel_trace_span, emit_channel_error, emit_channel_open};

pub use loopback::{LoopbackChannel, LoopbackConfig};
pub use r#virtual::{Fault, TablePoint, TimeFn, VirtualChannel, VirtualConfig};
pub use record::{RecordConfig, Recorder};
pub use replay::{
    decode_replay, kind_from_u8, kind_to_u8, ReplayChannel, ReplayConfig, ReplayData, ReplayMode,
    ReplayRecord, ReplaySource, REPLAY_FIXED_HEADER_LEN, REPLAY_MAGIC, REPLAY_VERSION,
};
pub use script::{Script, ScriptStep};

/// Raw code attached to simulated timeout faults.
pub const RAW_CODE_FAULT_TIMEOUT: i32 = 0x3001;
/// Raw code attached to simulated disconnect faults.
pub const RAW_CODE_FAULT_DISCONNECT: i32 = 0x3002;
/// Raw code attached to simulated out-of-range faults.
pub const RAW_CODE_FAULT_OUT_OF_RANGE: i32 = 0x3003;
/// Raw code attached to simulated invalid-frame faults.
pub const RAW_CODE_FAULT_INVALID_FRAME: i32 = 0x3004;
/// Raw code indicating end of replay/script data.
pub const RAW_CODE_EOF: i32 = 0x3005;

/// Selected simulated backend and its configuration.
#[derive(Clone, Debug, PartialEq)]
pub enum SimBackend {
    /// Write-to-read loopback backend.
    Loopback(LoopbackConfig),
    /// Virtual device backend with fault injection.
    Virtual(VirtualConfig),
    /// Replay backend.
    Replay(ReplayConfig),
}

impl Default for SimBackend {
    fn default() -> Self {
        SimBackend::Loopback(LoopbackConfig::default())
    }
}

/// Built-in simulated driver (`driver_name = "sim"`).
#[derive(Clone)]
pub struct SimDriver {
    clock: std::sync::Arc<dyn Clock>,
    backend: SimBackend,
}

impl Default for SimDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl SimDriver {
    /// Creates a simulated driver with a deterministic zero-origin
    /// `VirtualClock` and the default `Loopback` backend.
    pub fn new() -> Self {
        SimDriver {
            clock: std::sync::Arc::new(VirtualClock::new(0)),
            backend: SimBackend::default(),
        }
    }

    /// Injects a shared clock for deterministic timestamps.
    pub fn with_clock(mut self, clock: std::sync::Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Selects the simulated backend.
    pub fn backend(mut self, backend: SimBackend) -> Self {
        self.backend = backend;
        self
    }

    /// Opens a channel (delegates to `Driver::open`).
    pub fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError> {
        <Self as Driver>::open(self, cfg)
    }
}

/// Capabilities declared by the simulated driver.
pub fn sim_driver_caps() -> DriverCaps {
    DriverCaps {
        driver_name: "sim".to_string(),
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
        timestamp: TimestampCaps::FULL,
        supports_loopback: true,
        supports_fault_injection: true,
        supports_recording: true,
        supports_safe_state: true,
        platform: PlatformMask::ALL,
    }
}

impl Driver for SimDriver {
    fn driver_name(&self) -> &str {
        "sim"
    }

    fn capabilities(&self) -> DriverCaps {
        sim_driver_caps()
    }

    fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError> {
        let _driver_span = crate::tracing::driver_span("sim", "open");
        let _channel_span =
            crate::tracing::channel_lifecycle_span("sim", &cfg.channel, cfg.kind.name(), "open");
        match self.open_impl(cfg) {
            Ok(channel) => {
                emit_channel_open("sim", &cfg.channel, cfg.kind.name());
                Ok(channel)
            }
            Err(err) => {
                let err = attach_channel(err, "sim", &cfg.channel);
                if err.kind() == ErrorKind::UnsupportedCapability {
                    if let Some(capability) = err.capability() {
                        crate::tracing::emit_capability_mismatch(
                            "sim",
                            &cfg.channel,
                            capability,
                            err.expected().unwrap_or(""),
                            err.actual().unwrap_or(""),
                        );
                    }
                }
                emit_channel_error("sim", &cfg.channel, &err);
                Err(err)
            }
        }
    }
}

impl SimDriver {
    fn open_impl(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError> {
        validate_config(cfg, &Limits::default())?;
        let driver_caps = sim_driver_caps();
        let channel: Box<dyn Channel> = match &self.backend {
            SimBackend::Loopback(config) => Box::new(LoopbackChannel::open(
                cfg,
                self.clock.clone(),
                config.clone(),
                &driver_caps,
            )?),
            SimBackend::Virtual(config) => Box::new(VirtualChannel::open(
                cfg,
                self.clock.clone(),
                config.clone(),
                &driver_caps,
            )?),
            SimBackend::Replay(config) => Box::new(ReplayChannel::open(
                cfg,
                self.clock.clone(),
                config.clone(),
                &driver_caps,
            )?),
        };
        Ok(channel)
    }
}

fn attach_channel(err: IoError, driver: &str, channel: &str) -> IoError {
    if err.channel().is_some() {
        err
    } else {
        err.with_channel(ChannelId::new(driver, channel))
    }
}

/// Shared per-channel metadata.
pub(crate) struct ChannelMeta {
    pub driver: std::sync::Arc<str>,
    pub channel: std::sync::Arc<str>,
    pub kind: ChannelType,
    pub kind_name: &'static str,
    pub caps: ChannelCaps,
    pub timestamp: TimestampSource,
    pub clock: std::sync::Arc<dyn Clock>,
    pub system_clock: SystemClock,
    pub closed: bool,
}

impl ChannelMeta {
    pub(crate) fn new(
        cfg: &ChannelConfig,
        caps: ChannelCaps,
        clock: std::sync::Arc<dyn Clock>,
    ) -> Self {
        ChannelMeta {
            driver: std::sync::Arc::from("sim"),
            channel: std::sync::Arc::from(cfg.channel.as_str()),
            kind: cfg.kind.clone(),
            kind_name: cfg.kind.name(),
            caps,
            timestamp: cfg.timestamp,
            clock,
            system_clock: SystemClock::new(),
            closed: false,
        }
    }

    pub(crate) fn attach(&self, err: IoError) -> IoError {
        if err.channel().is_some() {
            err
        } else {
            err.with_channel(ChannelId::new(self.driver.clone(), self.channel.clone()))
        }
    }

    #[cold]
    pub(crate) fn fail(&self, err: IoError) -> IoError {
        let err = self.attach(err);
        emit_channel_error(&self.driver, &self.channel, &err);
        err
    }

    #[inline(always)]
    pub(crate) fn timestamp_now(&self) -> Option<Timestamp> {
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

    #[inline(always)]
    pub(crate) fn trace_span(&self, operation: &'static str) -> Option<crate::tracing::SpanGuard> {
        channel_trace_span(&self.driver, &self.channel, self.kind_name, operation)
    }
}

pub(crate) fn resolution_bits_for(kind: &ChannelType) -> Option<u8> {
    match kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => Some(1),
        ChannelType::AnalogIn | ChannelType::AnalogOut => Some(64),
        ChannelType::Counter => Some(64),
        ChannelType::Bus => Some(8),
        ChannelType::Custom(_) => None,
    }
}

pub(crate) fn default_value_for(kind: &ChannelType, frame_len: Option<u16>) -> SampleValue {
    match kind {
        ChannelType::Bus => {
            let len = frame_len.unwrap_or(0) as usize;
            SampleValue::Bus(crate::sample::BusFrame::new(0, vec![0u8; len]))
        }
        _ => SampleValue::default_for(kind),
    }
}

/// Validates a sample value against channel kind, range and frame length.
#[inline(always)]
pub(crate) fn validate_value(
    kind: &ChannelType,
    range: Option<Range>,
    frame_len: Option<u16>,
    value: &SampleValue,
    operation: &'static str,
) -> Result<(), IoError> {
    match (kind, value) {
        (ChannelType::DigitalIn | ChannelType::DigitalOut, SampleValue::Digital(_)) => Ok(()),
        (ChannelType::Counter, SampleValue::Counter(_)) => Ok(()),
        (ChannelType::AnalogIn | ChannelType::AnalogOut, SampleValue::Analog(v)) => {
            if !v.is_finite() {
                return Err(IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("analog sample must be finite"));
            }
            if let Some(r) = range {
                if !r.contains(*v) {
                    return Err(IoError::new(ErrorKind::OutOfRange, operation)
                        .with_detail("analog sample outside channel range"));
                }
            }
            Ok(())
        }
        (ChannelType::Bus, SampleValue::Bus(frame)) => {
            let expected = frame_len.unwrap_or(0) as usize;
            if frame.data.len() != expected {
                return Err(IoError::new(ErrorKind::InvalidFrame, operation)
                    .with_detail("bus frame length does not match frame_len"));
            }
            if frame.data.len() > MAX_FRAME_LEN {
                return Err(IoError::new(ErrorKind::InvalidFrame, operation)
                    .with_detail("bus frame exceeds MAX_FRAME_LEN"));
            }
            Ok(())
        }
        (ChannelType::Custom(name), SampleValue::Custom(custom)) => {
            if &custom.type_name != name {
                return Err(IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("custom sample type_name mismatch"));
            }
            if custom.data.len() > MAX_FRAME_LEN {
                return Err(IoError::new(ErrorKind::InvalidFrame, operation)
                    .with_detail("custom payload exceeds MAX_FRAME_LEN"));
            }
            Ok(())
        }
        _ => Err(IoError::new(ErrorKind::InvalidArgument, operation)
            .with_detail("sample value type does not match channel kind")),
    }
}

pub(crate) fn direction_for(kind: &ChannelType) -> Direction {
    expected_direction(kind).unwrap_or(Direction::InOut)
}

pub(crate) fn build_channel_caps(
    cfg: &ChannelConfig,
    direction: Direction,
    loopback: bool,
    hardware_trigger: bool,
    safe_state: bool,
) -> ChannelCaps {
    ChannelCaps {
        kind: cfg.kind.clone(),
        direction,
        resolution_bits: resolution_bits_for(&cfg.kind),
        range: match cfg.kind {
            ChannelType::AnalogIn | ChannelType::AnalogOut => cfg.range,
            _ => None,
        },
        max_sample_rate_hz: Some(u32::MAX),
        timestamp: TimestampCaps::FULL,
        frame_len: match cfg.kind {
            ChannelType::Bus => cfg.frame_len,
            _ => None,
        },
        loopback,
        hardware_trigger,
        safe_state,
        max_batch: None,
        zero_copy_slice: matches!(cfg.kind, ChannelType::Bus),
    }
}

pub(crate) fn compat_check(
    cfg: &ChannelConfig,
    driver_caps: &DriverCaps,
    caps: &ChannelCaps,
) -> Result<(), IoError> {
    validate_compat(cfg, driver_caps, caps)
}
