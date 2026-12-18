//! External adoption exercise driver (WP2-5).
//!
//! Built by copying `template/fh_io-driver-template` without consulting core
//! implementation internals beyond public docs and helpers. Supports digital
//! and analog output loopback channels.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use fh_io::caps::{
    ChannelCaps, ChannelType, Direction, DriverCaps, PlatformMask, TimestampCaps,
    TimestampSourceMask,
};
use fh_io::config::{validate_config, ChannelConfig, Limits};
use fh_io::error::{ChannelId, ErrorKind, IoError};
use fh_io::sample::{Sample, SampleValue};
use fh_io::{Channel, Driver};
use std::sync::Arc;

/// External echo driver.
pub struct ExternalEchoDriver;

impl ExternalEchoDriver {
    /// Creates the driver.
    pub fn new() -> Self {
        ExternalEchoDriver
    }
}

impl Default for ExternalEchoDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl Driver for ExternalEchoDriver {
    fn driver_name(&self) -> &str {
        "external_echo"
    }

    fn capabilities(&self) -> DriverCaps {
        DriverCaps {
            driver_name: "external_echo".into(),
            protocol_version: 1,
            supported_kinds: vec![ChannelType::DigitalOut, ChannelType::AnalogOut],
            max_channels: None,
            timestamp: TimestampCaps {
                supported: true,
                resolution_ns: Some(1),
                sources: TimestampSourceMask::ALL,
            },
            supports_loopback: true,
            supports_fault_injection: false,
            supports_recording: false,
            supports_safe_state: false,
            platform: PlatformMask::ALL,
        }
    }

    fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError> {
        let _driver_span = fh_io::tracing::driver_span("external_echo", "open");
        let _channel_span = fh_io::tracing::channel_lifecycle_span(
            "external_echo",
            &cfg.channel,
            cfg.kind.name(),
            "open",
        );
        match self.open_inner(cfg) {
            Ok(channel) => {
                fh_io::tracing::emit_channel_open("external_echo", &cfg.channel, cfg.kind.name());
                Ok(Box::new(channel))
            }
            Err(err) => {
                let err = if err.channel().is_some() {
                    err
                } else {
                    err.with_channel(ChannelId::new("external_echo", cfg.channel.clone()))
                };
                if err.kind() == ErrorKind::UnsupportedCapability {
                    if let Some(capability) = err.capability() {
                        fh_io::tracing::emit_capability_mismatch(
                            "external_echo",
                            &cfg.channel,
                            capability,
                            err.expected().unwrap_or(""),
                            err.actual().unwrap_or(""),
                        );
                    }
                }
                fh_io::tracing::emit_channel_error("external_echo", &cfg.channel, &err);
                Err(err)
            }
        }
    }
}

impl ExternalEchoDriver {
    fn open_inner(&self, cfg: &ChannelConfig) -> Result<ExternalEchoChannel, IoError> {
        validate_config(cfg, &Limits::default())?;
        let driver_caps = self.capabilities();
        if !driver_caps.platform.contains(PlatformMask::current()) {
            return Err(IoError::unsupported("open", "platform", "current", "other"));
        }
        let (resolution_bits, range, initial) = match &cfg.kind {
            ChannelType::DigitalOut => (Some(1), None, SampleValue::Digital(false)),
            ChannelType::AnalogOut => (
                Some(64),
                cfg.range,
                SampleValue::Analog(match cfg.range {
                    Some(r) => r.min + (r.max - r.min) / 2.0,
                    None => 0.0,
                }),
            ),
            other => {
                return Err(IoError::unsupported(
                    "open",
                    "kind",
                    "digital_out or analog_out",
                    other.to_string(),
                ));
            }
        };
        let caps = ChannelCaps {
            kind: cfg.kind.clone(),
            direction: Direction::Out,
            resolution_bits,
            range,
            max_sample_rate_hz: Some(u32::MAX),
            timestamp: TimestampCaps {
                supported: true,
                resolution_ns: Some(1),
                sources: TimestampSourceMask::ALL,
            },
            frame_len: None,
            loopback: true,
            hardware_trigger: false,
            safe_state: false,
            max_batch: None,
            zero_copy_slice: false,
        };
        fh_io::validate_compat(cfg, &driver_caps, &caps)?;
        Ok(ExternalEchoChannel {
            driver: Arc::from("external_echo"),
            channel: Arc::from(cfg.channel.as_str()),
            kind: cfg.kind.clone(),
            kind_name: cfg.kind.name(),
            caps,
            last: initial,
            closed: false,
        })
    }
}

struct ExternalEchoChannel {
    driver: Arc<str>,
    channel: Arc<str>,
    kind: ChannelType,
    kind_name: &'static str,
    caps: ChannelCaps,
    last: SampleValue,
    closed: bool,
}

impl ExternalEchoChannel {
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

    fn validate(&self, value: &SampleValue, operation: &'static str) -> Result<(), IoError> {
        match (&self.kind, value) {
            (ChannelType::DigitalOut, SampleValue::Digital(_)) => Ok(()),
            (ChannelType::AnalogOut, SampleValue::Analog(v)) => {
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
            _ => Err(IoError::new(ErrorKind::InvalidArgument, operation)
                .with_detail("sample type does not match channel kind")),
        }
    }
}

impl Channel for ExternalEchoChannel {
    fn caps(&self) -> ChannelCaps {
        self.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        let operation = "read";
        let _span = self.trace(operation);
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        Ok(Sample::new(self.last.clone()))
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        let operation = "write";
        let _span = self.trace(operation);
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        if let Err(err) = self.validate(&sample.value, operation) {
            return Err(self.fail(err));
        }
        self.last = sample.value.clone();
        Ok(())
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

impl Drop for ExternalEchoChannel {
    fn drop(&mut self) {
        self.closed = true;
    }
}
