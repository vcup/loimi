"""Documentation links are checked through the public make verify-docs seam."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class DocsLinkTests(unittest.TestCase):
    def run_check(self, root):
        return subprocess.run(
            [sys.executable, str(ROOT / "tools" / "check_docs.py"), "--root", str(root)],
            cwd=ROOT, text=True, capture_output=True, check=False,
        )

    def test_repository_documentation_links_resolve(self):
        result = self.run_check(ROOT)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(json.loads(result.stdout)["broken"], [])

    def test_external_absolute_link_is_classified_without_existence_check(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "docs").mkdir()
            target = "/home/vcup/projects/dnsmasq/does-not-exist.md"
            (root / "docs" / "index.md").write_text(f"[external]({target})\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["external_absolute"], 1)
            self.assertEqual(report["checked"], 0)
            self.assertEqual(report["broken"], [])

    def test_internal_absolute_link_is_validated(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "docs").mkdir()
            target = root / "exists.md"
            target.write_text("# exists\n", encoding="utf-8")
            (root / "docs" / "index.md").write_text(f"[internal]({target})\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["external_absolute"], 0)
            self.assertEqual(report["checked"], 1)
            target.unlink()
            result = self.run_check(root)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(json.loads(result.stdout)["broken"][0]["target"], str(target))

    def test_repo_prefixed_absolute_link_maps_to_current_root(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "docs").mkdir()
            (root / "README.md").write_text("# root\n", encoding="utf-8")
            (root / "docs" / "index.md").write_text(
                "[root](/home/vcup/projects/loimi/README.md)\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(json.loads(result.stdout)["checked"], 1)
            (root / "docs" / "index.md").write_text(
                "[missing](/home/vcup/projects/loimi/missing.md)\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(json.loads(result.stdout)["broken"][0]["target"],
                             "/home/vcup/projects/loimi/missing.md")

    def test_roadmap_and_harness_readmes_are_scanned(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "harness" / "vm").mkdir(parents=True)
            (root / "ROADMAP.md").write_text("[missing](missing-roadmap.md)\n", encoding="utf-8")
            (root / "harness" / "vm" / "README.md").write_text("[missing](missing-vm.md)\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertNotEqual(result.returncode, 0)
            sources = {item["source"] for item in json.loads(result.stdout)["broken"]}
            self.assertEqual(sources, {"ROADMAP.md", "harness/vm/README.md"})

    def test_absolute_autolink_is_checked_and_old_root_mapped(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "exists.md").write_text("# exists\n", encoding="utf-8")
            (root / "README.md").write_text("</home/vcup/projects/loimi/exists.md>\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            (root / "README.md").write_text("</home/vcup/projects/loimi/missing.md>\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(json.loads(result.stdout)["broken"][0]["target"],
                             "/home/vcup/projects/loimi/missing.md")

    def test_duplicate_target_is_counted_once_per_document(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "exists.md").write_text("# exists\n", encoding="utf-8")
            (root / "README.md").write_text(
                "[one](exists.md) <exists.md> [two](exists.md)\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(json.loads(result.stdout)["checked"], 1)

    def test_uri_and_mailto_links_remain_skipped(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "docs").mkdir()
            (root / "docs" / "index.md").write_text(
                "[web](https://example.com) [mail](mailto:test@example.com)\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["checked"], 0)
            self.assertEqual(report["external_absolute"], 0)

    def test_broken_relative_link_is_reported_with_source(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "docs").mkdir()
            (root / "docs" / "index.md").write_text("[missing](missing.md)\n", encoding="utf-8")
            result = self.run_check(root)
            self.assertNotEqual(result.returncode, 0)
            report = json.loads(result.stdout)
            self.assertEqual(report["broken"][0]["target"], "missing.md")


if __name__ == "__main__":
    unittest.main()
