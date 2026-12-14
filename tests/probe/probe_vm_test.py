"""VM-only public manifest seam; never discovered by generic verify-static."""
import hashlib
import json
import os
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]


class ProbeVmManifestTests(unittest.TestCase):
    def test_initramfs_manifest_matches_common_schema(self):
        manifest_path = Path(os.environ["PROBE_MANIFEST_PATH"])
        self.assertTrue(manifest_path.is_file(), "probe-vm must build its bound initramfs manifest")
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        for key in ("output", "sha256", "bytes", "build_command", "toolchain", "repository",
                    "sources", "bitwise_deterministic"):
            self.assertIn(key, manifest)
        self.assertEqual(set(manifest["toolchain"]), {"python", "gcc", "make", "rustc", "bpf_linker"})
        self.assertEqual(set(manifest["repository"]), {"head", "dirty"})
        self.assertIsInstance(manifest["repository"]["dirty"], bool)
        self.assertTrue(manifest["sources"])
        for relative, expected in manifest["sources"].items():
            with self.subTest(source=relative):
                current = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
                self.assertEqual(expected, current, f"manifest source drift: {relative}")
        for required in ("Cargo.toml", "Cargo.lock", "probes/Cargo.toml", "probes/Cargo.lock",
                         "mk/probes/tcx.mk", "harness/probe/vm.sh",
                         "harness/probe/build_initramfs.py", "probes/loimi-bpf-probe/src/runner.rs",
                         "probes/loimi-probe-ebpf/src/main.rs", "probes/loimi-probe-init/src/main.rs",
                         "probes/loimi-probe-init/src/lib.rs"):
            self.assertIn(required, manifest["sources"])
        self.assertIs(manifest["bitwise_deterministic"], False)
        self.assertEqual(len(manifest["sha256"]), 64)


if __name__ == "__main__":
    unittest.main()
