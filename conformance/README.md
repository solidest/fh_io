# fh_io-conformance

Conformance test suite for drivers implementing `fh_io::Driver` / `fh_io::Channel`.

```rust
use fh_io::Driver;
use fh_io_conformance::run_driver_suite;

fn assert_conforms(driver: &dyn Driver) {
    run_driver_suite(driver).expect("driver conforms to fh_io");
}
```

Or supply explicit channel configurations:

```rust
use fh_io::ChannelConfig;
use fh_io_conformance::Suite;

let report = Suite::new(&driver)
    .config(ChannelConfig::analog_out("dac0", range))
    .run()
    .expect("conformance passed");
```

The suite verifies object-safe trait semantics, capability consistency, structured
errors, closed-channel behavior, close idempotency, drop safety, explicit-only
safe state and the `fh_io` tracing field contract using a scoped subscriber (it
never installs a global subscriber).
