#!/usr/bin/env python3
"""Safely clean owned VM receipts, evidence, and verification/product images."""

import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def contained(root, path):
    resolved = path.resolve()
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"clean path is outside repository: {path}") from error
    if resolved == root:
        raise ValueError("clean path is repository root")
    return resolved


def remove_path(path):
    if path.is_symlink() or path.is_file():
        path.unlink()
    elif path.exists():
        shutil.rmtree(path)


def product_scenes(root, product_dir):
    """Validate every product scene before any domain is mutated."""
    product_dir = contained(root, product_dir)
    scenes = {}
    if not product_dir.exists():
        return scenes
    if not product_dir.is_dir():
        raise ValueError(f"product state root is not a directory: {product_dir}")
    roles = {"gateway", "client", "upstream"}
    for state_dir in sorted(product_dir.glob("*-state")):
        if not state_dir.is_dir():
            raise ValueError(f"product state path is not a directory: {state_dir}")
        contained(product_dir, state_dir)
        documents = {}
        for receipt in sorted(state_dir.glob("*.json")):
            contained(product_dir, receipt)
            try:
                document = json.loads(receipt.read_text(encoding="utf-8"))
            except (OSError, ValueError, json.JSONDecodeError) as error:
                raise ValueError(f"invalid product receipt {receipt}: {error}") from error
            if not isinstance(document, dict):
                raise ValueError(f"invalid product receipt {receipt}: expected an object")
            if receipt.name == "lifecycle-summary.json":
                continue
            if "task" not in document:
                raise ValueError(f"invalid product receipt {receipt}: missing task")
            if document.get("task") != "loimi-product-scene":
                raise ValueError(f"foreign product receipt {receipt}: wrong task")
            name, uri, role = document.get("name"), document.get("uri"), document.get("role")
            if (not isinstance(name, str) or not name or not isinstance(uri, str) or not uri
                    or role not in roles or not name.endswith(f"-{role}")):
                raise ValueError(f"invalid product receipt identity: {receipt}")
            prefix = name[:-(len(role) + 1)]
            if not prefix:
                raise ValueError(f"invalid product domain prefix: {receipt}")
            if receipt.name != f"{name}.json":
                raise ValueError(f"product receipt filename does not match identity: {receipt}")
            if documents:
                first = next(iter(documents.values()))
                if prefix != first["prefix"] or uri != first["uri"]:
                    raise ValueError(f"mixed product scene identities: {state_dir}")
            documents[role] = {"receipt": receipt, "document": document,
                               "prefix": prefix, "uri": uri}
        if documents:
            scenes[state_dir] = documents
    return scenes


def down_product_scene(root, state_dir, documents):
    """Use the scene orchestrator's identity/UUID-checked down implementation."""
    first = next(iter(documents.values()))
    kernel = first["document"].get("kernel")
    if not isinstance(kernel, str) or not kernel:
        kernel = str(root / "missing-product-kernel")
    helper = root / "harness" / "product" / "orchestrator.py"
    if not helper.is_file():
        raise ValueError(f"product cleanup helper is missing: {helper}")
    process = subprocess.run(
        [sys.executable, str(helper), "down", "--prefix", first["prefix"],
         "--uri", first["uri"], "--kernel", kernel,
         "--initramfs", str(root / "missing-product-gateway.img"),
         str(root / "missing-product-client.img"), str(root / "missing-product-upstream.img"),
         "--state-dir", str(state_dir), "--serial-dir", str(state_dir.parent / f"{state_dir.name[:-6]}-serial")],
        cwd=root, text=True, capture_output=True, check=False,
    )
    if process.returncode != 0:
        raise ValueError(f"product receipt cleanup failed: {state_dir}: "
                         f"{process.stderr.strip() or process.stdout.strip()}")
    try:
        result = json.loads(process.stdout)
    except json.JSONDecodeError as error:
        raise ValueError(f"unknown product cleanup outcome: {state_dir}") from error
    if not isinstance(result, dict) or result.get("status") != "passed":
        raise ValueError(f"unknown product cleanup outcome: {state_dir}: {result}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--evidence-dir", type=Path, default=None)
    parser.add_argument("--initramfs-dir", type=Path, default=None)
    args = parser.parse_args(argv)
    root = args.root.resolve()
    try:
        evidence = contained(root, args.evidence_dir or root / "artifacts" / "verification")
        initramfs_dir = contained(root, args.initramfs_dir or root / "artifacts" / "vm")
        probe_dir = contained(root, root / "artifacts" / "probe")
        probe_vm_dir = contained(root, root / "artifacts" / "probe-vm")
        map_probe_dir = contained(root, root / "artifacts" / "map-probe")
        timer_probe_dir = contained(root, root / "artifacts" / "timer-probe")
        product_dir = contained(root, root / "artifacts" / "product-vm")

        # Resolve every deletion target before any VM mutation. In particular,
        # reject a probe artifact symlink pointing outside the repository.
        probe_outputs = [probe_dir, probe_vm_dir, map_probe_dir, timer_probe_dir]
        for pattern in ("probe-*", "state-probe*", "loimi-probe*-serial.log",
                        "evidence/loimi-probe*", "map-initramfs-*", "state-map*",
                        "evidence/loimi-map-probe*", "timer-initramfs-*", "state-timer*",
                        "evidence/loimi-timer-probe*"):
            probe_outputs += sorted(initramfs_dir.glob(pattern))
        probe_outputs += [contained(root, root / "artifacts" / "probe-toolchain")]
        for pattern in ("product-initramfs-build*",):
            probe_outputs += sorted(initramfs_dir.glob(pattern))
        probe_outputs = [contained(root, path) for path in probe_outputs]
        product_images = [path for path in sorted(initramfs_dir.glob("product-*"))
                          if path.is_file() and (path.name.endswith(".img") or path.name.endswith(".manifest.json"))]
        for path in product_images:
            contained(root, path)

        # Product receipts carry a different task tag and are downed by the
        # product orchestrator, never by the generic verification helper.
        scenes = product_scenes(root, product_dir)

        receipt_roots = [
            (evidence, ("*-vm-state/*.json", "vm-state/*.json")),
            (probe_vm_dir, ("*-state/*.json",)),
            (map_probe_dir, ("*-state/*.json",)),
            (timer_probe_dir, ("*-state/*.json",)),
            (initramfs_dir, ("state-probe*/*.json", "*-probe-state/*.json",
                             "state-map*/*.json", "state-timer*/*.json")),
        ]
        receipts = []
        for directory, patterns in receipt_roots:
            for pattern in patterns:
                for receipt in sorted(directory.glob(pattern)):
                    contained(root, receipt)
                    if receipt not in receipts:
                        receipts.append(receipt)
    except ValueError as error:
        print(json.dumps({"status": "failed", "reason": str(error)}), file=sys.stderr)
        return 2

    helper = root / "tools" / "libvirt_vm.py"
    if scenes and not (root / "harness" / "product" / "orchestrator.py").is_file():
        print(json.dumps({"status": "failed", "reason": "product cleanup helper is missing"}), file=sys.stderr)
        return 1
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
            [sys.executable, str(helper), "down", "--name", name, "--uri", uri,
             "--state-dir", str(receipt.parent), "--if-present"],
            cwd=root, text=True, capture_output=True, check=False,
        )
        if process.returncode != 0:
            print(json.dumps({"status": "failed", "reason": f"receipt cleanup failed: {receipt}",
                              "stdout": process.stdout, "stderr": process.stderr}), file=sys.stderr)
            return 1
        cleaned.append(str(receipt))

    cleaned_scenes = []
    for state_dir, documents in scenes.items():
        try:
            down_product_scene(root, state_dir, documents)
        except (OSError, ValueError) as error:
            print(json.dumps({"status": "failed", "reason": str(error)}), file=sys.stderr)
            return 1
        cleaned_scenes.append(str(state_dir))

    removed_images = []
    try:
        remove_path(evidence)
        for path in probe_outputs:
            if path.exists() or path.is_symlink():
                remove_path(path)
                removed_images.append(str(path))
        if product_dir.exists() or product_dir.is_symlink():
            remove_path(product_dir)
            removed_images.append(str(product_dir))
        if initramfs_dir.exists():
            for path in sorted(initramfs_dir.glob("initramfs-*")):
                if path.is_file() and (path.name.endswith(".img") or path.name.endswith(".manifest.json")):
                    path.unlink()
                    removed_images.append(str(path))
        for path in product_images:
            if path.exists() or path.is_symlink():
                path.unlink()
                removed_images.append(str(path))
    except OSError as error:
        print(json.dumps({"status": "failed", "reason": f"artifact cleanup failed: {error}"}), file=sys.stderr)
        return 1
    print(json.dumps({"status": "passed", "receipts": cleaned,
                      "product_scenes": cleaned_scenes,
                      "evidence_removed": not evidence.exists(),
                      "initramfs_removed": removed_images}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
