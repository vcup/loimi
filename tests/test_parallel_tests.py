import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


RUNNER = Path(__file__).resolve().parents[1] / "tools/parallel_tests.py"


class ParallelTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def invoke(self):
        return subprocess.run(
            [sys.executable, RUNNER, "-s", ".", "-j", "2", "-v"],
            cwd=self.root, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=20,
        )

    def test_modules_overlap_and_keep_fixtures(self):
        for name in ("test_a", "test_b"):
            (self.root / f"{name}.py").write_text("""
import os, time, unittest
from pathlib import Path

def setUpModule():
    Path(__name__).mkdir()

def tearDownModule():
    Path(__name__, "done").touch()

class Example(unittest.TestCase):
    def test_first(self):
        Path(f"{os.getpid()}.ready").touch()
        deadline = time.monotonic() + 5
        while len(list(Path().glob("*.ready"))) < 2:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.01)

    def test_second(self):
        Path(__name__, "second").touch()
""")
        result = self.invoke()
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(len(list(self.root.glob("*/done"))), 2)
        self.assertEqual(len(list(self.root.glob("*/second"))), 2)

    def test_reports_import_and_nested_test_failures(self):
        (self.root / "test_bad.py").write_text("raise ImportError('broken import')")
        package = self.root / "nested"
        package.mkdir()
        (package / "__init__.py").touch()
        (package / "test_failure.py").write_text("""
import unittest
class Example(unittest.TestCase):
    def test_failure(self):
        self.fail("broken assertion")
""")
        result = self.invoke()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("broken import", result.stdout)
        self.assertIn("broken assertion", result.stdout)
