# fh_io v0.1.0 Release Notes

**Release date:** 2026-12-18
**Crates:** `fh_io` 0.1.0, `fh_io-conformance` 0.1.0
**Template:** `template/fh_io-driver-template/` (public copy: `fh_io-driver-template`)
**License:** MIT OR Apache-2.0

## Highlights

- Minimal, object-safe `Driver` / `Channel` abstraction for DigitalIn/Out,
  AnalogIn/Out, Counter, Bus and `Custom` channels with capability validation
  and structured `IoError` (`ErrorCode` 0x1001..=0x100F).
- Deterministic built-in simulation: Loopback, Virtual (time functions,
  scripts, fault injection), Replay v1 (Bytes/File/Script, ByStep/ByTime) and
  Recorder with Drop flush.
- Explicit-only `SafeState`, injectable `VirtualClock`, zero-allocation scalar
  hot paths and batch/bus slice APIs.
- FastHIL `tracing` baseline with `fh_io.driver`/`fh_io.channel` spans and
  100% `fh.*` field contract on error events; no subscriber = no-op.
- Driver ecosystem: publishable `fh_io-conformance` suite, example
  `vendor_can`-style driver, driver template and external adoption exercise.
- Fuzz targets (`replay_decode`, `config_kv_decode`, `config_doc`), property
  tests, allocation contract, determinism digests, API snapshot and CI matrix
  (Linux/macOS/Windows × MSRV 1.89/1.95).

## Compatibility

- Rust edition 2021, MSRV 1.89 (dev toolchain 1.95.0), little-endian only.
- Runtime dependencies: `tracing = "0.1"`, `fh_data = "=0.4.1"`
  (`default-features = false`, vendored at `vendor/fh_data`).
- Features: `doc` (optional `fh_data::Doc` configuration),
  `bench-support` (non-default benchmark reference only).
- Core crate is `#![forbid(unsafe_code)]`; no FH domain crate dependencies.

## Verification summary

| Gate | Result |
|---|---|
| `cargo test --all-features` / `--no-default-features` / `--features doc` | Pass |
| `cargo fmt --all -- --check`; `cargo clippy --all-targets --all-features -- -D warnings` | Pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps` | Pass |
| `cargo +1.89.0 check --all-targets --all-features` | Pass |
| Core + example + external + template conformance tests | Pass |
| `python3 scripts/check_tracing_baseline.py` | OK |
| `python3 scripts/check_docs.py` | OK |
| `python3 scripts/api_snapshot.py` | OK (`api/fh_io.api`, 1067 entries) |
| `python3 scripts/bench_gate.py` | OK (darwin-arm64 baseline recorded) |
| `python3 scripts/tracing_overhead.py --check` | OK (batch ratio ~1.003 ≤ 1.01) |
| `python3 scripts/coverage_gate.py` | OK (lines 93.36% ≥ 90%, branches 88.80% ≥ 80%) |
| `cargo fuzz run replay_decode/config_kv_decode/config_doc` | Smoke runs clean |
| `cargo deny check licenses bans sources` | OK |
| `cargo publish --dry-run` | Blocked by unpublished `fh_data 0.4.1` on crates.io (upstream); packaging verified with `cargo package --list` |

## Notes / known limitations

- `fh_data 0.4.1` is consumed from `vendor/fh_data` (path + pinned version);
  crates.io publishing of `fh_io` requires `fh_data 0.4.1` to be published
  first. Until then `cargo publish --dry-run` cannot resolve the crates.io
  dependency index; all other release checks pass.
- Simulation does not model propagation delay, jitter, electrical noise or
  hardware overload. Real timing must be validated on target hardware.
- `SafeState` is never triggered automatically; upper layers must call
  `enter_safe_state` explicitly.
