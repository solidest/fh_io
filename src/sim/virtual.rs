//! Virtual device backend with deterministic time functions and fault
//! injection (FR-06).

use super::script::{Script, ScriptStep};
use super::{
    build_channel_caps, compat_check, default_value_for, direction_for, validate_value,
    ChannelMeta, RAW_CODE_EOF, RAW_CODE_FAULT_DISCONNECT, RAW_CODE_FAULT_INVALID_FRAME,
    RAW_CODE_FAULT_OUT_OF_RANGE, RAW_CODE_FAULT_TIMEOUT,
};
use crate::caps::DriverCaps;
use crate::caps::{ChannelCaps, ChannelType, Direction};
use crate::channel::{BusRead, Channel};
use crate::clock::Clock;
use crate::config::limits::MAX_BATCH_ITEMS;
use crate::config::{ChannelConfig, Limits};
use crate::error::{ErrorKind, IoError};
use crate::safe_state::SafeState;
use crate::sample::{BusFrame, Sample, SampleValue};
use crate::tracing::{channel_lifecycle_span, emit_channel_close, emit_safe_state_applied};
use std::sync::Arc;

/// A point in a deterministic lookup table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TablePoint {
    /// Virtual time in nanoseconds (points must be strictly increasing).
    pub time_ns: u64,
    /// Value held from this time until the next point.
    pub value: f64,
}

/// Deterministic time function evaluated at `clock.now_ns()`.
#[derive(Clone, Debug, PartialEq)]
pub enum TimeFn {
    /// Constant value.
    Constant(f64),
    /// `offset + slope * t_seconds`.
    Linear {
        /// Slope per second.
        slope: f64,
        /// Offset at `t = 0`.
        offset: f64,
    },
    /// `amplitude * sin(2 * pi * frequency_hz * t_seconds + phase_rad)`.
    Sine {
        /// Peak amplitude.
        amplitude: f64,
        /// Frequency in Hz.
        frequency_hz: f64,
        /// Phase offset in radians.
        phase_rad: f64,
    },
    /// Piecewise-constant table; before the first point the first value is used.
    Table(Vec<TablePoint>),
}

impl TimeFn {
    /// Validates parameters and table ordering.
    pub fn validate(&self) -> Result<(), IoError> {
        let bad =
            || IoError::new(ErrorKind::Config, "open").with_detail("invalid time_fn parameters");
        match self {
            TimeFn::Constant(v) => {
                if v.is_finite() {
                    Ok(())
                } else {
                    Err(bad())
                }
            }
            TimeFn::Linear { slope, offset } => {
                if slope.is_finite() && offset.is_finite() {
                    Ok(())
                } else {
                    Err(bad())
                }
            }
            TimeFn::Sine {
                amplitude,
                frequency_hz,
                phase_rad,
            } => {
                if amplitude.is_finite() && frequency_hz.is_finite() && phase_rad.is_finite() {
                    Ok(())
                } else {
                    Err(bad())
                }
            }
            TimeFn::Table(points) => {
                if points.is_empty() {
                    return Err(bad());
                }
                let mut prev: Option<u64> = None;
                for point in points {
                    if !point.value.is_finite() {
                        return Err(bad());
                    }
                    if let Some(p) = prev {
                        if point.time_ns <= p {
                            return Err(bad());
                        }
                    }
                    prev = Some(point.time_ns);
                }
                Ok(())
            }
        }
    }

    /// Deterministically evaluates the function at virtual time `t_ns`.
    pub fn eval(&self, t_ns: u64) -> f64 {
        let t_sec = t_ns as f64 / 1_000_000_000.0;
        match self {
            TimeFn::Constant(v) => *v,
            TimeFn::Linear { slope, offset } => offset + slope * t_sec,
            TimeFn::Sine {
                amplitude,
                frequency_hz,
                phase_rad,
            } => {
                let omega = 2.0 * std::f64::consts::PI * frequency_hz;
                amplitude * (omega * t_sec + phase_rad).sin()
            }
            TimeFn::Table(points) => {
                let mut value = points.first().map(|p| p.value).unwrap_or(0.0);
                for point in points {
                    if point.time_ns <= t_ns {
                        value = point.value;
                    } else {
                        break;
                    }
                }
                value
            }
        }
    }
}

/// Fault injected into a virtual channel (deterministic, 1-based counters).
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// The `nth` read fails with `Timeout`.
    TimeoutOnRead {
        /// 1-based read index.
        nth: u32,
    },
    /// The `nth` write fails with `Timeout`.
    TimeoutOnWrite {
        /// 1-based write index.
        nth: u32,
    },
    /// After more than `ops` total operations the channel stays disconnected.
    DisconnectAfter {
        /// Number of operations that succeed before disconnect.
        ops: u32,
    },
    /// The `nth` read/write fails with `OutOfRange` when `value` is out of range.
    OutOfRange {
        /// 1-based read/write index.
        nth: u32,
        /// Injected out-of-range value.
        value: f64,
    },
    /// The `nth` bus read fails with `InvalidFrame`.
    InvalidFrame {
        /// 1-based bus read index.
        nth: u32,
        /// Simulated invalid payload (cold-path diagnostic only).
        payload: Vec<u8>,
    },
}

/// Configuration for the virtual backend.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VirtualConfig {
    /// Initial value returned before any write / absence of other sources.
    pub initial: Option<SampleValue>,
    /// Constant value returned on every read (mutually exclusive with `time_fn`).
    pub static_value: Option<SampleValue>,
    /// Time function evaluated on read (mutually exclusive with `static_value`/`script`).
    pub time_fn: Option<TimeFn>,
    /// Faults injected by operation index.
    pub faults: Vec<Fault>,
    /// Optional safe output sample (FR-08).
    pub safe_state: Option<SampleValue>,
    /// Optional scripted input sequence.
    pub script: Option<Script>,
}

impl VirtualConfig {
    /// Creates an empty virtual configuration.
    pub fn new() -> Self {
        VirtualConfig::default()
    }

    /// Sets the initial value.
    pub fn initial(mut self, value: impl Into<SampleValue>) -> Self {
        self.initial = Some(value.into());
        self
    }

    /// Sets the constant value returned on every read.
    pub fn static_value(mut self, value: impl Into<SampleValue>) -> Self {
        self.static_value = Some(value.into());
        self
    }

    /// Sets the time function.
    pub fn time_fn(mut self, time_fn: TimeFn) -> Self {
        self.time_fn = Some(time_fn);
        self
    }

    /// Appends a fault.
    pub fn fault(mut self, fault: Fault) -> Self {
        self.faults.push(fault);
        self
    }

    /// Replaces the fault list.
    pub fn faults(mut self, faults: Vec<Fault>) -> Self {
        self.faults = faults;
        self
    }

    /// Sets the safe output sample.
    pub fn safe_state(mut self, value: impl Into<SampleValue>) -> Self {
        self.safe_state = Some(value.into());
        self
    }

    /// Sets the scripted input sequence.
    pub fn script(mut self, script: Script) -> Self {
        self.script = Some(script);
        self
    }
}

/// Virtual channel instance.
pub struct VirtualChannel {
    meta: ChannelMeta,
    direction: Direction,
    initial: SampleValue,
    static_value: Option<SampleValue>,
    time_fn: Option<TimeFn>,
    script: Option<Script>,
    script_cursor: usize,
    faults: Vec<Fault>,
    last_written: Option<SampleValue>,
    read_ops: u32,
    write_ops: u32,
    total_ops: u32,
    disconnected: bool,
    safe_sample: Option<Sample>,
}

impl VirtualChannel {
    pub(crate) fn open(
        cfg: &ChannelConfig,
        clock: Arc<dyn Clock>,
        config: VirtualConfig,
        driver_caps: &DriverCaps,
    ) -> Result<Self, IoError> {
        if matches!(cfg.kind, ChannelType::Custom(_)) {
            return Err(IoError::unsupported(
                "open",
                "kind",
                "builtin channel type",
                cfg.kind.to_string(),
            ));
        }
        let limits = Limits::default();
        if config.faults.len() > limits.max_faults_per_channel {
            return Err(IoError::new(ErrorKind::ResourceLimit, "open")
                .with_detail("faults exceed MAX_FAULTS_PER_CHANNEL"));
        }
        if let Some(script) = &config.script {
            if script.len() > limits.max_script_steps {
                return Err(IoError::new(ErrorKind::ResourceLimit, "open")
                    .with_detail("script exceeds MAX_SCRIPT_STEPS"));
            }
        }
        if config.static_value.is_some() && config.time_fn.is_some() {
            return Err(IoError::new(ErrorKind::Config, "open")
                .with_detail("static_value and time_fn are mutually exclusive"));
        }
        if config.script.is_some() && config.time_fn.is_some() {
            return Err(IoError::new(ErrorKind::Config, "open")
                .with_detail("script and time_fn are mutually exclusive"));
        }
        if config.script.is_some() && config.static_value.is_some() {
            return Err(IoError::new(ErrorKind::Config, "open")
                .with_detail("script and static_value are mutually exclusive"));
        }
        if let Some(time_fn) = &config.time_fn {
            if !matches!(cfg.kind, ChannelType::AnalogIn | ChannelType::AnalogOut) {
                return Err(IoError::unsupported(
                    "open",
                    "time_fn",
                    "analog channel",
                    cfg.kind.to_string(),
                ));
            }
            time_fn.validate()?;
        }
        let initial = match &config.initial {
            Some(value) => {
                validate_value(&cfg.kind, cfg.range, cfg.frame_len, value, "open")?;
                value.clone()
            }
            None => default_value_for(&cfg.kind, cfg.frame_len),
        };
        if let Some(value) = &config.static_value {
            validate_value(&cfg.kind, cfg.range, cfg.frame_len, value, "open")?;
        }
        if let Some(script) = &config.script {
            for step in script.steps() {
                validate_value(
                    &cfg.kind,
                    cfg.range,
                    cfg.frame_len,
                    &step.sample.value,
                    "open",
                )?;
            }
        }
        let safe_sample = match &config.safe_state {
            Some(value) => {
                validate_value(&cfg.kind, cfg.range, cfg.frame_len, value, "open")?;
                Some(Sample::new(value.clone()))
            }
            None => None,
        };
        let direction = direction_for(&cfg.kind);
        let caps: ChannelCaps =
            build_channel_caps(cfg, direction, false, false, safe_sample.is_some());
        compat_check(cfg, driver_caps, &caps)?;
        Ok(VirtualChannel {
            meta: ChannelMeta::new(cfg, caps, clock),
            direction,
            initial,
            static_value: config.static_value,
            time_fn: config.time_fn,
            script: config.script,
            script_cursor: 0,
            faults: config.faults,
            last_written: None,
            read_ops: 0,
            write_ops: 0,
            total_ops: 0,
            disconnected: false,
            safe_sample,
        })
    }

    fn is_out_of_range(&self, value: f64) -> bool {
        match self.meta.caps.range {
            Some(r) => !r.contains(value),
            None => false,
        }
    }

    fn eval_disconnect(&mut self, operation: &'static str) -> Result<(), IoError> {
        for fault in &self.faults {
            if let Fault::DisconnectAfter { ops } = fault {
                if self.total_ops > *ops {
                    self.disconnected = true;
                    return Err(IoError::new(ErrorKind::Disconnected, operation)
                        .with_raw_code(RAW_CODE_FAULT_DISCONNECT));
                }
            }
        }
        Ok(())
    }

    fn next_script_value(
        &mut self,
        operation: &'static str,
    ) -> Result<Option<SampleValue>, IoError> {
        let cursor = self.script_cursor;
        let step: Option<ScriptStep> = match &self.script {
            Some(script) => match script.steps().get(cursor) {
                Some(step) => Some(step.clone()),
                None => {
                    return Err(
                        IoError::new(ErrorKind::Timeout, operation).with_raw_code(RAW_CODE_EOF)
                    );
                }
            },
            None => None,
        };
        match step {
            Some(step) => {
                if let Some(at) = step.at_ns {
                    if self.meta.clock.now_ns() < at {
                        return Err(IoError::new(ErrorKind::Timeout, operation));
                    }
                }
                self.script_cursor = cursor.saturating_add(1);
                Ok(Some(step.sample.value))
            }
            None => Ok(None),
        }
    }

    fn read_inner(&mut self, operation: &'static str) -> Result<Sample, IoError> {
        if self.meta.closed {
            return Err(IoError::new(ErrorKind::Closed, operation));
        }
        if self.disconnected {
            return Err(IoError::new(ErrorKind::Disconnected, operation)
                .with_raw_code(RAW_CODE_FAULT_DISCONNECT));
        }
        self.read_ops = self.read_ops.saturating_add(1);
        self.total_ops = self.total_ops.saturating_add(1);
        self.eval_disconnect(operation)?;
        let read_ops = self.read_ops;
        let is_bus = matches!(self.meta.kind, ChannelType::Bus);
        for fault in &self.faults {
            match fault {
                Fault::TimeoutOnRead { nth } if read_ops == *nth => {
                    return Err(IoError::new(ErrorKind::Timeout, operation)
                        .with_raw_code(RAW_CODE_FAULT_TIMEOUT));
                }
                Fault::OutOfRange { nth, value }
                    if read_ops == *nth && self.is_out_of_range(*value) =>
                {
                    return Err(IoError::new(ErrorKind::OutOfRange, operation)
                        .with_raw_code(RAW_CODE_FAULT_OUT_OF_RANGE));
                }
                Fault::InvalidFrame { nth, .. } if is_bus && read_ops == *nth => {
                    return Err(IoError::new(ErrorKind::InvalidFrame, operation)
                        .with_raw_code(RAW_CODE_FAULT_INVALID_FRAME));
                }
                _ => {}
            }
        }
        let value = if let Some(value) = &self.static_value {
            value.clone()
        } else if let Some(time_fn) = &self.time_fn {
            let v = time_fn.eval(self.meta.clock.now_ns());
            let evaluated = SampleValue::Analog(v);
            validate_value(
                &self.meta.kind,
                self.meta.caps.range,
                self.meta.caps.frame_len,
                &evaluated,
                operation,
            )?;
            evaluated
        } else if self.script.is_some() {
            match self.next_script_value(operation)? {
                Some(value) => value,
                None => self.initial.clone(),
            }
        } else if self.direction == Direction::In {
            self.initial.clone()
        } else {
            match &self.last_written {
                Some(value) => value.clone(),
                None => self.initial.clone(),
            }
        };
        let mut sample = Sample::new(value);
        sample.timestamp = self.meta.timestamp_now();
        Ok(sample)
    }

    fn write_inner(&mut self, sample: &Sample, operation: &'static str) -> Result<(), IoError> {
        if self.meta.closed {
            return Err(IoError::new(ErrorKind::Closed, operation));
        }
        if self.disconnected {
            return Err(IoError::new(ErrorKind::Disconnected, operation)
                .with_raw_code(RAW_CODE_FAULT_DISCONNECT));
        }
        if self.direction == Direction::In {
            return Err(IoError::unsupported(
                operation,
                "write",
                "output channel",
                "input",
            ));
        }
        self.write_ops = self.write_ops.saturating_add(1);
        self.total_ops = self.total_ops.saturating_add(1);
        self.eval_disconnect(operation)?;
        let write_ops = self.write_ops;
        for fault in &self.faults {
            match fault {
                Fault::TimeoutOnWrite { nth } if write_ops == *nth => {
                    return Err(IoError::new(ErrorKind::Timeout, operation)
                        .with_raw_code(RAW_CODE_FAULT_TIMEOUT));
                }
                Fault::OutOfRange { nth, value }
                    if write_ops == *nth && self.is_out_of_range(*value) =>
                {
                    return Err(IoError::new(ErrorKind::OutOfRange, operation)
                        .with_raw_code(RAW_CODE_FAULT_OUT_OF_RANGE));
                }
                _ => {}
            }
        }
        validate_value(
            &self.meta.kind,
            self.meta.caps.range,
            self.meta.caps.frame_len,
            &sample.value,
            operation,
        )?;
        self.last_written = Some(sample.value.clone());
        Ok(())
    }

    fn read_bus_into_inner(
        &mut self,
        out: &mut [u8],
        operation: &'static str,
    ) -> Result<BusRead, IoError> {
        if !matches!(self.meta.kind, ChannelType::Bus) {
            return Err(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.meta.kind_name,
            ));
        }
        let expected = self.meta.caps.frame_len.unwrap_or(0) as usize;
        if out.len() < expected {
            return Err(IoError::new(ErrorKind::InvalidArgument, operation)
                .with_detail("buffer smaller than frame_len"));
        }
        let sample = self.read_inner(operation)?;
        match sample.value {
            SampleValue::Bus(frame) => {
                let len = frame.data.len();
                out[..len].copy_from_slice(&frame.data);
                Ok(BusRead {
                    frame_id: frame.id,
                    len,
                    timestamp: self.meta.timestamp_now(),
                })
            }
            other => Err(IoError::unsupported(
                operation,
                "bus",
                "bus frame",
                other.kind_name(),
            )),
        }
    }
}

impl Channel for VirtualChannel {
    fn caps(&self) -> ChannelCaps {
        self.meta.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        let operation = "read";
        let _span = self.meta.trace_span(operation);
        match self.read_inner(operation) {
            Ok(sample) => Ok(sample),
            Err(err) => Err(self.meta.fail(err)),
        }
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        let operation = "write";
        let _span = self.meta.trace_span(operation);
        match self.write_inner(sample, operation) {
            Ok(()) => Ok(()),
            Err(err) => Err(self.meta.fail(err)),
        }
    }

    fn read_batch(&mut self, out: &mut [Sample]) -> Result<usize, IoError> {
        let operation = "read_batch";
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        if out.len() > MAX_BATCH_ITEMS {
            let err = self.meta.attach(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("batch exceeds MAX_BATCH_ITEMS"),
            );
            return Err(self.meta.fail(err));
        }
        let _span = self.meta.trace_span(operation);
        let mut count = 0usize;
        for slot in out.iter_mut() {
            match self.read_inner(operation) {
                Ok(sample) => {
                    *slot = sample;
                    count += 1;
                }
                Err(err)
                    if err.kind() == ErrorKind::Timeout && err.raw_code() == Some(RAW_CODE_EOF) =>
                {
                    break;
                }
                Err(err) => return Err(self.meta.fail(err)),
            }
        }
        Ok(count)
    }

    fn write_batch(&mut self, samples: &[Sample]) -> Result<usize, IoError> {
        let operation = "write_batch";
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        if samples.len() > MAX_BATCH_ITEMS {
            let err = self.meta.attach(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("batch exceeds MAX_BATCH_ITEMS"),
            );
            return Err(self.meta.fail(err));
        }
        let _span = self.meta.trace_span(operation);
        let mut count = 0usize;
        for sample in samples {
            match self.write_inner(sample, operation) {
                Ok(()) => count += 1,
                Err(err) => return Err(self.meta.fail(err)),
            }
        }
        Ok(count)
    }

    fn write_bus(&mut self, id: u32, payload: &[u8]) -> Result<(), IoError> {
        let operation = "write_bus";
        if !matches!(self.meta.kind, ChannelType::Bus) {
            let err = self.meta.attach(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.meta.kind_name,
            ));
            return Err(self.meta.fail(err));
        }
        let expected = self.meta.caps.frame_len.unwrap_or(0) as usize;
        if payload.len() != expected {
            let err = self.meta.attach(
                IoError::new(ErrorKind::InvalidFrame, operation)
                    .with_detail("payload length does not match frame_len"),
            );
            return Err(self.meta.fail(err));
        }
        let sample = Sample::new(SampleValue::Bus(BusFrame::new(id, payload.to_vec())));
        let _span = self.meta.trace_span(operation);
        match self.write_inner(&sample, operation) {
            Ok(()) => Ok(()),
            Err(err) => Err(self.meta.fail(err)),
        }
    }

    fn read_bus_into(&mut self, out: &mut [u8]) -> Result<BusRead, IoError> {
        let operation = "read_bus_into";
        let _span = self.meta.trace_span(operation);
        match self.read_bus_into_inner(out, operation) {
            Ok(read) => Ok(read),
            Err(err) => Err(self.meta.fail(err)),
        }
    }

    fn safe_state(&mut self) -> Option<&mut dyn SafeState> {
        if self.meta.caps.safe_state {
            Some(self)
        } else {
            None
        }
    }

    fn close(&mut self) -> Result<(), IoError> {
        if !self.meta.closed {
            let _span = channel_lifecycle_span(
                &self.meta.driver,
                &self.meta.channel,
                self.meta.kind_name,
                "close",
            );
            self.meta.closed = true;
            emit_channel_close(&self.meta.driver, &self.meta.channel, self.meta.kind_name);
        }
        Ok(())
    }
}

impl Drop for VirtualChannel {
    fn drop(&mut self) {
        self.meta.closed = true;
    }
}

impl SafeState for VirtualChannel {
    fn safe_output(&self) -> Option<&Sample> {
        if self.direction == Direction::In {
            None
        } else {
            self.safe_sample.as_ref()
        }
    }

    fn enter_safe_state(&mut self) -> Result<(), IoError> {
        let operation = "safe_state";
        let _span = channel_lifecycle_span(
            &self.meta.driver,
            &self.meta.channel,
            self.meta.kind_name,
            operation,
        );
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        if self.direction == Direction::In {
            let err = self.meta.attach(IoError::unsupported(
                operation,
                "safe_state",
                "output channel",
                "input",
            ));
            return Err(self.meta.fail(err));
        }
        let safe = match &self.safe_sample {
            Some(sample) => sample.value.clone(),
            None => {
                let err = self.meta.attach(IoError::unsupported(
                    operation,
                    "safe_state",
                    "configured safe output",
                    "none",
                ));
                return Err(self.meta.fail(err));
            }
        };
        self.last_written = Some(safe);
        self.static_value = None;
        self.time_fn = None;
        self.script = None;
        emit_safe_state_applied(&self.meta.driver, &self.meta.channel);
        Ok(())
    }
}
