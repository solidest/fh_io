# Cookbook

Runnable examples for common `fh_io` tasks. The snippets are covered by the
crate doc-tests or integration tests (`tests/`, `conformance/`,
`examples/example_driver`).

## 1. Loopback channel

```rust
use fh_io::{ChannelConfig, Driver, Range, Sample, SampleValue, SimDriver};

let mut channel = SimDriver::new()
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
channel.write(&Sample::new(SampleValue::Analog(3.25)))?;
let sample = channel.read()?;
assert_eq!(sample.value, SampleValue::Analog(3.25));
# Ok::<(), fh_io::IoError>(())
```

Inversion and an initial value are configured through `LoopbackConfig`:

```rust
use fh_io::{ChannelConfig, Driver, LoopbackConfig, Range, Sample, SampleValue, SimBackend, SimDriver};

let mut channel = SimDriver::new()
    .backend(SimBackend::Loopback(LoopbackConfig::new().invert(true).initial(1.0)))
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
assert_eq!(channel.read()?.value, SampleValue::Analog(1.0));
channel.write(&Sample::new(SampleValue::Analog(3.0)))?;
assert_eq!(channel.read()?.value, SampleValue::Analog(-3.0));
# Ok::<(), fh_io::IoError>(())
```

## 2. Fault injection

```rust
use fh_io::{ChannelConfig, Driver, ErrorKind, Fault, Range, Sample, SampleValue, SimBackend, SimDriver, VirtualConfig};

let mut channel = SimDriver::new()
    .backend(SimBackend::Virtual(
        VirtualConfig::new()
            .initial(0.0)
            .fault(Fault::TimeoutOnRead { nth: 2 })
            .fault(Fault::DisconnectAfter { ops: 10 }),
    ))
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
let _first = channel.read()?;       // ok
let err = channel.read().unwrap_err(); // injected timeout
assert_eq!(err.kind(), ErrorKind::Timeout);
# Ok::<(), fh_io::IoError>(())
```

Faults are deterministic, 1-based per operation index, reset on reopen, and
never enter safe state automatically.

## 3. Record and replay

```rust
use std::io::Cursor;
use fh_io::{
    ChannelConfig, ChannelType, Driver, Range, RecordConfig, Recorder, ReplayConfig,
    ReplaySource, Sample, SampleValue, SimBackend, SimDriver, Timestamp, TimestampSource,
};

let mut recorder = Recorder::new(
    Cursor::new(Vec::new()),
    RecordConfig::new("dac0", ChannelType::AnalogOut),
)?;
for i in 0..4u64 {
    recorder.record(&Sample {
        value: SampleValue::Analog(i as f64),
        timestamp: Some(Timestamp { ns: i * 100, source: TimestampSource::Virtual }),
    })?;
}
let bytes = recorder.finish()?.into_inner();

let driver = SimDriver::new().backend(SimBackend::Replay(ReplayConfig::new(
    ReplaySource::from(bytes),
)));
let mut replayed = driver.open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
let sample = replayed.read()?;
assert_eq!(sample.value, SampleValue::Analog(0.0));
# Ok::<(), fh_io::IoError>(())
```

`ReplaySource::File(path)` replays a file; `ReplaySource::Script(steps)` uses
the same engine for scripted input. `ReplayMode::ByTime` only returns records
whose `time_ns <= clock.now_ns()`.

## 4. Scripted stimuli

```rust
use fh_io::{
    ChannelConfig, Driver, Range, SampleValue, Script, ScriptStep, SimBackend, SimDriver,
    VirtualClock, VirtualConfig,
};
use std::sync::Arc;

let clock = Arc::new(VirtualClock::new(0));
let script = Script::new()
    .step(ScriptStep::new(SampleValue::Analog(1.0)).at(0))
    .step(ScriptStep::new(SampleValue::Analog(2.0)).at(1_000));
let mut channel = SimDriver::new()
    .with_clock(clock.clone())
    .backend(SimBackend::Virtual(VirtualConfig::new().script(script)))
    .open(&ChannelConfig::analog_in("adc0", Range::new(-10.0, 10.0)?))?;
assert_eq!(channel.read()?.value, SampleValue::Analog(1.0));
clock.set_ns(1_000)?;
assert_eq!(channel.read()?.value, SampleValue::Analog(2.0));
# Ok::<(), fh_io::IoError>(())
```

## 5. Register drivers and switch by configuration

```rust
use fh_io::{DriverRegistry, Limits, parse_kv};

let mut registry = DriverRegistry::with_builtin_sim();
// registry.register("vendor_can", vendor_can::Driver::new())?;
let kv = parse_kv(b"driver=sim\nchannel=dac0\ntype=analog_out\nrange=-10,10\n", &Limits::default())?;
let channel = registry.open_from_kv(&kv)?;
# let _ = channel;
# Ok::<(), fh_io::IoError>(())
```

With `feature = "doc"`, build an `fh_data::Doc` and call
`registry.open_from_config(&doc)`. Changing only `driver=sim` to
`driver=vendor_can` switches sim ↔ driver without touching business code.

## 6. Custom driver and conformance

See [`DRIVER_GUIDE.md`](DRIVER_GUIDE.md) and
`examples/example_driver/tests/conformance.rs`. A driver crate depends on
`fh_io-conformance` as a dev-dependency and runs `run_driver_suite(&driver)`.

## 7. SafeState (explicit only)

```rust
use fh_io::{ChannelConfig, Driver, Range, Sample, SampleValue, SimBackend, SimDriver, VirtualConfig};

let mut channel = SimDriver::new()
    .backend(SimBackend::Virtual(VirtualConfig::new().initial(0.0).safe_state(0.0)))
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
channel.write(&Sample::new(SampleValue::Analog(5.0)))?;
// Errors, close and Drop never call enter_safe_state; only explicit calls do:
if let Some(safe) = channel.safe_state() {
    safe.enter_safe_state()?;
}
assert_eq!(channel.read()?.value, SampleValue::Analog(0.0));
# Ok::<(), fh_io::IoError>(())
```

## 8. Tracing integration

The library never installs a subscriber. In your application install any
`tracing` subscriber and all spans/events become visible:

```rust
// Application code (not fh_io):
// tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).init();
```

To propagate a trace context across library boundaries use
`fh_io::with_trace_context(ctx, || { ... })`; every span/event in the closure
carries the injected `fh.trace_id` and sets `fh.parent_span_id` to the
injected span id.
