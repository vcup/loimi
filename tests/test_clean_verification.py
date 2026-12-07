"""Regression tests for cleaning old run-id VM receipts and images."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
CLEAN = ROOT / "tools" / "clean_verification.py"


class CleanVerificationTests(unittest.TestCase):
    def make_tree(self, directory):
        evidence = directory / "evidence"
        state = evidence / "old-run-vm-state"
        state.mkdir(parents=True)
        receipt = state / "loimi-old.json"
        receipt.write_text(json.dumps({
            "schema_version": 1, "task": "loimi-verification", "name": "loimi-old",
            "uri": "qemu:///session", "resources_created": False,
            "volume_create_attempted": False, "domain_define_attempted": False,
            "volume_created": False, "domain_defined": False,
        }), encoding="utf-8")
        (evidence / "evidence.json").write_text("{}", encoding="utf-8")
        images = directory / "images"
        images.mkdir()
        (images / "initramfs-old.img").write_bytes(b"old")
        (images / "initramfs-old.img.manifest.json").write_text("{}", encoding="utf-8")
        (images / "keep.bin").write_bytes(b"keep")
        return evidence, images, receipt

    def run_clean(self, directory, evidence, images, env):
        return subprocess.run(
            ["make", "clean", f"VERIFY_EVIDENCE_DIR={evidence}",
             f"VERIFY_VM_INITRAMFS_DIR={images}", "VERIFY_RUN_ID=new-run"],
            cwd=ROOT, env=env, text=True, capture_output=True, check=False,
        )

    def test_new_run_clean_removes_old_receipt_and_bound_images(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "artifacts") as temporary:
            directory = Path(temporary)
            evidence, images, receipt = self.make_tree(directory)
            bindir = directory / "bin"
            bindir.mkdir()
            fake = bindir / "virsh"
            fake.write_text("""#!/bin/sh
if [ "$3" = list ]; then exit 0; fi
if [ "$3" = dominfo ]; then echo 'Domain not found' >&2; exit 1; fi
exit 0
""", encoding="utf-8")
            fake.chmod(0o755)
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
            result = self.run_clean(directory, evidence, images, env)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertFalse(evidence.exists())
            self.assertFalse(receipt.exists())
            self.assertFalse((images / "initramfs-old.img").exists())
            self.assertFalse((images / "initramfs-old.img.manifest.json").exists())
            self.assertTrue((images / "keep.bin").exists())

    def test_failed_receipt_cleanup_preserves_evidence_and_images(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "artifacts") as temporary:
            directory = Path(temporary)
            evidence, images, receipt = self.make_tree(directory)
            bindir = directory / "bin"
            bindir.mkdir()
            fake = bindir / "virsh"
            fake.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
            fake.chmod(0o755)
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
            result = self.run_clean(directory, evidence, images, env)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(evidence.exists())
            self.assertTrue(receipt.exists())
            self.assertTrue((images / "initramfs-old.img").exists())

    def test_clean_rejects_repository_root_and_external_paths(self):
        for path in (ROOT, Path("/tmp")):
            with self.subTest(path=path):
                result = subprocess.run(
                    [sys.executable, str(CLEAN), "--root", str(ROOT), "--evidence-dir", str(path)],
                    cwd=ROOT, text=True, capture_output=True, check=False,
                )
                self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
