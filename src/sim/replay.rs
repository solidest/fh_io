//! Replay backend and deterministic replay format v1 (FR-06/FR-07).
//!
//! Format v1 (little-endian):
//!
//! Fixed header (64 bytes):
//! - `0..8` magic `FHIORPLY`
//! - `8..10` version `u16` = 1
//! - `10..12` `header_len` `u16` = 64 + `channel_len`
//! - `12` `channel_kind` `u8` (1..=7)
//! - `13` `flags` `u8` (bit0 = by_time, other bits zero)
//! - `14..16` `frame_len` `u16` (Bus only, otherwise 0)
//! - `16..20` `reserved` `u32` = 0
//! - `20..24` `record_count` `u32`
//! - `24..26` `channel_len` `u16` (1..=128)
//! - `26..64` reserved zero bytes
//! - `64..64+channel_len` channel name (UTF-8)
//!
//! Records (starting at `header_len`):
//! - `seq` `u32` (strictly increasing), `time_ns` `u64` (non-decreasing),
//!   `flags` `u8` (bit0 = injected_fault, other bits zero),
//!   `payload_len` `u16`, payload bytes.

use super::script::ScriptStep;
use super::{build_channel_caps, compat_check, validate_value, ChannelMeta, RAW_CODE_EOF};
use crate::caps::DriverCaps;
use crate::caps::{ChannelCaps, ChannelType};
use crate::channel::{BusRead, Channel};
use crate::clock::Clock;
use crate::config::limits::MAX_BATCH_ITEMS;
use crate::config::{ChannelConfig, Limits};
use crate::error::{ErrorKind, IoError};
use crate::sample::{BusFrame, CustomSample, Sample, SampleValue, Timestamp};
use crate::tracing::{channel_lifecycle_span, emit_channel_close, emit_channel_error};
use std::path::PathBuf;
use std::sync::Arc;

/// Replay file magic bytes.
pub const REPLAY_MAGIC: [u8; 8] = *b"FHIORPLY";
/// Replay format version.
pub const REPLAY_VERSION: u16 = 1;
/// Fixed header length in bytes before the channel name.
pub const REPLAY_FIXED_HEADER_LEN: usize = 64;
/// Binary record header length in bytes.
pub const RECORD_HEADER_LEN: usize = 15;

/// Replay timing mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayMode {
    /// One record per read, regardless of time.
    ByStep,
    /// Return records whose `time_ns <= clock.now_ns()`.
    ByTime,
}

/// Source of replay data.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplaySource {
    /// In-memory replay file bytes.
    Bytes(Arc<[u8]>),
    /// Replay file path.
    File(PathBuf),
    /// Scripted steps converted to in-memory records.
    Script(Vec<ScriptStep>),
}

impl From<Vec<u8>> for ReplaySource {
    fn from(bytes: Vec<u8>) -> Self {
        ReplaySource::Bytes(Arc::from(bytes.into_boxed_slice()))
    }
}

impl From<&[u8]> for ReplaySource {
    fn from(bytes: &[u8]) -> Self {
        ReplaySource::Bytes(Arc::from(bytes))
    }
}

/// Configuration for the replay backend.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayConfig {
    /// Source of replay data.
    pub source: ReplaySource,
    /// Step- or time-based replay mode.
    pub mode: ReplayMode,
}

impl ReplayConfig {
    /// Creates a replay configuration in `ByStep` mode.
    pub fn new(source: ReplaySource) -> Self {
        ReplayConfig {
            source,
            mode: ReplayMode::ByStep,
        }
    }

    /// Sets the replay mode.
    pub fn mode(mut self, mode: ReplayMode) -> Self {
        self.mode = mode;
        self
    }
}

/// One decoded replay record.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayRecord {
    /// Sequence number.
    pub seq: u32,
    /// Record time in nanoseconds.
    pub time_ns: u64,
    /// Whether the record was flagged as an injected fault.
    pub injected_fault: bool,
    /// Recorded value.
    pub value: SampleValue,
}

/// Decoded replay payload.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayData {
    /// Channel name recorded in the header.
    pub channel: String,
    /// Recorded channel kind.
    pub kind: ChannelType,
    /// Header `by_time` flag.
    pub by_time: bool,
    /// Recorded bus frame length (Bus only).
    pub frame_len: Option<u16>,
    /// Decoded records.
    pub records: Vec<ReplayRecord>,
}

/// Maps a channel kind to its header byte (`1..=7`).
pub fn kind_to_u8(kind: &ChannelType) -> u8 {
    match kind {
        ChannelType::DigitalIn => 1,
        ChannelType::DigitalOut => 2,
        ChannelType::AnalogIn => 3,
        ChannelType::AnalogOut => 4,
        ChannelType::Counter => 5,
        ChannelType::Bus => 6,
        ChannelType::Custom(_) => 7,
    }
}

/// Maps a header kind byte back to a channel kind.
pub fn kind_from_u8(value: u8) -> Option<ChannelType> {
    match value {
        1 => Some(ChannelType::DigitalIn),
        2 => Some(ChannelType::DigitalOut),
        3 => Some(ChannelType::AnalogIn),
        4 => Some(ChannelType::AnalogOut),
        5 => Some(ChannelType::Counter),
        6 => Some(ChannelType::Bus),
        7 => Some(ChannelType::Custom("custom".to_string())),
        _ => None,
    }
}

fn protocol(detail: &'static str) -> IoError {
    IoError::new(ErrorKind::Protocol, "replay").with_detail(detail)
}

fn invalid_frame(detail: &'static str) -> IoError {
    IoError::new(ErrorKind::InvalidFrame, "replay").with_detail(detail)
}

pub(crate) fn encode_payload(kind: &ChannelType, value: &SampleValue) -> Result<Vec<u8>, IoError> {
    match (kind, value) {
        (ChannelType::DigitalIn | ChannelType::DigitalOut, SampleValue::Digital(b)) => {
            Ok(vec![u8::from(*b)])
        }
        (ChannelType::AnalogIn | ChannelType::AnalogOut, SampleValue::Analog(v)) => {
            if !v.is_finite() {
                return Err(IoError::new(ErrorKind::InvalidArgument, "record")
                    .with_detail("analog value must be finite"));
            }
            Ok(v.to_le_bytes().to_vec())
        }
        (ChannelType::Counter, SampleValue::Counter(c)) => Ok(c.to_le_bytes().to_vec()),
        (ChannelType::Bus, SampleValue::Bus(frame)) => {
            if frame.data.len() > crate::config::limits::MAX_FRAME_LEN {
                return Err(invalid_frame("bus frame exceeds MAX_FRAME_LEN"));
            }
            let mut out = Vec::with_capacity(4 + frame.data.len());
            out.extend_from_slice(&frame.id.to_le_bytes());
            out.extend_from_slice(&frame.data);
            Ok(out)
        }
        (ChannelType::Custom(_), SampleValue::Custom(custom)) => {
            if custom.data.len() > crate::config::limits::MAX_FRAME_LEN {
                return Err(invalid_frame("custom payload exceeds MAX_FRAME_LEN"));
            }
            Ok(custom.data.to_vec())
        }
        _ => Err(IoError::new(ErrorKind::InvalidArgument, "record")
            .with_detail("sample type does not match channel kind")),
    }
}

fn decode_payload(
    kind: &ChannelType,
    frame_len: Option<u16>,
    payload: &[u8],
    max_frame_len: usize,
) -> Result<SampleValue, IoError> {
    match kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => {
            if payload.len() != 1 {
                return Err(invalid_frame("digital payload must be 1 byte"));
            }
            match payload.first().copied() {
                Some(0) => Ok(SampleValue::Digital(false)),
                Some(1) => Ok(SampleValue::Digital(true)),
                _ => Err(invalid_frame("digital payload must be 0 or 1")),
            }
        }
        ChannelType::AnalogIn | ChannelType::AnalogOut => {
            if payload.len() != 8 {
                return Err(invalid_frame("analog payload must be 8 bytes"));
            }
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(payload);
            let value = f64::from_le_bytes(bytes);
            if !value.is_finite() {
                return Err(invalid_frame("analog payload must be finite"));
            }
            Ok(SampleValue::Analog(value))
        }
        ChannelType::Counter => {
            if payload.len() != 8 {
                return Err(invalid_frame("counter payload must be 8 bytes"));
            }
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(payload);
            Ok(SampleValue::Counter(u64::from_le_bytes(bytes)))
        }
        ChannelType::Bus => {
            let frame_len =
                frame_len.ok_or_else(|| invalid_frame("bus payload requires frame_len"))?;
            let expected = 4usize
                .checked_add(frame_len as usize)
                .ok_or_else(|| invalid_frame("bus payload length overflow"))?;
            if payload.len() != expected {
                return Err(invalid_frame("bus payload length mismatch"));
            }
            if payload.len() > max_frame_len.saturating_add(4) {
                return Err(invalid_frame("bus payload exceeds limit"));
            }
            let mut id_bytes = [0u8; 4];
            if let Some(head) = payload.get(0..4) {
                id_bytes.copy_from_slice(head);
            }
            let id = u32::from_le_bytes(id_bytes);
            let data = payload.get(4..).unwrap_or(&[]);
            Ok(SampleValue::Bus(BusFrame::new(
                id,
                data.to_vec().into_boxed_slice(),
            )))
        }
        ChannelType::Custom(_) => {
            if payload.len() > max_frame_len {
                return Err(invalid_frame("custom payload exceeds limit"));
            }
            Ok(SampleValue::Custom(CustomSample {
                type_name: "custom".to_string(),
                data: payload.to_vec().into_boxed_slice(),
            }))
        }
    }
}

fn expected_payload_len(kind: &ChannelType, frame_len: Option<u16>) -> Option<usize> {
    match kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => Some(1),
        ChannelType::AnalogIn | ChannelType::AnalogOut | ChannelType::Counter => Some(8),
        ChannelType::Bus => frame_len.map(|len| 4 + len as usize),
        ChannelType::Custom(_) => None,
    }
}

/// Decodes a replay payload with explicit resource limits.
///
/// Never panics on malformed input and validates the entire payload before
/// returning; no partial state is created on failure.
pub fn decode_replay(bytes: &[u8], limits: &Limits) -> Result<ReplayData, IoError> {
    if bytes.len() > limits.max_replay_bytes {
        return Err(IoError::new(ErrorKind::ResourceLimit, "replay")
            .with_detail("replay exceeds MAX_REPLAY_BYTES"));
    }
    if bytes.len() < REPLAY_FIXED_HEADER_LEN {
        return Err(protocol("truncated header"));
    }
    match bytes.get(0..8) {
        Some(magic) if magic == REPLAY_MAGIC => {}
        _ => return Err(protocol("bad magic")),
    }
    let version = read_u16(bytes, 8);
    if version != Some(REPLAY_VERSION) {
        return Err(protocol("unsupported version"));
    }
    let header_len = read_u16(bytes, 10).map(|v| v as usize);
    let channel_kind_byte = match bytes.get(12) {
        Some(v) => *v,
        None => return Err(protocol("truncated header")),
    };
    let flags = match bytes.get(13) {
        Some(v) => *v,
        None => return Err(protocol("truncated header")),
    };
    let frame_len_raw = read_u16(bytes, 14);
    let reserved = read_u32(bytes, 16);
    let record_count = read_u32(bytes, 20);
    let channel_len = read_u16(bytes, 24).map(|v| v as usize);
    let (frame_len_raw, reserved, record_count, channel_len) =
        match (frame_len_raw, reserved, record_count, channel_len) {
            (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
            _ => return Err(protocol("truncated header")),
        };
    if flags & !0x01 != 0 {
        return Err(protocol("reserved header flags set"));
    }
    if reserved != 0 {
        return Err(protocol("reserved header field non-zero"));
    }
    // Fixed reserved bytes 26..64 must be zero.
    match bytes.get(26..REPLAY_FIXED_HEADER_LEN) {
        Some(slice) if slice.iter().all(|b| *b == 0) => {}
        _ => return Err(protocol("reserved header bytes non-zero")),
    }
    if channel_len == 0 || channel_len > limits.max_channel_name_len {
        return Err(IoError::new(ErrorKind::ResourceLimit, "replay")
            .with_detail("channel length exceeds limit"));
    }
    let expected_header_len = REPLAY_FIXED_HEADER_LEN
        .checked_add(channel_len)
        .ok_or_else(|| protocol("header length overflow"))?;
    if header_len != Some(expected_header_len) {
        return Err(protocol("invalid header_len"));
    }
    if bytes.len() < expected_header_len {
        return Err(protocol("truncated channel name"));
    }
    let kind = kind_from_u8(channel_kind_byte).ok_or_else(|| protocol("invalid channel_kind"))?;
    let frame_len = if matches!(kind, ChannelType::Bus) {
        let len = frame_len_raw as usize;
        if len == 0 || len > limits.max_frame_len {
            return Err(protocol("invalid bus frame_len"));
        }
        Some(frame_len_raw)
    } else {
        if frame_len_raw != 0 {
            return Err(protocol("frame_len must be zero for non-bus kind"));
        }
        None
    };
    let channel = match bytes.get(REPLAY_FIXED_HEADER_LEN..expected_header_len) {
        Some(slice) => std::str::from_utf8(slice)
            .map_err(|_| protocol("channel name is not UTF-8"))?
            .to_string(),
        None => return Err(protocol("truncated channel name")),
    };
    if channel.is_empty() {
        return Err(protocol("empty channel name"));
    }
    let record_count = record_count as usize;
    if record_count > limits.max_replay_records {
        return Err(IoError::new(ErrorKind::ResourceLimit, "replay")
            .with_detail("record_count exceeds MAX_REPLAY_RECORDS"));
    }
    let remaining = bytes.len() - expected_header_len;
    let min_needed = record_count
        .checked_mul(RECORD_HEADER_LEN)
        .ok_or_else(|| protocol("record count overflow"))?;
    if min_needed > remaining {
        return Err(protocol("truncated records"));
    }
    let capacity = record_count.min(remaining / RECORD_HEADER_LEN);
    let mut records = Vec::with_capacity(capacity);
    let mut cursor = expected_header_len;
    let mut prev_seq: Option<u32> = None;
    let mut prev_time: Option<u64> = None;
    for _ in 0..record_count {
        let header_end = cursor
            .checked_add(RECORD_HEADER_LEN)
            .ok_or_else(|| protocol("record offset overflow"))?;
        if header_end > bytes.len() {
            return Err(protocol("truncated record header"));
        }
        let seq = read_u32(bytes, cursor).ok_or_else(|| protocol("truncated record header"))?;
        let time_ns =
            read_u64(bytes, cursor + 4).ok_or_else(|| protocol("truncated record header"))?;
        let rec_flags = *bytes
            .get(cursor + 12)
            .ok_or_else(|| protocol("truncated record header"))?;
        let payload_len = read_u16(bytes, cursor + 13)
            .ok_or_else(|| protocol("truncated record header"))? as usize;
        if rec_flags & !0x01 != 0 {
            return Err(protocol("reserved record flags set"));
        }
        let payload_start = header_end;
        let payload_end = payload_start
            .checked_add(payload_len)
            .ok_or_else(|| protocol("payload length overflow"))?;
        if payload_end > bytes.len() {
            return Err(protocol("truncated record payload"));
        }
        if let Some(expected) = expected_payload_len(&kind, frame_len) {
            if payload_len != expected {
                return Err(invalid_frame("payload_len mismatch"));
            }
        } else if payload_len > limits.max_frame_len {
            return Err(invalid_frame("payload_len exceeds limit"));
        }
        let payload = bytes.get(payload_start..payload_end).unwrap_or(&[]);
        let value = decode_payload(&kind, frame_len, payload, limits.max_frame_len)?;
        if let Some(prev) = prev_seq {
            if seq <= prev {
                return Err(protocol("seq not strictly increasing"));
            }
        }
        if let Some(prev) = prev_time {
            if time_ns < prev {
                return Err(protocol("time_ns not monotonic"));
            }
        }
        prev_seq = Some(seq);
        prev_time = Some(time_ns);
        records.push(ReplayRecord {
            seq,
            time_ns,
            injected_fault: rec_flags & 0x01 != 0,
            value,
        });
        cursor = payload_end;
    }
    if cursor != bytes.len() {
        return Err(protocol("trailing bytes after last record"));
    }
    Ok(ReplayData {
        channel,
        kind,
        by_time: flags & 0x01 != 0,
        frame_len,
        records,
    })
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    let mut b = [0u8; 2];
    b.copy_from_slice(slice);
    Some(u16::from_le_bytes(b))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    let mut b = [0u8; 4];
    b.copy_from_slice(slice);
    Some(u32::from_le_bytes(b))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let slice = bytes.get(offset..offset.checked_add(8)?)?;
    let mut b = [0u8; 8];
    b.copy_from_slice(slice);
    Some(u64::from_le_bytes(b))
}

pub(crate) fn encode_header(
    channel: &str,
    kind: &ChannelType,
    frame_len: Option<u16>,
    by_time: bool,
    record_count: u32,
) -> Result<Vec<u8>, IoError> {
    let channel_len = channel.len();
    if channel_len == 0 || channel_len > crate::config::limits::MAX_CHANNEL_NAME_LEN {
        return Err(IoError::new(ErrorKind::InvalidArgument, "record")
            .with_detail("channel name must be 1..=MAX_CHANNEL_NAME_LEN bytes"));
    }
    let header_len = REPLAY_FIXED_HEADER_LEN
        .checked_add(channel_len)
        .ok_or_else(|| {
            IoError::new(ErrorKind::Internal, "record").with_detail("header overflow")
        })?;
    let header_len_u16 = u16::try_from(header_len).map_err(|_| {
        IoError::new(ErrorKind::InvalidArgument, "record").with_detail("header too long")
    })?;
    let mut out = vec![0u8; header_len];
    if let Some(head) = out.get_mut(0..8) {
        head.copy_from_slice(&REPLAY_MAGIC);
    }
    let put_u16 = |buf: &mut [u8], off: usize, v: u16| {
        if let Some(slot) = buf.get_mut(off..off + 2) {
            slot.copy_from_slice(&v.to_le_bytes());
        }
    };
    put_u16(&mut out, 8, REPLAY_VERSION);
    put_u16(&mut out, 10, header_len_u16);
    if let Some(slot) = out.get_mut(12) {
        *slot = kind_to_u8(kind);
    }
    if let Some(slot) = out.get_mut(13) {
        *slot = u8::from(by_time);
    }
    put_u16(&mut out, 14, frame_len.unwrap_or(0));
    if let Some(slot) = out.get_mut(20..24) {
        slot.copy_from_slice(&record_count.to_le_bytes());
    }
    put_u16(&mut out, 24, channel_len as u16);
    if let Some(slot) = out.get_mut(REPLAY_FIXED_HEADER_LEN..header_len) {
        slot.copy_from_slice(channel.as_bytes());
    }
    Ok(out)
}

/// Replay channel instance.
pub struct ReplayChannel {
    meta: ChannelMeta,
    records: Vec<ReplayRecord>,
    cursor: usize,
    mode: ReplayMode,
}

impl ReplayChannel {
    pub(crate) fn open(
        cfg: &ChannelConfig,
        clock: Arc<dyn Clock>,
        config: ReplayConfig,
        driver_caps: &DriverCaps,
    ) -> Result<Self, IoError> {
        let limits = Limits::default();
        let caps: ChannelCaps =
            build_channel_caps(cfg, super::direction_for(&cfg.kind), false, false, false);
        compat_check(cfg, driver_caps, &caps)?;
        let data = match &config.source {
            ReplaySource::Bytes(bytes) => decode_replay(bytes, &limits)?,
            ReplaySource::File(path) => {
                let meta = std::fs::metadata(path).map_err(|e| {
                    let base = IoError::new(ErrorKind::Io, "open")
                        .with_detail("failed to stat replay file");
                    match e.raw_os_error() {
                        Some(code) => base.with_raw_code(code),
                        None => base,
                    }
                })?;
                if meta.len() > limits.max_replay_bytes as u64 {
                    return Err(IoError::new(ErrorKind::ResourceLimit, "open")
                        .with_detail("replay file exceeds MAX_REPLAY_BYTES"));
                }
                let bytes = std::fs::read(path).map_err(|e| {
                    let base = IoError::new(ErrorKind::Io, "open")
                        .with_detail("failed to read replay file");
                    match e.raw_os_error() {
                        Some(code) => base.with_raw_code(code),
                        None => base,
                    }
                })?;
                decode_replay(&bytes, &limits)?
            }
            ReplaySource::Script(steps) => build_script_data(cfg, steps, config.mode, &limits)?,
        };
        if !data.kind.matches(&cfg.kind) {
            return Err(IoError::unsupported(
                "open",
                "kind",
                cfg.kind.to_string(),
                data.kind.to_string(),
            ));
        }
        if matches!(cfg.kind, ChannelType::Bus) && data.frame_len != cfg.frame_len {
            return Err(IoError::unsupported(
                "open",
                "frame_len",
                format!("{:?}", cfg.frame_len),
                format!("{:?}", data.frame_len),
            ));
        }
        for record in &data.records {
            validate_value(&cfg.kind, cfg.range, cfg.frame_len, &record.value, "open")?;
        }
        Ok(ReplayChannel {
            meta: ChannelMeta::new(cfg, caps, clock),
            records: data.records,
            cursor: 0,
            mode: config.mode,
        })
    }

    fn read_inner(&mut self, operation: &'static str) -> Result<Sample, IoError> {
        if self.meta.closed {
            return Err(IoError::new(ErrorKind::Closed, operation));
        }
        let index = self.cursor;
        match self.mode {
            ReplayMode::ByStep => {
                let record = self.records.get(index).ok_or_else(|| {
                    IoError::new(ErrorKind::Timeout, operation).with_raw_code(RAW_CODE_EOF)
                })?;
                let mut sample = Sample::new(record.value.clone());
                sample.timestamp = self.record_timestamp(record.time_ns);
                self.cursor = index.saturating_add(1);
                Ok(sample)
            }
            ReplayMode::ByTime => {
                let now = self.meta.clock.now_ns();
                let record = match self.records.get(index) {
                    Some(record) => record,
                    None => {
                        return Err(
                            IoError::new(ErrorKind::Timeout, operation).with_raw_code(RAW_CODE_EOF)
                        );
                    }
                };
                if record.time_ns > now {
                    return Err(IoError::new(ErrorKind::Timeout, operation));
                }
                let mut sample = Sample::new(record.value.clone());
                sample.timestamp = self.record_timestamp(record.time_ns);
                self.cursor = index.saturating_add(1);
                Ok(sample)
            }
        }
    }

    fn record_timestamp(&self, time_ns: u64) -> Option<Timestamp> {
        match self.meta.timestamp {
            crate::sample::TimestampSource::None => None,
            source => Some(Timestamp {
                ns: time_ns,
                source,
            }),
        }
    }
}

fn build_script_data(
    cfg: &ChannelConfig,
    steps: &[ScriptStep],
    mode: ReplayMode,
    limits: &Limits,
) -> Result<ReplayData, IoError> {
    if steps.len() > limits.max_script_steps || steps.len() > limits.max_replay_records {
        return Err(
            IoError::new(ErrorKind::ResourceLimit, "open").with_detail("script exceeds limits")
        );
    }
    let mut records = Vec::with_capacity(steps.len());
    let mut last_time = 0u64;
    for (index, step) in steps.iter().enumerate() {
        let seq = u32::try_from(index).map_err(|_| {
            IoError::new(ErrorKind::ResourceLimit, "open").with_detail("script too long")
        })?;
        let time_ns = match step.at_ns {
            Some(at) => {
                if at < last_time {
                    return Err(IoError::new(ErrorKind::Config, "open")
                        .with_detail("script timestamps must be non-decreasing"));
                }
                last_time = at;
                at
            }
            None => last_time,
        };
        validate_value(
            &cfg.kind,
            cfg.range,
            cfg.frame_len,
            &step.sample.value,
            "open",
        )?;
        records.push(ReplayRecord {
            seq,
            time_ns,
            injected_fault: false,
            value: step.sample.value.clone(),
        });
    }
    Ok(ReplayData {
        channel: cfg.channel.clone(),
        kind: cfg.kind.clone(),
        by_time: matches!(mode, ReplayMode::ByTime),
        frame_len: match cfg.kind {
            ChannelType::Bus => cfg.frame_len,
            _ => None,
        },
        records,
    })
}

impl Channel for ReplayChannel {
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

    fn write(&mut self, _sample: &Sample) -> Result<(), IoError> {
        let operation = "write";
        let err = self.meta.attach(IoError::unsupported(
            operation,
            "write",
            "read-only replay",
            "replay",
        ));
        emit_channel_error(&self.meta.driver, &self.meta.channel, &err);
        Err(err)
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
                Err(err) if err.kind() == ErrorKind::Timeout => {
                    break;
                }
                Err(err) => return Err(self.meta.fail(err)),
            }
        }
        Ok(count)
    }

    fn write_batch(&mut self, _samples: &[Sample]) -> Result<usize, IoError> {
        let operation = "write_batch";
        let err = self.meta.attach(IoError::unsupported(
            operation,
            "write",
            "read-only replay",
            "replay",
        ));
        emit_channel_error(&self.meta.driver, &self.meta.channel, &err);
        Err(err)
    }

    fn write_bus(&mut self, _id: u32, _payload: &[u8]) -> Result<(), IoError> {
        let operation = "write_bus";
        let err = self.meta.attach(IoError::unsupported(
            operation,
            "write",
            "read-only replay",
            "replay",
        ));
        emit_channel_error(&self.meta.driver, &self.meta.channel, &err);
        Err(err)
    }

    fn read_bus_into(&mut self, out: &mut [u8]) -> Result<BusRead, IoError> {
        let operation = "read_bus_into";
        if !matches!(self.meta.kind, ChannelType::Bus) {
            let err = self.meta.attach(IoError::unsupported(
                operation,
                "bus",
                "bus channel",
                self.meta.kind_name,
            ));
            return Err(self.meta.fail(err));
        }
        let _span = self.meta.trace_span(operation);
        let expected = self.meta.caps.frame_len.unwrap_or(0) as usize;
        if out.len() < expected {
            let err = self.meta.attach(
                IoError::new(ErrorKind::InvalidArgument, operation)
                    .with_detail("buffer smaller than frame_len"),
            );
            return Err(self.meta.fail(err));
        }
        let sample = match self.read_inner(operation) {
            Ok(sample) => sample,
            Err(err) => return Err(self.meta.fail(err)),
        };
        match sample.value {
            SampleValue::Bus(frame) => {
                let len = frame.data.len();
                out[..len].copy_from_slice(&frame.data);
                Ok(BusRead {
                    frame_id: frame.id,
                    len,
                    timestamp: sample.timestamp,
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

impl Drop for ReplayChannel {
    fn drop(&mut self) {
        self.meta.closed = true;
    }
}
