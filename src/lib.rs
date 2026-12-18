//! # fh_io
//!
//! 硬件通道统一抽象与模拟后端（FastHIL 独立开源库）。
//!
//! `fh_io` provides a minimal, object-safe [`Driver`]/[`Channel`] abstraction
//! for digital, analog, counter, bus and custom channels, capability validation,
//! structured errors ([`IoError`]), a driver registry, deterministic simulated
//! backends (Loopback, Virtual with fault injection, Replay), recording,
//! scripted stimuli, an injectable clock, safe-state helpers and the FastHIL
//! `tracing` baseline.
//!
//! Requirements: `docs/PRD.md`; design: `docs/DESIGN.md`; contribution rules:
//! `AGENT.md`.
//!
//! ```no_run
//! use fh_io::{
//!     ChannelConfig, Driver, Fault, Range, Sample, SampleValue, SimBackend, SimDriver,
//!     VirtualConfig,
//! };
//! # fn main() -> Result<(), fh_io::IoError> {
//! let mut channel = SimDriver::new()
//!     .backend(SimBackend::Virtual(
//!         VirtualConfig::new()
//!             .initial(0.0)
//!             .fault(Fault::TimeoutOnRead { nth: 2 }),
//!     ))
//!     .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
//! channel.write(&Sample::new(SampleValue::Analog(3.3)))?;
//! let _sample = channel.read()?;
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(target_endian = "big")]
compile_error!("fh_io requires a little-endian target");

#[cfg(feature = "bench-support")]
pub mod bench_support;
pub mod caps;
pub mod channel;
pub mod clock;
pub mod config;
pub mod driver;
pub mod error;
pub mod registry;
pub mod safe_state;
pub mod sample;
pub mod sim;
pub mod tracing;

pub use caps::{
    expected_direction, validate_compat, validate_driver_compat, ChannelCaps, ChannelType,
    Direction, DriverCaps, PlatformMask, Range, TimestampCaps, TimestampSourceMask,
};
pub use channel::{BusRead, Channel};
pub use clock::{Clock, SystemClock, VirtualClock};
#[cfg(feature = "doc")]
pub use config::channel_config_from_doc;
pub use config::limits;
pub use config::{channel_config_from_kv, parse_kv, ChannelConfig, KeyValueConfig, Limits};
pub use driver::Driver;
pub use error::{ChannelId, ErrorCode, ErrorKind, IoError};
pub use registry::DriverRegistry;
pub use safe_state::SafeState;
pub use sample::{BusFrame, CustomSample, Sample, SampleValue, Timestamp, TimestampSource};
pub use sim::{
    decode_replay, kind_from_u8, kind_to_u8, LoopbackChannel, LoopbackConfig, RecordConfig,
    Recorder, ReplayChannel, ReplayConfig, ReplayData, ReplayMode, ReplayRecord, ReplaySource,
    Script, ScriptStep, SimBackend, SimDriver, TablePoint, TimeFn, VirtualChannel, VirtualConfig,
};
pub use sim::{
    Fault, RAW_CODE_EOF, RAW_CODE_FAULT_DISCONNECT, RAW_CODE_FAULT_INVALID_FRAME,
    RAW_CODE_FAULT_OUT_OF_RANGE, RAW_CODE_FAULT_TIMEOUT,
};
pub use tracing::{with_trace_context, TraceContext};

/// 当前库版本（与 `Cargo.toml` 一致）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
