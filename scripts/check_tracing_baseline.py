#!/usr/bin/env python3
"""Static audit of the FastHIL tracing baseline (ARCHITECTURE §8.11, FR-10).

Checks:
  * Cargo.toml: `tracing = "0.1"` is a mandatory dependency (not optional and
    not feature-gated); no subscriber/exporter crate in [dependencies];
    no FH domain crate in any dependency section.
  * Library sources under src/ (core), conformance/src, examples/*/src and
    template/*/src never install a global subscriber, never write stdout/stderr
    and never mention `unsafe` outside test modules.
  * Library paths avoid `unwrap()` / `expect(` / `panic!` / `todo!()` /
    `unimplemented!()` (test modules after `#[cfg(test)]` are excluded).
  * Tracing macros never embed `format!` / `.to_string()` directly.
  * Driver crates list `tracing = "0.1"` as a normal dependency and never list
    `tracing-subscriber` in normal dependencies.
"""
from __future__ import annotations

import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
FORBIDDEN_EXPORTERS = (
    "tracing-subscriber",
    "tracing-appender",
    "tracing-opentelemetry",
    "tracing-jaeger",
    "tracing-slf4j",
    "opentelemetry",
)
FORBIDDEN_FH_CRATES = (
    "fh_spec",
    "fh_sdk",
    "fh_fault",
    "fh_control",
    "fh_exec",
    "fh_mock",
)
SRC_DIRS = (
    "src",
    "conformance/src",
    "examples/example_driver/src",
    "examples/external_adoption/src",
    "template/fh_io-driver-template/src",
)
DRIVER_CARGO_FILES = (
    "examples/example_driver/Cargo.toml",
    "examples/external_adoption/Cargo.toml",
    "template/fh_io-driver-template/Cargo.toml",
)


def strip_cfg_test(text: str) -> str:
    idx = text.find("#[cfg(test)]")
    return text if idx == -1 else text[:idx]


def strip_line_comments(text: str) -> str:
    return "\n".join(line.split("//", 1)[0] for line in text.splitlines())


def load_toml(path: pathlib.Path) -> dict:
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise SystemExit(f"check_tracing_baseline: cannot read {path}: {exc}") from exc


def check_core_cargo(errors: list[str]) -> None:
    data = load_toml(ROOT / "Cargo.toml")
    deps = data.get("dependencies", {})
    dev_deps = data.get("dev-dependencies", {})
    tracing_dep = deps.get("tracing")
    if tracing_dep is None:
        errors.append("Cargo.toml: [dependencies] must contain tracing")
    elif isinstance(tracing_dep, dict):
        if tracing_dep.get("optional") is True:
            errors.append("Cargo.toml: tracing must not be optional")
        if "version" in tracing_dep and not str(tracing_dep["version"]).startswith("0.1"):
            errors.append("Cargo.toml: tracing version must be 0.1.x")
        if "path" in tracing_dep or "git" in tracing_dep:
            errors.append("Cargo.toml: tracing must come from crates.io")
    elif not str(tracing_dep).startswith("0.1"):
        errors.append("Cargo.toml: tracing version must be 0.1.x")

    for feat, members in data.get("features", {}).items():
        for member in members:
            if "tracing" in str(member):
                errors.append(f"Cargo.toml: feature '{feat}' must not toggle tracing")

    for name in FORBIDDEN_EXPORTERS:
        if name in deps:
            errors.append(f"Cargo.toml: forbidden dependency in [dependencies]: {name}")
    for name in FORBIDDEN_FH_CRATES:
        if name in deps or name in dev_deps:
            errors.append(f"Cargo.toml: forbidden FH domain dependency: {name}")
    for name in dev_deps:
        if name in FORBIDDEN_FH_CRATES:
            errors.append(f"Cargo.toml: forbidden FH dev-dependency: {name}")
    fh_data = deps.get("fh_data")
    if fh_data is None:
        errors.append("Cargo.toml: [dependencies] must contain fh_data (=0.4.1)")
    else:
        version = fh_data.get("version") if isinstance(fh_data, dict) else str(fh_data)
        if version != "=0.4.1":
            errors.append(f"Cargo.toml: fh_data must be pinned to =0.4.1 (got {version})")
        if isinstance(fh_data, dict) and fh_data.get("default-features", True) is not False:
            errors.append("Cargo.toml: fh_data must set default-features = false")
    if "doc" not in data.get("features", {}):
        errors.append("Cargo.toml: feature 'doc' must exist")


def check_driver_cargo(errors: list[str]) -> None:
    for rel in DRIVER_CARGO_FILES:
        path = ROOT / rel
        if not path.is_file():
            errors.append(f"{rel}: driver crate manifest missing")
            continue
        data = load_toml(path)
        deps = data.get("dependencies", {})
        if "tracing" not in deps:
            errors.append(f"{rel}: driver must list tracing = \"0.1\" as a normal dependency")
        for name in FORBIDDEN_EXPORTERS:
            if name in deps:
                errors.append(f"{rel}: forbidden normal dependency {name}")
        for name in FORBIDDEN_FH_CRATES:
            if name in deps or name in data.get("dev-dependencies", {}):
                errors.append(f"{rel}: forbidden FH domain dependency {name}")


def check_conformance_cargo(errors: list[str]) -> None:
    path = ROOT / "conformance" / "Cargo.toml"
    if not path.is_file():
        errors.append("conformance/Cargo.toml missing")
        return
    data = load_toml(path)
    deps = data.get("dependencies", {})
    if "tracing" not in deps:
        errors.append("conformance/Cargo.toml: tracing dependency missing")
    # tracing-subscriber is allowed only in the conformance tooling crate; it
    # is used exclusively for scoped (per-thread) capture.
    for name in FORBIDDEN_FH_CRATES:
        if name in deps:
            errors.append(f"conformance/Cargo.toml: forbidden FH dependency {name}")


def check_sources(errors: list[str]) -> None:
    forbidden_patterns = [
        (re.compile(r"\bset_global_default\s*\("), "global subscriber initialization"),
        (re.compile(r"\.try_init\s*\("), "subscriber try_init"),
        (re.compile(r"\.init\s*\(\s*\)"), "subscriber init()"),
        (re.compile(r"\bprintln!\s*\("), "stdout println!"),
        (re.compile(r"\beprintln!\s*\("), "stderr eprintln!"),
        (re.compile(r"\bprint!\s*\("), "stdout print!"),
        (re.compile(r"\beprint!\s*\("), "stderr eprint!"),
        (re.compile(r"\bdbg!\s*\("), "dbg! macro"),
        (re.compile(r"io::stdout\s*\(|io::stderr\s*\("), "stdout/stderr handle"),
        (re.compile(r"\bunsafe\b"), "unsafe code"),
    ]
    panic_patterns = [
        (re.compile(r"\.unwrap\s*\(\s*\)"), "unwrap()"),
        (re.compile(r"\.expect\s*\("), "expect("),
        (re.compile(r"\bpanic!\s*\("), "panic!"),
        (re.compile(r"\btodo!\s*\("), "todo!"),
        (re.compile(r"\bunimplemented!\s*\("), "unimplemented!"),
    ]
    tracing_macro_re = re.compile(
        r"(?:tracing|tr)::(?:span|event|info|warn|debug|trace|error)!\s*\("
    )
    any_file = False
    for rel_dir in SRC_DIRS:
        base = ROOT / rel_dir
        if not base.is_dir():
            errors.append(f"{rel_dir}: source directory missing")
            continue
        for path in sorted(base.rglob("*.rs")):
            any_file = True
            rel = path.relative_to(ROOT).as_posix()
            raw = path.read_text(encoding="utf-8")
            text = strip_cfg_test(raw)
            code = strip_line_comments(text)
            for pat, label in forbidden_patterns:
                if pat.search(code):
                    errors.append(f"{rel}: forbidden {label}")
            for pat, label in panic_patterns:
                if pat.search(code):
                    errors.append(f"{rel}: forbidden {label} in library path")
            for match in tracing_macro_re.finditer(code):
                start = match.start()
                depth = 0
                end = start
                for idx in range(start, len(code)):
                    ch = code[idx]
                    if ch == "(":
                        depth += 1
                    elif ch == ")":
                        depth -= 1
                        if depth == 0:
                            end = idx + 1
                            break
                segment = code[start:end]
                if "format!" in segment or ".to_string()" in segment:
                    errors.append(
                        f"{rel}: tracing macro embeds allocation ({segment[:60]!r})"
                    )
    if not any_file:
        errors.append("no library source files found")


def main() -> int:
    errors: list[str] = []
    check_core_cargo(errors)
    check_driver_cargo(errors)
    check_conformance_cargo(errors)
    check_sources(errors)
    lib = ROOT / "src" / "lib.rs"
    if lib.is_file() and "#![forbid(unsafe_code)]" not in lib.read_text(encoding="utf-8"):
        errors.append("src/lib.rs: missing #![forbid(unsafe_code)]")
    if errors:
        for err in errors:
            print(f"check_tracing_baseline: {err}", file=sys.stderr)
        return 1
    print("check_tracing_baseline: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
