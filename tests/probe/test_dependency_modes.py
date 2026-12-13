"""Dependency policy at the public probe Make and toolchain entry points."""
import hashlib
import io
import os
import re
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class DependencyModeTests(unittest.TestCase):
    def test_all_probe_cargo_commands_are_locked_and_offline_only_on_request(self):
        env = dict(os.environ)
        for key in ("MAKEFLAGS", "MFLAGS", "MAKELEVEL", "PROBE_OFFLINE"):
            env.pop(key, None)
        targets = [f"{probe}-{action}"
                   for probe in ("probe", "map-probe", "timer-probe")
                   for action in ("build", "test", "clippy")]
        for mode in ([], ["PROBE_OFFLINE=1"]):
            with self.subTest(mode=mode):
                result = subprocess.run(["make", "-n", *mode, *targets], cwd=ROOT, env=env,
                                        text=True, capture_output=True, check=True)
                commands = re.findall(r"\bcargo (?:build|test|clippy) [^\n]+", result.stdout)
                self.assertGreaterEqual(len(commands), len(targets))
                for command in commands:
                    self.assertIn("--locked", command.split())
                    self.assertEqual("--offline" in command.split(), bool(mode), command)

    def test_offline_toolchain_never_downloads_and_verifies_archive(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name, command in {
                "rustc": "echo rustc 1.100.1",
                "bpf-linker": "echo bpf-linker 0.13.0",
                "curl": 'touch "$PROBE_TOOLCHAIN_DIR/curl-called"; exit 90',
            }.items():
                script = root / name
                script.write_text(f"#!/bin/sh\n{command}\n")
                script.chmod(0o755)
            env = dict(os.environ, PROBE_OFFLINE="1", PROBE_TOOLCHAIN_DIR=str(root),
                       PATH=f"{root}:{os.environ['PATH']}")

            def prepare():
                result = subprocess.run(["bash", "harness/probe/toolchain.sh"], cwd=ROOT, env=env,
                                        text=True, capture_output=True)
                self.assertFalse((root / "curl-called").exists())
                return result

            missing = prepare()
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("offline: missing rust-src checksum", missing.stderr)
            archive = root / "rust-src-1.100.1.tar.xz"
            with tarfile.open(archive, "w:xz") as tar:
                content = b"version = 4\n"
                info = tarfile.TarInfo("rust-src-1.100.1/rust-src/lib/rustlib/src/rust/library/Cargo.lock")
                info.size = len(content)
                tar.addfile(info, io.BytesIO(content))
            checksum = root / f"{archive.name}.sha256"
            checksum.write_text(f"{'0' * 64}  {archive.name}\n")
            corrupt = prepare()
            self.assertNotEqual(corrupt.returncode, 0)
            self.assertIn("sha256 mismatch", corrupt.stderr)
            checksum.write_text(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n")
            verified = prepare()
            self.assertEqual(verified.returncode, 0, verified.stderr)
            self.assertEqual((Path(verified.stdout.strip()) / "Cargo.lock").read_bytes(), content)
