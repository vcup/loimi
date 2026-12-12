"""Public CLI/Make seams for the first Rust/Aya TC probe."""

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target" / "probes" / "debug" / "loimi-bpf-probe"
OBJECT = ROOT / "target" / "probes" / "bpfel-unknown-none" / "release" / "loimi-probe-ebpf"


class ProbeCliTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if os.environ.get("PROBE_REQUIRE_BUILD") != "1" and (
                shutil.which("cargo") is None or shutil.which("bpf-linker") is None):
            raise unittest.SkipTest("probe toolchain unavailable; make probe-test requires it explicitly")
        build = subprocess.run(["make", "probe-build"], cwd=ROOT, text=True,
                               capture_output=True, check=False)
        if build.returncode != 0:
            raise AssertionError(build.stdout + build.stderr)

    def cli(self, *arguments, cwd=None, env=None):
        return subprocess.run([str(BINARY), *arguments], cwd=cwd or ROOT,
                              env=env, text=True, capture_output=True, check=False)

    def test_plan_is_json_and_has_no_filesystem_side_effects(self):
        with tempfile.TemporaryDirectory() as temporary:
            result = self.cli("plan", "--interface", "loimi0", cwd=temporary)
            self.assertEqual(result.returncode, 0, result.stderr)
            plan = json.loads(result.stdout)
            self.assertEqual(plan["schema_version"], 2)
            self.assertEqual(plan["command"], "plan")
            self.assertEqual(plan["interface"], "loimi0")
            self.assertEqual(plan["attach"]["direction"], "ingress")
            self.assertEqual(plan["attach"]["backend"], "tcx")
            self.assertEqual(plan["program"], "probe_ingress")
            self.assertEqual(plan["maps"], ["PKT_COUNT"])
            self.assertEqual(plan["toolchain"]["aya"], "0.16.0")
            self.assertEqual(plan["toolchain"]["aya_ebpf"], "0.3.0")
            self.assertEqual(plan["toolchain"]["bpf_linker"], "0.13.0")
            self.assertEqual(plan["toolchain"]["target"], "bpfel-unknown-none")
            self.assertEqual(plan["defaults"]["min_packets"], 10)
            self.assertEqual(list(Path(temporary).iterdir()), [])

    def test_plan_rejects_empty_interface_with_structured_error(self):
        result = self.cli("plan", "--interface", "")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["stage"], "arguments")

    def test_inspect_reports_elf_btf_maps_sections_license_and_sha256(self):
        result = self.cli("inspect", "--object", str(OBJECT))
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["schema_version"], 2)
        self.assertEqual(report["object"]["sha256"], hashlib.sha256(OBJECT.read_bytes()).hexdigest())
        self.assertEqual(report["elf"]["class"], "ELF64")
        self.assertEqual(report["elf"]["machine"], "BPF")
        self.assertEqual(report["btf"]["present"], True)
        self.assertEqual(report["maps"], [{"name": "PKT_COUNT", "type": "percpu_array", "max_entries": 1}])
        self.assertTrue({"classifier", ".maps", ".BTF", ".BTF.ext", "license"}.issubset(report["sections"]))
        self.assertEqual(report["license"], "Dual BSD/GPL")

    def test_inspect_missing_object_fails_closed_as_json(self):
        result = self.cli("inspect", "--object", "/definitely/missing/probe.o")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["stage"], "inspect")

    def test_inspect_rejects_sha256_mismatch(self):
        result = self.cli("inspect", "--object", str(OBJECT), "--expect-sha256", "0" * 64)
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["stage"], "inspect")
        self.assertIn("sha256", report["error"])

    def test_run_invalid_interface_fails_closed_without_kernel_side_effects(self):
        result = self.cli("run", "--interface", "definitely/no/such/interface",
                          "--object", str(OBJECT), "--duration-ms", "10", "--min-packets", "1")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["attached"], False)
        self.assertEqual(report["detached"], True)
        self.assertEqual(report["stage"], "arguments")
        self.assertIsNone(report["program_info"])
        self.assertIsNone(report["post_detach_delta"])
        self.assertFalse(report["post_detach_checked"])
        self.assertFalse(report["post_detach_traffic"])
        self.assertIsNone(report["post_detach_target"])
        self.assertIsNone(report["post_detach_exit_code"])
        self.assertIsNone(report["post_detach_netns"])

    def test_run_zero_duration_fails_before_load(self):
        result = self.cli("run", "--interface", "loimi0", "--object", str(OBJECT),
                          "--duration-ms", "0", "--min-packets", "1")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["stage"], "arguments")
        self.assertFalse(report["loaded"])
        self.assertIsNone(report["program_info"])

    def test_run_missing_object_has_uniform_failure_schema(self):
        result = self.cli("run", "--interface", "loimi0")
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["schema_version"], 2)
        self.assertEqual(report["stage"], "arguments")
        self.assertEqual(report["loaded"], False)
        self.assertEqual(report["attached"], False)
        self.assertEqual(report["detached"], True)
        self.assertIsNone(report["program_info"])


class ProbeMakeTests(unittest.TestCase):
    def make(self, *arguments):
        env = dict(os.environ)
        for key in ("MAKEFLAGS", "MFLAGS", "MAKELEVEL", "VERIFY_RUN_ID"):
            env.pop(key, None)
        return subprocess.run(["make", *arguments], cwd=ROOT, env=env, text=True,
                              capture_output=True, check=False)

    def test_public_probe_targets_are_discoverable_and_dry_runnable(self):
        help_result = self.make("help")
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        for target in ("probe-build", "probe-inspect", "probe-vm", "probe-test", "probe-clippy", "probe-verify", "verify-all"):
            self.assertIn(target, help_result.stdout)
            with self.subTest(target=target):
                result = self.make("-n", target)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertTrue(result.stdout.strip())

    def test_probe_build_uses_locked_cargo_and_bpf_flags(self):
        result = self.make("-n", "probe-build")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--locked", result.stdout)
        self.assertIn("bpfel-unknown-none", result.stdout)
        self.assertIn("--btf", result.stdout)

    def test_probe_clippy_checks_host_and_bpf_targets_separately(self):
        result = self.make("-n", "probe-clippy")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("cargo clippy --manifest-path probes/Cargo.toml --target-dir target/probes --offline --workspace --exclude loimi-probe-ebpf --exclude loimi-map-probe-ebpf --exclude loimi-timer-probe-ebpf --all-targets --locked -- -D warnings", result.stdout)
        self.assertIn("cargo clippy --manifest-path probes/Cargo.toml --target-dir target/probes --offline -p loimi-probe-ebpf -Z build-std=core", result.stdout)
        self.assertIn("--target bpfel-unknown-none", result.stdout)
        self.assertIn("-- -D warnings", result.stdout)

    def test_verify_all_help_describes_all_eight_layers(self):
        result = self.make("help")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(
            "make verify-all        Run generic, version, TCX, product, WebUI, 3-VM, map, and timer verification",
            result.stdout,
        )

    def test_verify_all_orders_all_eight_layers(self):
        result = self.make("-n", "verify-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        layers = (
            "verify.py run",                    # generic
            "tools/version.py --root . check",  # version
            "cargo clippy --manifest-path probes/Cargo.toml",  # TCX
            "cargo test --locked -p loimi-core -- ",
            "cargo test --locked -p loimi -- ",
            "cargo test --locked -p loimi-core --features nat-netfilter -- ",
            "cargo test --locked -p loimi --features nat-netfilter -- ",
            "python3 -m unittest discover -s tests/webui -v",  # WebUI
            "python3 -m unittest discover -s tests/product_vm -p 'test_*.py' -v",  # 3-VM product
            "harness/map-probe/vm.sh",          # map
            "harness/timer-probe/vm.sh",        # timer
        )
        positions = []
        for layer in layers:
            with self.subTest(layer=layer):
                self.assertIn(layer, result.stdout)
                positions.append(result.stdout.index(layer))
        self.assertEqual(positions, sorted(positions))
        self.assertLess(
            result.stdout.index("harness/probe/vm.sh"),
            result.stdout.index("harness/map-probe/vm.sh"),
        )

    def test_probe_vm_default_initramfs_is_bound_to_run_id(self):
        result = self.make("-n", "probe-vm", "VERIFY_RUN_ID=unique-probe-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("probe-initramfs-unique-probe-run.img", result.stdout)
        self.assertIn("probe-initramfs-unique-probe-run.img.manifest.json", result.stdout)

    def test_probe_vm_manifest_check_is_split_from_probe_test(self):
        probe = self.make("-n", "probe-test")
        self.assertNotIn("probe_vm_test.py", probe.stdout)
        self.assertNotIn("PROBE_VM_CHECKS", probe.stdout)
        vm = self.make("-n", "probe-vm")
        self.assertIn("tests/probe_vm_test.py", vm.stdout)

    def test_toolchain_rejects_wrong_bpf_linker_version(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            bindir = root / "bin"
            bindir.mkdir()
            (bindir / "rustc").write_text("#!/bin/sh\necho 'rustc 1.100.1 (test)'\n")
            (bindir / "bpf-linker").write_text("#!/bin/sh\necho 'bpf-linker 0.12.0'\n")
            (bindir / "rustc").chmod(0o755)
            (bindir / "bpf-linker").chmod(0o755)
            cache = root / "cache"
            (cache / "sysroot/lib/rustlib/src/rust/library").mkdir(parents=True)
            (cache / "sysroot/lib/rustlib/src/rust/library/Cargo.lock").write_text("")
            (cache / ".rustc-version").write_text("1.100.1\n")
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}", PROBE_TOOLCHAIN_DIR=str(cache))
            result = subprocess.run(["bash", "harness/probe/toolchain.sh"], cwd=ROOT, env=env,
                                    text=True, capture_output=True, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("0.13.0", result.stderr)

    def test_toolchain_rejects_rustc_cache_mismatch(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            bindir = root / "bin"
            bindir.mkdir()
            (bindir / "rustc").write_text("#!/bin/sh\necho 'rustc 1.100.2 (test)'\n")
            (bindir / "bpf-linker").write_text("#!/bin/sh\necho 'bpf-linker 0.13.0'\n")
            (bindir / "rustc").chmod(0o755)
            (bindir / "bpf-linker").chmod(0o755)
            cache = root / "cache"
            (cache / "sysroot/lib/rustlib/src/rust/library").mkdir(parents=True)
            (cache / "sysroot/lib/rustlib/src/rust/library/Cargo.lock").write_text("")
            (cache / ".rustc-version").write_text("1.100.1\n")
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}", PROBE_TOOLCHAIN_DIR=str(cache))
            result = subprocess.run(["bash", "harness/probe/toolchain.sh"], cwd=ROOT, env=env,
                                    text=True, capture_output=True, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("rustc", result.stderr)

    def test_test_profile_panic_declaration_is_removed(self):
        self.assertNotIn("[profile.test]", (ROOT / "Cargo.toml").read_text(encoding="utf-8"))

    def test_probe_test_does_not_build_initramfs_and_static_does_not_discover_it(self):
        probe = self.make("-n", "probe-test")
        self.assertEqual(probe.returncode, 0, probe.stderr)
        self.assertNotIn("build_initramfs.py", probe.stdout)
        self.assertNotIn("probe-initramfs", probe.stdout)
        static = self.make("-n", "verify-static")
        self.assertEqual(static.returncode, 0, static.stderr)
        self.assertNotIn("probe_cli_test", static.stdout)

    def test_probe_inspect_invokes_public_cli_and_fails_on_error(self):
        result = self.make("-n", "probe-inspect")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("loimi-bpf-probe inspect", result.stdout)
        self.assertIn("--object", result.stdout)


if __name__ == "__main__":
    unittest.main()
