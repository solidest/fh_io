#!/usr/bin/env python3
"""Documentation consistency and cross-reference checks (DEV_PLAN §6.2).

Verifies that the required documents exist, that versions/requirement IDs are
consistent across the authoritative docs and that local markdown links point
to existing files.
"""
from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent

REQUIRED = [
    "README.md",
    "AGENT.md",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "CODE_OF_CONDUCT.md",
    "SECURITY.md",
    "docs/PRD.md",
    "docs/DESIGN.md",
    "docs/DEV_PLAN.md",
    "docs/API_STABILITY.md",
    "docs/RFC.md",
    "docs/COOKBOOK.md",
    "docs/DRIVER_GUIDE.md",
    "docs/BENCHMARKS.md",
    "docs/COVERAGE.md",
    "docs/EXTERNAL_ADOPTION.md",
    "api/fh_io.api",
]
LINK_FILES = [
    "README.md",
    "AGENT.md",
    "docs/PRD.md",
    "docs/DESIGN.md",
    "docs/DEV_PLAN.md",
    "docs/COOKBOOK.md",
    "docs/DRIVER_GUIDE.md",
    "CHANGELOG.md",
]
FR_IDS = [f"FR-{i:02d}" for i in range(1, 11)]
NFR_IDS = [f"NFR-{i:02d}" for i in range(1, 9)]
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)]+)\)")


def check_links(errors: list[str]) -> None:
    for rel in LINK_FILES:
        path = ROOT / rel
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        for target in LINK_RE.findall(text):
            target = target.strip()
            if not target or target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            target = target.split("#", 1)[0]
            if not target:
                continue
            resolved = (path.parent / target).resolve()
            try:
                resolved.relative_to(ROOT.resolve())
            except ValueError:
                continue
            if not resolved.exists():
                errors.append(f"{rel}: broken link target {target}")


def main() -> int:
    errors: list[str] = []
    for rel in REQUIRED:
        if not (ROOT / rel).is_file():
            errors.append(f"missing required document: {rel}")

    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    version_match = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.MULTILINE)
    version = version_match.group(1) if version_match else ""
    if version != "0.1.0":
        errors.append(f"Cargo.toml version expected 0.1.0, got {version!r}")
    changelog = ROOT / "CHANGELOG.md"
    if changelog.is_file() and version and version not in changelog.read_text(encoding="utf-8"):
        errors.append("CHANGELOG.md must document the current version")
    for rel in ("docs/PRD.md", "docs/DESIGN.md", "docs/DEV_PLAN.md", "AGENT.md"):
        path = ROOT / rel
        if path.is_file():
            text = path.read_text(encoding="utf-8")
            if "v0.1" not in text:
                errors.append(f"{rel}: missing v0.1 version marker")

    prd = (ROOT / "docs/PRD.md").read_text(encoding="utf-8") if (ROOT / "docs/PRD.md").is_file() else ""
    design = (ROOT / "docs/DESIGN.md").read_text(encoding="utf-8") if (ROOT / "docs/DESIGN.md").is_file() else ""
    for req in FR_IDS + NFR_IDS:
        if req not in prd:
            errors.append(f"docs/PRD.md: missing requirement {req}")
        if req not in design:
            errors.append(f"docs/DESIGN.md: traceability missing {req}")

    check_links(errors)
    if errors:
        for err in errors:
            print(f"check_docs: {err}", file=sys.stderr)
        return 1
    print("check_docs: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
