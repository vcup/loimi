#!/usr/bin/env python3
"""Offline config check acceptance for DNSSEC anchors. Requires BIND dnssec-keygen."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile

CONFIG = """schema 1
management {
    listen "127.0.0.1:8080"
    token "offline-test-management-token-123456"
}
dns {
    upstream "192.0.2.1:53"
"""
MARKER = "PRIVATE_ANCHOR_CONTENT"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default="target/release/loimi")
    args = parser.parse_args()
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        config = root / "loimi.kdl"

        def check(name, anchor, valid):
            text = CONFIG
            if anchor is not None:
                text += f"    dnssec-trust-anchor {json.dumps(str(anchor))}\n"
            config.write_text(text + "}\n")
            result = subprocess.run(
                [args.binary, "config", "check", "--config", config],
                capture_output=True, text=True, timeout=10,
            )
            output = result.stdout + result.stderr
            if MARKER in output:
                failures.append(f"{name}: disclosed anchor content")
            if valid and result.returncode != 0:
                failures.append(f"{name}: rejected valid configuration")
            if not valid and (result.returncode <= 0 or "anchor" not in output.lower()):
                failures.append(f"{name}: expected anchor error, exit {result.returncode}")

        check("unset", None, True)
        key = subprocess.check_output(
            ["dnssec-keygen", "-q", "-a", "ECDSAP256SHA256", "-f", "KSK", "test."],
            cwd=root, text=True, timeout=15,
        ).strip()
        check("BIND DNSKEY", root / f"{key}.key", True)
        bad = root / "bad.key"
        check("missing", bad, False)
        bad.write_text("")
        check("empty", bad, False)
        bad.write_text(f"test. IN DNSKEY 257 3 13 {MARKER}!\n")
        check("malformed", bad, False)

    if failures:
        raise SystemExit("\n".join(failures))
    print("DNSSEC anchor checks passed")


if __name__ == "__main__":
    main()
