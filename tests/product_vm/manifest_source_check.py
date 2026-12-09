#!/usr/bin/env python3
"""Cheap, hypervisor-free manifest source gate for the 3-VM product scene.

`make product-vm-run` ends with `product_vm_evidence_check.py`, which rebinds the
whole scene (serial logs, receipts, environment) and therefore can only run after
a real KVM round-trip. This checker answers the narrower question *before* that
cost is paid: do the three freshly built initramfs manifests bind the same source
set the worktree compiles and runs?

It is deliberately not named `test_*.py`: it is an operator/CI entry point, not a
unit test, and `product-vm-test` must stay hypervisor-free and side-effect-free.
"""
import argparse
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/product_vm"))
import product_vm_evidence_check as evidence  # noqa: E402


def fail(message):
    print(json.dumps({"status": "failed", "reason": message}, indent=2))
    return 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for role in ("gateway", "client", "upstream"):
        parser.add_argument(f"--{role}", type=Path, required=True,
                            help=f"{role} initramfs image")
    args = parser.parse_args(argv)
    os.environ["PRODUCT_VM_INITRAMFS_GATEWAY"] = str(args.gateway)
    os.environ["PRODUCT_VM_INITRAMFS_CLIENT"] = str(args.client)
    os.environ["PRODUCT_VM_INITRAMFS_UPSTREAM"] = str(args.upstream)
    try:
        validated = evidence.validate_manifest_sources()
    except SystemExit:
        # validate_manifest_sources() already printed a JSON verdict; make the
        # exit status explicit for make.
        return 1
    summary = {}
    for role, path in (("gateway", args.gateway), ("client", args.client),
                       ("upstream", args.upstream)):
        manifest = json.loads(Path(str(path) + ".manifest.json").read_text(encoding="utf-8"))
        summary[role] = {
            "image": str(path),
            "sha256": manifest.get("sha256"),
            "sources": len(manifest.get("sources", {})),
            "compiled_sources": len(evidence.compiled_crate_sources()) if role == "gateway" else 0,
        }
    print(json.dumps({"status": "passed", "sources_checked": validated,
                      "roles": summary}, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
