#!/usr/bin/env python3
"""Safely clean all owned VM receipts, evidence, and run-id initramfs images."""

import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HELPER = ROOT / "tools" / "libvirt_vm.py"


def contained(root, path):
    resolved = path.resolve()
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"clean path is outside repository: {path}") from error
    if resolved == root:
        raise ValueError("clean path is repository root")
    return resolved


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--evidence-dir", type=Path, default=ROOT / "artifacts" / "verification")
    parser.add_argument("--initramfs-dir", type=Path, default=ROOT / "artifacts" / "vm")
    args = parser.parse_args(argv)
    root = args.root.resolve()
    try:
        evidence = contained(root, args.evidence_dir)
        initramfs_dir = contained(root, args.initramfs_dir)
    except ValueError as error:
        print(json.dumps({"status": "failed", "reason": str(error)}), file=sys.stderr)
        return 2
    receipts = []
    for pattern in ("*-vm-state/*.json", "vm-state/*.json"):
        receipts.extend(sorted(evidence.glob(pattern)))
    cleaned = []
    for receipt in receipts:
        try:
            document = json.loads(receipt.read_text(encoding="utf-8"))
            name, uri = document["name"], document["uri"]
            if not isinstance(name, str) or not name or not isinstance(uri, str) or not uri:
                raise ValueError("invalid receipt identity")
        except (OSError, ValueError, KeyError, json.JSONDecodeError) as error:
            print(json.dumps({"status": "failed", "reason": f"invalid receipt {receipt}: {error}"}), file=sys.stderr)
            return 1
        process = subprocess.run(
            [sys.executable, str(HELPER), "down", "--name", name, "--uri", uri,
             "--state-dir", str(receipt.parent), "--if-present"],
            cwd=root, text=True, capture_output=True, check=False,
        )
        if process.returncode != 0:
            print(json.dumps({"status": "failed", "reason": f"receipt cleanup failed: {receipt}",
                              "stdout": process.stdout, "stderr": process.stderr}), file=sys.stderr)
            return 1
        cleaned.append(str(receipt))
    if evidence.exists():
        shutil.rmtree(evidence)
    removed_images = []
    if initramfs_dir.exists():
        for path in sorted(initramfs_dir.glob("initramfs-*")):
            if path.is_file() and (path.name.endswith(".img") or path.name.endswith(".manifest.json")):
                path.unlink()
                removed_images.append(str(path))
    print(json.dumps({"status": "passed", "receipts": cleaned,
                      "evidence_removed": not evidence.exists(), "initramfs_removed": removed_images}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
