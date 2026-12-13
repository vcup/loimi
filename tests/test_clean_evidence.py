"""Public CLI safety tests for evidence cleanup."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
CLEAN = ROOT / "tools" / "clean_evidence.py"


class CleanEvidenceTests(unittest.TestCase):
    def run_clean(self, path):
        return subprocess.run([sys.executable, str(CLEAN), "--path", str(path)],
                              cwd=ROOT, text=True, capture_output=True, check=False)

    def test_repository_root_is_rejected(self):
        result = self.run_clean(ROOT)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("root", result.stderr)

    def test_external_path_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            # TMPDIR itself may be inside the checkout. Use sibling paths.
            root = Path(temporary) / "repo"
            root.mkdir()
            outside = Path(temporary) / "outside"
            outside.mkdir()
            result = subprocess.run([sys.executable, str(CLEAN), "--root", str(root),
                                     "--path", str(outside)], cwd=ROOT, text=True,
                                    capture_output=True, check=False)
            self.assertTrue(outside.is_dir())
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("outside", result.stderr)

    def test_contained_evidence_directory_is_removed(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "artifacts") as temporary:
            path = Path(temporary)
            (path / "evidence.txt").write_text("x", encoding="utf-8")
            result = self.run_clean(path)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["status"], "passed")
            self.assertFalse(path.exists())


if __name__ == "__main__":
    unittest.main()
