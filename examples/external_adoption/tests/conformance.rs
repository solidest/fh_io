//! WP2-5 external adoption: conformance for a driver built from the template.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::config::ChannelConfig;
use fh_io::sample::{Sample, SampleValue};
use fh_io::Driver;
use fh_io_conformance::{run_driver_suite, Suite};
use fh_io_external_echo::ExternalEchoDriver;

#[test]
fn external_driver_conforms() {
    let report = run_driver_suite(&ExternalEchoDriver::new()).unwrap();
    assert_eq!(report.channels_checked, 2);
    assert_eq!(report.skipped, 0);
}

#[test]
fn external_driver_explicit_config_and_behavior() {
    let driver = ExternalEchoDriver::new();
    Suite::new(&driver)
        .config(
            ChannelConfig::analog_out("dac0", fh_io::Range::new(-5.0, 5.0).unwrap())
                .with_timestamp(fh_io::TimestampSource::Virtual),
        )
        .config(ChannelConfig::digital_out("dout0"))
        .run()
        .unwrap();
    let mut ch = driver
        .open(&ChannelConfig::analog_out(
            "dac0",
            fh_io::Range::new(-5.0, 5.0).unwrap(),
        ))
        .unwrap();
    ch.write(&Sample::new(SampleValue::Analog(1.5))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Analog(1.5));
    ch.close().unwrap();
    assert_eq!(
        ch.write(&Sample::new(SampleValue::Analog(1.0)))
            .unwrap_err()
            .kind(),
        fh_io::ErrorKind::Closed
    );
}
