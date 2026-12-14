"""Public CLI tests for build scope, panic policy, and snapshot exclusions."""

import importlib.util
import json
import threading
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "tools" / "check_build.py"


class BuildToolTests(unittest.TestCase):
    def make_root(self, root, cargo=False):
        (root / "scripts").mkdir()
        (root / "tests").mkdir()
        (root / "tools").mkdir()
        (root / "Makefile").write_text("all:\n\t@true\n", encoding="utf-8")
        (root / "scripts" / "verify-all.sh").write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        (root / "host-cmdline").write_text("console=ttyS0\n", encoding="utf-8")
        for name in ("verify.py", "check_policy.py", "libvirt_vm.py"):
            (root / "tools" / name).write_text("pass\n", encoding="utf-8")
        if cargo:
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")

    def run_build(self, root, env=None, cmdline_file=None):
        command = [sys.executable, str(BUILD), "--root", str(root),
                   "--cmdline-file", str(cmdline_file or root / "host-cmdline")]
        return subprocess.run(command, cwd=ROOT, env=env, text=True,
                              capture_output=True, check=False)

    def test_direct_boot_guest_checks_foundation_without_claiming_cargo_build(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_root(root, cargo=True)
            cmdline = root / "cmdline"
            cmdline.write_text("console=ttyS0 quiet rdinit=/init\n", encoding="utf-8")
            marker = root / "cargo-ran"
            bindir = root / "bin"
            bindir.mkdir()
            cargo = bindir / "cargo"
            cargo.write_text(f"#!/bin/sh\ntouch {marker}\nexit 0\n", encoding="utf-8")
            cargo.chmod(0o755)
            result = self.run_build(root, dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}"), cmdline)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["scope"], "engineering_foundation_guest")
            self.assertFalse(report["product_compiled"])
            cargo_check = next(check for check in report["checks"] if check["name"] == "cargo_workspace")
            self.assertEqual(cargo_check["status"], "not_run")
            self.assertIn("guest", cargo_check["reason"])
            self.assertFalse(marker.exists())

    def test_host_cmdline_still_checks_cargo_workspace(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_root(root, cargo=True)
            cmdline = root / "cmdline"
            cmdline.write_text("console=ttyS0 rdinit=/sbin/init\n", encoding="utf-8")
            bindir = root / "bin"
            bindir.mkdir()
            cargo = bindir / "cargo"
            cargo.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            cargo.chmod(0o755)
            result = self.run_build(root, dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}"), cmdline)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["scope"], "engineering_foundation")
            self.assertTrue(report["product_compiled"])
            self.assertTrue(any(check["name"] == "cargo_workspace" and check["status"] == "passed"
                                for check in report["checks"]))

    def test_workspace_check_explicitly_uses_abort_panic_for_no_std(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_root(root, cargo=True)
            bindir = root / "bin"
            bindir.mkdir()
            cargo = bindir / "cargo"
            cargo.write_text("""#!/bin/sh
printf '%s\\n' "$@" > "$CARGO_ARGV"
case "$*" in
  *'profile.dev.panic="abort"'*) exit 0 ;;
  *) echo 'unwinding panics are not supported without std' >&2; exit 101 ;;
esac
""", encoding="utf-8")
            cargo.chmod(0o755)
            argv = root / "cargo-argv"
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}", CARGO_ARGV=str(argv))
            result = self.run_build(root, env=env)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            arguments = argv.read_text(encoding="utf-8").splitlines()
            self.assertEqual(arguments[:5], ["check", "--workspace", "--exclude", "loimi-webui", "--config"])
            self.assertIn('profile.dev.panic="abort"', arguments)
            self.assertIn('--config', arguments)
            self.assertTrue(json.loads(result.stdout)["product_compiled"])

    def test_host_workspace_excludes_webui_and_reports_wasm_gate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_root(root, cargo=True)
            bindir = root / "bin"
            bindir.mkdir()
            cargo = bindir / "cargo"
            cargo.write_text("""#!/bin/sh
printf '%s\\n' "$@" > "$CARGO_ARGV"
exit 0
""", encoding="utf-8")
            cargo.chmod(0o755)
            argv = root / "cargo-argv"
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}", CARGO_ARGV=str(argv))
            result = self.run_build(root, env=env)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            arguments = argv.read_text(encoding="utf-8").splitlines()
            self.assertEqual(arguments[arguments.index("--exclude") + 1], "loimi-webui")
            report = json.loads(result.stdout)
            self.assertIn("--exclude loimi-webui", report["scope_note"])
            self.assertIn("webui-build wasm32 target", report["scope_note"])

            webui_makefile = (ROOT / "mk/product/webui.mk").read_text(encoding="utf-8")
            self.assertIn("build --locked -p loimi-webui --target $(WEBUI_TARGET)", webui_makefile)
            self.assertIn("WEBUI_TARGET := wasm32-unknown-unknown", webui_makefile)

    def test_source_package_without_git_passes_and_marks_unavailable(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_root(root)
            result = self.run_build(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["status"], "passed")
            self.assertEqual(report["source_control"]["status"], "unavailable")

    def test_failed_foundation_outranks_unavailable_cargo(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
            env = dict(os.environ, PATH=str(root / "no-cargo"))
            result = self.run_build(root, env=env)
            self.assertNotEqual(result.returncode, 0)
            report = json.loads(result.stdout)
            self.assertEqual(report["status"], "failed")
            self.assertTrue(any(check["status"] == "unavailable" for check in report["checks"]))


class InitramfsSnapshotTests(unittest.TestCase):
    def test_generic_guest_includes_rsync(self):
        builder_path = ROOT / "harness" / "vm" / "build_initramfs.py"
        spec = importlib.util.spec_from_file_location("build_initramfs_under_test", builder_path)
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        self.assertIn("/usr/bin/rsync", builder.BINARIES)

    def test_snapshot_excludes_target_before_concurrent_cargo_writes(self):
        builder_path = ROOT / "harness" / "vm" / "build_initramfs.py"
        spec = importlib.util.spec_from_file_location("build_initramfs_under_test", builder_path)
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "repo"
            (root / "target" / "debug").mkdir(parents=True)
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
            # rsync must exclude target at the copy boundary, not delete it afterward.
            stop = threading.Event()
            started = threading.Event()

            def write_target():
                index = 0
                started.set()
                while not stop.is_set():
                    (root / "target" / "debug" / f"changing-{index % 200}").write_text("x", encoding="utf-8")
                    index += 1

            writer = threading.Thread(target=write_target)
            writer.start()
            self.assertTrue(started.wait(timeout=5))
            destination = Path(temporary) / "snapshot"
            try:
                with mock.patch.object(builder.subprocess, "run", wraps=builder.subprocess.run) as run:
                    builder.rsync(root, destination, builder.REPO_EXCLUDES)
                    arguments = run.call_args.args[0]
            finally:
                stop.set()
                writer.join(timeout=5)
            self.assertFalse(writer.is_alive())
            self.assertIn("--exclude", arguments)
            self.assertEqual(arguments[arguments.index("target") - 1], "--exclude")
            self.assertTrue((destination / "Cargo.toml").is_file())
            self.assertFalse((destination / "target").exists())


if __name__ == "__main__":
    unittest.main()
