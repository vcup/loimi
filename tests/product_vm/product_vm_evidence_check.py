#!/usr/bin/env python3
"""Fail-closed evidence gate for the v0.3.0 multi-VM DHCP/DNS/LAN scene.

The gate reparses every raw serial log, requires the exact marker contract for
the run's NAT profile, and rebinds the lifecycle summary to the artifacts, source
revision, run id, hypervisor versions and profile in the invoking environment.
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

ROLE_MARKERS = {role: constants.markers_for(role) for role in constants.ROLES}
ACTIVE_MARKERS = constants.active_markers()
# The HTTP marker whose claim depends on the profile: `LAN_NAT_HTTP` proves
# masquerade by comparing two *different* observed peers, `LAN_FORWARD_HTTP`
# proves forwarding by the unchanged source. Exactly one is in the contract of a
# run, and which one is bound to the profile in the environment.
PROFILE_HTTP_MARKERS = {
    "netfilter": "LOIMI_PRODUCT_LAN_NAT_HTTP",
    "none": "LOIMI_PRODUCT_LAN_FORWARD_HTTP",
}
ENVIRONMENT_KEYS = (
    "PRODUCT_VM_PREFIX", "PRODUCT_VM_KERNEL", "PRODUCT_VM_INITRAMFS_GATEWAY",
    "PRODUCT_VM_INITRAMFS_CLIENT", "PRODUCT_VM_INITRAMFS_UPSTREAM",
    "PRODUCT_VM_GATEWAY_BINARY", "PRODUCT_VM_RUN_ID", "PRODUCT_VM_SOURCE_REVISION",
)


def fail(message: str) -> None:
    print(json.dumps({"status": "failed", "reason": message}, indent=2))
    sys.exit(1)


def compiled_crate_sources():
    """Independently derive every Rust input of the gateway binary.

    This mirrors what `cargo build -p loimi` compiles: the workspace manifest and
    lockfile, each member crate manifest, and *all* `src/*.rs` files including
    nested modules. The glob is recursive so a nested module cannot be skipped
    again; a non-recursive glob here would re-open the M-A hole from the other
    side of the gate.
    """
    root = ROOT.resolve()
    crates = root / "crates"
    return {str(path.relative_to(root)) for path in
            [root / "Cargo.toml", root / "Cargo.lock",
             *crates.glob("*/Cargo.toml"), *crates.glob("*/src/**/*.rs")]
            if path.is_file()}


def required_scene_sources(role):
    """Build/run inputs every role manifest must bind, derived without the builder.

    The list is re-derived from the worktree instead of being imported from the
    builder on purpose: sharing one implementation would make the gate agree
    with the builder by construction and unable to catch an omission.
    """
    root = ROOT.resolve()
    candidates = [
        "Cargo.toml", "Cargo.lock", "Makefile", "mk/common.mk", "mk/product-vm.mk",
        "harness/vm/build_initramfs.py", "harness/vm/init.c",
        "harness/product/build_initramfs.py",
        "harness/product/constants.py", "harness/product/init.sh",
        "harness/product/poweroff.c",
        # Runtime side of the scene: the orchestrator defines the domains, the
        # mcast planes, the receipts and the cleanup under test.
        "harness/product/orchestrator.py",
    ]
    roles = root / "harness/product/roles"
    if roles.is_dir():
        candidates += [str(path.relative_to(root)) for path in sorted(roles.iterdir())
                       if path.is_file() and path.suffix in (".py", ".sh")]
    required = {relative for relative in candidates if (root / relative).is_file()}
    if role == "gateway":
        required |= compiled_crate_sources()
    return required


def validate_manifest_sources() -> int:
    """Recompute every manifest source hash against the current worktree."""
    root = ROOT.resolve()
    validated = 0
    for role in constants.ROLES:
        variable = f"PRODUCT_VM_INITRAMFS_{role.upper()}"
        image = Path(os.environ[variable]).resolve()
        manifest_path = Path(str(image) + ".manifest.json")
        try:
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            fail(f"cannot read {role} initramfs manifest: {error}")
        if not isinstance(manifest, dict) or not isinstance(manifest.get("sources"), dict):
            fail(f"{role} initramfs manifest carries no sources map")
        sources = manifest["sources"]
        if not sources:
            fail(f"{role} initramfs manifest sources map is empty")
        for relative, expected in sorted(sources.items()):
            if not isinstance(relative, str) or not isinstance(expected, str):
                fail(f"{role} initramfs manifest has a malformed source entry")
            try:
                source = (root / relative).resolve()
                source.relative_to(root)
            except (OSError, ValueError):
                fail(f"{role} initramfs manifest source escapes worktree: {relative}")
            if Path(relative).is_absolute() or not source.is_file():
                fail(f"{role} initramfs manifest source missing: {relative}")
            actual = orchestrator.sha256(source)
            if actual != expected:
                fail(f"{role} initramfs source drift for {relative}: "
                     f"manifest {expected}, current {actual}")
            validated += 1
        # A manifest can only be as strong as its source set: verify the
        # compiled crate sources and the live scene inputs are all inside it.
        # Missing entries are the failure mode a recursive collection fixes, so
        # they must fail here rather than pass as "zero drift" over a subset.
        covered = {str(Path(relative).as_posix()) for relative in sources}
        missing = sorted(required_scene_sources(role) - covered)
        if missing:
            fail(f"{role} initramfs manifest sources are incomplete: {missing}")
    return validated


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
    # gateway initramfs manifest; environment_binding binds the profile-scoped
    # path (`constants.GATEWAY_BINARY`). Both profiles build the same cargo
    # package, so `target/release/loimi` is overwritten by a rebuild of the other
    # profile — comparing against that path would validate the *wrong* binary.
    binary = Path(os.environ["PRODUCT_VM_GATEWAY_BINARY"]).resolve()
    if str(binary) != bound["artifacts"]["gateway_binary"]["path"]:
        fail("PRODUCT_VM_GATEWAY_BINARY is not the profile's canonical gateway binary")
    expected_binary = (ROOT / constants.GATEWAY_BINARY).resolve()
    if binary != expected_binary:
        fail(f"PRODUCT_VM_GATEWAY_BINARY {binary} is not this profile's "
             f"binary {expected_binary}")
    # The gateway image must prove it was built for the run's NAT profile. The
    # default `none` profile needs no `nft` and bakes no netfilter module, so
    # requiring an nft digest there would reject a correct default run; the
    # escape hatch needs both, because the LAN slice cannot own its nftables
    # table without them. Demanding the profile's own shape (and refusing the
    # other profile's shape) is what keeps one run's summary from being read as
    # the other's evidence.
    gateway_image = bound["artifacts"]["initramfs"]["gateway"]
    profile = bound["lan_plan"]
    if profile["nat_backend"] != constants.NAT_BACKEND:
        fail("bound LAN plan names a different NAT backend than this gate's profile")
    if profile["masquerade"] is not constants.MASQUERADE:
        fail("bound LAN plan masquerade flag disagrees with this gate's profile")
    if constants.REQUIRES_NFT:
        nft_image = gateway_image.get("nft") or {}
        if not nft_image.get("sha256"):
            fail("the gateway manifest binds no nft digest for the escape-hatch profile")
    elif gateway_image.get("nft"):
        fail("the gateway manifest binds an nft digest for the forwarding profile")
    validate_manifest_sources()
    return bound


# The source-validation observation printed by `client_checks.py` on every run,
# passing or failing. It is not a `LOIMI_PRODUCT_*` marker (those are booleans and
# the orchestrator's contract), so the gate has to re-read it directly — which is
# the point: a boolean `LAN_SOURCE_VALIDATION=True` says the claim held, while
# this line says *what the kernel and the wire actually showed*. Requiring the
# fields makes a passing run that recorded nothing impossible to present as
# evidence of the reverse-path check.
SOURCE_VALIDATION_OBSERVATION = "LOIMI_SOURCE_VALIDATION_OBSERVATION="
# Every field the client's observation must carry. A line missing one cannot be
# checked against the profile, so it is not evidence of the reverse-path check.
SOURCE_VALIDATION_REQUIRED_FIELDS = (
    "policy", "resolved", "strict", "interfaces", "reason", "ingress",
    "forged_sources", "forged_sent", "forged_arrived", "control_source",
    "control_sent", "control_arrived", "lan_http_status", "lan_peer", "ok",
)


def validate_source_validation_observation(text):
    """Require exactly one, complete, and self-consistent observation line.

    The client prints this as one JSON object on every run, passing or failing —
    it is not a `LOIMI_PRODUCT_*` marker (those are the orchestrator's boolean
    contract), so the gate re-reads it and re-derives the verdict itself. Four
    failure modes are refused, each of which would otherwise survive as "the
    marker said True":

    * **absent** — a client image predating the probe cannot have produced the
      marker through this code path;
    * **malformed** — an unparseable line is not evidence of anything;
    * **incomplete** — a missing field cannot be compared with the profile, so
      "the claim held" would rest on the producer's own sentence;
    * **self-contradicting** — the recorded fields are checked directly: strict
      must be true, the reason must be the strict word, the configured policy and
      ingress must be this run's, no forgery may have arrived, at least one
      control must have, and the legitimate LAN path must have been up (HTTP 200)
      during the same window. A gateway that dropped *everything* would satisfy
      "no forgery arrived" — the control and the HTTP status are what exclude it.
    """
    lines = [line.strip() for line in text.splitlines()
             if line.strip().startswith(SOURCE_VALIDATION_OBSERVATION)]
    if len(lines) != 1:
        fail("client serial must contain exactly one source-validation "
             f"observation, found {len(lines)}")
    payload = lines[0][len(SOURCE_VALIDATION_OBSERVATION):]
    try:
        observation = json.loads(payload)
    except ValueError as error:
        fail(f"source-validation observation is not JSON: {error}")
    if not isinstance(observation, dict):
        fail("source-validation observation is not a JSON object")
    missing = [name for name in SOURCE_VALIDATION_REQUIRED_FIELDS
               if name not in observation]
    if missing:
        fail(f"source-validation observation is missing fields: {missing}")
    if observation["policy"] != constants.SOURCE_VALIDATION_POLICY:
        fail("source-validation observation reports a different configured policy")
    if observation["resolved"] != "rp_filter":
        fail("source-validation observation does not resolve to rp_filter")
    if observation["strict"] is not True:
        fail("source-validation observation reports strict=false: the check is "
             "configured but not in place")
    if not str(observation["reason"]).startswith(
            constants.SOURCE_VALIDATION_STRICT_REASON):
        fail(f"source-validation reason {observation['reason']!r} is not the "
             "strict word")
    if constants.WAN_INGRESS not in (observation["interfaces"] or []):
        fail("source-validation observation does not name the WAN ingress as strict")
    if observation["forged_arrived"]:
        fail("source-validation observation records a delivered forgery")
    if observation["forged_sent"] != (constants.SOURCE_VALIDATION_FORGED_COUNT * 2):
        fail("source-validation observation does not account for every forgery sent")
    if len(observation["control_arrived"] or []) != constants.SOURCE_VALIDATION_CONTROL_COUNT:
        fail("source-validation observation does not record every control datagram")
    if observation["lan_http_status"] != 200:
        fail("the legitimate LAN path was not working during the injection window")
    if observation["ok"] is not True:
        fail("source-validation observation is marked not ok")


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
    # The contract is profile-specific: `LAN_NAT_HTTP` and `LAN_FORWARD_HTTP`
    # are different claims, and only one of them belongs to a run. Comparing the
    # summary to the profile's *active* marker set (rather than the union) is what
    # makes a forwarding serial unusable as masquerade evidence and vice versa.
    if not isinstance(markers, dict) or set(markers) != set(ACTIVE_MARKERS):
        fail(f"summary marker keys must equal this profile's active markers exactly "
             f"({constants.NAT_BACKEND})")
    if any(value != "True" for value in markers.values()):
        fail("summary contains a marker value other than 'True'")
    # The summary's own profile record must exist and agree. A summary that
    # omitted it could be re-read under the other profile's environment.
    recorded_profile = summary.get("profile")
    if not isinstance(recorded_profile, dict):
        fail("summary carries no NAT profile record")
    expected_profile = {
        "backend": constants.NAT_BACKEND,
        "masquerade": constants.MASQUERADE,
        "compiled_backends": list(constants.COMPILED_BACKENDS),
        "expected_lan_peer": constants.EXPECTED_LAN_PEER,
        "upstream_return_route": (None if constants.UPSTREAM_RETURN_ROUTE is None
                                  else list(constants.UPSTREAM_RETURN_ROUTE)),
        # The reverse-path policy is a claim of the run, so the summary has to
        # carry it and the gate has to compare it. A summary without it could be
        # re-read as evidence for a gateway that never asked for the check.
        "source_validation": constants.SOURCE_VALIDATION_POLICY,
        "wan_interfaces": [constants.WAN_INGRESS],
    }
    if recorded_profile != expected_profile:
        fail(f"summary profile {recorded_profile!r} does not match the invoking "
             f"environment's {expected_profile!r}")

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
        # The DHCP lease claim only means something if the LAN interface booted
        # addressless. The client script asserts that premise before it obtains
        # anything and attests it on its own serial; requiring the attestation
        # here keeps an older client image (the v0.2.0 static-LAN one, which
        # would pass every LAN check without a DHCP exchange) from being
        # presented as v0.3.0 DHCP evidence.
        attestations = re.findall(r"^LOIMI_CLIENT_LAN_ADDRESSLESS=(\S+)$", text,
                                  re.MULTILINE)
        if role == "client" and attestations != ["True"]:
            fail("client serial must contain exactly one "
                 "LOIMI_CLIENT_LAN_ADDRESSLESS=True")
        if role != "client" and attestations:
            fail(f"{role} serial unexpectedly attests the client LAN premise")
        if role == "client":
            validate_source_validation_observation(text)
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
