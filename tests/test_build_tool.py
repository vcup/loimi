"""Public CLI tests for build scope and source-control availability."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "tools" / "check_build.py"


class BuildToolTests(unittest.TestCase):
    def make_root(self, root, cargo=False):
        (root / "scripts").mkdir()
        (root / "tests").mkdir()
        (root / "tools").mkdir()
        (root / "Makefile").write_text("all:\n\t@true\n", encoding="utf-8")
        (root / "scripts" / "verify-all.sh").write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        for name in ("verify.py", "formal_check.py", "libvirt_vm.py"):
            (root / "tools" / name).write_text("pass\n", encoding="utf-8")
        if cargo:
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")

    def run_build(self, root, env=None):
        return subprocess.run([sys.executable, str(BUILD), "--root", str(root)],
                              cwd=ROOT, env=env, text=True, capture_output=True, check=False)

    def test_source_package_without_git_passes_and_marks_unavailable(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_root(root)
            result = self.run_build(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["status"], "passed")
            self.assertEqual(report["source_control"]["status"], "unavailable")

    def test_failed_foundation_outranks_unavailable_cargo(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
            env = dict(os.environ, PATH=str(root / "no-cargo"))
            result = self.run_build(root, env=env)
            self.assertNotEqual(result.returncode, 0)
            report = json.loads(result.stdout)
            self.assertEqual(report["status"], "failed")
            self.assertTrue(any(check["status"] == "unavailable" for check in report["checks"]))


if __name__ == "__main__":
    unittest.main()
