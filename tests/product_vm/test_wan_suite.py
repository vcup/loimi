import io
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from harness.product import wan_suite


class WanSuiteTest(unittest.TestCase):
    def test_all_failures_have_separate_logs(self):
        with TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()) as output:
            root = Path(tmp)
            cases = ["tests/missing_a.py", "tests/missing_b.py"]
            self.assertEqual(wan_suite.run(cases, 2, "", root), 1)
            for index, case in enumerate(cases, 1):
                self.assertIn(case, (root / f"{index:02}.log").read_text())
            self.assertIn("2/2 failed", output.getvalue())
