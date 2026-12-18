#!/usr/bin/env python3
"""Performance gate for fh_io (NFR-03, NFR-08).

Runs the loopback and tracing overhead benchmarks three times, takes the median
of each metric and enforces the PRD hard thresholds plus an optional baseline
regression check (15% relative tolerance).

Usage:
  python3 scripts/bench_gate.py
  python3 scripts/bench_gate.py --update-baseline
"""
from __future__ import annotations

import argparse
import json
import platform
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

PRD_THRESHOLDS = {
    "loopback": {
        "overhead_ns": 1_000.0,
    },
    "tracing_overhead": {
        "overhead_ratio": 1.01,
    },
}

REGRESSION_TOLERANCE = 0.15


def platform_key() -> str:
    return f"{platform.system().lower()}-{platform.machine().lower()}"


def run_bench(name: str, extra_features: list[str]) -> dict[str, float] | None:
    cmd = ["cargo", "bench", "--bench", name]
    if extra_features:
        cmd += ["--features", ",".join(extra_features)]
    cmd += ["--", "--gate"]
    proc = subprocess.run(
        cmd,
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        print(f"bench_gate: `{' '.join(cmd)}` failed", file=sys.stderr)
        print(proc.stderr[-4000:], file=sys.stderr)
        return None
    for line in proc.stdout.splitlines():
        if line.startswith("BENCH_JSON "):
            try:
                data = json.loads(line[len("BENCH_JSON "):])
            except json.JSONDecodeError:
                continue
            if data.get("bench") == name:
                return {
                    k: float(v)
                    for k, v in data.get("metrics", {}).items()
                    if isinstance(v, (int, float))
                }
    print(f"bench_gate: no BENCH_JSON for {name}", file=sys.stderr)
    return None


def median_metrics(samples: list[dict[str, float]]) -> dict[str, float]:
    keys = sorted({k for s in samples for k in s.keys()})
    out: dict[str, float] = {}
    for key in keys:
        values = [s[key] for s in samples if key in s]
        if values:
            out[key] = statistics.median(values)
    return out


def check_thresholds(bench: str, metrics: dict[str, float]) -> list[str]:
    errors: list[str] = []
    if metrics.get("skipped", 0.0) == 1.0:
        return errors
    for metric, limit in PRD_THRESHOLDS.get(bench, {}).items():
        if metric not in metrics:
            errors.append(f"{bench}: missing metric {metric}")
            continue
        if metrics[metric] > limit:
            errors.append(
                f"{bench}.{metric}={metrics[metric]:.4f} exceeds PRD threshold {limit}"
            )
    if bench == "loopback":
        single = metrics.get("single_ns", 0.0)
        for key in ("batch_64_per_frame_ns", "batch_256_per_frame_ns"):
            if key not in metrics:
                errors.append(f"loopback: missing metric {key}")
            elif single > 0.0 and metrics[key] > single:
                errors.append(
                    f"loopback.{key}={metrics[key]:.4f} exceeds single frame {single:.4f}"
                )
    if bench == "tracing_overhead" and "overhead_ratio" not in metrics:
        errors.append("tracing_overhead: missing overhead_ratio (run with bench-support)")
    return errors


def check_regression(
    bench: str, current: dict[str, float], baseline: dict[str, float] | None
) -> list[str]:
    errors: list[str] = []
    if baseline is None:
        return errors
    for key, value in current.items():
        if key not in baseline or baseline[key] <= 0.0:
            continue
        if value > baseline[key] * (1.0 + REGRESSION_TOLERANCE):
            errors.append(
                f"{bench}.{key} regressed: {value:.4f} > baseline "
                f"{baseline[key]:.4f} * {1.0 + REGRESSION_TOLERANCE:.2f}"
            )
    return errors


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--update-baseline", action="store_true")
    args = parser.parse_args()

    benches = [
        ("loopback", []),
        ("tracing_overhead", ["bench-support"]),
    ]
    baseline_dir = ROOT / "benches" / "baselines"
    baseline_path = baseline_dir / f"{platform_key()}.json"
    baseline_doc: dict = {}
    if baseline_path.is_file():
        try:
            baseline_doc = json.loads(baseline_path.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            baseline_doc = {}

    errors: list[str] = []
    results: dict[str, dict[str, float]] = {}
    for bench, features in benches:
        samples: list[dict[str, float]] = []
        for _ in range(max(1, args.repeat)):
            metrics = run_bench(bench, features)
            if metrics is not None:
                samples.append(metrics)
        if not samples:
            errors.append(f"{bench}: benchmark failed to produce results")
            continue
        med = median_metrics(samples)
        results[bench] = med
        errors.extend(check_thresholds(bench, med))
        errors.extend(check_regression(bench, med, baseline_doc.get("benches", {}).get(bench)))

    if args.update_baseline:
        baseline_dir.mkdir(parents=True, exist_ok=True)
        baseline_doc = {
            "platform": platform_key(),
            "generated_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "benches": results,
        }
        baseline_path.write_text(json.dumps(baseline_doc, indent=2, sort_keys=True) + "\n")
        print(f"bench_gate: baseline updated -> {baseline_path}")
    elif not baseline_path.is_file():
        print(
            f"bench_gate: note: no baseline for {platform_key()} at "
            f"{baseline_path.relative_to(ROOT)}; enforcing PRD thresholds only",
            file=sys.stderr,
        )

    print(json.dumps({"platform": platform_key(), "results": results}, indent=2, sort_keys=True))
    if errors:
        for err in errors:
            print(f"bench_gate: FAIL {err}", file=sys.stderr)
        return 1
    print(f"bench_gate: OK ({platform_key()})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
