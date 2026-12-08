#!/usr/bin/env python3
"""Check the engineering foundation without inventing a product build.

With no Cargo workspace this validates Python syntax, the shell wrapper, and
required verification files.  When a real root Cargo workspace exists it runs
`cargo check --workspace` instead, excluding the wasm-only WebUI package; its
result is never inferred from helpers.  A direct-boot guest only validates that
foundation and skips the host Cargo check.
"""

import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

from verify import ROOT


def is_direct_boot_guest(cmdline_file):
    try:
        return "rdinit=/init" in cmdline_file.read_text(encoding="utf-8").split()
    except OSError:
        return False


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=ROOT / "config" / "verification.json")
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--cmdline-file", type=Path, default=Path("/proc/cmdline"),
                        help="kernel command line used to detect the direct-boot guest")
    args = parser.parse_args(argv)
    root = args.root.resolve()
    guest = is_direct_boot_guest(args.cmdline_file)
    checks = []
    required = [
        root / "Makefile", root / "scripts" / "verify-all.sh", root / "tests",
        root / "tools" / "verify.py", root / "tools" / "formal_check.py",
        root / "tools" / "libvirt_vm.py",
    ]
    missing = [str(path.relative_to(root)) for path in required if not path.exists()]
    checks.append({"name": "foundation_files", "status": "failed" if missing else "passed", "missing": missing})
    syntax_errors = []
    for path in sorted((root / "tools").glob("*.py")) + sorted((root / "tests").glob("*.py")):
        try:
            compile(path.read_text(encoding="utf-8"), str(path), "exec")
        except (SyntaxError, OSError) as error:
            syntax_errors.append({"path": str(path.relative_to(root)), "error": str(error)})
    checks.append({"name": "python_syntax", "status": "failed" if syntax_errors else "passed", "errors": syntax_errors})
    bash = shutil.which("bash")
    if bash is None:
        checks.append({"name": "wrapper_syntax", "status": "unavailable", "reason": "bash is not installed"})
    else:
        wrapper = subprocess.run([bash, "-n", str(root / "scripts" / "verify-all.sh")],
                                 text=True, capture_output=True, check=False)
        checks.append({"name": "wrapper_syntax", "status": "passed" if wrapper.returncode == 0 else "failed",
                       "stderr": wrapper.stderr})

    cargo = root / "Cargo.toml"
    product_compiled = False
    cargo_result = None
    if guest:
        checks.append({"name": "cargo_workspace", "status": "not_run",
                       "reason": "direct-boot guest validates the engineering foundation, not the host Cargo workspace"})
    elif cargo.is_file():
        product_compiled = True
        executable = shutil.which("cargo")
        if executable is None:
            checks.append({"name": "cargo_workspace", "status": "unavailable", "reason": "cargo is not installed"})
        else:
            # A workspace-wide host check also sees no_std crates whose panic
            # handler is incompatible with the default unwind dev profile.
            cargo_result = subprocess.run(
                [executable, "check", "--workspace", "--exclude", "loimi-webui",
                 "--config", 'profile.dev.panic="abort"'],
                cwd=root, text=True, capture_output=True, check=False,
            )
            checks.append({"name": "cargo_workspace", "status": "passed" if cargo_result.returncode == 0 else "failed",
                           "exit_code": cargo_result.returncode, "stdout": cargo_result.stdout, "stderr": cargo_result.stderr})
    statuses = {check["status"] for check in checks}
    status = "failed" if "failed" in statuses else "unavailable" if "unavailable" in statuses else "passed"
    source_control = {"status": "available" if (root / ".git").exists() else "unavailable",
                      "head": None}
    print(json.dumps({
        "schema_version": 1, "status": status,
        "scope": "engineering_foundation_guest" if guest else "engineering_foundation",
        "source_control": source_control,
        "product_compiled": product_compiled,
        "scope_note": "Direct-boot guest; Python/shell/foundation checks only, not product compilation."
        if guest else "No Cargo workspace exists; helper syntax and engineering base only, not product compilation."
        if not product_compiled else
        'Cargo workspace exists; host cargo check --workspace --exclude loimi-webui used '
        'profile.dev.panic="abort"; no_std eBPF target artifacts are built by the dedicated '
        'probe targets; the CSR/wasm-only WebUI is validated by the webui-build wasm32 target.',
        "checks": checks,
    }, indent=2, ensure_ascii=False))
    return 0 if status == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
