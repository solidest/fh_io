//! Deterministic recorder producing replay format v1 (FR-07).

use super::replay::{encode_header, encode_payload, ReplayMode, RECORD_HEADER_LEN, REPLAY_VERSION};
use super::validate_value;
use crate::caps::ChannelType;
use crate::config::{ChannelConfig, Limits};
use crate::error::{ErrorKind, IoError};
use crate::sample::Sample;
use std::io::{Seek, SeekFrom, Write};

/// Configuration for [`Recorder`].
#[derive(Clone, Debug, PartialEq)]
pub struct RecordConfig {
    /// Channel name encoded in the header.
    pub channel: String,
    /// Recorded channel kind.
    pub kind: ChannelType,
    /// Bus frame length (required for `Bus`, must be `None` otherwise).
    pub frame_len: Option<u16>,
    /// Replay mode flag encoded in the header.
    pub mode: ReplayMode,
}

impl RecordConfig {
    /// Creates a record configuration in `ByStep` mode.
    pub fn new(channel: impl Into<String>, kind: ChannelType) -> Self {
        RecordConfig {
            channel: channel.into(),
            kind,
            frame_len: None,
            mode: ReplayMode::ByStep,
        }
    }

    /// Sets the bus frame length.
    pub fn with_frame_len(mut self, frame_len: u16) -> Self {
        self.frame_len = Some(frame_len);
        self
    }

    /// Sets the recorded mode flag.
    pub fn with_mode(mut self, mode: ReplayMode) -> Self {
        self.mode = mode;
        self
    }

    /// Derives a record configuration from a channel configuration.
    pub fn from_channel_config(cfg: &ChannelConfig) -> Self {
        RecordConfig {
            channel: cfg.channel.clone(),
            kind: cfg.kind.clone(),
            frame_len: cfg.frame_len,
            mode: ReplayMode::ByStep,
        }
    }

    fn validate(&self, limits: &Limits) -> Result<(), IoError> {
        if self.channel.is_empty() {
            return Err(IoError::new(ErrorKind::InvalidArgument, "record")
                .with_detail("channel name must not be empty"));
        }
        if self.channel.len() > limits.max_channel_name_len {
            return Err(IoError::new(ErrorKind::ResourceLimit, "record")
                .with_detail("channel name exceeds limit"));
        }
        match &self.kind {
            ChannelType::Bus => match self.frame_len {
                Some(len) if len > 0 && len as usize <= limits.max_frame_len => Ok(()),
                _ => Err(IoError::new(ErrorKind::InvalidArgument, "record")
                    .with_detail("bus requires frame_len in 1..=MAX_FRAME_LEN")),
            },
            _ => {
                if self.frame_len.is_some() {
                    return Err(IoError::new(ErrorKind::InvalidArgument, "record")
                        .with_detail("frame_len is only valid for bus channels"));
                }
                Ok(())
            }
        }
    }
}

/// Streaming recorder writing replay format v1 to any `Write + Seek` sink.
pub struct Recorder<W: Write + Seek> {
    sink: Option<W>,
    kind: ChannelType,
    frame_len: Option<u16>,
    limits: Limits,
    record_count: u32,
    last_time: u64,
    total_bytes: usize,
    finished: bool,
}

fn io_error(operation: &'static str, err: &std::io::Error) -> IoError {
    let base = IoError::new(ErrorKind::Io, operation).with_detail("recorder sink I/O failed");
    match err.raw_os_error() {
        Some(code) => base.with_raw_code(code),
        None => base,
    }
}

impl<W: Write + Seek> Recorder<W> {
    /// Creates a recorder with default resource limits.
    pub fn new(sink: W, config: RecordConfig) -> Result<Self, IoError> {
        Self::new_with_limits(sink, config, Limits::default())
    }

    /// Creates a recorder with explicit resource limits.
    pub fn new_with_limits(
        mut sink: W,
        config: RecordConfig,
        limits: Limits,
    ) -> Result<Self, IoError> {
        config.validate(&limits)?;
        let header = encode_header(
            &config.channel,
            &config.kind,
            config.frame_len,
            matches!(config.mode, ReplayMode::ByTime),
            0,
        )?;
        if header.len() > limits.max_replay_bytes {
            return Err(IoError::new(ErrorKind::ResourceLimit, "record")
                .with_detail("header exceeds MAX_REPLAY_BYTES"));
        }
        sink.write_all(&header)
            .map_err(|e| io_error("record", &e))?;
        let total_bytes = header.len();
        Ok(Recorder {
            sink: Some(sink),
            kind: config.kind,
            frame_len: config.frame_len,
            limits,
            record_count: 0,
            last_time: 0,
            total_bytes,
            finished: false,
        })
    }

    /// Number of records written so far.
    pub fn record_count(&self) -> u32 {
        self.record_count
    }

    /// Appends one sample. Uses `sample.timestamp.ns` when present, else the
    /// previous record time.
    pub fn record(&mut self, sample: &Sample) -> Result<(), IoError> {
        if self.finished {
            return Err(
                IoError::new(ErrorKind::Closed, "record").with_detail("recorder already finished")
            );
        }
        validate_value(&self.kind, None, self.frame_len, &sample.value, "record")?;
        let time_ns = match sample.timestamp {
            Some(ts) => ts.ns,
            None => self.last_time,
        };
        if time_ns < self.last_time {
            return Err(IoError::new(ErrorKind::InvalidArgument, "record")
                .with_detail("time_ns must be non-decreasing"));
        }
        if self.record_count as usize >= self.limits.max_replay_records {
            return Err(IoError::new(ErrorKind::ResourceLimit, "record")
                .with_detail("records exceed MAX_REPLAY_RECORDS"));
        }
        let payload = encode_payload(&self.kind, &sample.value)?;
        let payload_len = u16::try_from(payload.len()).map_err(|_| {
            IoError::new(ErrorKind::InvalidFrame, "record").with_detail("payload too long")
        })?;
        let record_size = RECORD_HEADER_LEN
            .checked_add(payload.len())
            .ok_or_else(|| {
                IoError::new(ErrorKind::ResourceLimit, "record").with_detail("size overflow")
            })?;
        let new_total = self.total_bytes.checked_add(record_size).ok_or_else(|| {
            IoError::new(ErrorKind::ResourceLimit, "record").with_detail("size overflow")
        })?;
        if new_total > self.limits.max_replay_bytes {
            return Err(IoError::new(ErrorKind::ResourceLimit, "record")
                .with_detail("recording exceeds MAX_REPLAY_BYTES"));
        }
        let mut header = [0u8; RECORD_HEADER_LEN];
        header[0..4].copy_from_slice(&self.record_count.to_le_bytes());
        header[4..12].copy_from_slice(&time_ns.to_le_bytes());
        header[12] = 0;
        header[13..15].copy_from_slice(&payload_len.to_le_bytes());
        if let Some(sink) = self.sink.as_mut() {
            sink.write_all(&header)
                .map_err(|e| io_error("record", &e))?;
            sink.write_all(&payload)
                .map_err(|e| io_error("record", &e))?;
        } else {
            return Err(
                IoError::new(ErrorKind::Internal, "record").with_detail("recorder sink missing")
            );
        }
        self.record_count = self.record_count.saturating_add(1);
        self.last_time = time_ns;
        self.total_bytes = new_total;
        Ok(())
    }

    fn backfill_and_flush(&mut self) -> Result<(), IoError> {
        let sink = self.sink.as_mut().ok_or_else(|| {
            IoError::new(ErrorKind::Internal, "record").with_detail("missing sink")
        })?;
        sink.seek(SeekFrom::Start(20))
            .map_err(|e| io_error("record", &e))?;
        sink.write_all(&self.record_count.to_le_bytes())
            .map_err(|e| io_error("record", &e))?;
        let end = sink
            .seek(SeekFrom::End(0))
            .map_err(|e| io_error("record", &e))?;
        if end != self.total_bytes as u64 {
            return Err(
                IoError::new(ErrorKind::Internal, "record").with_detail("recorder size mismatch")
            );
        }
        sink.flush().map_err(|e| io_error("record", &e))?;
        Ok(())
    }

    /// Backfills `record_count`, validates total size, flushes and returns the sink.
    pub fn finish(mut self) -> Result<W, IoError> {
        self.backfill_and_flush()?;
        self.finished = true;
        self.sink
            .take()
            .ok_or_else(|| IoError::new(ErrorKind::Internal, "record").with_detail("missing sink"))
    }
}

impl<W: Write + Seek> Drop for Recorder<W> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.backfill_and_flush();
        }
    }
}

/// Format version constant mirrored for callers.
pub const RECORDER_FORMAT_VERSION: u16 = REPLAY_VERSION;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn record_config_validation() {
        let cfg = RecordConfig::new("can0", ChannelType::Bus);
        let mut sink = std::io::Cursor::new(Vec::new());
        assert!(Recorder::new(&mut sink, cfg).is_err());
        let cfg = RecordConfig::new("x", ChannelType::DigitalIn).with_frame_len(8);
        assert!(Recorder::new(&mut sink, cfg).is_err());
        let cfg = RecordConfig::new("", ChannelType::DigitalIn);
        assert!(Recorder::new(&mut sink, cfg).is_err());
        let base = ChannelConfig::digital_in("din0");
        let derived = RecordConfig::from_channel_config(&base);
        assert_eq!(derived.channel, "din0");
        assert_eq!(derived.kind, ChannelType::DigitalIn);
        assert_eq!(derived.mode, ReplayMode::ByStep);
        assert_eq!(
            derived.clone().with_mode(ReplayMode::ByTime).mode,
            ReplayMode::ByTime
        );
        assert_eq!(RECORDER_FORMAT_VERSION, 1);
    }
}
