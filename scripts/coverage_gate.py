#!/usr/bin/env python3
"""Coverage gate for fh_io (NFR-05/07, DEV_PLAN WP2-4).

Runs `cargo llvm-cov` over the core crate (`src/` library + its tests) and
enforces line coverage >= 90% and branch coverage >= 80%.
"""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LINES_MIN = 90.0
BRANCHES_MIN = 80.0


def main() -> int:
    out_path = ROOT / "target" / "coverage-summary.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    cmd = [
        "cargo",
        "+nightly",
        "llvm-cov",
        "--branch",
        "--features",
        "doc",
        "--lib",
        "--tests",
        "--json",
        "--summary-only",
        "--output-path",
        str(out_path),
    ]
    proc = subprocess.run(cmd, cwd=ROOT, text=True, check=False)
    if proc.returncode != 0:
        print("coverage_gate: cargo llvm-cov failed", file=sys.stderr)
        return 1
    try:
        doc = json.loads(out_path.read_text(encoding="utf-8"))
        totals = doc["data"][0]["totals"]
        line_percent = float(totals["lines"]["percent"])
        branch_percent = float(totals["branches"]["percent"])
        region_percent = float(totals["regions"]["percent"])
        function_percent = float(totals["functions"]["percent"])
    except (OSError, KeyError, IndexError, TypeError, ValueError, json.JSONDecodeError) as exc:
        print(f"coverage_gate: cannot parse coverage summary: {exc}", file=sys.stderr)
        return 1

    summary = {
        "regions_percent": round(region_percent, 2),
        "functions_percent": round(function_percent, 2),
        "lines_percent": round(line_percent, 2),
        "branches_percent": round(branch_percent, 2),
        "lines_min": LINES_MIN,
        "branches_min": BRANCHES_MIN,
    }
    print(json.dumps(summary, indent=2, sort_keys=True))
    failed = False
    if line_percent < LINES_MIN:
        print(
            f"coverage_gate: FAIL lines {line_percent:.2f}% < {LINES_MIN}%",
            file=sys.stderr,
        )
        failed = True
    if branch_percent < BRANCHES_MIN:
        print(
            f"coverage_gate: FAIL branches {branch_percent:.2f}% < {BRANCHES_MIN}%",
            file=sys.stderr,
        )
        failed = True
    if failed:
        return 1
    print("coverage_gate: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
