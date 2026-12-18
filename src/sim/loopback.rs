//! Loopback simulated backend: writes are read back (optionally inverted).

use super::{build_channel_caps, compat_check, default_value_for, validate_value, ChannelMeta};
use crate::caps::DriverCaps;
use crate::caps::{ChannelCaps, ChannelType, Direction, Range};
use crate::channel::{BusRead, Channel};
use crate::clock::Clock;
use crate::config::limits::MAX_BATCH_ITEMS;
use crate::config::ChannelConfig;
use crate::error::{ErrorKind, IoError};
use crate::sample::{BusFrame, Sample, SampleValue};
use crate::tracing::{channel_lifecycle_span, emit_channel_close};
use std::sync::Arc;

/// Configuration for the loopback backend.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoopbackConfig {
    /// Invert values between write and read.
    pub invert: bool,
    /// Initial value returned before any write.
    pub initial: Option<SampleValue>,
}

impl LoopbackConfig {
    /// Creates a default loopback configuration (no inversion, zero initial).
    pub fn new() -> Self {
        LoopbackConfig::default()
    }

    /// Enables or disables inversion.
    pub fn invert(mut self, invert: bool) -> Self {
        self.invert = invert;
        self
    }

    /// Sets the initial value returned before the first write.
    pub fn initial(mut self, value: impl Into<SampleValue>) -> Self {
        self.initial = Some(value.into());
        self
    }
}

/// Loopback channel instance.
pub struct LoopbackChannel {
    meta: ChannelMeta,
    invert: bool,
    initial: Sample,
    last: Option<Sample>,
    #[cfg(feature = "bench-support")]
    trace_enabled: bool,
}

impl LoopbackChannel {
    pub(crate) fn open(
        cfg: &ChannelConfig,
        clock: Arc<dyn Clock>,
        config: LoopbackConfig,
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
        if config.invert && matches!(cfg.kind, ChannelType::Counter | ChannelType::Bus) {
            return Err(IoError::unsupported("open", "invert", "false", "true"));
        }
        let initial_value = match &config.initial {
            Some(value) => {
                validate_value(&cfg.kind, cfg.range, cfg.frame_len, value, "open")?;
                value.clone()
            }
            None => default_value_for(&cfg.kind, cfg.frame_len),
        };
        let caps: ChannelCaps = build_channel_caps(cfg, Direction::InOut, true, false, false);
        compat_check(cfg, driver_caps, &caps)?;
        Ok(LoopbackChannel {
            meta: ChannelMeta::new(cfg, caps, clock),
            invert: config.invert,
            initial: Sample::new(initial_value),
            last: None,
            #[cfg(feature = "bench-support")]
            trace_enabled: true,
        })
    }

    #[inline(always)]
    fn trace_span(&self, operation: &'static str) -> Option<crate::tracing::SpanGuard> {
        #[cfg(feature = "bench-support")]
        {
            if !self.trace_enabled {
                return None;
            }
        }
        self.meta.trace_span(operation)
    }

    #[cfg(feature = "bench-support")]
    pub(crate) fn set_trace_enabled(&mut self, enabled: bool) {
        self.trace_enabled = enabled;
    }

    #[inline(always)]
    fn invert_value(&self, value: &mut SampleValue) -> Result<(), IoError> {
        if !self.invert {
            return Ok(());
        }
        match value {
            SampleValue::Digital(b) => {
                *b = !*b;
                Ok(())
            }
            SampleValue::Analog(v) => {
                let mirrored = match self.meta.caps.range {
                    Some(r) => r.min + r.max - *v,
                    None => -*v,
                };
                let r: Option<Range> = self.meta.caps.range;
                validate_value(
                    &self.meta.kind,
                    r,
                    self.meta.caps.frame_len,
                    &SampleValue::Analog(mirrored),
                    "write",
                )?;
                *v = mirrored;
                Ok(())
            }
            _ => Err(IoError::unsupported("write", "invert", "false", "true")),
        }
    }
}

impl Channel for LoopbackChannel {
    fn caps(&self) -> ChannelCaps {
        self.meta.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        let operation = "read";
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        let _span = self.trace_span(operation);
        let mut sample = match &self.last {
            Some(last) => last.clone(),
            None => self.initial.clone(),
        };
        sample.timestamp = self.meta.timestamp_now();
        Ok(sample)
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        let operation = "write";
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        let _span = self.trace_span(operation);
        if let Err(err) = validate_value(
            &self.meta.kind,
            self.meta.caps.range,
            self.meta.caps.frame_len,
            &sample.value,
            operation,
        ) {
            return Err(self.meta.fail(err));
        }
        let mut value = sample.value.clone();
        if let Err(err) = self.invert_value(&mut value) {
            return Err(self.meta.fail(err));
        }
        self.last = Some(Sample::new(value));
        Ok(())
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
        let _span = self.trace_span(operation);
        for slot in out.iter_mut() {
            let mut sample = match &self.last {
                Some(last) => last.clone(),
                None => self.initial.clone(),
            };
            sample.timestamp = self.meta.timestamp_now();
            *slot = sample;
        }
        Ok(out.len())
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
        let _span = self.trace_span(operation);
        // Validate and transform everything before mutating state.
        for sample in samples {
            if let Err(err) = validate_value(
                &self.meta.kind,
                self.meta.caps.range,
                self.meta.caps.frame_len,
                &sample.value,
                operation,
            ) {
                return Err(self.meta.fail(err));
            }
            let mut value = sample.value.clone();
            if let Err(err) = self.invert_value(&mut value) {
                return Err(self.meta.fail(err));
            }
        }
        if let Some(last) = samples.last() {
            let mut value = last.value.clone();
            if let Err(err) = self.invert_value(&mut value) {
                return Err(self.meta.fail(err));
            }
            self.last = Some(Sample::new(value));
        }
        Ok(samples.len())
    }

    fn write_bus(&mut self, id: u32, payload: &[u8]) -> Result<(), IoError> {
        let operation = "write_bus";
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        if !matches!(self.meta.kind, ChannelType::Bus) {
            let err = self.meta.attach(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.meta.kind_name,
            ));
            return Err(self.meta.fail(err));
        }
        let _span = self.trace_span(operation);
        let expected = self.meta.caps.frame_len.unwrap_or(0) as usize;
        if payload.len() != expected {
            let err = self.meta.attach(
                IoError::new(ErrorKind::InvalidFrame, operation)
                    .with_detail("payload length does not match frame_len"),
            );
            return Err(self.meta.fail(err));
        }
        self.last = Some(Sample::new(SampleValue::Bus(BusFrame::new(
            id,
            payload.to_vec(),
        ))));
        Ok(())
    }

    fn read_bus_into(&mut self, out: &mut [u8]) -> Result<BusRead, IoError> {
        let operation = "read_bus_into";
        if self.meta.closed {
            let err = self.meta.attach(IoError::new(ErrorKind::Closed, operation));
            return Err(self.meta.fail(err));
        }
        if !matches!(self.meta.kind, ChannelType::Bus) {
            let err = self.meta.attach(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.meta.kind_name,
            ));
            return Err(self.meta.fail(err));
        }
        let _span = self.trace_span(operation);
        let expected = self.meta.caps.frame_len.unwrap_or(0) as usize;
        if out.len() < expected {
            let err = self.meta.attach(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("buffer smaller than frame_len"),
            );
            return Err(self.meta.fail(err));
        }
        let sample = match &self.last {
            Some(last) => last.clone(),
            None => self.initial.clone(),
        };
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
            other => Err(self.meta.fail(IoError::unsupported(
                operation,
                "bus",
                "bus frame",
                other.kind_name(),
            ))),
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

impl Drop for LoopbackChannel {
    fn drop(&mut self) {
        self.meta.closed = true;
    }
}
