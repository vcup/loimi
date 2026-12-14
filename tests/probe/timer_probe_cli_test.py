"""Public CLI and Make seams for the Rust/Aya bpf_timer lifecycle probe."""

import json
import os
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / "target/probes/debug/loimi-timer-probe"
OBJECT = ROOT / "target/probes/bpfel-unknown-none/release/loimi-timer-probe-ebpf"


class TimerProbeCliTests(unittest.TestCase):
    def cli(self, *arguments):
        return subprocess.run([str(BINARY), *arguments], cwd=ROOT, text=True,
                              capture_output=True, check=False)

    def test_plan_describes_timer_control_and_lifecycle(self):
        result = self.cli("plan", "--interface", "loimi0")
        self.assertEqual(result.returncode, 0, result.stderr)
        plan = json.loads(result.stdout)
        self.assertEqual(plan["schema_version"], 1)
        self.assertEqual(plan["command"], "plan")
        self.assertEqual(plan["interface"], "loimi0")
        self.assertEqual(plan["program"], "timer_gate")
        self.assertEqual(plan["maps"], ["TIMER_VALUE", "CONTROL"])
        self.assertEqual(plan["timer_value"], {
            "key_size": 4, "value_size": 24, "max_entries": 1,
            "timer_offset": 0, "timer_size": 16, "ticks_offset": 16,
            "ticks_type": "u64", "ticks_size": 8,
        })
        self.assertEqual(plan["control"], {"stop": 0, "arm": 1, "armed": 2, "stopped": 3})
        self.assertEqual(plan["attach"], {"direction": "ingress", "backend": "tcx"})
        self.assertEqual(plan["toolchain"]["aya"], "=0.16.0")
        self.assertEqual(plan["defaults"], {"interval_ms": 10, "wait_ms": 500, "freeze_ms": 800})
        self.assertEqual(plan["lifecycle"], [
            "load", "attach", "uninitialised", "start", "growth", "program_info",
            "stop", "freeze", "rearm_start", "rearm_growth", "rearm_stop", "rearm_freeze",
            "failure_cleanup_on_error", "detach", "post_detach_check",
        ])

    def test_plan_rejects_invalid_interface(self):
        result = self.cli("plan", "--interface", "bad/name")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(result.stdout)["stage"], "arguments")

    def test_plan_rejects_run_only_flags(self):
        for flag, value in (("--interval-ms", "10"), ("--wait-ms", "100"),
                            ("--freeze-ms", "100"), ("--fail-after-arm", "1"),
                            ("--object", "probe.o"),
                            ("--traffic-target", "192.0.2.1"),
                            ("--expect-sha256", "0" * 64)):
            with self.subTest(flag=flag):
                result = self.cli("plan", "--interface", "loimi0", flag, value)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(json.loads(result.stdout)["stage"], "arguments")


class TimerProbeInspectTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        build = subprocess.run(["make", "timer-probe-build"], cwd=ROOT, text=True,
                               capture_output=True, check=False)
        if build.returncode != 0:
            raise AssertionError(build.stdout + build.stderr)

    def cli(self, *arguments):
        return subprocess.run([str(BINARY), *arguments], cwd=ROOT, text=True,
                              capture_output=True, check=False)

    def test_inspect_proves_timer_value_callback_and_hash(self):
        result = self.cli("inspect", "--object", str(OBJECT))
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["object"]["sha256"],
                         __import__("hashlib").sha256(OBJECT.read_bytes()).hexdigest())
        self.assertEqual(report["elf"], {"class": "ELF64", "machine": "BPF"})
        self.assertEqual(report["btf"]["present"], True)
        self.assertEqual(report["btf"]["extensions_present"], True)
        self.assertGreater(report["btf"]["timer_value_type_id"], 0)
        maps = {item["name"]: item for item in report["maps"]}
        self.assertEqual(maps["TIMER_VALUE"], {
            "name": "TIMER_VALUE", "type": "array", "key_size": 4,
            "value_size": 24, "max_entries": 1, "timer_offset": 0,
            "timer_size": 16, "ticks_offset": 16, "ticks_type": "u64", "ticks_size": 8,
        })
        self.assertEqual(maps["CONTROL"], {
            "name": "CONTROL", "type": "array", "key_size": 4,
            "value_size": 4, "max_entries": 1,
        })
        self.assertTrue({"classifier", ".maps", ".BTF", ".BTF.ext", "license"}.issubset(report["sections"]))
        self.assertEqual(report["license"], "Dual BSD/GPL")
        self.assertEqual(report["programs"], ["timer_gate"])
        self.assertEqual(report["callback"], {
            "name": "timer_callback", "binding": "local", "kind": "func",
            "arguments": 3, "return_type": "i32", "parameter_types": ["c_void_ptr", "u32_ptr", "timer_value_ptr"],
            "returns_zero": True, "self_rearms": True,
        })

    def test_inspect_rejects_run_only_flags(self):
        for flag, value in (("--interface", "loimi0"), ("--interval-ms", "10"),
                            ("--wait-ms", "100"), ("--freeze-ms", "800"),
                            ("--traffic-target", "192.0.2.1"),
                            ("--traffic-netns", "peer")):
            with self.subTest(flag=flag):
                result = self.cli("inspect", "--object", str(OBJECT), flag, value)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(json.loads(result.stdout)["stage"], "inspect")

    def test_run_argument_and_inspect_failures_keep_lifecycle_schema(self):
        for arguments, stage in [
            (("run", "--interface", "bad/name", "--object", str(OBJECT)), "arguments"),
            (("run", "--interface", "loimi0", "--object", str(OBJECT),
              "--interval-ms", "0"), "arguments"),
            (("run", "--interface", "loimi0", "--object", "/definitely/missing/timer.o"), "inspect"),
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
                for key in ("uninitialised_checked", "growth_checked", "freeze_checked",
                            "post_detach_checked", "maps", "program_info", "link_id"):
                    self.assertIn(key, report)

    def test_inspect_rejects_hash_mismatch_and_missing_object(self):
        mismatch = self.cli("inspect", "--object", str(OBJECT), "--expect-sha256", "0" * 64)
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertEqual(json.loads(mismatch.stdout)["stage"], "inspect")
        missing = self.cli("inspect", "--object", "/definitely/missing/timer.o")
        self.assertNotEqual(missing.returncode, 0)
        self.assertEqual(json.loads(missing.stdout)["status"], "failed")


class TimerProbeMakeTests(unittest.TestCase):
    def make(self, *arguments):
        env = dict(os.environ)
        for key in ("MAKEFLAGS", "MFLAGS", "MAKELEVEL", "VERIFY_RUN_ID"):
            env.pop(key, None)
        return subprocess.run(["make", *arguments], cwd=ROOT, env=env, text=True,
                              capture_output=True, check=False)

    def test_public_timer_probe_targets_are_discoverable_and_dry_runnable(self):
        help_result = self.make("help-all")
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        for target in ("timer-probe-build", "timer-probe-inspect", "timer-probe-test",
                       "timer-probe-clippy", "timer-probe-vm", "timer-probe-verify"):
            with self.subTest(target=target):
                self.assertIn(target, help_result.stdout)
                result = self.make("-n", target)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertTrue(result.stdout.strip())

    def test_build_and_clippy_keep_locked_host_and_bpf_targets_separate(self):
        build = self.make("-n", "timer-probe-build")
        self.assertEqual(build.returncode, 0, build.stderr)
        self.assertIn("--locked", build.stdout)
        self.assertIn("bpfel-unknown-none", build.stdout)
        self.assertIn("--btf", build.stdout)
        clippy = self.make("-n", "timer-probe-clippy")
        self.assertEqual(clippy.returncode, 0, clippy.stderr)
        self.assertIn("--workspace --exclude loimi-timer-probe-ebpf", clippy.stdout)
        self.assertIn("-p loimi-timer-probe-ebpf", clippy.stdout)

    def test_vm_reuses_generic_lifecycle_and_run_id(self):
        result = self.make("-n", "timer-probe-vm", "VERIFY_RUN_ID=timer-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("timer-initramfs-timer-run.img", result.stdout)
        self.assertIn("harness/timer-probe/vm.sh", result.stdout)
        script = (ROOT / "harness/timer-probe/vm.sh").read_text(encoding="utf-8")
        self.assertIn("tools/libvirt_vm.py", script)
        self.assertIn("lifecycle", script)
        self.assertIn("timer-run-lifecycle.json", result.stdout)
        self.assertIn("tests/probe/timer_probe_vm_test.py", result.stdout)

    def test_verify_all_appends_timer_probe_verification(self):
        result = self.make("-n", "verify-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("verify.py run", result.stdout)
        self.assertIn("-p loimi-timer-probe-ebpf", result.stdout)
        self.assertIn("harness/timer-probe/vm.sh", result.stdout)
        self.assertLess(result.stdout.index("verify.py run"), result.stdout.index("-p loimi-timer-probe-ebpf"))
        self.assertLess(result.stdout.index("-p loimi-timer-probe-ebpf"), result.stdout.index("harness/timer-probe/vm.sh"))

    def test_verify_orders_lint_test_inspect_vm(self):
        result = self.make("-n", "timer-probe-verify")
        self.assertEqual(result.returncode, 0, result.stderr)
        positions = [result.stdout.index(token) for token in
                     ("cargo clippy --manifest-path probes/Cargo.toml", "test --manifest-path probes/Cargo.toml", "inspect --object", "harness/timer-probe/vm.sh")]
        self.assertEqual(positions, sorted(positions))


if __name__ == "__main__":
    unittest.main()
