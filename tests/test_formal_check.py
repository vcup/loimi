"""Exhaustive orchestration checks through the formal_check.py CLI."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FORMAL = ROOT / "tools" / "formal_check.py"


class FormalCliTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.config = Path(self.temp.name) / "verification.json"

    def write_config(self):
        self.config.write_text(json.dumps({
            "schema_version": 1,
            "models": {
                "frontend_design": "workbuddy/minimax-m4",
                "implementation": "workbuddy/step-5",
                "independent_review": ["workbuddy/minimax-m4", "workbuddy/step-5",
                                       "deepseek-official/deepseek-flash", "deepseek-official/deepseek-v4-pro"],
            },
            "required_review_models": ["workbuddy/minimax-m4", "workbuddy/step-5",
                                       "deepseek-official/deepseek-flash", "deepseek-official/deepseek-v4-pro"],
            "review_policy": {"manifest": "config/review-manifest.json",
                              "required_models": ["workbuddy/minimax-m4", "workbuddy/step-5",
                                                  "deepseek-official/deepseek-flash", "deepseek-official/deepseek-v4-pro"],
                              "require_approved": True},
            "checks": {
                kind: {"required": True, "command": ["make", f"verify-{kind}"], "timeout_seconds": 1}
                for kind in ("static", "formal", "build", "vm")
            },
            "makefile_policy": {"first_class": True, "domains": ["static", "formal", "build", "vm"]},
            "evidence_policy": {"format": "json", "allow_skip": False, "fail_closed": True,
                                "required_fields": ["schema_version", "status", "checks", "counterexamples", "review"]},
        }), encoding="utf-8")

    def run_cli(self, *extra):
        return subprocess.run(
            [sys.executable, str(FORMAL), "--config", str(self.config), *extra],
            cwd=ROOT, text=True, capture_output=True, check=False,
        )

    def test_exhausts_every_domain_outcome_and_reports_no_counterexamples(self):
        self.write_config()
        result = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["order"], ["static", "formal", "build", "vm"])
        self.assertEqual(report["coverage"]["outcome_space"], ["passed", "failed", "unavailable", "skipped", "blocked", "not_run"])
        self.assertEqual(report["coverage"]["outcome_vectors"], 1296)
        self.assertEqual(report["coverage"]["differential"]["vectors"], 1296)
        self.assertEqual(report["coverage"]["differential"]["mismatches"], 0)
        self.assertEqual(report["counterexamples"], [])

    def test_divergent_runner_is_detected(self):
        self.write_config()
        result = self.run_cli("--divergent-runner")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertGreater(report["coverage"]["differential"]["mismatches"], 0)
        self.assertIn("model_matches_real_runner", report["counterexamples"][0]["invariant"])

    def test_disabled_differential_fails_closed(self):
        self.write_config()
        result = self.run_cli("--disable-differential")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertTrue(any(item["invariant"] == "differential_disabled" for item in report["counterexamples"]))

    def test_real_results_independently_enforce_invariants(self):
        self.write_config()
        result = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertTrue(report["invariants"]["required_failure_stops_execution"])
        self.assertTrue(report["invariants"]["any_failure_fails_evidence"])
        self.assertTrue(report["invariants"]["skip_not_allowed"])
        self.assertTrue(report["invariants"]["model_matches_real_runner"])


if __name__ == "__main__":
    unittest.main()
