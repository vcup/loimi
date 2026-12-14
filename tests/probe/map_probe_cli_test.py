"""Public CLI/Make seams for the Rust/Aya map-in-map generation probe."""

import hashlib
import json
import os
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / "target/probes/debug/loimi-map-probe"
OBJECT = ROOT / "target/probes/bpfel-unknown-none/release/loimi-map-probe-ebpf"


class MapProbePlanTests(unittest.TestCase):
    def cli(self, *arguments):
        return subprocess.run([str(BINARY), *arguments], cwd=ROOT, text=True,
                              capture_output=True, check=False)

    def test_plan_describes_two_generations_and_tcx_lifecycle(self):
        result = self.cli("plan", "--interface", "loimi0")
        self.assertEqual(result.returncode, 0, result.stderr)
        plan = json.loads(result.stdout)
        self.assertEqual(plan["schema_version"], 1)
        self.assertEqual(plan["command"], "plan")
        self.assertEqual(plan["interface"], "loimi0")
        self.assertEqual(plan["program"], "map_probe_ingress")
        self.assertEqual(plan["maps"], ["SLOT_COUNTER", "ACTIVE_SLOT"])
        self.assertEqual(plan["map_in_map"], {
            "outer": "SLOT_COUNTER", "slots": 2,
            "inner_type": "percpu_array_u64_1", "active": "ACTIVE_SLOT",
        })
        self.assertEqual(plan["attach"], {"direction": "ingress", "backend": "tcx"})
        self.assertEqual(plan["lifecycle"], [
            "load", "create_inner_maps", "install_slots", "attach", "slot0_observe",
            "switch_slot1", "slot1_observe", "detach", "post_detach_check",
        ])
        self.assertEqual(plan["toolchain"]["aya"], "=0.16.0")

    def test_plan_rejects_invalid_interface(self):
        result = self.cli("plan", "--interface", "bad/name")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(result.stdout)["stage"], "arguments")

    def test_plan_rejects_run_only_flags(self):
        for flag, value in (("--duration-ms", "10"), ("--min-packets", "1"),
                            ("--traffic-target", "192.0.2.1"),
                            ("--traffic-netns", "peer"), ("--object", "probe.o"),
                            ("--expect-sha256", "0" * 64)):
            with self.subTest(flag=flag):
                result = self.cli("plan", "--interface", "loimi0", flag, value)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(json.loads(result.stdout)["stage"], "arguments")


class MapProbeInspectTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        build = subprocess.run(["make", "map-probe-build"], cwd=ROOT, text=True,
                               capture_output=True, check=False)
        if build.returncode != 0:
            raise AssertionError(build.stdout + build.stderr)

    def cli(self, *arguments):
        return subprocess.run([str(BINARY), *arguments], cwd=ROOT, text=True,
                              capture_output=True, check=False)

    def test_inspect_proves_btf_inner_template_and_distinct_public_maps(self):
        result = self.cli("inspect", "--object", str(OBJECT))
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["object"]["sha256"], hashlib.sha256(OBJECT.read_bytes()).hexdigest())
        self.assertEqual(report["elf"], {"class": "ELF64", "machine": "BPF"})
        self.assertEqual(report["btf"], {"present": True, "extensions_present": True})
        maps = {item["name"]: item for item in report["maps"]}
        self.assertEqual(set(maps), {"SLOT_COUNTER", "ACTIVE_SLOT"})
        self.assertEqual(maps["SLOT_COUNTER"]["type"], "array_of_maps")
        self.assertEqual(maps["SLOT_COUNTER"]["max_entries"], 2)
        self.assertEqual(maps["SLOT_COUNTER"]["key_size"], 4)
        self.assertEqual(maps["SLOT_COUNTER"]["value_size"], 4)
        self.assertEqual(maps["SLOT_COUNTER"]["inner_template"], {
            "type": "percpu_array", "key_size": 4, "value_size": 8, "max_entries": 1,
        })
        self.assertEqual(maps["ACTIVE_SLOT"]["type"], "array")
        self.assertEqual(maps["ACTIVE_SLOT"]["value_size"], 4)
        self.assertTrue({"classifier", ".maps", ".BTF", ".BTF.ext", "license"}.issubset(report["sections"]))
        self.assertEqual(report["license"], "Dual BSD/GPL")
        self.assertEqual(report["programs"], ["map_probe_ingress"])

    def test_run_invalid_arguments_fail_before_any_kernel_side_effect(self):
        for arguments, stage in [
            (("run", "--interface", "bad/name", "--object", str(OBJECT)), "arguments"),
            (("run", "--interface", "loimi0", "--object", str(OBJECT),
              "--duration-ms", "0"), "arguments"),
            (("run", "--interface", "loimi0", "--object", str(OBJECT),
              "--traffic-netns", "peer"), "arguments"),
            (("run", "--interface", "loimi0", "--object", "/definitely/missing/map.o"), "inspect"),
            (("run", "--interface", "loimi0", "--object", str(OBJECT),
              "--expect-sha256", "0" * 64), "inspect"),
        ]:
            with self.subTest(arguments=arguments):
                result = self.cli(*arguments)
                self.assertNotEqual(result.returncode, 0)
                report = json.loads(result.stdout)
                self.assertEqual(report["status"], "failed")
                self.assertEqual(report["stage"], stage)
                self.assertFalse(report["loaded"])
                self.assertFalse(report["attached"])
                self.assertTrue(report["detached"])
                self.assertFalse(report["slot0_checked"])
                self.assertFalse(report["slot1_checked"])
                self.assertFalse(report["post_detach_checked"])
                for key in ("interface", "object", "object_sha256", "object_bytes",
                            "maps", "program_info", "link_id", "counting_notes"):
                    self.assertIn(key, report)

    def test_inspect_rejects_hash_mismatch_and_missing_object(self):
        mismatch = self.cli("inspect", "--object", str(OBJECT), "--expect-sha256", "0" * 64)
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertEqual(json.loads(mismatch.stdout)["stage"], "inspect")
        missing = self.cli("inspect", "--object", "/definitely/missing/map-probe.o")
        self.assertNotEqual(missing.returncode, 0)
        self.assertEqual(json.loads(missing.stdout)["status"], "failed")


class MapProbeMakeTests(unittest.TestCase):
    def make(self, *arguments):
        env = dict(os.environ)
        for key in ("MAKEFLAGS", "MFLAGS", "MAKELEVEL", "VERIFY_RUN_ID"):
            env.pop(key, None)
        return subprocess.run(["make", *arguments], cwd=ROOT, env=env, text=True,
                              capture_output=True, check=False)

    def test_public_map_probe_targets_are_discoverable_and_dry_runnable(self):
        help_result = self.make("help-all")
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        for target in ("map-probe-build", "map-probe-inspect", "map-probe-test",
                       "map-probe-clippy", "map-probe-vm", "map-probe-verify"):
            with self.subTest(target=target):
                self.assertIn(target, help_result.stdout)
                result = self.make("-n", target)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertTrue(result.stdout.strip())

    def test_build_and_clippy_keep_locked_host_and_bpf_targets_separate(self):
        build = self.make("-n", "map-probe-build")
        self.assertEqual(build.returncode, 0, build.stderr)
        self.assertIn("--locked", build.stdout)
        self.assertIn("bpfel-unknown-none", build.stdout)
        self.assertIn("--btf", build.stdout)
        clippy = self.make("-n", "map-probe-clippy")
        self.assertEqual(clippy.returncode, 0, clippy.stderr)
        self.assertIn("--workspace --exclude loimi-map-probe-ebpf --exclude loimi-probe-ebpf --exclude loimi-timer-probe-ebpf", clippy.stdout)
        self.assertIn("-p loimi-map-probe-ebpf", clippy.stdout)
        self.assertIn("-- -D warnings", clippy.stdout)

    def test_vm_reuses_generic_lifecycle_and_run_id(self):
        result = self.make("-n", "map-probe-vm", "VERIFY_RUN_ID=map-generation-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("map-initramfs-map-generation-run.img", result.stdout)
        self.assertIn("harness/map-probe/vm.sh", result.stdout)
        vm_script = (ROOT / "harness/map-probe/vm.sh").read_text(encoding="utf-8")
        self.assertIn("tools/libvirt_vm.py", vm_script)
        self.assertIn("lifecycle", vm_script)
        self.assertIn("map-generation-run-lifecycle.json", result.stdout)
        self.assertIn("tests/probe/map_probe_vm_test.py", result.stdout)

    def test_verify_all_appends_map_probe_verification(self):
        result = self.make("-n", "verify-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("-p loimi-map-probe-ebpf", result.stdout)
        self.assertIn("harness/map-probe/vm.sh", result.stdout)
        self.assertIn("-p loimi-timer-probe-ebpf", result.stdout)
        self.assertIn("harness/timer-probe/vm.sh", result.stdout)
        self.assertLess(result.stdout.index("cargo clippy --manifest-path probes/Cargo.toml"), result.stdout.index("-p loimi-map-probe-ebpf"))
        self.assertLess(result.stdout.index("harness/map-probe/vm.sh"), result.stdout.index("harness/timer-probe/vm.sh"))

    def test_verify_orders_lint_test_inspect_vm(self):
        result = self.make("-n", "map-probe-verify")
        self.assertEqual(result.returncode, 0, result.stderr)
        positions = [result.stdout.index(token) for token in
                     ("cargo clippy --manifest-path probes/Cargo.toml", "test --manifest-path probes/Cargo.toml", "inspect --object", "harness/map-probe/vm.sh")]
        self.assertEqual(positions, sorted(positions))


if __name__ == "__main__":
    unittest.main()
