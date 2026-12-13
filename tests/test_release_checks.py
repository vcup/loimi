"""Check every status combination against the real release orchestrator."""

from itertools import product
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import verify


class ReleaseChecks(unittest.TestCase):
    outcomes = ("passed", "failed", "unavailable", "skipped", "blocked", "not_run")
    order = ("static", "integration", "build", "vm")

    def test_aggregation_priority(self):
        for vector in product(self.outcomes, repeat=4):
            with self.subTest(vector=vector):
                expected = next((result for status, result in (
                    ("failed", "failed"), ("skipped", "failed"),
                    ("blocked", "blocked"), ("not_run", "blocked"),
                    ("unavailable", "unavailable"),
                ) if status in vector), "passed")
                self.assertEqual(verify.aggregate_checks([{"status": s} for s in vector]), expected)
        self.assertEqual(verify.aggregate_checks([]), "blocked")

    def test_first_required_failure_stops_execution(self):
        config = verify.load_contract(ROOT / "config/verification.json")
        for vector in product(self.outcomes, repeat=4):
            with self.subTest(vector=vector):
                called = []

                def execute(check):
                    called.append(check["kind"])
                    return {"status": vector[len(called) - 1]}

                results = verify.run_checks(config, executor=execute)
                end = next((i + 1 for i, s in enumerate(vector) if s != "passed"), 4)
                self.assertEqual(tuple(called), self.order[:end])
                expected = vector[:end] + ("not_run",) * (4 - end)
                self.assertEqual(tuple(r["status"] for r in results), expected)
                self.assertEqual(verify.aggregate_checks(results) == "passed",
                                 vector == ("passed",) * 4)
