"""Negative public CLI tests for Makefile policy invariants."""

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
POLICY = ROOT / "tools" / "check_policy.py"


class PolicyToolTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ("Makefile", "mk", "scripts", "config"):
            source = ROOT / name
            target = self.root / name
            if source.is_dir():
                shutil.copytree(source, target)
            else:
                target.write_bytes(source.read_bytes())

    def run_policy(self):
        return subprocess.run(
            [sys.executable, str(POLICY), "--root", str(self.root),
             "--config", str(self.root / "config" / "verification.json")],
            cwd=ROOT, text=True, capture_output=True, check=False,
        )

    def mutate_fragment(self, old, new):
        path = self.root / "mk/verify/static.mk"
        text = path.read_text(encoding="utf-8")
        self.assertIn(old, text)
        path.write_text(text.replace(old, new, 1), encoding="utf-8")

    def test_valid_policy_passes(self):
        result = self.run_policy()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_shell_error_suppression_is_rejected(self):
        self.mutate_fragment("$(PYTHON) tools/check_policy.py", "$(PYTHON) tools/check_policy.py || true")
        result = self.run_policy()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("suppress", result.stdout)

    def test_make_ignore_error_prefix_is_rejected(self):
        self.mutate_fragment("\t$(PYTHON) tools/check_policy.py", "\t-$(PYTHON) tools/check_policy.py")
        result = self.run_policy()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ignore", result.stdout)

    def test_missing_phony_is_rejected(self):
        self.mutate_fragment(".PHONY: verify-static verify-tests verify-policy verify-docs",
                             ".PHONY: verify-tests verify-policy verify-docs")
        result = self.run_policy()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(".PHONY", result.stdout)

    def test_config_make_entry_drift_is_rejected(self):
        path = self.root / "config" / "verification.json"
        document = json.loads(path.read_text(encoding="utf-8"))
        document["checks"]["static"]["command"] = ["make", "verify-other"]
        path.write_text(json.dumps(document), encoding="utf-8")
        result = self.run_policy()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("exactly make verify-static", result.stderr)


if __name__ == "__main__":
    unittest.main()
