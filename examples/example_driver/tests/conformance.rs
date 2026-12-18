//! Example driver conformance suite (WP2-2, NFR-02/07).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use example_driver::VendorCanDriver;
use fh_io::{ChannelConfig, DriverRegistry, Limits, Range, Sample, SampleValue};
use fh_io_conformance::{run_driver_suite, Suite};

#[test]
fn example_driver_passes_auto_conformance() {
    let report = run_driver_suite(&VendorCanDriver::new()).unwrap();
    assert_eq!(report.channels_checked, 6);
    assert_eq!(report.skipped, 0);
    assert!(report.checks() > 50);
}

#[test]
fn example_driver_passes_explicit_conformance() {
    let driver = VendorCanDriver::new();
    let report = Suite::new(&driver)
        .config(
            ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap())
                .with_timestamp(fh_io::TimestampSource::Virtual),
        )
        .config(ChannelConfig::bus("can0", 8))
        .config(ChannelConfig::digital_in("din0"))
        .config(ChannelConfig::counter("cnt0"))
        .run()
        .unwrap();
    assert_eq!(report.channels_checked, 4);
}

#[test]
fn switching_sim_and_example_driver_only_changes_config() {
    let mut registry = DriverRegistry::new();
    registry.register("sim", fh_io::SimDriver::new()).unwrap();
    registry
        .register("vendor_can", VendorCanDriver::new())
        .unwrap();

    let base_kv = "channel=dac0\ntype=analog_out\nrange=-10,10\ntimestamp=virtual\n";
    let mut sim = registry
        .open_from_kv(
            &fh_io::parse_kv(
                format!("driver=sim\n{base_kv}").as_bytes(),
                &Limits::default(),
            )
            .unwrap(),
        )
        .unwrap();
    let mut vendor = registry
        .open_from_kv(
            &fh_io::parse_kv(
                format!("driver=vendor_can\n{base_kv}").as_bytes(),
                &Limits::default(),
            )
            .unwrap(),
        )
        .unwrap();

    for channel in [&mut sim, &mut vendor] {
        assert_eq!(channel.caps().kind, fh_io::ChannelType::AnalogOut);
        assert_eq!(channel.caps().range, Some(Range::new(-10.0, 10.0).unwrap()));
        channel
            .write(&Sample::new(SampleValue::Analog(3.25)))
            .unwrap();
        let sample = channel.read().unwrap();
        assert_eq!(sample.value, SampleValue::Analog(3.25));
        channel.close().unwrap();
    }
}
