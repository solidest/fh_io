//! Registry, configuration entry points and compile-time API assertions
//! (FR-03, NFR-01/02).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::caps::ChannelType;
use fh_io::clock::Clock;
use fh_io::config::{parse_kv, ChannelConfig, Limits};
use fh_io::{
    Driver, DriverRegistry, ErrorKind, IoError, SafeState, Sample, SampleValue, SimDriver,
};
use static_assertions::{assert_impl_all, assert_obj_safe};

fn expect_err<T>(result: Result<T, IoError>) -> IoError {
    match result {
        Err(err) => err,
        Ok(_) => panic!("expected error"),
    }
}

#[test]
fn traits_are_object_safe_and_send() {
    assert_obj_safe!(Driver, fh_io::Channel, SafeState, Clock);
    assert_impl_all!(DriverRegistry: Send, Sync);
    assert_impl_all!(SimDriver: Send, Sync);
    assert_impl_all!(Box<dyn fh_io::Channel>: Send);
    assert_impl_all!(std::sync::Arc<dyn Driver>: Send, Sync);
    let mut channel: Box<dyn fh_io::Channel> = SimDriver::new()
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    assert!(channel.safe_state().is_none());
    channel.close().unwrap();
}

#[test]
fn registry_register_duplicate_replace_and_get() {
    let mut reg = DriverRegistry::new();
    assert!(reg.is_empty());
    reg.register("sim", SimDriver::new()).unwrap();
    assert_eq!(reg.len(), 1);
    assert!(reg.get("sim").is_some());
    assert!(reg.get("missing").is_none());
    let err = reg.register("sim", SimDriver::new()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    let err = reg.register("mismatch", SimDriver::new()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    let old = reg.replace("sim", SimDriver::new()).unwrap();
    assert!(old.is_some());
    let replacement = reg.replace("sim", SimDriver::new()).unwrap();
    assert!(replacement.is_some());
    let builtin = DriverRegistry::with_builtin_sim();
    assert!(builtin.get("sim").is_some());
    assert!(DriverRegistry::default().is_empty());
}

#[test]
fn registry_open_kv_and_errors() {
    let reg = DriverRegistry::with_builtin_sim();
    let kv = parse_kv(
        b"driver=sim\nchannel=can0\ntype=bus\nframe_len=8\ntimestamp=virtual\n",
        &Limits::default(),
    )
    .unwrap();
    let mut channel = reg.open_from_kv(&kv).unwrap();
    assert_eq!(channel.caps().kind, ChannelType::Bus);
    assert_eq!(channel.caps().frame_len, Some(8));
    channel.write_bus(7, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    let mut buf = [0u8; 8];
    let read = channel.read_bus_into(&mut buf).unwrap();
    assert_eq!(read.frame_id, 7);
    assert_eq!(read.len, 8);
    assert_eq!(buf, [1, 2, 3, 4, 5, 6, 7, 8]);

    // Missing driver field in config.
    let err = expect_err(reg.open(&ChannelConfig::digital_out("d0")));
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    // Unknown driver.
    let err = expect_err(reg.open(&ChannelConfig::digital_out("d0").with_driver("nope")));
    assert_eq!(err.kind(), ErrorKind::NotFound);
    assert_eq!(err.channel().unwrap().driver(), "nope");
    // Capability mismatch at driver level.
    let err = expect_err(
        reg.open(
            &ChannelConfig::digital_out("d0")
                .with_driver("sim")
                .require_hardware_trigger(true),
        ),
    );
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("hardware_trigger"));
    assert!(err.channel().is_some());
    // Unsupported kind.
    let err = expect_err(reg.open(&ChannelConfig::custom("c0", "vendor").with_driver("sim")));
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("kind"));
    // Invalid config structure.
    let err = expect_err(reg.open(&ChannelConfig::bus("can0", 0).with_driver("sim")));
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
}

#[test]
fn open_from_kv_parse_errors() {
    let reg = DriverRegistry::with_builtin_sim();
    let kv = parse_kv(b"driver=sim\nchannel=x\ntype=nope", &Limits::default()).unwrap();
    assert_eq!(expect_err(reg.open_from_kv(&kv)).kind(), ErrorKind::Config);
    let kv = parse_kv(b"driver=sim\ntype=digital_in", &Limits::default()).unwrap();
    assert_eq!(expect_err(reg.open_from_kv(&kv)).kind(), ErrorKind::Config);
    let kv = parse_kv(b"driver=sim\nchannel=x\ntype=bus", &Limits::default()).unwrap();
    assert_eq!(expect_err(reg.open_from_kv(&kv)).kind(), ErrorKind::Config);
    let kv = parse_kv(
        b"driver=sim\nchannel=x\ntype=analog_out\nrange=10,-10",
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        expect_err(reg.open_from_kv(&kv)).kind(),
        ErrorKind::InvalidArgument
    );
}

#[test]
fn shared_sim_driver_can_open_multiple_channels() {
    let mut reg = DriverRegistry::new();
    reg.register("sim", SimDriver::new()).unwrap();
    let mut a = reg
        .open(
            &ChannelConfig::analog_out("dac0", fh_io::Range::new(-1.0, 1.0).unwrap())
                .with_driver("sim"),
        )
        .unwrap();
    let mut b = reg
        .open(&ChannelConfig::digital_out("dout0").with_driver("sim"))
        .unwrap();
    a.write(&Sample::new(SampleValue::Analog(0.5))).unwrap();
    b.write(&Sample::new(SampleValue::Digital(true))).unwrap();
    assert_eq!(a.read().unwrap().value, SampleValue::Analog(0.5));
    assert_eq!(b.read().unwrap().value, SampleValue::Digital(true));
    a.close().unwrap();
    b.close().unwrap();
}
