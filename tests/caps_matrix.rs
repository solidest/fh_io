//! Capability compatibility matrix (FR-02, NFR-02, AGENT.md §4).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::caps::{
    expected_direction, validate_compat, ChannelCaps, ChannelType, Direction, DriverCaps,
    PlatformMask, Range, TimestampCaps, TimestampSourceMask,
};
use fh_io::config::{validate_config, ChannelConfig, Limits};
use fh_io::sample::TimestampSource;
use fh_io::{ErrorKind, IoError};

fn base_range() -> Range {
    Range::new(-10.0, 10.0).unwrap()
}

fn driver_caps_for(_kind: &ChannelType) -> DriverCaps {
    DriverCaps {
        driver_name: "test".into(),
        protocol_version: 1,
        supported_kinds: vec![
            ChannelType::DigitalIn,
            ChannelType::DigitalOut,
            ChannelType::AnalogIn,
            ChannelType::AnalogOut,
            ChannelType::Counter,
            ChannelType::Bus,
        ],
        max_channels: None,
        timestamp: TimestampCaps::FULL,
        supports_loopback: true,
        supports_fault_injection: false,
        supports_recording: false,
        supports_safe_state: false,
        platform: PlatformMask::ALL,
    }
}

fn base_caps(kind: &ChannelType) -> ChannelCaps {
    ChannelCaps {
        kind: kind.clone(),
        direction: expected_direction(kind).unwrap_or(Direction::InOut),
        resolution_bits: Some(64),
        range: match kind {
            ChannelType::AnalogIn | ChannelType::AnalogOut => Some(base_range()),
            _ => None,
        },
        max_sample_rate_hz: Some(100_000),
        timestamp: TimestampCaps::FULL,
        frame_len: match kind {
            ChannelType::Bus => Some(8),
            _ => None,
        },
        loopback: false,
        hardware_trigger: false,
        safe_state: false,
        max_batch: None,
        zero_copy_slice: false,
    }
}

fn base_cfg(kind: &ChannelType) -> ChannelConfig {
    let mut cfg = match kind {
        ChannelType::DigitalIn => ChannelConfig::digital_in("ch0"),
        ChannelType::DigitalOut => ChannelConfig::digital_out("ch0"),
        ChannelType::AnalogIn => ChannelConfig::analog_in("ch0", base_range()),
        ChannelType::AnalogOut => ChannelConfig::analog_out("ch0", base_range()),
        ChannelType::Counter => ChannelConfig::counter("ch0"),
        ChannelType::Bus => ChannelConfig::bus("ch0", 8),
        ChannelType::Custom(name) => ChannelConfig::custom("ch0", name.clone()),
    };
    cfg.driver = Some("test".into());
    cfg
}

fn assert_mismatch(result: Result<(), IoError>, capability: &'static str) {
    let err = match result {
        Err(err) => err,
        Ok(()) => panic!("expected capability mismatch for {capability}"),
    };
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability, "{err}");
    assert_eq!(err.code(), ErrorKind::UnsupportedCapability.code());
    assert_eq!(err.operation(), "open");
    assert_eq!(err.capability(), Some(capability), "{err}");
    assert!(err.expected().is_some(), "{err}");
    assert!(err.actual().is_some(), "{err}");
}

#[test]
fn all_six_builtin_kinds_pass_with_matching_caps() {
    let kinds = [
        ChannelType::DigitalIn,
        ChannelType::DigitalOut,
        ChannelType::AnalogIn,
        ChannelType::AnalogOut,
        ChannelType::Counter,
        ChannelType::Bus,
    ];
    for kind in &kinds {
        let cfg = base_cfg(kind);
        let dcaps = driver_caps_for(kind);
        let ccaps = base_caps(kind);
        validate_config(&cfg, &Limits::default()).unwrap();
        validate_compat(&cfg, &dcaps, &ccaps).unwrap();
    }
}

#[test]
fn kind_mismatch_is_reported() {
    let cfg = base_cfg(&ChannelType::DigitalOut);
    let dcaps = driver_caps_for(&ChannelType::DigitalOut);
    let mut ccaps = base_caps(&ChannelType::DigitalIn);
    ccaps.direction = Direction::Out;
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "kind");

    let mut dcaps = driver_caps_for(&ChannelType::DigitalOut);
    dcaps
        .supported_kinds
        .retain(|k| *k != ChannelType::DigitalOut);
    let ccaps = base_caps(&ChannelType::DigitalOut);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "kind");
}

#[test]
fn directions_are_enforced_for_io_kinds() {
    for (kind, wrong) in [
        (ChannelType::DigitalIn, Direction::Out),
        (ChannelType::DigitalOut, Direction::In),
        (ChannelType::AnalogIn, Direction::Out),
        (ChannelType::AnalogOut, Direction::In),
        (ChannelType::Counter, Direction::Out),
    ] {
        let cfg = base_cfg(&kind);
        let dcaps = driver_caps_for(&kind);
        let mut ccaps = base_caps(&kind);
        ccaps.direction = wrong;
        assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "direction");
    }
    // Loopback override allows InOut direction when caps.loopback is set.
    let cfg = base_cfg(&ChannelType::AnalogOut);
    let dcaps = driver_caps_for(&ChannelType::AnalogOut);
    let mut ccaps = base_caps(&ChannelType::AnalogOut);
    ccaps.direction = Direction::InOut;
    ccaps.loopback = true;
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();
    // Without loopback flag it still fails.
    ccaps.loopback = false;
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "direction");
}

#[test]
fn range_resolution_rate_frame_len_mismatches() {
    let cfg = base_cfg(&ChannelType::AnalogOut);
    let dcaps = driver_caps_for(&ChannelType::AnalogOut);
    let mut ccaps = base_caps(&ChannelType::AnalogOut);
    ccaps.range = Some(Range::new(-5.0, 5.0).unwrap());
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "range");
    ccaps.range = None;
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "range");
    ccaps.range = Some(Range::new(-20.0, 20.0).unwrap());
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();

    let mut cfg = base_cfg(&ChannelType::AnalogOut);
    cfg.resolution_bits = Some(16);
    let mut ccaps = base_caps(&ChannelType::AnalogOut);
    ccaps.resolution_bits = Some(8);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "resolution_bits");
    ccaps.resolution_bits = Some(16);
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();
    ccaps.resolution_bits = None;
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "resolution_bits");

    let mut cfg = base_cfg(&ChannelType::AnalogOut);
    cfg.max_sample_rate_hz = Some(1000);
    let mut ccaps = base_caps(&ChannelType::AnalogOut);
    ccaps.max_sample_rate_hz = Some(500);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "max_sample_rate_hz");
    ccaps.max_sample_rate_hz = Some(1000);
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();

    let cfg = base_cfg(&ChannelType::Bus);
    let dcaps = driver_caps_for(&ChannelType::Bus);
    let mut ccaps = base_caps(&ChannelType::Bus);
    ccaps.frame_len = Some(16);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "frame_len");
    ccaps.frame_len = Some(8);
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();
}

#[test]
fn timestamp_loopback_and_trigger_mismatches() {
    for kind in [ChannelType::DigitalIn, ChannelType::AnalogOut] {
        let cfg = base_cfg(&kind).with_timestamp(TimestampSource::System);
        let dcaps = driver_caps_for(&kind);
        let mut ccaps = base_caps(&kind);
        ccaps.timestamp = TimestampCaps {
            supported: true,
            resolution_ns: Some(1),
            sources: TimestampSourceMask::VIRTUAL,
        };
        assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "timestamp");
        ccaps.timestamp = TimestampCaps::FULL;
        validate_compat(&cfg, &dcaps, &ccaps).unwrap();
        ccaps.timestamp = TimestampCaps::NONE;
        assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "timestamp");
    }
    let cfg = base_cfg(&ChannelType::DigitalOut);
    let dcaps = driver_caps_for(&ChannelType::DigitalOut);
    let mut ccaps = base_caps(&ChannelType::DigitalOut);
    // Driver-level timestamp requirement.
    let cfg_ts = cfg.clone().with_timestamp(TimestampSource::Driver);
    let mut bad_driver = dcaps.clone();
    bad_driver.timestamp = TimestampCaps::NONE;
    assert_mismatch(validate_compat(&cfg_ts, &bad_driver, &ccaps), "timestamp");
    validate_compat(&cfg_ts, &dcaps, &ccaps).unwrap();

    let cfg = cfg.clone().require_loopback(true);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "loopback");
    ccaps.loopback = true;
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();
    let cfg = cfg.require_hardware_trigger(true);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "hardware_trigger");
    ccaps.hardware_trigger = true;
    validate_compat(&cfg, &dcaps, &ccaps).unwrap();
}

#[test]
fn driver_level_and_config_structure_errors() {
    let cfg = base_cfg(&ChannelType::DigitalIn).with_driver("other");
    let dcaps = driver_caps_for(&ChannelType::DigitalIn);
    let ccaps = base_caps(&ChannelType::DigitalIn);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "driver");

    let cfg = base_cfg(&ChannelType::DigitalIn);
    let mut dcaps = driver_caps_for(&ChannelType::DigitalIn);
    dcaps.platform = PlatformMask::from_bits(0);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "platform");

    let mut dcaps = driver_caps_for(&ChannelType::DigitalIn);
    dcaps.protocol_version = 2;
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "protocol_version");

    let mut dcaps = driver_caps_for(&ChannelType::DigitalIn);
    dcaps.max_channels = Some(0);
    assert_mismatch(validate_compat(&cfg, &dcaps, &ccaps), "max_channels");

    let mut bad_cfg = base_cfg(&ChannelType::Bus);
    bad_cfg.frame_len = None;
    assert_eq!(
        validate_config(&bad_cfg, &Limits::default())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );

    let mut bad_cfg = base_cfg(&ChannelType::DigitalIn);
    bad_cfg.channel = String::new();
    assert_eq!(
        validate_config(&bad_cfg, &Limits::default())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );

    let custom = ChannelType::Custom("x".into());
    assert_eq!(expected_direction(&custom), None);
    assert_eq!(expected_direction(&ChannelType::Bus), None);
}
