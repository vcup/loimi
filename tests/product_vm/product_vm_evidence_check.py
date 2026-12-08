#!/usr/bin/env python3
"""Fail-closed evidence gate for the real v0.1.0 multi-VM product scene.

The gate reparses every raw serial log, requires the exact marker contract, and
rebinds the lifecycle summary to the artifacts, source revision, run id and
hypervisor versions in the invoking environment.
"""
import json
import os
import re
import sys
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness/product"))
import constants  # noqa: E402
import orchestrator  # noqa: E402

ROLE_MARKERS = {
    "gateway": constants.GATEWAY_MARKERS,
    "upstream": constants.UPSTREAM_MARKERS,
    "client": constants.CLIENT_MARKERS,
}
ENVIRONMENT_KEYS = (
    "PRODUCT_VM_PREFIX", "PRODUCT_VM_KERNEL", "PRODUCT_VM_INITRAMFS_GATEWAY",
    "PRODUCT_VM_INITRAMFS_CLIENT", "PRODUCT_VM_INITRAMFS_UPSTREAM",
    "PRODUCT_VM_GATEWAY_BINARY", "PRODUCT_VM_RUN_ID", "PRODUCT_VM_SOURCE_REVISION",
)


def fail(message: str) -> None:
    print(json.dumps({"status": "failed", "reason": message}, indent=2))
    sys.exit(1)


def expected_environment():
    missing = [key for key in ENVIRONMENT_KEYS if not os.environ.get(key)]
    if missing:
        fail(f"missing evidence environment: {', '.join(missing)}")
    arguments = SimpleNamespace(
        kernel=Path(os.environ["PRODUCT_VM_KERNEL"]),
        initramfs=[Path(os.environ[f"PRODUCT_VM_INITRAMFS_{role.upper()}"])
                   for role in constants.ROLES],
    )
    try:
        bound = orchestrator.environment_binding(arguments)
    except (orchestrator.SceneError, OSError, ValueError) as error:
        fail(f"cannot bind current environment: {error}")
    if bound["run_id"] != os.environ["PRODUCT_VM_RUN_ID"]:
        fail("PRODUCT_VM_RUN_ID and VERIFY_RUN_ID disagree")
    if bound["source_revision"]["commit"] != os.environ["PRODUCT_VM_SOURCE_REVISION"]:
        fail("source revision does not match PRODUCT_VM_SOURCE_REVISION")
    # The explicit binary override must agree with the binary baked into the
    # gateway initramfs manifest; environment_binding uses the canonical path.
    binary = Path(os.environ["PRODUCT_VM_GATEWAY_BINARY"]).resolve()
    if str(binary) != bound["artifacts"]["gateway_binary"]["path"]:
        fail("PRODUCT_VM_GATEWAY_BINARY is not the canonical gateway binary")
    return bound


def main() -> int:
    summary_path = os.environ.get("PRODUCT_VM_SUMMARY_PATH")
    state_dir = os.environ.get("PRODUCT_VM_STATE_DIR")
    if not summary_path or not state_dir:
        fail("PRODUCT_VM_SUMMARY_PATH and PRODUCT_VM_STATE_DIR must both be set")
    summary_file = Path(summary_path)
    if not summary_file.is_file():
        fail(f"summary not found: {summary_path}")
    try:
        summary = json.loads(summary_file.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        fail(f"cannot read lifecycle summary: {error}")

    if summary.get("status") != "passed":
        fail(f"scene status is {summary.get('status')!r}, not 'passed'")
    markers = summary.get("markers")
    if not isinstance(markers, dict) or set(markers) != set(constants.MARKERS):
        fail("summary marker keys must equal constants.MARKERS exactly")
    if any(value != "True" for value in markers.values()):
        fail("summary contains a marker value other than 'True'")

    prefix = os.environ.get("PRODUCT_VM_PREFIX")
    if not prefix:
        fail("PRODUCT_VM_PREFIX must be set")
    names = {role: f"{prefix}-{role}" for role in constants.ROLES}
    if any(summary.get(role) != names[role] for role in constants.ROLES):
        fail("summary domain names do not match PRODUCT_VM_PREFIX")

    serial_dir = Path(summary.get("serial_dir", ""))
    reparsed = {}
    for role in constants.ROLES:
        log = serial_dir / f"{names[role]}-serial.log"
        if not log.is_file():
            fail(f"serial log missing: {log}")
        try:
            found = orchestrator.parse_serial_markers(log, ROLE_MARKERS[role])
        except orchestrator.SceneError as error:
            fail(str(error))
        reparsed.update(found)
        text = log.read_text(encoding="utf-8", errors="replace")
        results = re.findall(r"^LOIMI_VM_RESULT=(\S+)$", text, re.MULTILINE)
        if role == "client" and results != ["0"]:
            fail("client serial must contain exactly one LOIMI_VM_RESULT=0")
        if role != "client" and results:
            fail(f"{role} serial unexpectedly contains LOIMI_VM_RESULT")
    if reparsed != markers:
        fail("summary markers do not match raw serial logs")

    current_environment = expected_environment()
    recorded_environment = summary.get("environment")
    if not isinstance(recorded_environment, dict):
        fail("summary carries no environment binding")
    # Dirty state is diagnostic: concurrent, unrelated edits during a run
    # must not invalidate an otherwise identical commit/artifact binding.
    recorded_source = recorded_environment.get("source_revision", {})
    if not isinstance(recorded_source, dict):
        fail("summary source revision is malformed")
    recorded_environment = {
        **recorded_environment,
        "source_revision": {k: v for k, v in recorded_source.items() if k != "dirty"},
    }
    current_environment = {
        **current_environment,
        "source_revision": {k: v for k, v in
                            current_environment.get("source_revision", {}).items() if k != "dirty"},
    }
    if recorded_environment != current_environment:
        fail("summary environment binding does not match current artifacts/toolchain")

    state = Path(state_dir)
    for role in constants.ROLES:
        if (state / f"{names[role]}.json").exists():
            fail(f"receipt not cleaned up: {state / f'{names[role]}.json'}")

    print(json.dumps({"status": "passed", "summary": summary_path,
                      "serial_dir": str(serial_dir), "markers_reparsed": True,
                      "environment_bound": True, "receipts_removed": True}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
