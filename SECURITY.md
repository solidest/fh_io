# Security Policy

## Supported versions

| Version | Supported |
|---|---|
| 0.1.x | Yes (initial release) |

## Reporting a vulnerability

Please do **not** open a public issue for security problems. Report privately to
the maintainers via GitHub's private vulnerability reporting
("Security" → "Report a vulnerability") on
<https://github.com/solidest/fh_io>. Include a description, reproduction steps
and affected versions. We aim to acknowledge reports within 72 hours.

## Scope and trust model

- `fh_io` core only opens logical or simulated channels. Real hardware access
  happens exclusively in external driver crates which share the process and are
  trusted with their declared device permissions; the core cannot sandbox
  drivers.
- The library provides no authentication, encryption, access control or
  hardware discovery. Deployments should isolate devices with OS permissions.
- The core never enters `SafeState` automatically; safe-state decisions and
  watchdogs belong to the upper layer (e.g. FH execution node).
- Malformed configuration, replay files and scripted input are rejected without
  panics and with bounded resource usage (`docs/DESIGN.md` §8.2).
- External drivers are expected to minimise `unsafe` (documented `SAFETY`
  blocks), pass `fh_io-conformance` and follow the tracing rules in
  `docs/DRIVER_GUIDE.md`.
- Dependency policy: only `tracing` (required) and pinned `fh_data = 0.4.1`
  (`default-features = false`) at runtime; no FFI/logging/exporter crates in
  the core dependency graph. `cargo deny` and `cargo audit` run in CI.
