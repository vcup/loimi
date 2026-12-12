"""Browser-report contract: bind one browser run to its time, toolchain and bundle.

`browser_test.py` builds and validates the report through these pure helpers, so
a report can never claim a run against a bundle or toolchain it did not use.
Standard library only: `make webui-test` must not need Selenium installed.
"""
from __future__ import annotations

import hashlib
import re
from datetime import datetime
from pathlib import Path

RUN_ID = re.compile(r"^\d{8}T\d{6}Z-[0-9a-f]{8}$")
SHA256 = re.compile(r"^[0-9a-f]{64}$")
# The gate drives one of these; anything else is not a run this project accepts.
BROWSERS = ("firefox", "chrome")
REQUIRED = ("run_id", "started_at", "finished_at", "browser", "selenium_version",
            "dist", "checks", "screenshots")
# `trunk` drops a zero-byte lock into the output directory while it builds. It is
# the bundler's own bookkeeping, not a byte the browser fetched, so binding it
# would let a lock left behind by a crashed build invalidate a report over an
# unchanged bundle. Named one by one rather than excluded by a dotfile prefix:
# anything else in `dist/`, hidden or not, is a shipped byte and must bind.
BUILD_LOCKS = (".trunk-lock",)


def dist_binding(dist: Path) -> dict:
    """Content-address every shipped file, minus the bundler's own build locks."""
    files = {}
    for path in sorted(candidate for candidate in dist.rglob("*")
                       if candidate.is_file()
                       and candidate.relative_to(dist).as_posix() not in BUILD_LOCKS):
        files[path.relative_to(dist).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    overall = hashlib.sha256(
        "\n".join(f"{name}:{digest}" for name, digest in sorted(files.items())).encode()
    ).hexdigest()
    return {"sha256": overall, "files": files}


def new_run_id(now: datetime) -> str:
    return f"{now.strftime('%Y%m%dT%H%M%SZ')}-{hashlib.sha256(now.isoformat().encode()).hexdigest()[:8]}"


def build_report(*, root: Path, run_id: str, started_at: str, finished_at: str,
                 browser: dict, selenium_version: str, dist: Path,
                 checks: list[str], screenshots: list[Path]) -> dict:
    return {
        "run_id": run_id,
        "started_at": started_at,
        "finished_at": finished_at,
        "browser": browser,
        "selenium_version": selenium_version,
        "dist": dist_binding(dist),
        "checks": list(checks),
        "screenshots": [str(Path(path).resolve().relative_to(root.resolve())) for path in screenshots],
    }


def build_failure_report(*, error: str, **fields) -> dict:
    """A run that failed still records what it saw, but never as accepted evidence."""
    document = build_report(**fields)
    document["status"] = "failed"
    document["error"] = error
    return document


def _instant(value: str):
    try:
        parsed = datetime.fromisoformat(value)
    except (TypeError, ValueError):
        return None
    return parsed if parsed.tzinfo is not None else None


def validate_report(evidence: dict, dist: Path, root: Path) -> list[str]:
    """Return every reason this report does not describe the current bundle; empty is valid."""
    problems = []
    for key in REQUIRED:
        if key not in evidence:
            problems.append(f"missing field {key}")
    if problems:
        return problems
    if evidence.get("status") == "failed":
        problems.append(f"report is marked failed: {evidence.get('error', 'no reason recorded')}")
        return problems

    if not isinstance(evidence["run_id"], str) or not RUN_ID.match(evidence["run_id"]):
        problems.append(f"run_id {evidence['run_id']!r} is not a UTC run identity")
    started, finished = _instant(evidence["started_at"]), _instant(evidence["finished_at"])
    if started is None:
        problems.append(f"started_at {evidence['started_at']!r} is not an offset-aware timestamp")
    if finished is None:
        problems.append(f"finished_at {evidence['finished_at']!r} is not an offset-aware timestamp")
    if started and finished and finished < started:
        problems.append("finished_at precedes started_at")

    browser = evidence["browser"]
    if not isinstance(browser, dict) or browser.get("name") not in BROWSERS:
        problems.append(f"browser {browser.get('name') if isinstance(browser, dict) else browser!r} is not a driven browser")
    else:
        for key in ("version", "binary", "driver"):
            value = browser.get(key)
            if not isinstance(value, str) or not value.strip():
                problems.append(f"browser {key} is empty")
    if not re.match(r"^\d+\.\d+", str(evidence["selenium_version"])):
        problems.append(f"selenium_version {evidence['selenium_version']!r} is not a version")

    current = dist_binding(dist)
    recorded = evidence["dist"]
    if not isinstance(recorded, dict) or not SHA256.match(str(recorded.get("sha256", ""))):
        problems.append("dist sha256 is not a sha256 digest")
    elif recorded.get("sha256") != current["sha256"] or recorded.get("files") != current["files"]:
        problems.append("dist digest does not match the built bundle")

    if not evidence["checks"] or not all(isinstance(check, str) and check.strip() for check in evidence["checks"]):
        problems.append("checks are empty or unnamed")
    if not evidence["screenshots"]:
        problems.append("no screenshot recorded")
    for relative in evidence["screenshots"]:
        if not (root / relative).is_file():
            problems.append(f"screenshot {relative} is missing")
    return problems
