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
        # Keep the repository's real probe evidence out of generic clean tests.
        (directory / "tools").symlink_to(ROOT / "tools", target_is_directory=True)
        return subprocess.run(
            [sys.executable, str(CLEAN), "--root", str(directory),
             "--evidence-dir", str(evidence), "--initramfs-dir", str(images)],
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

    def make_probe_root(self, directory):
        root = Path(directory)
        (root / "tools").mkdir()
        (root / "artifacts" / "vm").mkdir(parents=True)
        helper = root / "tools" / "libvirt_vm.py"
        helper.write_text("""import pathlib
import sys
root = pathlib.Path(__file__).resolve().parents[1]
with (root / "down-argv").open("a", encoding="utf-8") as stream:
    stream.write(" ".join(sys.argv[1:]) + "\\n")
if (root / "fail-down").exists():
    print("simulated down failure", file=sys.stderr)
    raise SystemExit(1)
""", encoding="utf-8")
        states = (("probe-vm", "run-state"), ("vm", "state-probe-run"))
        for parent, state in states:
            state_dir = root / "artifacts" / parent / state
            state_dir.mkdir(parents=True)
            (state_dir / "owned.json").write_text(json.dumps({
                "name": f"loimi-{state}", "uri": "qemu:///session",
            }), encoding="utf-8")
        for relative in ("probe/receipt", "probe-toolchain/bin/rustc",
                         "vm/probe-initramfs-build/base.img",
                         "vm/probe-initramfs-run.img",
                         "vm/probe-initramfs-run.img.manifest.json",
                         "vm/probe-test-initramfs.img",
                         "vm/loimi-probe-serial.log",
                         "vm/evidence/loimi-probe-old/summary.json"):
            path = root / "artifacts" / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("generated", encoding="utf-8")
        (root / "artifacts" / "vm" / "keep.bin").write_text("keep", encoding="utf-8")
        (root / "artifacts" / "vm" / "state-probe-empty").mkdir()
        (root / "artifacts" / "vm" / "evidence" / "loimi-verify").mkdir(parents=True)
        return root

    def run_probe_clean(self, root):
        return subprocess.run(
            [sys.executable, str(CLEAN), "--root", str(root)],
            cwd=ROOT, text=True, capture_output=True, check=False,
        )

    def test_probe_receipts_are_downed_by_identity_and_all_probe_outputs_removed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_probe_root(temporary)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = (root / "down-argv").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(calls), 2)
            self.assertTrue(any("--name loimi-run-state --uri qemu:///session" in call for call in calls))
            self.assertTrue(any("--name loimi-state-probe-run --uri qemu:///session" in call for call in calls))
            self.assertFalse((root / "artifacts" / "probe").exists())
            self.assertFalse((root / "artifacts" / "probe-toolchain").exists())
            self.assertFalse((root / "artifacts" / "probe-vm").exists())
            for relative in ("probe-initramfs-build", "probe-initramfs-run.img",
                             "probe-initramfs-run.img.manifest.json", "probe-test-initramfs.img"):
                self.assertFalse((root / "artifacts" / "vm" / relative).exists())
            self.assertFalse((root / "artifacts" / "vm" / "state-probe-empty").exists())
            self.assertFalse((root / "artifacts" / "vm" / "loimi-probe-serial.log").exists())
            self.assertFalse((root / "artifacts" / "vm" / "evidence" / "loimi-probe-old").exists())
            self.assertTrue((root / "artifacts" / "vm" / "evidence" / "loimi-verify").exists())
            self.assertTrue((root / "artifacts" / "vm" / "keep.bin").exists())

    def test_probe_down_failure_preserves_all_receipts_and_outputs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_probe_root(temporary)
            (root / "fail-down").touch()
            result = self.run_probe_clean(root)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue((root / "artifacts" / "probe-vm" / "run-state" / "owned.json").exists())
            self.assertTrue((root / "artifacts" / "probe-toolchain").exists())
            self.assertTrue((root / "artifacts" / "vm" / "probe-initramfs-build").exists())

    def test_probe_cleanup_rejects_symlink_escape_before_down(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as external:
            root = self.make_probe_root(temporary)
            outside = Path(external)
            (outside / "keep").write_text("keep", encoding="utf-8")
            (root / "artifacts" / "probe" / "receipt").unlink()
            (root / "artifacts" / "probe").rmdir()
            (root / "artifacts" / "probe").symlink_to(outside, target_is_directory=True)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertTrue((outside / "keep").exists())
            self.assertFalse((root / "down-argv").exists())

    def make_map_root(self, directory):
        root = Path(directory)
        (root / "tools").mkdir()
        (root / "artifacts" / "vm").mkdir(parents=True)
        (root / "tools" / "libvirt_vm.py").write_text("""import pathlib
import sys
root = pathlib.Path(__file__).resolve().parents[1]
with (root / "down-argv").open("a", encoding="utf-8") as stream:
    stream.write(" ".join(sys.argv[1:]) + "\\n")
if (root / "fail-down").exists():
    raise SystemExit(1)
""", encoding="utf-8")
        for parent, state in (("map-probe", "run-state"), ("vm", "state-map-run")):
            state_dir = root / "artifacts" / parent / state
            state_dir.mkdir(parents=True)
            (state_dir / "owned.json").write_text(json.dumps({
                "name": f"loimi-map-{state}", "uri": "qemu:///session",
            }), encoding="utf-8")
        for relative in ("map-probe/receipt", "vm/map-initramfs-run.img",
                         "vm/map-initramfs-run.img.manifest.json",
                         "vm/map-initramfs-build/base.img",
                         "vm/evidence/loimi-map-probe-old/summary.json"):
            path = root / "artifacts" / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("generated", encoding="utf-8")
        (root / "artifacts" / "vm" / "state-map-empty").mkdir()
        (root / "artifacts" / "vm" / "evidence" / "loimi-verify").mkdir(parents=True)
        return root

    def test_map_receipts_are_downed_and_map_outputs_removed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_map_root(temporary)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = (root / "down-argv").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(calls), 2)
            self.assertTrue(any("--name loimi-map-run-state --uri qemu:///session" in call for call in calls))
            self.assertTrue(any("--name loimi-map-state-map-run --uri qemu:///session" in call for call in calls))
            for relative in ("map-probe", "vm/map-initramfs-run.img",
                             "vm/map-initramfs-run.img.manifest.json", "vm/map-initramfs-build",
                             "vm/state-map-empty", "vm/evidence/loimi-map-probe-old"):
                self.assertFalse((root / "artifacts" / relative).exists())
            self.assertTrue((root / "artifacts" / "vm" / "evidence" / "loimi-verify").exists())

    def test_map_down_failure_preserves_receipts_and_outputs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_map_root(temporary)
            (root / "fail-down").touch()
            result = self.run_probe_clean(root)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue((root / "artifacts" / "map-probe" / "run-state" / "owned.json").exists())
            self.assertTrue((root / "artifacts" / "vm" / "map-initramfs-build").exists())
            self.assertTrue((root / "artifacts" / "vm" / "evidence" / "loimi-map-probe-old").exists())

    def make_timer_root(self, directory):
        root = Path(directory)
        (root / "tools").mkdir()
        (root / "artifacts" / "vm").mkdir(parents=True)
        (root / "tools" / "libvirt_vm.py").write_text("""import pathlib
import sys
root = pathlib.Path(__file__).resolve().parents[1]
with (root / "down-argv").open("a", encoding="utf-8") as stream:
    stream.write(" ".join(sys.argv[1:]) + "\\n")
if (root / "fail-down").exists():
    raise SystemExit(1)
if (root / "unknown-down").exists():
    print('{"status":"blocked","reason":"unknown cleanup outcome"}')
    raise SystemExit(1)
""", encoding="utf-8")
        for parent, state in (("timer-probe", "run-state"), ("vm", "state-timer-run")):
            state_dir = root / "artifacts" / parent / state
            state_dir.mkdir(parents=True)
            (state_dir / "owned.json").write_text(json.dumps({
                "name": f"loimi-timer-{state}", "uri": "qemu:///session",
            }), encoding="utf-8")
        for relative in ("timer-probe/receipt", "vm/timer-initramfs-run.img",
                         "vm/timer-initramfs-run.img.manifest.json",
                         "vm/timer-initramfs-build/base.img",
                         "vm/evidence/loimi-timer-probe-old/summary.json"):
            path = root / "artifacts" / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("generated", encoding="utf-8")
        (root / "artifacts" / "vm" / "state-timer-empty").mkdir()
        (root / "artifacts" / "vm" / "evidence" / "loimi-verify").mkdir(parents=True)
        return root

    def test_timer_receipts_are_downed_and_timer_outputs_removed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_timer_root(temporary)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = (root / "down-argv").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(calls), 2)
            self.assertTrue(any("--name loimi-timer-run-state --uri qemu:///session" in call for call in calls))
            self.assertTrue(any("--name loimi-timer-state-timer-run --uri qemu:///session" in call for call in calls))
            for relative in ("timer-probe", "vm/timer-initramfs-run.img",
                             "vm/timer-initramfs-run.img.manifest.json", "vm/timer-initramfs-build",
                             "vm/state-timer-empty", "vm/evidence/loimi-timer-probe-old"):
                self.assertFalse((root / "artifacts" / relative).exists())
            self.assertTrue((root / "artifacts" / "vm" / "evidence" / "loimi-verify").exists())

    def test_timer_down_failure_or_unknown_preserves_receipts_and_outputs(self):
        for marker in ("fail-down", "unknown-down"):
            with self.subTest(marker=marker), tempfile.TemporaryDirectory() as temporary:
                root = self.make_timer_root(temporary)
                (root / marker).touch()
                result = self.run_probe_clean(root)
                self.assertNotEqual(result.returncode, 0)
                self.assertTrue((root / "artifacts" / "timer-probe" / "run-state" / "owned.json").exists())
                self.assertTrue((root / "artifacts" / "vm" / "timer-initramfs-run.img").exists())
                self.assertTrue((root / "artifacts" / "vm" / "timer-initramfs-build").exists())
                self.assertTrue((root / "artifacts" / "vm" / "evidence" / "loimi-timer-probe-old").exists())

    def test_timer_cleanup_rejects_symlink_escape_before_down(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as external:
            root = self.make_timer_root(temporary)
            outside = Path(external)
            (outside / "keep").write_text("keep", encoding="utf-8")
            (root / "artifacts" / "timer-probe" / "receipt").unlink()
            (root / "artifacts" / "timer-probe" / "run-state" / "owned.json").unlink()
            (root / "artifacts" / "timer-probe" / "run-state").rmdir()
            (root / "artifacts" / "timer-probe").rmdir()
            (root / "artifacts" / "timer-probe").symlink_to(outside, target_is_directory=True)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertTrue((outside / "keep").exists())
            self.assertFalse((root / "down-argv").exists())

    def make_product_root(self, directory):
        root = Path(directory)
        (root / "tools").mkdir()
        (root / "harness" / "product").mkdir(parents=True)
        (root / "tools" / "libvirt_vm.py").write_text(
            'raise SystemExit("generic helper must not handle product receipts")\n', encoding="utf-8")
        (root / "harness" / "product" / "orchestrator.py").write_text("""import argparse
import json
import pathlib
import sys
root = pathlib.Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser()
parser.add_argument("action")
parser.add_argument("--prefix")
parser.add_argument("--uri")
parser.add_argument("--kernel")
parser.add_argument("--initramfs", nargs=3)
parser.add_argument("--state-dir", type=pathlib.Path)
parser.add_argument("--serial-dir", type=pathlib.Path)
args = parser.parse_args()
assert args.action == "down"
with (root / "down-argv").open("a", encoding="utf-8") as stream:
    stream.write(json.dumps(vars(args), default=str) + "\\n")
state = args.state_dir
if (root / "unknown-success").exists():
    print('{"status":"unknown"}')
    raise SystemExit(0)
for role in ("gateway", "client", "upstream"):
    receipt = state / f"{args.prefix}-{role}.json"
    if (root / "fail-down").exists() or (root / f"fail-{role}").exists():
        raise SystemExit(1)
    if receipt.exists():
        receipt.unlink()
print('{"status":"passed","deleted":[]}')
""", encoding="utf-8")
        for run, prefix, uri in (("run", "loimi-product", "qemu:///session"),
                                 ("other", "scene-other", "qemu:///system")):
            state_dir = root / "artifacts" / "product-vm" / f"{run}-state"
            serial_dir = root / "artifacts" / "product-vm" / f"{run}-serial"
            state_dir.mkdir(parents=True)
            serial_dir.mkdir()
            for role in ("gateway", "client", "upstream"):
                (state_dir / f"{prefix}-{role}.json").write_text(json.dumps({
                    "schema_version": 1, "task": "loimi-product-scene", "name": f"{prefix}-{role}",
                    "uri": uri, "role": role, "domain_uuid": f"uuid-{run}-{role}",
                    "kernel": "/missing/product-kernel", "domain_defined": True,
                }), encoding="utf-8")
            (serial_dir / f"{prefix}-gateway-serial.log").write_text("LOIMI_VM_RESULT=0\n", encoding="utf-8")
            (state_dir / "lifecycle-summary.json").write_text(
                '{"status":"passed","markers":{}}\n', encoding="utf-8")
        for relative in ("verification/evidence.json", "vm/product-gateway-run.img",
                         "vm/product-client-run.img", "vm/product-upstream-run.img",
                         "vm/product-gateway-run.img.manifest.json",
                         "vm/product-client-run.img.manifest.json",
                         "vm/product-upstream-run.img.manifest.json",
                         "vm/product-initramfs-build/product-gateway-run/rootfs/base.img",
                         "vm/keep.bin"):
            path = root / "artifacts" / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("generated", encoding="utf-8")
        return root

    def product_calls(self, root):
        path = root / "down-argv"
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]

    def test_product_scenes_are_downed_by_receipt_identity_and_outputs_removed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_product_root(temporary)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = self.product_calls(root)
            self.assertEqual(len(calls), 2)
            self.assertEqual({(call["prefix"], call["uri"], call["state_dir"]) for call in calls}, {
                ("loimi-product", "qemu:///session", str(root / "artifacts/product-vm/run-state")),
                ("scene-other", "qemu:///system", str(root / "artifacts/product-vm/other-state")),
            })
            for relative in ("product-vm", "vm/product-gateway-run.img",
                             "vm/product-client-run.img", "vm/product-upstream-run.img",
                             "vm/product-gateway-run.img.manifest.json",
                             "vm/product-client-run.img.manifest.json",
                             "vm/product-upstream-run.img.manifest.json",
                             "vm/product-initramfs-build", "verification"):
                self.assertFalse((root / "artifacts" / relative).exists())
            self.assertTrue((root / "artifacts" / "vm" / "keep.bin").exists())
            summary = json.loads(result.stdout)
            self.assertEqual(len(summary["product_scenes"]), 2)

    def test_product_down_failure_or_unknown_preserves_receipts_and_outputs(self):
        for marker in ("fail-down", "unknown-success"):
            with self.subTest(marker=marker), tempfile.TemporaryDirectory() as temporary:
                root = self.make_product_root(temporary)
                (root / marker).touch()
                result = self.run_probe_clean(root)
                self.assertNotEqual(result.returncode, 0)
                for run, prefix in (("run", "loimi-product"), ("other", "scene-other")):
                    for role in ("gateway", "client", "upstream"):
                        self.assertTrue((root / "artifacts/product-vm" / f"{run}-state" /
                                         f"{prefix}-{role}.json").exists())
                for relative in ("verification/evidence.json", "vm/product-gateway-run.img",
                                 "vm/product-gateway-run.img.manifest.json",
                                 "vm/product-initramfs-build/product-gateway-run/rootfs/base.img",
                                 "product-vm/run-serial/loimi-product-gateway-serial.log"):
                    self.assertTrue((root / "artifacts" / relative).exists())

    def test_partial_product_scene_is_safely_downed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_product_root(temporary)
            state = root / "artifacts/product-vm/run-state"
            (state / "loimi-product-client.json").unlink()
            (state / "loimi-product-upstream.json").unlink()
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = self.product_calls(root)
            self.assertEqual(len(calls), 2)
            self.assertIn("loimi-product", {call["prefix"] for call in calls})
            self.assertFalse((root / "artifacts/product-vm").exists())

    def test_invalid_or_foreign_product_receipt_is_rejected_before_down(self):
        mutations = {
            "wrong task": ('"task": "loimi-product-scene"', '"task": "loimi-verification"'),
            "wrong name": ('"name": "loimi-product-gateway"', '"name": "foreign-gateway"'),
            "wrong role": ('"role": "gateway"', '"role": "unknown"'),
            "mixed uri": ('"uri": "qemu:///session"', '"uri": "qemu:///system"'),
        }
        for label, (old, new) in mutations.items():
            with self.subTest(label=label), tempfile.TemporaryDirectory() as temporary:
                root = self.make_product_root(temporary)
                receipt = root / "artifacts/product-vm/run-state/loimi-product-gateway.json"
                receipt.write_text(receipt.read_text(encoding="utf-8").replace(old, new, 1), encoding="utf-8")
                result = self.run_probe_clean(root)
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertEqual(self.product_calls(root), [])
                self.assertTrue(receipt.exists())
                self.assertTrue((root / "artifacts/vm/product-gateway-run.img").exists())

    def test_unknown_product_receipt_is_rejected_before_down(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_product_root(temporary)
            state = root / "artifacts/product-vm/run-state"
            (state / "unknown.json").write_text('{"name":"mystery"}\n', encoding="utf-8")
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertEqual(self.product_calls(root), [])
            self.assertTrue((root / "artifacts/product-vm").exists())

    def test_product_build_symlink_escape_is_rejected_before_down(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as external:
            root = self.make_product_root(temporary)
            outside = Path(external)
            (outside / "keep").write_text("keep", encoding="utf-8")
            build = root / "artifacts/vm/product-initramfs-build"
            build.rename(root / "artifacts/vm/saved-build")
            build.symlink_to(outside, target_is_directory=True)
            result = self.run_probe_clean(root)
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertTrue((outside / "keep").exists())
            self.assertEqual(self.product_calls(root), [])

    def test_missing_product_orchestrator_preserves_product_artifacts(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = self.make_product_root(temporary)
            (root / "harness/product/orchestrator.py").unlink()
            result = self.run_probe_clean(root)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(self.product_calls(root), [])
            self.assertTrue((root / "artifacts/product-vm/run-state/loimi-product-gateway.json").exists())
            self.assertTrue((root / "artifacts/vm/product-gateway-run.img").exists())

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
