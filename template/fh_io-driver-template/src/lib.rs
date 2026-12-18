//! Starter template for external `fh_io` drivers.
//!
//! Replace the in-memory loopback state with your hardware access while
//! keeping the trait, error and tracing contracts intact.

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

/// Example driver implementation; rename it for your device.
pub struct TemplateDriver;

impl TemplateDriver {
    /// Creates the driver.
    pub fn new() -> Self {
        TemplateDriver
    }
}

impl Default for TemplateDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl Driver for TemplateDriver {
    fn driver_name(&self) -> &str {
        "template"
    }

    fn capabilities(&self) -> DriverCaps {
        DriverCaps {
            driver_name: "template".into(),
            protocol_version: 1,
            supported_kinds: vec![ChannelType::DigitalOut],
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
        let _driver_span = fh_io::tracing::driver_span("template", "open");
        let _channel_span = fh_io::tracing::channel_lifecycle_span(
            "template",
            &cfg.channel,
            cfg.kind.name(),
            "open",
        );
        match self.open_inner(cfg) {
            Ok(channel) => {
                fh_io::tracing::emit_channel_open("template", &cfg.channel, cfg.kind.name());
                Ok(Box::new(channel))
            }
            Err(err) => {
                let err = if err.channel().is_some() {
                    err
                } else {
                    err.with_channel(ChannelId::new("template", cfg.channel.clone()))
                };
                if err.kind() == ErrorKind::UnsupportedCapability {
                    if let Some(capability) = err.capability() {
                        fh_io::tracing::emit_capability_mismatch(
                            "template",
                            &cfg.channel,
                            capability,
                            err.expected().unwrap_or(""),
                            err.actual().unwrap_or(""),
                        );
                    }
                }
                fh_io::tracing::emit_channel_error("template", &cfg.channel, &err);
                Err(err)
            }
        }
    }
}

impl TemplateDriver {
    fn open_inner(&self, cfg: &ChannelConfig) -> Result<TemplateChannel, IoError> {
        validate_config(cfg, &Limits::default())?;
        let driver_caps = self.capabilities();
        if cfg.kind != ChannelType::DigitalOut {
            return Err(IoError::unsupported(
                "open",
                "kind",
                "digital_out",
                cfg.kind.to_string(),
            ));
        }
        if !driver_caps.platform.contains(PlatformMask::current()) {
            return Err(IoError::unsupported("open", "platform", "current", "other"));
        }
        let caps = ChannelCaps {
            kind: ChannelType::DigitalOut,
            direction: Direction::Out,
            resolution_bits: Some(1),
            range: None,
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
        // Reject capability mismatches using the shared validator.
        fh_io::validate_compat(cfg, &driver_caps, &caps)?;
        Ok(TemplateChannel {
            driver: Arc::from("template"),
            channel: Arc::from(cfg.channel.as_str()),
            caps,
            last: false,
            closed: false,
        })
    }
}

struct TemplateChannel {
    driver: Arc<str>,
    channel: Arc<str>,
    caps: ChannelCaps,
    last: bool,
    closed: bool,
}

impl TemplateChannel {
    fn trace(&self, operation: &'static str) -> Option<fh_io::tracing::SpanGuard> {
        fh_io::tracing::channel_trace_span(&self.driver, &self.channel, "digital_out", operation)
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
}

impl Channel for TemplateChannel {
    fn caps(&self) -> ChannelCaps {
        self.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        let operation = "read";
        let _span = self.trace(operation);
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        Ok(Sample::new(SampleValue::Digital(self.last)))
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        let operation = "write";
        let _span = self.trace(operation);
        if self.closed {
            return Err(self.fail(IoError::new(ErrorKind::Closed, operation)));
        }
        match sample.value {
            SampleValue::Digital(value) => {
                self.last = value;
                Ok(())
            }
            _ => Err(self.fail(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("template driver accepts digital samples only"),
            )),
        }
    }

    fn close(&mut self) -> Result<(), IoError> {
        if !self.closed {
            let _span = fh_io::tracing::channel_lifecycle_span(
                &self.driver,
                &self.channel,
                "digital_out",
                "close",
            );
            self.closed = true;
            fh_io::tracing::emit_channel_close(&self.driver, &self.channel, "digital_out");
        }
        Ok(())
    }
}

impl Drop for TemplateChannel {
    fn drop(&mut self) {
        self.closed = true;
    }
}
