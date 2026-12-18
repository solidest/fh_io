//! Replay format v1, recorder and script tests (FR-06/07, NFR-04/05).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::{
    decode_replay, ChannelConfig, ChannelType, ErrorKind, IoError, Limits, Range, RecordConfig,
    Recorder, ReplayConfig, ReplayMode, ReplaySource, Sample, SampleValue, Script, ScriptStep,
    SimBackend, SimDriver, Timestamp, TimestampSource, VirtualClock, RAW_CODE_EOF,
};
use std::io::Cursor;
use std::sync::Arc;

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

fn ts(ns: u64) -> Option<Timestamp> {
    Some(Timestamp {
        ns,
        source: TimestampSource::Virtual,
    })
}

fn sample(value: impl Into<SampleValue>, time_ns: Option<u64>) -> Sample {
    Sample {
        value: value.into(),
        timestamp: time_ns.map(|ns| Timestamp {
            ns,
            source: TimestampSource::Virtual,
        }),
    }
}

fn record(
    channel: &str,
    kind: ChannelType,
    frame_len: Option<u16>,
    mode: ReplayMode,
    samples: &[Sample],
) -> Vec<u8> {
    let mut cfg = RecordConfig::new(channel, kind).with_mode(mode);
    if let Some(len) = frame_len {
        cfg = cfg.with_frame_len(len);
    }
    let mut recorder = Recorder::new(Cursor::new(Vec::new()), cfg).unwrap();
    for item in samples {
        recorder.record(item).unwrap();
    }
    recorder.finish().unwrap().into_inner()
}

#[test]
fn record_and_decode_roundtrip_all_kinds() {
    let samples = vec![sample(true, Some(10)), sample(false, Some(20))];
    let bytes = record(
        "din0",
        ChannelType::DigitalIn,
        None,
        ReplayMode::ByStep,
        &samples,
    );
    let data = decode_replay(&bytes, &Limits::default()).unwrap();
    assert_eq!(data.channel, "din0");
    assert_eq!(data.kind, ChannelType::DigitalIn);
    assert!(!data.by_time);
    assert_eq!(data.records.len(), 2);
    assert_eq!(data.records[0].seq, 0);
    assert_eq!(data.records[0].time_ns, 10);
    assert_eq!(data.records[0].value, SampleValue::Digital(true));
    assert_eq!(data.records[1].value, SampleValue::Digital(false));

    let samples = vec![sample(-1.5, Some(0)), sample(2.5, Some(5))];
    let bytes = record(
        "adc0",
        ChannelType::AnalogIn,
        None,
        ReplayMode::ByTime,
        &samples,
    );
    let data = decode_replay(&bytes, &Limits::default()).unwrap();
    assert!(data.by_time);
    assert_eq!(data.records[0].value, SampleValue::Analog(-1.5));
    assert_eq!(data.records[1].time_ns, 5);

    let samples = vec![sample(7u64, Some(1)), sample(9u64, Some(2))];
    let bytes = record(
        "cnt0",
        ChannelType::Counter,
        None,
        ReplayMode::ByStep,
        &samples,
    );
    let data = decode_replay(&bytes, &Limits::default()).unwrap();
    assert_eq!(data.records[1].value, SampleValue::Counter(9));

    let samples = vec![
        sample(fh_io::BusFrame::new(3, vec![1, 2, 3, 4]), Some(1)),
        sample(fh_io::BusFrame::new(4, vec![5, 6, 7, 8]), Some(2)),
    ];
    let bytes = record(
        "can0",
        ChannelType::Bus,
        Some(4),
        ReplayMode::ByStep,
        &samples,
    );
    let data = decode_replay(&bytes, &Limits::default()).unwrap();
    assert_eq!(data.frame_len, Some(4));
    assert_eq!(
        data.records[0].value,
        SampleValue::Bus(fh_io::BusFrame::new(3, vec![1, 2, 3, 4]))
    );

    let custom = fh_io::CustomSample {
        type_name: "custom".into(),
        data: vec![1, 2, 3].into_boxed_slice(),
    };
    let custom_sample = Sample::new(SampleValue::Custom(custom));
    let bytes = record(
        "cust0",
        ChannelType::Custom("custom".into()),
        None,
        ReplayMode::ByStep,
        &[custom_sample],
    );
    let data = decode_replay(&bytes, &Limits::default()).unwrap();
    assert_eq!(data.kind, ChannelType::Custom("custom".into()));
    assert_eq!(
        data.records[0].value,
        SampleValue::Custom(fh_io::CustomSample {
            type_name: "custom".into(),
            data: vec![1, 2, 3].into_boxed_slice()
        })
    );
}

#[test]
fn recorder_to_bytes_and_file_replay_step_mode() {
    let samples = vec![
        sample(1.0, Some(100)),
        sample(2.0, Some(200)),
        sample(3.0, Some(300)),
    ];
    let bytes = record(
        "dac0",
        ChannelType::AnalogOut,
        None,
        ReplayMode::ByStep,
        &samples,
    );
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::from(bytes.clone()),
    )));
    let mut ch = driver
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    for expected in [1.0, 2.0, 3.0] {
        assert_eq!(ch.read().unwrap().value, SampleValue::Analog(expected));
    }
    let err = ch.read().io_err();
    assert_eq!(err.kind(), ErrorKind::Timeout);
    assert_eq!(err.raw_code(), Some(RAW_CODE_EOF));
    // Batch on exhausted replay returns Ok(0).
    let mut out = vec![Sample::default_for(&ChannelType::AnalogOut); 2];
    assert_eq!(ch.read_batch(&mut out).unwrap(), 0);
    // Writes are unsupported.
    assert_eq!(
        ch.write(&Sample::new(SampleValue::Analog(1.0)))
            .io_err()
            .kind(),
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        ch.write_batch(&out).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        ch.write_bus(1, &[1]).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    ch.close().unwrap();
    ch.close().unwrap();
    assert_eq!(ch.read().io_err().kind(), ErrorKind::Closed);

    // File source round trip.
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), &bytes).unwrap();
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::File(file.path().to_path_buf()),
    )));
    let mut ch = driver
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    let mut out = vec![Sample::default_for(&ChannelType::AnalogOut); 2];
    assert_eq!(ch.read_batch(&mut out).unwrap(), 2);
    assert_eq!(out[0].value, SampleValue::Analog(1.0));
    assert_eq!(out[1].value, SampleValue::Analog(2.0));
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(3.0));

    // Missing file -> Io error.
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::File(std::path::PathBuf::from("/nonexistent/fh_io_replay.bin")),
    )));
    let err = driver
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::Io);
}

#[test]
fn replay_by_time_uses_injected_clock_and_timestamps() {
    let samples = vec![
        sample(1u64, Some(100)),
        sample(2u64, Some(200)),
        sample(3u64, Some(200)),
    ];
    let bytes = record(
        "cnt0",
        ChannelType::Counter,
        None,
        ReplayMode::ByTime,
        &samples,
    );
    let clock = Arc::new(VirtualClock::new(50));
    let driver = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Replay(
            ReplayConfig::new(ReplaySource::Bytes(Arc::from(bytes.into_boxed_slice())))
                .mode(ReplayMode::ByTime),
        ));
    let mut ch = driver
        .open(&ChannelConfig::counter("cnt0").with_timestamp(TimestampSource::Virtual))
        .unwrap();
    // Nothing due yet.
    assert_eq!(ch.read().io_err().kind(), ErrorKind::Timeout);
    let mut out = vec![Sample::default_for(&ChannelType::Counter); 3];
    assert_eq!(ch.read_batch(&mut out).unwrap(), 0);
    clock.set_ns(100).unwrap();
    let first = ch.read().unwrap();
    assert_eq!(first.value, SampleValue::Counter(1));
    assert_eq!(
        first.timestamp,
        Some(Timestamp {
            ns: 100,
            source: TimestampSource::Virtual
        })
    );
    clock.set_ns(200).unwrap();
    let mut out = vec![Sample::default_for(&ChannelType::Counter); 4];
    assert_eq!(ch.read_batch(&mut out).unwrap(), 2);
    assert_eq!(out[0].value, SampleValue::Counter(2));
    assert_eq!(out[1].value, SampleValue::Counter(3));
    assert_eq!(ch.read().io_err().raw_code(), Some(RAW_CODE_EOF));
}

#[test]
fn replay_bus_slice_path_and_errors() {
    let samples = vec![
        sample(fh_io::BusFrame::new(1, vec![1, 2]), Some(0)),
        sample(fh_io::BusFrame::new(2, vec![3, 4]), Some(1)),
    ];
    let bytes = record(
        "can0",
        ChannelType::Bus,
        Some(2),
        ReplayMode::ByStep,
        &samples,
    );
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::from(bytes),
    )));
    let mut ch = driver.open(&ChannelConfig::bus("can0", 2)).unwrap();
    let mut buf = [0u8; 2];
    let read = ch.read_bus_into(&mut buf).unwrap();
    assert_eq!(read.frame_id, 1);
    assert_eq!(read.len, 2);
    assert_eq!(buf, [1, 2]);
    let mut small = [0u8; 1];
    assert_eq!(
        ch.read_bus_into(&mut small).io_err().kind(),
        ErrorKind::InvalidArgument
    );

    // read_bus_into on a non-bus replay channel is unsupported.
    let bytes = record(
        "adc0",
        ChannelType::AnalogIn,
        None,
        ReplayMode::ByStep,
        &[sample(1.0, Some(0))],
    );
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::from(bytes),
    )));
    let mut analog = driver
        .open(&ChannelConfig::analog_in(
            "adc0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(
        analog.read_bus_into(&mut buf).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );

    // Replay kind must match configuration.
    let bytes = record(
        "x",
        ChannelType::AnalogOut,
        None,
        ReplayMode::ByStep,
        &[sample(1.0, Some(0))],
    );
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::from(bytes),
    )));
    let err = driver
        .open(&ChannelConfig::analog_in(
            "x",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("kind"));

    // Bus frame length must match configuration.
    let bytes = record(
        "can0",
        ChannelType::Bus,
        Some(4),
        ReplayMode::ByStep,
        &[sample(fh_io::BusFrame::new(1, vec![1, 2, 3, 4]), Some(0))],
    );
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::from(bytes),
    )));
    let err = driver.open(&ChannelConfig::bus("can0", 2)).io_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("frame_len"));
}

#[test]
fn replay_script_source_reuses_engine() {
    let script = vec![
        ScriptStep::new(SampleValue::Digital(true)).at(10),
        ScriptStep::new(SampleValue::Digital(false)).at(20),
    ];
    let clock = Arc::new(VirtualClock::new(0));
    let driver = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Replay(
            ReplayConfig::new(ReplaySource::Script(script.clone())).mode(ReplayMode::ByTime),
        ));
    let mut ch = driver.open(&ChannelConfig::digital_in("din0")).unwrap();
    assert_eq!(ch.read().io_err().kind(), ErrorKind::Timeout);
    clock.set_ns(10).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Digital(true));
    clock.set_ns(20).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Digital(false));
    assert_eq!(ch.read().io_err().raw_code(), Some(RAW_CODE_EOF));

    // Step mode script ignores times.
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::Script(script),
    )));
    let mut ch = driver.open(&ChannelConfig::digital_in("din0")).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Digital(true));
    assert_eq!(ch.read().unwrap().value, SampleValue::Digital(false));

    // Non-monotonic script timestamps are rejected.
    let bad = vec![
        ScriptStep::new(SampleValue::Digital(true)).at(20),
        ScriptStep::new(SampleValue::Digital(false)).at(10),
    ];
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::Script(bad),
    )));
    assert_eq!(
        driver
            .open(&ChannelConfig::digital_in("din0"))
            .io_err()
            .kind(),
        ErrorKind::Config
    );
    // Invalid sample value in script.
    let bad = Script::from_steps(vec![ScriptStep::new(SampleValue::Digital(true))]);
    let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
        ReplaySource::Script(bad.steps().to_vec()),
    )));
    assert_eq!(
        driver
            .open(&ChannelConfig::analog_in(
                "adc",
                Range::new(-1.0, 1.0).unwrap()
            ))
            .io_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
}

#[test]
fn recorder_drop_flushes_and_finishes() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_path_buf();
    {
        let sink = std::fs::File::create(&path).unwrap();
        let mut recorder =
            Recorder::new(sink, RecordConfig::new("dout0", ChannelType::DigitalOut)).unwrap();
        recorder.record(&sample(true, Some(5))).unwrap();
        recorder.record(&sample(false, Some(6))).unwrap();
        // Dropped without finish: Drop backfills and flushes.
    }
    let bytes = std::fs::read(&path).unwrap();
    let data = decode_replay(&bytes, &Limits::default()).unwrap();
    assert_eq!(data.records.len(), 2);
    assert_eq!(data.records[1].value, SampleValue::Digital(false));
    assert_eq!(data.records[1].time_ns, 6);
}

#[test]
fn recorder_validates_limits_and_samples() {
    let mut recorder = Recorder::new_with_limits(
        Cursor::new(Vec::new()),
        RecordConfig::new("dout0", ChannelType::DigitalOut),
        Limits {
            max_replay_records: 1,
            ..Default::default()
        },
    )
    .unwrap();
    recorder.record(&sample(true, Some(0))).unwrap();
    assert_eq!(
        recorder.record(&sample(false, Some(1))).io_err().kind(),
        ErrorKind::ResourceLimit
    );

    let tiny_header = Recorder::new_with_limits(
        Cursor::new(Vec::new()),
        RecordConfig::new("dout0", ChannelType::DigitalOut),
        Limits {
            max_replay_bytes: 10,
            ..Default::default()
        },
    );
    match tiny_header {
        Err(err) => assert_eq!(err.kind(), ErrorKind::ResourceLimit),
        Ok(_) => panic!("expected header limit error"),
    }

    let mut recorder = Recorder::new_with_limits(
        Cursor::new(Vec::new()),
        RecordConfig::new("adc0", ChannelType::AnalogIn),
        Limits {
            max_replay_bytes: 80,
            ..Default::default()
        },
    )
    .unwrap();
    // First record: 15 + 8 = 23 bytes -> total 66 + 8? header 68 bytes, so this
    // should exceed the limit.
    let err = recorder.record(&sample(1.0, Some(0))).io_err();
    assert_eq!(err.kind(), ErrorKind::ResourceLimit);

    let mut recorder = Recorder::new(
        Cursor::new(Vec::new()),
        RecordConfig::new("adc0", ChannelType::AnalogIn),
    )
    .unwrap();
    assert_eq!(recorder.record(&sample(1.0, Some(10))).unwrap(), ());
    // Time going backwards is rejected.
    assert_eq!(
        recorder.record(&sample(2.0, Some(5))).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    // Wrong sample type is rejected.
    assert_eq!(
        recorder.record(&sample(true, Some(20))).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    // NaN analog rejected.
    assert_eq!(
        recorder.record(&sample(f64::NAN, Some(20))).io_err().kind(),
        ErrorKind::InvalidArgument
    );
}

#[test]
fn decode_rejects_malformed_inputs_without_panicking() {
    let base = record(
        "dout0",
        ChannelType::DigitalOut,
        None,
        ReplayMode::ByStep,
        &[sample(true, Some(1)), sample(false, Some(2))],
    );
    let limits = Limits::default();
    assert!(decode_replay(&base, &limits).is_ok());

    // Bad magic.
    let mut bad = base.clone();
    bad[0] = b'X';
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Bad version.
    let mut bad = base.clone();
    bad[8] = 2;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Reserved header flags.
    let mut bad = base.clone();
    bad[13] |= 0x02;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Reserved u32 field.
    let mut bad = base.clone();
    bad[16] = 1;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Reserved fixed header bytes.
    let mut bad = base.clone();
    bad[30] = 1;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Wrong header_len.
    let mut bad = base.clone();
    let header_len = u16::from_le_bytes([bad[10], bad[11]]);
    let changed = (header_len + 1).to_le_bytes();
    bad[10..12].copy_from_slice(&changed);
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Zero channel length / invalid kind.
    let mut bad = base.clone();
    bad[12] = 0;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    bad[12] = 8;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // frame_len non-zero for non-bus.
    let mut bad = base.clone();
    bad[14] = 1;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Truncations at every length below the header.
    for len in 0..20 {
        let err = decode_replay(&base[..len], &limits).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Protocol);
    }
    // Truncated record payload.
    let cut = base.len() - 1;
    assert_eq!(
        decode_replay(&base[..cut], &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Trailing byte.
    let mut trailing = base.clone();
    trailing.push(0);
    assert_eq!(
        decode_replay(&trailing, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Reserved record flags.
    let header_len = u16::from_le_bytes([base[10], base[11]]) as usize;
    let record_offset = header_len;
    let mut bad = base.clone();
    bad[record_offset + 12] = 0x02;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Payload length mismatch (digital expects 1 byte).
    let mut bad = base.clone();
    bad[record_offset + 13] = 2;
    bad[record_offset + 14] = 0;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::InvalidFrame
    );
    // Invalid digital payload (2 is not 0/1).
    let mut bad = base.clone();
    bad[record_offset + 15] = 2;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::InvalidFrame
    );
    // Non-increasing sequence number.
    let mut bad = base.clone();
    // Second record seq is at record_offset + (15+1) = record_offset+16.
    let second = record_offset + 16;
    bad[second..second + 4].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Non-monotonic time.
    let mut bad = base.clone();
    bad[second + 4..second + 12].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Non-UTF8 channel name.
    let mut bad = base.clone();
    bad[64] = 0xff;
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Limits.
    assert_eq!(
        decode_replay(
            &base,
            &Limits {
                max_replay_bytes: 10,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    assert_eq!(
        decode_replay(
            &base,
            &Limits {
                max_replay_records: 1,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    assert_eq!(
        decode_replay(
            &base,
            &Limits {
                max_channel_name_len: 2,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    // Analog NaN payload.
    let analog = record(
        "adc0",
        ChannelType::AnalogIn,
        None,
        ReplayMode::ByStep,
        &[sample(1.0, Some(0))],
    );
    let header_len = u16::from_le_bytes([analog[10], analog[11]]) as usize;
    let mut bad = analog.clone();
    bad[header_len + 15..header_len + 23].copy_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::InvalidFrame
    );
    // Bus with zero frame_len is rejected.
    let bus = record(
        "can0",
        ChannelType::Bus,
        Some(2),
        ReplayMode::ByStep,
        &[sample(fh_io::BusFrame::new(1, vec![1, 2]), Some(0))],
    );
    let mut bad = bus.clone();
    bad[14..16].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(
        decode_replay(&bad, &limits).unwrap_err().kind(),
        ErrorKind::Protocol
    );
    // Record config rejects frame_len on non-bus and missing frame_len on bus.
    assert!(Recorder::new(
        Cursor::new(Vec::new()),
        RecordConfig::new("dout0", ChannelType::DigitalOut).with_frame_len(2)
    )
    .is_err());
    assert!(Recorder::new(
        Cursor::new(Vec::new()),
        RecordConfig::new("can0", ChannelType::Bus)
    )
    .is_err());
    // Keep ts helper referenced.
    assert_eq!(ts(3).unwrap().ns, 3);
}
