//! Run the shared conformance suite against the template driver.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::ChannelConfig;
use fh_io_conformance::{run_driver_suite, Suite};
use fh_io_driver_template::TemplateDriver;

#[test]
fn template_driver_conforms() {
    let report = run_driver_suite(&TemplateDriver::new()).unwrap();
    assert_eq!(report.channels_checked, 1);
    assert_eq!(report.skipped, 0);

    Suite::new(&TemplateDriver::new())
        .config(ChannelConfig::digital_out("dout0"))
        .run()
        .unwrap();
}
