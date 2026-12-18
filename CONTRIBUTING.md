# Contributing to fh_io

Thank you for contributing! `fh_io` is the hardware channel abstraction and
simulated backend library for FastHIL (M08). Please read `AGENT.md` and
`docs/DESIGN.md` before changing public API, error codes, the replay wire
format or the tracing field contract.

## Development setup

- Rust 1.95.0 (see `rust-toolchain.toml`), MSRV 1.89.
- No hardware, network or external services are required for tests; all tests
  are deterministic and use `VirtualClock`.
- `fh_data = "=0.4.1"` is vendored under `vendor/fh_data` so builds work
  offline.

## Workflow

1. Read the corresponding `FR/NFR` in `docs/PRD.md` and the design section in
   `docs/DESIGN.md`.
2. Write a failing test first (unit/conformance/integration) for new behavior
   or bug fixes.
3. Keep changes minimal and hot paths allocation-free (no `unwrap`/`expect`/
   `panic!`, no formatting or locks in scalar read/write paths).
4. Run the gates:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps
cargo test --all-features
cargo test --no-default-features
cargo test --features doc
cargo +1.89.0 check --all-targets --all-features
cargo test --manifest-path conformance/Cargo.toml
cargo test --manifest-path examples/example_driver/Cargo.toml
cargo test --manifest-path examples/external_adoption/Cargo.toml
cargo test --manifest-path template/fh_io-driver-template/Cargo.toml
python3 scripts/check_tracing_baseline.py
python3 scripts/check_docs.py
python3 scripts/api_snapshot.py
python3 scripts/bench_gate.py
python3 scripts/tracing_overhead.py --check
python3 scripts/coverage_gate.py
cargo fuzz run replay_decode -- -max_total_time=60
```

5. Update `CHANGELOG.md`, `docs/DESIGN.md` and (for public API changes)
   `api/fh_io.api` (`python3 scripts/api_snapshot.py --update`). Public API
   changes after v0.1 require an RFC (`docs/RFC.md`).

## Adding a driver

Do not add real hardware drivers to the core crate. Copy
`template/fh_io-driver-template/`, follow `docs/DRIVER_GUIDE.md`, add the
`fh_io-conformance` dev-dependency and run the suite in your tests.

## Code of conduct

By participating you agree to the [Code of Conduct](CODE_OF_CONDUCT.md). Report
security issues privately as described in [SECURITY.md](SECURITY.md).
