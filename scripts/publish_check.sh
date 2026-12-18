#!/usr/bin/env bash
# Verify publishable package contents for fh_io (WP3-3).
#
# Note: `cargo publish --dry-run` additionally requires the pinned dependency
# `fh_data = "=0.4.1"` to exist on crates.io (nested packages such as
# vendor/fh_data are not packaged). Until fh_data 0.4.1 is published upstream,
# the dry-run stops at dependency resolution; this script checks that the
# packaged file list contains the library and licenses and excludes
# tests/examples/template/fuzz/conformance.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
LIST="$(cargo package --allow-dirty --no-verify --list)"
for required in Cargo.toml README.md LICENSE-MIT LICENSE-APACHE src/lib.rs src/sim/loopback.rs src/sim/virtual.rs src/sim/replay.rs; do
  if ! grep -qx "$required" <<<"$LIST"; then
    echo "publish_check: missing required packaged file: $required" >&2
    exit 1
  fi
done
for banned in conformance/ examples/ fuzz/ template/ tests/ benches/ scripts/; do
  if grep -q "^$banned" <<<"$LIST"; then
    echo "publish_check: unexpected packaged path: $banned" >&2
    exit 1
  fi
done
echo "publish_check: package contents OK ($(wc -l <<<"$LIST" | tr -d ' ') files)"
