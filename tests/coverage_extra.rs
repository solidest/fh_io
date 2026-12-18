//! Additional edge-case coverage for error paths and malformed inputs across
//! simulation, replay, recorder and configuration (NFR-05).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::caps::{ChannelType, Range};
use fh_io::config::{channel_config_from_kv, parse_kv};
use fh_io::{
    ChannelConfig, ErrorKind, Fault, IoError, Limits, LoopbackConfig, RecordConfig, Recorder,
    ReplayConfig, ReplayMode, ReplaySource, Sample, SampleValue, SimBackend, SimDriver, Timestamp,
    TimestampSource, VirtualConfig, RAW_CODE_EOF,
};
use std::io::{Cursor, Seek, SeekFrom, Write};

trait ErrExt<T> {
    fn io_err(self) -> IoError;
}

impl<T> ErrExt<T> for Result<T, IoError> {
    fn io_err(self) -> IoError {
        match self {
            Err(err) => err,
            Ok(_) => panic!("expected error"),
        }
    }
}

#[test]
fn loopback_custom_kind_and_unbounded_range_invert() {
    let err = SimDriver::new()
        .open(&ChannelConfig::custom("c0", "vendor"))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("kind"));

    // Analog loopback without range: inversion mirrors around zero.
    let mut cfg = ChannelConfig::analog_out("dac0", Range::new(-1.0, 1.0).unwrap());
    cfg.range = None;
    let mut channel = SimDriver::new()
        .backend(SimBackend::Loopback(LoopbackConfig::new().invert(true)))
        .open(&cfg)
        .unwrap();
    channel
        .write(&Sample::new(SampleValue::Analog(2.0)))
        .unwrap();
    assert_eq!(channel.read().unwrap().value, SampleValue::Analog(-2.0));
    let mut batch = vec![Sample::new(SampleValue::Analog(3.0))];
    channel.write_batch(&batch).unwrap();
    assert_eq!(channel.read().unwrap().value, SampleValue::Analog(-3.0));
    channel.read_batch(&mut batch).unwrap();
    assert_eq!(batch[0].value, SampleValue::Analog(-3.0));
}

#[test]
fn loopback_closed_and_bus_errors() {
    let mut channel = SimDriver::new()
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    channel.close().unwrap();
    let mut out = [Sample::default_for(&ChannelType::DigitalOut); 1];
    assert_eq!(
        channel.read_batch(&mut out).io_err().kind(),
        ErrorKind::Closed
    );
    assert_eq!(channel.write_batch(&out).io_err().kind(), ErrorKind::Closed);
    let mut buf = [0u8; 1];
    assert_eq!(
        channel.read_bus_into(&mut buf).io_err().kind(),
        ErrorKind::Closed
    );

    let mut bus = SimDriver::new()
        .open(&ChannelConfig::bus("can0", 2))
        .unwrap();
    let mut small = [0u8; 1];
    assert_eq!(
        bus.read_bus_into(&mut small).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    let mut non_bus = SimDriver::new()
        .open(&ChannelConfig::digital_out("d1"))
        .unwrap();
    assert_eq!(
        non_bus.read_bus_into(&mut buf).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        non_bus.write_bus(1, &[0]).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    let huge = vec![0u8; 4097];
    assert_eq!(
        bus.write_bus(1, &huge).io_err().kind(),
        ErrorKind::InvalidFrame
    );
    let mut big_out = vec![Sample::default_for(&ChannelType::Bus); 4097];
    assert_eq!(
        bus.read_batch(&mut big_out).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    let big_in = vec![Sample::default_for(&ChannelType::Bus); 4097];
    assert_eq!(
        bus.write_batch(&big_in).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    bus.close().unwrap();
    assert_eq!(bus.write_bus(1, &[1, 2]).io_err().kind(), ErrorKind::Closed);
    assert_eq!(
        bus.read_bus_into(&mut [0u8; 2]).io_err().kind(),
        ErrorKind::Closed
    );
}

#[test]
fn virtual_closed_and_non_bus_paths() {
    let mut channel = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().initial(1.0)))
        .open(&ChannelConfig::analog_in(
            "adc",
            Range::new(-5.0, 5.0).unwrap(),
        ))
        .unwrap();
    let mut out = vec![Sample::default_for(&ChannelType::AnalogIn); 1];
    let mut big = vec![Sample::default_for(&ChannelType::AnalogIn); 4097];
    assert_eq!(
        channel.read_batch(&mut big).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    let big_out = vec![Sample::default_for(&ChannelType::AnalogIn); 4097];
    assert_eq!(
        channel.write_batch(&big_out).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    channel.write_batch(&out).io_err();
    let mut buf = [0u8; 1];
    assert_eq!(
        channel.read_bus_into(&mut buf).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        channel.write_bus(1, &[0]).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    channel.close().unwrap();
    assert_eq!(
        channel.read_batch(&mut out).io_err().kind(),
        ErrorKind::Closed
    );
    assert_eq!(channel.write_batch(&out).io_err().kind(), ErrorKind::Closed);
    assert_eq!(
        channel.read_bus_into(&mut buf).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );

    // Bus channel closed semantics and payload mismatch.
    let mut bus = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new()))
        .open(&ChannelConfig::bus("can0", 4))
        .unwrap();
    assert_eq!(
        bus.write_bus(1, &[1, 2]).io_err().kind(),
        ErrorKind::InvalidFrame
    );
    assert_eq!(
        bus.write_bus(1, &vec![0u8; 4097]).io_err().kind(),
        ErrorKind::InvalidFrame
    );
    bus.close().unwrap();
    assert_eq!(
        bus.write_bus(1, &[1, 2, 3, 4]).io_err().kind(),
        ErrorKind::Closed
    );
    assert_eq!(
        bus.read_bus_into(&mut [0u8; 4]).io_err().kind(),
        ErrorKind::Closed
    );
    let mut bus_out = vec![Sample::default_for(&ChannelType::Bus); 1];
    assert_eq!(
        bus.read_batch(&mut bus_out).io_err().kind(),
        ErrorKind::Closed
    );
}

#[test]
fn virtual_static_mismatch_and_safe_state_closed_paths() {
    let err = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().static_value(true)))
        .open(&ChannelConfig::analog_in(
            "adc",
            Range::new(-1.0, 1.0).unwrap(),
        ))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);

    // Out-of-range fault that is inert.
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(0.0)
            .static_value(0.5)
            .fault(Fault::OutOfRange { nth: 1, value: 0.0 })
            .fault(Fault::OutOfRange {
                nth: 9,
                value: 99.0,
            }),
    ));
    let mut channel = driver
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-1.0, 1.0).unwrap(),
        ))
        .unwrap();
    channel
        .write(&Sample::new(SampleValue::Analog(0.25)))
        .unwrap();
    assert_eq!(channel.read().unwrap().value, SampleValue::Analog(0.5));

    // Safe state on a channel without configured safe output.
    let mut plain = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new()))
        .open(&ChannelConfig::analog_out(
            "dac1",
            Range::new(-1.0, 1.0).unwrap(),
        ))
        .unwrap();
    assert!(plain.safe_state().is_none());
    plain.close().unwrap();

    // Bus script with read_bus_into small buffer / success.
    let script = fh_io::Script::new().step(fh_io::ScriptStep::new(SampleValue::Bus(
        fh_io::BusFrame::new(2, vec![8, 9]),
    )));
    let mut bus = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().script(script)))
        .open(&ChannelConfig::bus("can0", 2))
        .unwrap();
    let mut small = [0u8; 1];
    assert_eq!(
        bus.read_bus_into(&mut small).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    let mut buf = [0u8; 2];
    let read = bus.read_bus_into(&mut buf).unwrap();
    assert_eq!(read.frame_id, 2);
    assert_eq!(buf, [8, 9]);
    assert_eq!(bus.read().io_err().raw_code(), Some(RAW_CODE_EOF));
}

#[test]
fn replay_malformed_extras_and_closed_paths() {
    // Build a valid bus recording.
    let mut recorder = Recorder::new(
        Cursor::new(Vec::new()),
        RecordConfig::new("can0", ChannelType::Bus).with_frame_len(2),
    )
    .unwrap();
    recorder
        .record(&Sample::new(SampleValue::Bus(fh_io::BusFrame::new(
            1,
            vec![1, 2],
        ))))
        .unwrap();
    let bytes = recorder.finish().unwrap().into_inner();
    let limits = Limits::default();

    // Decode with tiny max_frame_len rejects bus frame length.
    assert_eq!(
        fh_io::decode_replay(
            &bytes,
            &Limits {
                max_frame_len: 1,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::Protocol
    );
    // Channel length zero -> ResourceLimit.
    let mut bad = bytes.clone();
    bad[24..26].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(
        fh_io::decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::ResourceLimit
    );
    // Bus payload length mismatch.
    let mut bad = bytes.clone();
    let header_len = u16::from_le_bytes([bad[10], bad[11]]) as usize;
    bad[header_len + 13..header_len + 15].copy_from_slice(&3u16.to_le_bytes());
    assert_eq!(
        fh_io::decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::InvalidFrame
    );
    // Custom payload over limit.
    let mut custom = Recorder::new(
        Cursor::new(Vec::new()),
        RecordConfig::new("cust", ChannelType::Custom("custom".into())),
    )
    .unwrap();
    custom
        .record(&Sample::new(SampleValue::Custom(fh_io::CustomSample {
            type_name: "custom".into(),
            data: vec![1, 2, 3].into_boxed_slice(),
        })))
        .unwrap();
    let custom_bytes = custom.finish().unwrap().into_inner();
    assert_eq!(
        fh_io::decode_replay(
            &custom_bytes,
            &Limits {
                max_frame_len: 2,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::InvalidFrame
    );
    // Kind unknown byte.
    let mut bad = bytes.clone();
    bad[12] = 9;
    assert_eq!(
        fh_io::decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );

    // Replay channel closed ops.
    let driver = SimDriver::new().backend(SimBackend::Replay(
        ReplayConfig::new(ReplaySource::from(bytes)).mode(ReplayMode::ByStep),
    ));
    let mut channel = driver.open(&ChannelConfig::bus("can0", 2)).unwrap();
    let mut out = vec![Sample::default_for(&ChannelType::Bus); 4097];
    assert_eq!(
        channel.read_batch(&mut out).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    channel.close().unwrap();
    assert_eq!(
        channel.read_bus_into(&mut [0u8; 2]).io_err().kind(),
        ErrorKind::Closed
    );
    let mut small_out = vec![Sample::default_for(&ChannelType::Bus); 1];
    assert_eq!(
        channel.read_batch(&mut small_out).io_err().kind(),
        ErrorKind::Closed
    );
    assert_eq!(
        channel.write_bus(1, &[1, 2]).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        channel.write_batch(&small_out).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );

    // Replay file exceeding MAX_REPLAY_BYTES is rejected before reading.
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(64 * 1024 * 1024 + 1).unwrap();
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::File(file.path().to_path_buf()),
    )));
    assert_eq!(
        driver
            .open(&ChannelConfig::analog_out(
                "x",
                Range::new(-1.0, 1.0).unwrap()
            ))
            .io_err()
            .kind(),
        ErrorKind::ResourceLimit
    );
}

struct FailingSink {
    limit: usize,
    written: usize,
    pos: u64,
    data: Vec<u8>,
}

impl Write for FailingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() > self.limit {
            return Err(std::io::Error::other("disk full"));
        }
        let allow = buf.len().min(self.limit - self.written);
        self.written += allow;
        let end = (self.pos as usize).min(self.data.len());
        self.data.truncate(end);
        self.pos += allow as u64;
        self.data.extend_from_slice(&buf[..allow]);
        Ok(allow)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for FailingSink {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        match pos {
            SeekFrom::Start(v) => {
                self.pos = v;
                Ok(v)
            }
            SeekFrom::End(v) => {
                let base = self.data.len() as i64;
                let next = base + v;
                if next < 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "oveff",
                    ));
                }
                self.pos = next as u64;
                Ok(self.pos)
            }
            SeekFrom::Current(_) => Ok(self.pos),
        }
    }
}

#[test]
fn recorder_io_errors_and_bus_and_custom_recording() {
    let sink = FailingSink {
        limit: 0,
        written: 0,
        pos: 0,
        data: Vec::new(),
    };
    let err = Recorder::new(sink, RecordConfig::new("dout0", ChannelType::DigitalOut)).io_err();
    assert_eq!(err.kind(), ErrorKind::Io);
    assert!(err.raw_code().is_none());

    let sink = FailingSink {
        limit: 70,
        written: 0,
        pos: 0,
        data: Vec::new(),
    };
    let config = RecordConfig::new("d", ChannelType::DigitalOut);
    let mut recorder = match Recorder::new_with_limits(sink, config, Limits::default()) {
        Ok(rec) => rec,
        Err(err) => panic!("unexpected init error: {err}"),
    };
    assert_eq!(recorder.record_count(), 0);
    // Header is 64 + 1 = 65 bytes; first record writes 15+1=16 -> fails at limit 70.
    let err = recorder
        .record(&Sample::new(SampleValue::Digital(true)))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::Io);

    // Custom recording with a header-only check.
    let mut custom = Recorder::new(
        Cursor::new(Vec::new()),
        RecordConfig::new("cust", ChannelType::Custom("vendor".into())),
    )
    .unwrap();
    custom
        .record(&Sample::new(SampleValue::Custom(fh_io::CustomSample {
            type_name: "vendor".into(),
            data: vec![4, 5].into_boxed_slice(),
        })))
        .unwrap();
    let bytes = custom.finish().unwrap().into_inner();
    assert!(fh_io::decode_replay(&bytes, &Limits::default()).is_ok());
}

#[test]
fn config_kv_error_branches() {
    let limits = Limits::default();
    let cases: &[(&[u8], ErrorKind)] = &[
        (b"channel=x", ErrorKind::Config),
        (b"channel=x\ntype=nope", ErrorKind::Config),
        (b"channel=x\ntype=analog_out\nrange=10", ErrorKind::Config),
        (b"channel=x\ntype=analog_out\nrange=a,b", ErrorKind::Config),
        (
            b"channel=x\ntype=digital_in\nresolution_bits=999",
            ErrorKind::Config,
        ),
        (
            b"channel=x\ntype=digital_in\nmax_sample_rate_hz=99999999999",
            ErrorKind::Config,
        ),
        (
            b"channel=x\ntype=digital_in\nframe_len=99999",
            ErrorKind::Config,
        ),
        (
            b"channel=x\ntype=digital_in\ntimestamp=bad",
            ErrorKind::Config,
        ),
        (
            b"channel=x\ntype=digital_in\nrequire_loopback=maybe",
            ErrorKind::Config,
        ),
        (
            b"channel=x\ntype=digital_in\nrequire_hardware_trigger=maybe",
            ErrorKind::Config,
        ),
        (b"driver=\nchannel=x\ntype=digital_in", ErrorKind::Config),
        (b"channel=x\ntype=bus", ErrorKind::Config),
        (
            b"channel=x\ntype=digital_in\nresolution_bits=0",
            ErrorKind::InvalidArgument,
        ),
        (
            b"channel=x\ntype=digital_in\nmax_sample_rate_hz=0",
            ErrorKind::InvalidArgument,
        ),
        (
            b"channel=x\ntype=digital_in\nframe_len=0",
            ErrorKind::InvalidArgument,
        ),
        (
            b"channel=x\ntype=digital_in\noptions.=v",
            ErrorKind::InvalidArgument,
        ),
    ];
    for (text, expected) in cases {
        let kv = parse_kv(text, &limits).unwrap();
        assert_eq!(
            channel_config_from_kv(&kv, &limits).unwrap_err().kind(),
            *expected,
            "input {:?}",
            String::from_utf8_lossy(text)
        );
    }
    // Options prefix with small limits.
    let kv = parse_kv(b"channel=x\ntype=digital_in\noptions.k=12345", &limits).unwrap();
    assert_eq!(
        channel_config_from_kv(
            &kv,
            &Limits {
                max_config_value_len: 2,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    // Timestamp / analog out round trip through config.
    let kv = parse_kv(
        b"channel=x\ntype=analog_out\nrange=-1,1\ntimestamp=system\nrequire_hardware_trigger=true",
        &limits,
    )
    .unwrap();
    let cfg = channel_config_from_kv(&kv, &limits).unwrap();
    assert_eq!(cfg.timestamp, TimestampSource::System);
    assert!(cfg.require_hardware_trigger);
    // Keep imports exercised.
    let _ = Timestamp {
        ns: 1,
        source: TimestampSource::Virtual,
    };
}
