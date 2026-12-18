#!/usr/bin/env python3
"""Tracing no-subscriber overhead gate (NFR-08).

Runs the paired `tracing_overhead` benchmark (`bench-support` reference vs the
instrumented Loopback channel) three times and checks the median ratio against
the PRD 1% threshold (ratio <= 1.01).
"""
from __future__ import annotations

import argparse
import json
import statistics
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
THRESHOLD = 1.01


def run_once() -> dict[str, float] | None:
    proc = subprocess.run(
        [
            "cargo",
            "bench",
            "--features",
            "bench-support",
            "--bench",
            "tracing_overhead",
            "--",
            "--gate",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        print(proc.stderr[-3000:], file=sys.stderr)
        return None
    for line in proc.stdout.splitlines():
        if line.startswith("BENCH_JSON "):
            try:
                data = json.loads(line[len("BENCH_JSON "):])
            except json.JSONDecodeError:
                continue
            if data.get("bench") == "tracing_overhead":
                return {k: float(v) for k, v in data.get("metrics", {}).items()}
    return None


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="enforce the overhead threshold")
    parser.add_argument("--repeat", type=int, default=3)
    args = parser.parse_args()

    samples = []
    for _ in range(max(1, args.repeat)):
        metrics = run_once()
        if metrics is not None and metrics.get("skipped", 0.0) != 1.0:
            samples.append(metrics)
    if not samples:
        print("tracing_overhead: benchmark failed or skipped", file=sys.stderr)
        return 1
    keys = sorted({k for s in samples for k in s.keys()})
    med = {
        k: statistics.median([s[k] for s in samples if k in s])
        for k in keys
    }
    ratio = med.get("overhead_ratio", 0.0)
    single = med.get("single_overhead_ratio", 0.0)
    print(json.dumps({"median": med, "overhead_ratio": ratio, "single_overhead_ratio": single}, indent=2, sort_keys=True))
    if ratio > THRESHOLD:
        print(f"tracing_overhead: FAIL ratio {ratio:.4f} > {THRESHOLD}", file=sys.stderr)
        return 1
    print(f"tracing_overhead: OK (batch ratio {ratio:.4f}, scalar ratio {single:.4f})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
