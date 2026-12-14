#!/usr/bin/env python3
"""Validate the machine-readable Makefile organization policy."""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

from verify import ContractError, ROOT, load_contract


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=ROOT / "config" / "verification.json")
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    root = args.root.resolve()
    try:
        document = load_contract(args.config)
    except ContractError as error:
        print(f"verify_policy: {error}", file=sys.stderr)
        return 2
    policy = document["makefile_policy"]
    errors = []
    if policy.get("first_class") is not True:
        errors.append("makefile_policy.first_class must be true")
    entry = root / policy.get("entry", "Makefile")
    if not entry.is_file():
        errors.append("Makefile entry is missing")
        root_text = ""
    else:
        root_text = entry.read_text(encoding="utf-8")
    graph = root / "mk/graph.mk"
    if "$(eval include mk/graph.mk)" in root_text.splitlines() and graph.is_file():
        root_text += "\n" + graph.read_text(encoding="utf-8")
    fragments = []
    for pattern in policy.get("fragments", []):
        fragments.extend(sorted(root.glob(pattern)))
    if not fragments:
        errors.append("no Makefile fragments match makefile_policy.fragments")
    fragment_text = root_text + "\n" + "\n".join(path.read_text(encoding="utf-8") for path in fragments)
    for path in fragments:
        include = f"include {path.relative_to(root)}"
        if include not in root_text:
            errors.append(f"root Makefile does not include {path.relative_to(root)}")
    for path in fragments:
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            if "|| true" in stripped or "|| :" in stripped:
                errors.append(f"{path.relative_to(root)}:{number} suppresses command failure")
            if line.startswith("\t-") or line.startswith(" -"):
                errors.append(f"{path.relative_to(root)}:{number} uses make ignore-error prefix")
    expected_commands = {kind: ["make", f"verify-{kind}"] for kind in ("static", "integration", "build", "vm")}
    for kind, expected in expected_commands.items():
        if document["checks"][kind]["command"] != expected:
            errors.append(f"checks.{kind}.command has drift from the Makefile entry")
    required = ["verify", "verify-plan", "verify-static", "verify-integration", "verify-build", "verify-vm", "verify-vm-down", "help"]
    for target in required:
        if not re.search(rf"^{re.escape(target)}\s*:", fragment_text, re.MULTILINE):
            errors.append(f"missing public target {target}")
    phony = re.findall(r"^\.PHONY:\s*(.+)$", fragment_text, re.MULTILINE)
    phony_targets = {item for line in phony for item in line.split()}
    for target in required:
        if target not in phony_targets:
            errors.append(f"public target {target} is not .PHONY")
    wrapper = root / "scripts" / "verify-all.sh"
    if not wrapper.is_file():
        errors.append("scripts/verify-all.sh is missing")
    else:
        content = [line.strip() for line in wrapper.read_text(encoding="utf-8").splitlines()
                   if line.strip() and not line.lstrip().startswith("#")]
        if len(content) > 10 or not any(line.startswith("exec make verify") for line in content):
            errors.append("scripts/verify-all.sh must be a thin exec make verify wrapper")
    graph = subprocess.run(["make", "-n", "verify-plan"], cwd=root,
                           text=True, capture_output=True, check=False)
    if graph.returncode != 0:
        errors.append(f"make verify-plan graph is invalid: {graph.stderr.strip()}")
    print(json.dumps({"status": "failed" if errors else "passed", "scope": "makefile_organization",
                      "fragments": [str(path.relative_to(root)) for path in fragments],
                      "errors": errors}, indent=2, ensure_ascii=False))
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
