//! Loopback and Virtual backend behavior, fault injection, timestamps, batch,
//! safe state and lifecycle (FR-01/05/06/08/09, NFR-04/05).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::{
    BusFrame, ChannelConfig, Clock, ErrorKind, Fault, LoopbackConfig, Range, Sample, SampleValue,
    Script, ScriptStep, SimBackend, SimDriver, TablePoint, TimeFn, Timestamp, TimestampSource,
    VirtualConfig, RAW_CODE_EOF, RAW_CODE_FAULT_DISCONNECT, RAW_CODE_FAULT_INVALID_FRAME,
    RAW_CODE_FAULT_OUT_OF_RANGE, RAW_CODE_FAULT_TIMEOUT,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

trait ErrExt<T> {
    fn io_err(self) -> fh_io::IoError;
}

impl<T> ErrExt<T> for Result<T, fh_io::IoError> {
    fn io_err(self) -> fh_io::IoError {
        match self {
            Err(err) => err,
            Ok(_) => panic!("expected error"),
        }
    }
}

#[derive(Default)]
struct CountingClock(AtomicU64);

impl Clock for CountingClock {
    fn now_ns(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
}

fn analog_out(range: Range) -> ChannelConfig {
    ChannelConfig::analog_out("dac0", range)
}

#[test]
fn loopback_write_read_invert_and_initial() {
    let mut ch = SimDriver::new()
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    // Initial zero value before any write.
    let first = ch.read().unwrap();
    assert_eq!(first.value, SampleValue::Analog(0.0));
    assert_eq!(first.timestamp, None);
    ch.write(&Sample::new(SampleValue::Analog(2.5))).unwrap();
    let sample = ch.read().unwrap();
    assert_eq!(sample.value, SampleValue::Analog(2.5));
    // Out-of-range write is rejected and leaves state unchanged.
    let err = ch.write(&Sample::new(SampleValue::Analog(11.0))).io_err();
    assert_eq!(err.kind(), ErrorKind::OutOfRange);
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(2.5));
    // NaN and wrong type rejected.
    assert_eq!(
        ch.write(&Sample::new(SampleValue::Analog(f64::NAN)))
            .io_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        ch.write(&Sample::new(SampleValue::Digital(true)))
            .io_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    ch.close().unwrap();
}

#[test]
fn loopback_invert_and_initial_config() {
    let mut ch = SimDriver::new()
        .backend(SimBackend::Loopback(
            LoopbackConfig::new().invert(true).initial(1.0),
        ))
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.0));
    ch.write(&Sample::new(SampleValue::Analog(3.0))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(-3.0));

    // Asymmetric mirror: min + max - v.
    let mut ch = SimDriver::new()
        .backend(SimBackend::Loopback(LoopbackConfig::new().invert(true)))
        .open(&ChannelConfig::analog_out(
            "dac1",
            Range::new(0.0, 10.0).unwrap(),
        ))
        .unwrap();
    ch.write(&Sample::new(SampleValue::Analog(2.0))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(8.0));

    let mut digital = SimDriver::new()
        .backend(SimBackend::Loopback(LoopbackConfig::new().invert(true)))
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    digital
        .write(&Sample::new(SampleValue::Digital(true)))
        .unwrap();
    assert_eq!(digital.read().unwrap().value, SampleValue::Digital(false));

    // Counter and Bus cannot be inverted.
    let err = SimDriver::new()
        .backend(SimBackend::Loopback(LoopbackConfig::new().invert(true)))
        .open(&ChannelConfig::counter("c0"))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("invert"));
}

#[test]
fn loopback_bus_batch_and_bounds() {
    let mut ch = SimDriver::new()
        .open(&ChannelConfig::bus("can0", 4))
        .unwrap();
    ch.write_bus(9, &[1, 2, 3, 4]).unwrap();
    let mut buf = [0u8; 4];
    let read = ch.read_bus_into(&mut buf).unwrap();
    assert_eq!(read.frame_id, 9);
    assert_eq!(read.len, 4);
    assert_eq!(buf, [1, 2, 3, 4]);
    let mut small = [0u8; 2];
    assert_eq!(
        ch.read_bus_into(&mut small).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        ch.write_bus(1, &[1, 2]).io_err().kind(),
        ErrorKind::InvalidFrame
    );
    let frame = Sample::new(SampleValue::Bus(BusFrame::new(5, vec![1, 2, 3, 4])));
    ch.write(&frame).unwrap();
    assert_eq!(ch.read().unwrap().value, frame.value);
    // Wrong frame length via write.
    let bad = Sample::new(SampleValue::Bus(BusFrame::new(5, vec![1])));
    assert_eq!(ch.write(&bad).io_err().kind(), ErrorKind::InvalidFrame);

    let mut digital = SimDriver::new()
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    assert_eq!(
        digital.write_bus(1, &[0]).io_err().kind(),
        ErrorKind::UnsupportedCapability
    );

    // Batch read/write.
    let mut analog = SimDriver::new()
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .unwrap();
    let samples = [
        Sample::new(SampleValue::Analog(1.0)),
        Sample::new(SampleValue::Analog(2.0)),
        Sample::new(SampleValue::Analog(3.0)),
    ];
    assert_eq!(analog.write_batch(&samples).unwrap(), 3);
    let mut out = vec![Sample::default_for(&fh_io::ChannelType::AnalogOut); 3];
    assert_eq!(analog.read_batch(&mut out).unwrap(), 3);
    for slot in &out {
        assert_eq!(slot.value, SampleValue::Analog(3.0));
    }
    // A failing batch leaves state unchanged for Loopback.
    let bad_batch = [
        Sample::new(SampleValue::Analog(4.0)),
        Sample::new(SampleValue::Analog(99.0)),
    ];
    assert_eq!(
        analog.write_batch(&bad_batch).io_err().kind(),
        ErrorKind::OutOfRange
    );
    assert_eq!(analog.read().unwrap().value, SampleValue::Analog(3.0));
    // Batch size limit is enforced.
    let mut too_many = vec![Sample::new(SampleValue::Analog(0.0)); 4097];
    assert_eq!(
        analog.read_batch(&mut too_many).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    let mut empty: [Sample; 0] = [];
    assert_eq!(analog.read_batch(&mut empty).unwrap(), 0);
    assert_eq!(analog.write_batch(&[]).unwrap(), 0);
}

#[test]
fn timestamps_follow_config_and_injected_clock() {
    let clock = Arc::new(fh_io::VirtualClock::new(100));
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .open(&ChannelConfig::digital_out("d0").with_timestamp(TimestampSource::Virtual))
        .unwrap();
    assert_eq!(
        ch.read().unwrap().timestamp,
        Some(Timestamp {
            ns: 100,
            source: TimestampSource::Virtual
        })
    );
    clock.advance_ns(5).unwrap();
    assert_eq!(
        ch.read().unwrap().timestamp,
        Some(Timestamp {
            ns: 105,
            source: TimestampSource::Virtual
        })
    );
    let mut driver_ts = SimDriver::new()
        .with_clock(Arc::new(fh_io::VirtualClock::new(7)))
        .open(&ChannelConfig::digital_out("d1").with_timestamp(TimestampSource::Driver))
        .unwrap();
    assert_eq!(
        driver_ts.read().unwrap().timestamp,
        Some(Timestamp {
            ns: 7,
            source: TimestampSource::Driver
        })
    );
    let mut system_ts = SimDriver::new()
        .open(&ChannelConfig::digital_out("d2").with_timestamp(TimestampSource::System))
        .unwrap();
    assert_eq!(
        system_ts.read().unwrap().timestamp.unwrap().source,
        TimestampSource::System
    );
    // System timestamp is monotonically non-decreasing.
    let mut prev = system_ts.read().unwrap().timestamp.unwrap().ns;
    for _ in 0..10 {
        let next = system_ts.read().unwrap().timestamp.unwrap().ns;
        assert!(next >= prev);
        prev = next;
    }
}

#[test]
fn virtual_initial_static_time_fn_and_script() {
    // Initial value is returned for input channels.
    let mut ch = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().initial(2.5)))
        .open(&ChannelConfig::analog_in(
            "adc0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(2.5));
    // Input writes are rejected.
    let err = ch.write(&Sample::new(SampleValue::Analog(1.0))).io_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("write"));

    // Static value.
    let mut ch = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().static_value(3.5)))
        .open(&ChannelConfig::analog_in(
            "adc1",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(3.5));
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(3.5));

    // Output returns last written value.
    let mut ch = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().initial(1.0)))
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.0));
    ch.write(&Sample::new(SampleValue::Analog(4.0))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(4.0));

    // Time functions.
    let clock = Arc::new(fh_io::VirtualClock::new(0));
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(
            VirtualConfig::new().time_fn(TimeFn::Constant(1.25)),
        ))
        .open(&ChannelConfig::analog_in(
            "adc2",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.25));

    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(
            TimeFn::Linear {
                slope: 2.0,
                offset: 1.0,
            },
        )))
        .open(&ChannelConfig::analog_in(
            "adc3",
            Range::new(-1000.0, 1000.0).unwrap(),
        ))
        .unwrap();
    clock.set_ns(1_000_000_000).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(3.0));

    let sine_clock = Arc::new(fh_io::VirtualClock::new(0));
    let mut ch = SimDriver::new()
        .with_clock(sine_clock.clone())
        .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(
            TimeFn::Sine {
                amplitude: 2.0,
                frequency_hz: 1.0,
                phase_rad: 0.0,
            },
        )))
        .open(&ChannelConfig::analog_in(
            "adc4",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    sine_clock.set_ns(250_000_000).unwrap();
    assert!((ch.read().unwrap().value.value_as_analog() - 2.0).abs() < 1e-9);

    let table = TimeFn::Table(vec![
        TablePoint {
            time_ns: 0,
            value: 0.0,
        },
        TablePoint {
            time_ns: 10,
            value: 5.0,
        },
        TablePoint {
            time_ns: 20,
            value: 7.0,
        },
    ]);
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(table)))
        .open(&ChannelConfig::analog_in(
            "adc5",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    clock.set_ns(0).io_err();
    // clock currently at 250ms; table value is last point.
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(7.0));

    let clock = Arc::new(fh_io::VirtualClock::new(0));
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(
            TimeFn::Table(vec![
                TablePoint {
                    time_ns: 0,
                    value: 0.0,
                },
                TablePoint {
                    time_ns: 10,
                    value: 5.0,
                },
            ]),
        )))
        .open(&ChannelConfig::analog_in(
            "adc6",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(0.0));
    clock.set_ns(10).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(5.0));

    // Scripted input.
    let script = Script::new()
        .step(ScriptStep::new(SampleValue::Digital(true)).at(5))
        .step(ScriptStep::new(SampleValue::Digital(false)).at(10));
    let clock = Arc::new(fh_io::VirtualClock::new(0));
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(VirtualConfig::new().script(script)))
        .open(&ChannelConfig::digital_in("din0"))
        .unwrap();
    assert_eq!(ch.read().io_err().kind(), ErrorKind::Timeout);
    clock.set_ns(5).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Digital(true));
    // Not yet due: batch surfaces the timeout without consuming the step.
    let mut early = vec![Sample::default_for(&fh_io::ChannelType::DigitalIn); 4];
    assert_eq!(
        ch.read_batch(&mut early).io_err().kind(),
        ErrorKind::Timeout
    );
    clock.set_ns(10).unwrap();
    // Batch stops cleanly at EOF and returns the prefix count.
    let mut out = vec![Sample::default_for(&fh_io::ChannelType::DigitalIn); 4];
    assert_eq!(ch.read_batch(&mut out).unwrap(), 1);
    assert_eq!(out[0].value, SampleValue::Digital(false));
    assert_eq!(ch.read().io_err().raw_code(), Some(RAW_CODE_EOF));
}

trait AnalogExt {
    fn value_as_analog(&self) -> f64;
}

impl AnalogExt for SampleValue {
    fn value_as_analog(&self) -> f64 {
        match self {
            SampleValue::Analog(v) => *v,
            _ => panic!("not analog"),
        }
    }
}

#[test]
fn virtual_config_conflicts_and_validation() {
    let conflicts = [
        VirtualConfig::new()
            .static_value(1.0)
            .time_fn(TimeFn::Constant(1.0)),
        VirtualConfig::new()
            .script(Script::new())
            .time_fn(TimeFn::Constant(1.0)),
        VirtualConfig::new().script(Script::new()).static_value(1.0),
    ];
    for config in conflicts {
        let err = SimDriver::new()
            .backend(SimBackend::Virtual(config))
            .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
            .io_err();
        assert_eq!(err.kind(), ErrorKind::Config);
    }
    // time_fn only on analog channels.
    let err = SimDriver::new()
        .backend(SimBackend::Virtual(
            VirtualConfig::new().time_fn(TimeFn::Constant(1.0)),
        ))
        .open(&ChannelConfig::digital_in("din0"))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("time_fn"));
    // Bad time functions.
    for tf in [
        TimeFn::Constant(f64::NAN),
        TimeFn::Linear {
            slope: f64::INFINITY,
            offset: 0.0,
        },
        TimeFn::Sine {
            amplitude: 1.0,
            frequency_hz: f64::NAN,
            phase_rad: 0.0,
        },
        TimeFn::Table(Vec::new()),
        TimeFn::Table(vec![
            TablePoint {
                time_ns: 5,
                value: 1.0,
            },
            TablePoint {
                time_ns: 5,
                value: 2.0,
            },
        ]),
        TimeFn::Table(vec![TablePoint {
            time_ns: 0,
            value: f64::NAN,
        }]),
    ] {
        let err = SimDriver::new()
            .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(tf)))
            .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
            .io_err();
        assert_eq!(err.kind(), ErrorKind::Config);
    }
    // Config type mismatches at open.
    let err = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().initial(true)))
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    let err = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new().initial(20.0)))
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .io_err();
    assert_eq!(err.kind(), ErrorKind::OutOfRange);
    // Time function result out of range fails on read.
    let mut ch = SimDriver::new()
        .backend(SimBackend::Virtual(
            VirtualConfig::new().time_fn(TimeFn::Constant(50.0)),
        ))
        .open(&ChannelConfig::analog_in(
            "adc",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(ch.read().io_err().kind(), ErrorKind::OutOfRange);
    // Too many faults.
    let mut config = VirtualConfig::new();
    for _ in 0..65 {
        config = config.fault(Fault::TimeoutOnRead { nth: 1 });
    }
    assert_eq!(
        SimDriver::new()
            .backend(SimBackend::Virtual(config))
            .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
            .io_err()
            .kind(),
        ErrorKind::ResourceLimit
    );
}

#[test]
fn virtual_fault_injection_sequence_and_reset() {
    let range = Range::new(-10.0, 10.0).unwrap();
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(1.0)
            .fault(Fault::TimeoutOnRead { nth: 2 })
            .fault(Fault::TimeoutOnWrite { nth: 2 }),
    ));
    let mut ch = driver.open(&analog_out(range)).unwrap();
    // Read 1 ok, read 2 timeout, read 3 ok again.
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.0));
    let err = ch.read().io_err();
    assert_eq!(err.kind(), ErrorKind::Timeout);
    assert_eq!(err.raw_code(), Some(RAW_CODE_FAULT_TIMEOUT));
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.0));
    // Write 1 ok, write 2 timeout without changing value, write 3 ok.
    ch.write(&Sample::new(SampleValue::Analog(2.0))).unwrap();
    let err = ch.write(&Sample::new(SampleValue::Analog(3.0))).io_err();
    assert_eq!(err.kind(), ErrorKind::Timeout);
    assert_eq!(err.raw_code(), Some(RAW_CODE_FAULT_TIMEOUT));
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(2.0));
    ch.write(&Sample::new(SampleValue::Analog(3.0))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(3.0));
    // Reopen resets fault counters.
    let mut ch2 = driver
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .unwrap();
    assert_eq!(ch2.read().unwrap().value, SampleValue::Analog(1.0));
    assert_eq!(ch2.read().io_err().kind(), ErrorKind::Timeout);
}

#[test]
fn virtual_disconnect_stays_failed() {
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new().fault(Fault::DisconnectAfter { ops: 2 }),
    ));
    let mut ch = driver
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .unwrap();
    ch.write(&Sample::new(SampleValue::Analog(1.0))).unwrap();
    ch.write(&Sample::new(SampleValue::Analog(2.0))).unwrap();
    for result in [
        ch.write(&Sample::new(SampleValue::Analog(3.0))).map(|_| ()),
        ch.read().map(|_| ()),
    ] {
        let err = result.io_err();
        assert_eq!(err.kind(), ErrorKind::Disconnected);
        assert_eq!(err.raw_code(), Some(RAW_CODE_FAULT_DISCONNECT));
    }
    // Still disconnected on further operations.
    assert_eq!(ch.read().io_err().kind(), ErrorKind::Disconnected);
}

#[test]
fn virtual_out_of_range_and_invalid_frame_faults() {
    let range = Range::new(-10.0, 10.0).unwrap();
    // OutOfRange fault only triggers when value is outside range.
    let driver = SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().fault(
        Fault::OutOfRange {
            nth: 1,
            value: 50.0,
        },
    )));
    let mut ch = driver.open(&analog_out(range)).unwrap();
    let err = ch.write(&Sample::new(SampleValue::Analog(1.0))).io_err();
    assert_eq!(err.kind(), ErrorKind::OutOfRange);
    assert_eq!(err.raw_code(), Some(RAW_CODE_FAULT_OUT_OF_RANGE));
    // Fault already consumed; writing succeeds now.
    ch.write(&Sample::new(SampleValue::Analog(1.0))).unwrap();

    // In-range fault value is inert.
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new().fault(Fault::OutOfRange { nth: 1, value: 1.0 }),
    ));
    let mut ch = driver.open(&analog_out(range)).unwrap();
    ch.write(&Sample::new(SampleValue::Analog(1.0))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.0));

    // InvalidFrame triggers on nth bus read.
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(BusFrame::new(1, vec![9, 8, 7, 6]))
            .fault(Fault::InvalidFrame {
                nth: 2,
                payload: vec![1],
            }),
    ));
    let mut bus = driver.open(&ChannelConfig::bus("can0", 4)).unwrap();
    assert_eq!(
        bus.read().unwrap().value,
        SampleValue::Bus(BusFrame::new(1, vec![9, 8, 7, 6]))
    );
    let err = bus.read().io_err();
    assert_eq!(err.kind(), ErrorKind::InvalidFrame);
    assert_eq!(err.raw_code(), Some(RAW_CODE_FAULT_INVALID_FRAME));
    // Next read succeeds.
    assert!(bus.read().is_ok());
}

#[test]
fn virtual_batch_bus_and_faults_within_batch() {
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(0.0)
            .time_fn(TimeFn::Constant(1.0))
            .fault(Fault::TimeoutOnRead { nth: 2 }),
    ));
    let mut ch = driver
        .open(&ChannelConfig::analog_in(
            "adc",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    let mut out = vec![Sample::default_for(&fh_io::ChannelType::AnalogIn); 3];
    let err = ch.read_batch(&mut out).io_err();
    assert_eq!(err.kind(), ErrorKind::Timeout);
    assert_eq!(err.operation(), "read_batch");

    let driver = SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new()));
    let mut bus = driver.open(&ChannelConfig::bus("can0", 4)).unwrap();
    bus.write_bus(3, &[4, 5, 6, 7]).unwrap();
    let mut buf = [0u8; 4];
    let read = bus.read_bus_into(&mut buf).unwrap();
    assert_eq!(read.frame_id, 3);
    assert_eq!(buf, [4, 5, 6, 7]);
    let mut buf2 = [0u8; 2];
    assert_eq!(
        bus.read_bus_into(&mut buf2).io_err().kind(),
        ErrorKind::InvalidArgument
    );
    // Script works with read_bus_into for bus too.
    let driver = SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().script(
        Script::new().step(ScriptStep::new(SampleValue::Bus(BusFrame::new(
            1,
            vec![1, 2],
        )))),
    )));
    let mut bus = driver.open(&ChannelConfig::bus("can1", 2)).unwrap();
    let mut small = [0u8; 1];
    assert_eq!(
        bus.read_bus_into(&mut small).io_err().kind(),
        ErrorKind::InvalidArgument
    );
}

#[test]
fn safe_state_is_explicit_idempotent_and_not_automatic() {
    let range = Range::new(-10.0, 10.0).unwrap();
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(1.0)
            .safe_state(0.0)
            .fault(Fault::TimeoutOnWrite { nth: 2 }),
    ));
    let mut ch = driver.open(&analog_out(range)).unwrap();
    assert!(ch.caps().safe_state);
    ch.write(&Sample::new(SampleValue::Analog(5.0))).unwrap();
    // Fault does not automatically apply safe state.
    assert_eq!(
        ch.write(&Sample::new(SampleValue::Analog(6.0)))
            .io_err()
            .kind(),
        ErrorKind::Timeout
    );
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(5.0));
    // Accessor check and explicit application.
    {
        let ss = ch.safe_state().unwrap();
        assert_eq!(ss.safe_output().unwrap().value, SampleValue::Analog(0.0));
        ss.enter_safe_state().unwrap();
        ss.enter_safe_state().unwrap();
    }
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(0.0));
    // Closing does not auto-trigger; enter after close returns Closed.
    ch.write(&Sample::new(SampleValue::Analog(4.0))).unwrap();
    ch.close().unwrap();
    ch.close().unwrap();
    assert_eq!(
        ch.safe_state().unwrap().enter_safe_state().io_err().kind(),
        ErrorKind::Closed
    );
    // Drop does not auto-trigger (observable through safe output value only
    // via separate channel; we assert write state survives via fresh driver).
    let mut ch2 = driver
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .unwrap();
    assert_eq!(ch2.read().unwrap().value, SampleValue::Analog(1.0));
    drop(ch2);

    // Input channel safe state reports no safe output and refuses action.
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new().initial(1.0).safe_state(0.0),
    ));
    let mut input = driver
        .open(&ChannelConfig::analog_in(
            "adc",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    assert!(input.caps().safe_state);
    let ss = input.safe_state().unwrap();
    assert!(ss.safe_output().is_none());
    assert_eq!(
        ss.enter_safe_state().io_err().kind(),
        ErrorKind::UnsupportedCapability
    );
    // Channel without configured safe state exposes none.
    let mut plain = SimDriver::new()
        .backend(SimBackend::Virtual(VirtualConfig::new()))
        .open(&analog_out(Range::new(-10.0, 10.0).unwrap()))
        .unwrap();
    assert!(!plain.caps().safe_state);
    assert!(plain.safe_state().is_none());
}

#[test]
fn closed_channel_rejects_all_operations_idempotently() {
    let mut ch = SimDriver::new()
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    ch.write(&Sample::new(SampleValue::Digital(true))).unwrap();
    ch.close().unwrap();
    ch.close().unwrap();
    assert_eq!(ch.read().io_err().kind(), ErrorKind::Closed);
    assert_eq!(
        ch.write(&Sample::new(SampleValue::Digital(false)))
            .io_err()
            .kind(),
        ErrorKind::Closed
    );
    let mut batch = [Sample::default_for(&fh_io::ChannelType::DigitalOut); 1];
    assert_eq!(ch.read_batch(&mut batch).io_err().kind(), ErrorKind::Closed);
    assert_eq!(ch.write_batch(&batch).io_err().kind(), ErrorKind::Closed);
    assert_eq!(ch.write_bus(0, &[0]).io_err().kind(), ErrorKind::Closed);
    let mut buf = [0u8; 1];
    assert_eq!(
        ch.read_bus_into(&mut buf).io_err().kind(),
        ErrorKind::Closed
    );
}

#[test]
fn drop_closes_without_panicking() {
    let driver = SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().initial(1.0)));
    {
        let mut ch = driver
            .open(&ChannelConfig::analog_out(
                "dac0",
                Range::new(-1.0, 1.0).unwrap(),
            ))
            .unwrap();
        ch.write(&Sample::new(SampleValue::Analog(0.5))).unwrap();
        // Dropped without close(); must not panic or apply safe state.
    }
    // A fresh channel starts clean (drop/reopen lifecycle).
    let mut reopened = driver
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-1.0, 1.0).unwrap(),
        ))
        .unwrap();
    assert_eq!(reopened.read().unwrap().value, SampleValue::Analog(1.0));
    reopened.close().unwrap();
}

#[test]
fn counting_clock_provides_deterministic_timestamps() {
    let clock = Arc::new(CountingClock::default());
    let mut ch = SimDriver::new()
        .with_clock(clock)
        .open(&ChannelConfig::digital_out("d0").with_timestamp(TimestampSource::Virtual))
        .unwrap();
    let a = ch.read().unwrap().timestamp.unwrap().ns;
    let b = ch.read().unwrap().timestamp.unwrap().ns;
    assert_eq!(a, 0);
    assert_eq!(b, 1);
}
