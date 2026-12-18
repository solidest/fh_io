//! Conformance suite exercised against built-in sim backends (FR-03/08,
//! NFR-02/07).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::caps::{
    ChannelCaps, ChannelType, Direction, DriverCaps, PlatformMask, Range, TimestampCaps,
};
use fh_io::{
    ChannelConfig, Driver, Fault, IoError, LoopbackConfig, Sample, SampleValue, SimBackend,
    SimDriver, TimeFn, VirtualConfig,
};
use fh_io_conformance::{run_driver_suite, Suite};

#[test]
fn sim_loopback_passes_auto_suite() {
    let report = run_driver_suite(&SimDriver::new()).unwrap();
    assert_eq!(report.channels_checked, 6);
    assert_eq!(report.skipped, 0);
    assert!(report.checks() > 50, "checks={}", report.checks());
}

#[test]
fn sim_loopback_invert_and_bus_pass_explicit_suite() {
    let invert_driver =
        SimDriver::new().backend(SimBackend::Loopback(LoopbackConfig::new().invert(true)));
    let report = Suite::new(&invert_driver)
        .config(ChannelConfig::digital_out("d0"))
        .config(ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .run()
        .unwrap();
    assert_eq!(report.channels_checked, 2);
    assert_eq!(report.skipped, 0);

    let plain_driver = SimDriver::new().backend(SimBackend::Loopback(LoopbackConfig::new()));
    let report = Suite::new(&plain_driver)
        .config(ChannelConfig::counter("cnt0"))
        .config(ChannelConfig::bus("can0", 8))
        .run()
        .unwrap();
    assert_eq!(report.channels_checked, 2);
}

#[test]
fn sim_virtual_configs_pass_suite() {
    let initial_driver =
        SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().initial(1.5)));
    let report = Suite::new(&initial_driver)
        .config(ChannelConfig::analog_in(
            "adc0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .run()
        .unwrap();
    assert_eq!(report.channels_checked, 1);

    let static_driver =
        SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().static_value(2.5)));
    Suite::new(&static_driver)
        .config(ChannelConfig::analog_in(
            "adc0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .run()
        .unwrap();

    let time_driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new().time_fn(TimeFn::Constant(0.5)),
    ));
    Suite::new(&time_driver)
        .config(ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .run()
        .unwrap();

    let output_driver =
        SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().safe_state(0.0)));
    let report = Suite::new(&output_driver)
        .config(ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .run()
        .unwrap();
    assert!(report.checks() > 20);

    let input_safe_driver =
        SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new().safe_state(false)));
    Suite::new(&input_safe_driver)
        .config(ChannelConfig::digital_in("din0"))
        .run()
        .unwrap();

    let bus_driver = SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new()));
    Suite::new(&bus_driver)
        .config(ChannelConfig::bus("can0", 4))
        .run()
        .unwrap();

    let digital_driver = SimDriver::new().backend(SimBackend::Virtual(VirtualConfig::new()));
    Suite::new(&digital_driver)
        .config(ChannelConfig::digital_out("dout0"))
        .config(ChannelConfig::counter("cnt0"))
        .run()
        .unwrap();
}

#[test]
fn virtual_fault_injection_config_is_still_driver_semantics() {
    // A fault that is still structured/emitting events is allowed by the suite:
    // read errors are accepted on input channels when traced correctly.
    let driver = SimDriver::new().backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(0.0)
            .fault(Fault::TimeoutOnRead { nth: 1 }),
    ));
    let report = Suite::new(&driver)
        .config(ChannelConfig::analog_in(
            "adc0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .run();
    // Fault returns Timeout on read which the suite treats as a structured error.
    assert!(report.is_ok(), "{report:?}");
}

struct BrokenDriver;

struct BrokenChannel {
    caps: ChannelCaps,
    closed: bool,
}

impl Driver for BrokenDriver {
    fn driver_name(&self) -> &str {
        "broken"
    }

    fn capabilities(&self) -> DriverCaps {
        DriverCaps {
            driver_name: "broken".into(),
            protocol_version: 1,
            supported_kinds: vec![ChannelType::DigitalIn],
            max_channels: None,
            timestamp: TimestampCaps::NONE,
            supports_loopback: false,
            supports_fault_injection: false,
            supports_recording: false,
            supports_safe_state: false,
            platform: PlatformMask::ALL,
        }
    }

    fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn fh_io::Channel>, IoError> {
        Ok(Box::new(BrokenChannel {
            caps: ChannelCaps {
                kind: cfg.kind.clone(),
                direction: Direction::In,
                resolution_bits: Some(1),
                range: None,
                max_sample_rate_hz: Some(1000),
                timestamp: TimestampCaps::FULL,
                frame_len: None,
                loopback: false,
                hardware_trigger: false,
                safe_state: false,
                max_batch: None,
                zero_copy_slice: false,
            },
            closed: false,
        }))
    }
}

impl fh_io::Channel for BrokenChannel {
    fn caps(&self) -> ChannelCaps {
        self.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        // Violates closed semantics and never emits a trace span.
        Ok(Sample::new(SampleValue::Digital(false)))
    }

    fn write(&mut self, _sample: &Sample) -> Result<(), IoError> {
        // Violates tracing contract: returns error without event and accepts
        // input writes.
        Ok(())
    }

    fn close(&mut self) -> Result<(), IoError> {
        self.closed = true;
        Ok(())
    }
}

#[test]
fn suite_detects_broken_driver() {
    let driver = BrokenDriver;
    let result = Suite::new(&driver)
        .config(ChannelConfig::digital_in("broken0"))
        .run();
    let failures = match result {
        Ok(report) => panic!("expected failures, got {report:?}"),
        Err(failures) => failures,
    };
    let names: Vec<&str> = failures.iter().map(|f| f.check.as_str()).collect();
    assert!(names.contains(&"channel_open_event"), "{names:?}");
    assert!(names.contains(&"fh_io_driver_span"), "{names:?}");
    assert!(names.contains(&"input_write_unsupported"), "{names:?}");
    assert!(names.contains(&"closed_read"), "{names:?}");
    assert!(!failures.is_empty());
}
