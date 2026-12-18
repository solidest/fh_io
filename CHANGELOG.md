# Changelog

All notable changes to `fh_io` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-18

### Added

- Core channel model (FR-01): object-safe `Driver` (`Send + Sync`) and
  `Channel` (`Send`) traits; `DigitalIn/Out`, `AnalogIn/Out`, `Counter`, `Bus`
  (fixed-length frames) and `Custom` channel types; batch read/write and
  zero-copy bus slice (`write_bus`/`read_bus_into`) default paths.
- Capability descriptors and validation (FR-02): `ChannelCaps`, `DriverCaps`,
  `TimestampCaps`, `TimestampSourceMask`, `PlatformMask`,
  `caps::validate_compat` and `config::validate_config` returning
  `UnsupportedCapability` with `capability`/`expected`/`actual` fields.
- Driver registry and configuration (FR-03): `DriverRegistry` with
  `register`/`register_arc`/`replace`/`get`/`open`/`open_from_kv` and feature
  `doc` `open_from_config` for `fh_data::Doc` configurations with node/depth/
  option limits.
- Unified error model (FR-04): `IoError` with stable `ErrorCode`s
  (`0x1001..=0x100F`), `ErrorKind`, `ChannelId`, operation name, optional
  `raw_code` and cold-path detail; no panics on malformed input.
- Deterministic clocks and timestamps (FR-05): `Clock`, `VirtualClock`
  (checked advance, monotonic `set_ns`), `SystemClock`, `TimestampSource::{None,
  Virtual, System, Driver}`.
- Simulated backends (FR-06): `Loopback` (write-to-read, inversion, initial
  value), `Virtual` (initial/static/time functions `Constant`/`Linear`/`Sine`/
  `Table`, scripted input, faults `TimeoutOnRead`, `TimeoutOnWrite`,
  `DisconnectAfter`, `OutOfRange`, `InvalidFrame`), and `Replay` (deterministic
  format v1, `Bytes`/`File`/`Script` sources, `ByStep`/`ByTime` modes).
- Recording and scripted stimuli (FR-07): `Recorder` writing replay format v1
  with `finish` backfill and Drop flush; `Script`/`ScriptStep`.
- Safe state helper (FR-08): `SafeState` trait, `Channel::safe_state`, explicit
  `enter_safe_state` with idempotency and `Closed` after close; never triggered
  automatically by errors, close or Drop.
- Deterministic tracing baseline (FR-10/NFR-08): spans `fh_io.driver` and
  `fh_io.channel`, events `channel.open`, `channel.close`, `channel.error`,
  `driver.error`, `driver.register`, `capability.mismatch`,
  `safe_state.applied`, all carrying `fh.trace_id`/`fh.span_id`/
  `fh.parent_span_id`/`fh.trace_flags` and reusing `fh_data 0.4.1`
  `TraceContext`; hot path gated at trace level with zero allocations when no
  subscriber is active.
- Driver ecosystem (NFR-07): publishable `fh_io-conformance` crate
  (`conformance/`), example `vendor_can`-style driver
  (`examples/example_driver`), external driver template
  (`template/fh_io-driver-template`) and external adoption exercise
  (`examples/external_adoption`).
- Robustness and tooling: `fuzz/` targets (`replay_decode`, `config_kv_decode`,
  `config_doc`), property tests, allocation-contract test, deterministic digest
  tests, tracing contract tests, `scripts/check_tracing_baseline.py`,
  `scripts/bench_gate.py`, `scripts/tracing_overhead.py`,
  `scripts/check_docs.py`, `scripts/api_snapshot.py`,
  `scripts/coverage_gate.py`, criterion benchmarks, `api/fh_io.api` snapshot.
- Governance documents: `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `SECURITY.md`,
  `docs/API_STABILITY.md`, `docs/RFC.md`, `docs/COOKBOOK.md`,
  `docs/DRIVER_GUIDE.md`, `docs/BENCHMARKS.md`, `docs/COVERAGE.md`,
  `docs/EXTERNAL_ADOPTION.md`.

### Fixed

- Scoped-subscriber robustness: span helpers now return `None` when the
  current thread has no active subscriber even if another thread has one;
  `fh_io-conformance` and the tracing contract tests serialize scoped capture
  sessions and keep a guard dispatch so tracing's shared callsite interest
  cache cannot be poisoned to `never` under parallel tests.

### Notes

- Core crate is `#![forbid(unsafe_code)]`, requires little-endian targets, MSRV
  1.89, and has zero FH domain crate dependencies.
- `fh_data` is pinned to `=0.4.1` (vendored at `vendor/fh_data`) with
  `default-features = false`.
- Added non-default `bench-support` feature for the paired tracing overhead
  benchmark reference channel; it does not change default behavior.
