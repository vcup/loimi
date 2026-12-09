"""Candidate receipt generation contract for the fixed clean HEAD."""

import hashlib
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("loimi_verify", ROOT / "tools" / "verify.py")
verify = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verify)
CANDIDATE_SPEC = importlib.util.spec_from_file_location(
    "loimi_review_candidate", ROOT / "tools" / "review_candidate.py")
review_candidate = importlib.util.module_from_spec(CANDIDATE_SPEC)
with mock.patch.dict(sys.modules, {"verify": verify}):
    CANDIDATE_SPEC.loader.exec_module(review_candidate)


class ReviewCandidateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.receipt = self.root / "artifacts" / "review" / "candidate.json"

    def result(self, stdout):
        return subprocess.CompletedProcess([], 0, stdout=stdout, stderr=b"")

    def generate(self, dirty=b"", head=b"a" * 40 + b"\n", diff=b"candidate diff\n"):
        self.commands = []
        def run(command, **kwargs):
            self.commands.append(command)
            if command[1] == "rev-parse":
                return self.result(head)
            if command[1] == "status":
                return self.result(dirty)
            return self.result(diff)
        with mock.patch.object(review_candidate.subprocess, "run", side_effect=run):
            return review_candidate.write_receipt(self.root)

    def test_generates_receipt_for_clean_head_with_bound_diff(self):
        diff = b"candidate diff\n"
        receipt = self.generate(diff=diff)
        self.assertEqual(json.loads(self.receipt.read_text(encoding="utf-8")), receipt)
        self.assertEqual(receipt["schema_version"], 1)
        self.assertEqual(receipt["commit"], "a" * 40)
        self.assertEqual(receipt["diff_sha256"], hashlib.sha256(diff).hexdigest())
        self.assertIn("+00:00", receipt["created_at"])
        command = next(command for command in self.commands if command[1] == "show")
        self.assertEqual(command[7:], [
            "--", ".", ":(exclude)config/review-manifest.json",
            ":(exclude)docs/product/v0.1.0-release-record.md",
            ":(exclude)docs/research/v0.1.0-review-record.md",
        ])

    def test_dirty_worktree_cannot_generate_or_replace_receipt(self):
        with self.assertRaisesRegex(review_candidate.CandidateError, "clean worktree"):
            self.generate(dirty=b"?? untracked\n")
        self.assertFalse(self.receipt.exists())

    def test_receipt_path_must_be_gitignored(self):
        head = self.result(b"a" * 40 + b"\n")
        status = self.result(b"")
        not_ignored = subprocess.CompletedProcess([], 1, stdout=b"", stderr=b"")
        with mock.patch.object(review_candidate.subprocess, "run", side_effect=[head, status, not_ignored]):
            with self.assertRaisesRegex(review_candidate.CandidateError, "gitignored"):
                review_candidate.write_receipt(self.root)
        self.assertFalse(self.receipt.exists())

    def test_git_failure_is_explicit(self):
        failed = subprocess.CompletedProcess([], 128, stdout=b"", stderr=b"not a repository")
        with mock.patch.object(review_candidate.subprocess, "run", return_value=failed):
            with self.assertRaisesRegex(review_candidate.CandidateError, "Git HEAD failed"):
                review_candidate.write_receipt(self.root)
        self.assertFalse(self.receipt.exists())

    def test_receipt_cannot_carry_approvals_across_versions(self):
        """A receipt for the current HEAD must not revive approvals from another release."""
        head = b"a" * 40 + b"\n"
        diff = b"candidate diff\n"
        (self.root / "VERSION").write_text("0.2.0\n", encoding="utf-8")
        config = self.root / "config"
        config.mkdir(parents=True, exist_ok=True)
        report = self.root / "review.md"
        report.write_text("# review\n", encoding="utf-8")
        manifest = config / "review-manifest.json"
        manifest.write_text(json.dumps({
            "schema_version": 1, "candidate_version": "0.1.0",
            "candidate_receipt": "artifacts/review/candidate.json",
            "reviews": [{"model": "workbuddy/step-5", "reviewer": "reviewer",
                         "status": "approved", "blockers": 0, "report": "review.md#review"}],
        }), encoding="utf-8")

        def run(command, **kwargs):
            if command[1] == "rev-parse":
                return self.result(head)
            if command[1] == "status":
                return self.result(b"")
            if command[1] == "check-ignore":
                return subprocess.CompletedProcess([], 0, stdout=b"", stderr=b"")
            return self.result(diff)

        with mock.patch.object(review_candidate.subprocess, "run", side_effect=run):
            receipt = review_candidate.write_receipt(self.root)
        self.assertEqual(receipt["commit"], "a" * 40)
        self.assertEqual(receipt["diff_sha256"], hashlib.sha256(diff).hexdigest())
        self.assertNotIn("candidate_version", receipt)

        def verify_run(command, **kwargs):
            if command[1] == "show":
                return self.result(diff)
            return run(command, **kwargs)

        document = {"review_policy": {"manifest": "config/review-manifest.json",
                                      "required_models": [], "require_approved": True}}
        with mock.patch.object(verify, "ROOT", self.root), \
                mock.patch.object(verify.subprocess, "run", side_effect=verify_run):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertEqual(summary["candidate_version"], "0.1.0")
        self.assertEqual(summary["release_version"], "0.2.0")
        self.assertIn("candidate_version", summary["reason"])


if __name__ == "__main__":
    unittest.main()
