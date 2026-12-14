"""VM-only manifest, generic lifecycle, and real generation-counter evidence."""
import hashlib
import json
import os
import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]


class MapProbeVmTests(unittest.TestCase):
    def test_manifest_binds_sources_and_run_id_artifacts(self):
        manifest_path = Path(os.environ["MAP_PROBE_MANIFEST_PATH"])
        self.assertTrue(manifest_path.is_file())
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertEqual(manifest["sha256"], hashlib.sha256(Path(manifest["output"]).read_bytes()).hexdigest())
        self.assertEqual(manifest["bytes"], Path(manifest["output"]).stat().st_size)
        self.assertIs(manifest["bitwise_deterministic"], False)
        self.assertEqual(set(manifest["repository"]), {"head", "dirty"})
        required_sources = {
            "Cargo.toml", "Cargo.lock", "probes/Cargo.toml", "probes/Cargo.lock",
            "Makefile", "mk/probes/map.mk", "mk/common.mk",
            "harness/map-probe/vm.sh", "harness/map-probe/build_initramfs.py",
            "harness/probe/toolchain.sh",
            "probes/loimi-map-probe/Cargo.toml", "probes/loimi-map-probe/src/main.rs",
            "probes/loimi-map-probe/src/cli.rs", "probes/loimi-map-probe/src/runner.rs",
            "probes/loimi-map-probe/src/inspect.rs",
            "probes/loimi-map-probe-ebpf/Cargo.toml", "probes/loimi-map-probe-ebpf/src/main.rs",
            "probes/loimi-map-probe-init/Cargo.toml", "probes/loimi-map-probe-init/src/main.rs",
            "probes/loimi-probe-init/Cargo.toml", "probes/loimi-probe-init/src/lib.rs",
        }
        self.assertTrue(required_sources.issubset(manifest["sources"]), required_sources - set(manifest["sources"]))
        object_path = ROOT / "target/probes/bpfel-unknown-none/release/loimi-map-probe-ebpf"
        self.assertEqual(manifest["object_sha256"], hashlib.sha256(object_path.read_bytes()).hexdigest())
        self.assertEqual(manifest["object_bytes"], object_path.stat().st_size)
        self.assertEqual(manifest["serial_markers"], [
            "LOIMI_MAP_SLOT0_DELTA", "LOIMI_MAP_SLOT0_SWITCH_DELTA", "LOIMI_MAP_SLOT1_DELTA",
            "LOIMI_MAP_POST_DETACH_SLOT0_DELTA", "LOIMI_MAP_POST_DETACH_SLOT1_DELTA",
            "LOIMI_MAP_PROBE_DETAIL", "LOIMI_STAGE_STATIC_EXIT", "LOIMI_STAGE_INTEGRATION_EXIT",
            "LOIMI_STAGE_BUILD_EXIT", "LOIMI_VM_RESULT",
        ])
        for relative in required_sources:
            self.assertIn(relative, manifest["sources"])
        for relative, expected in manifest["sources"].items():
            with self.subTest(source=relative):
                self.assertEqual(hashlib.sha256((ROOT / relative).read_bytes()).hexdigest(), expected)

    def test_generic_lifecycle_passed_and_cleaned_up(self):
        summary = json.loads(Path(os.environ["MAP_PROBE_SUMMARY_PATH"]).read_text(encoding="utf-8"))
        self.assertEqual(summary["status"], "passed")
        self.assertEqual(summary["boot_mode"], "direct")
        self.assertTrue(summary["cleanup"]["completed"])
        self.assertFalse(summary["partial_cleanup"])
        self.assertEqual(summary["stages"]["run"]["result"]["mask"], 0)
        self.assertEqual(len(summary["initramfs_sha256"]), 64)
        self.assertEqual(len(summary["kernel_sha256"]), 64)
        self.assertIn("build_manifest_sha256", summary)
        manifest_path = Path(os.environ["MAP_PROBE_MANIFEST_PATH"])
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertEqual(summary["object_sha256"], manifest["object_sha256"])
        self.assertEqual(summary["object_bytes"], manifest["object_bytes"])
        receipt = json.loads((evidence_dir := Path(summary["stages"]["collect"]["evidence_dir"]))
                             .joinpath("vm-receipt.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["object_sha256"], manifest["object_sha256"])
        self.assertEqual(receipt["object_bytes"], manifest["object_bytes"])
        self.assertEqual(receipt["build_manifest_sha256"], summary["build_manifest_sha256"])

    def test_serial_proves_growth_switch_freeze_and_detach(self):
        summary = json.loads(Path(os.environ["MAP_PROBE_SUMMARY_PATH"]).read_text(encoding="utf-8"))
        evidence = Path(summary["stages"]["collect"]["evidence_dir"])
        serial = (evidence / "serial.log").read_text(encoding="utf-8")
        values = {name: int(value) for name, value in re.findall(
            r"^(LOIMI_MAP_(?:SLOT0_DELTA|SLOT0_SWITCH_DELTA|SLOT1_DELTA|POST_DETACH_SLOT0_DELTA|POST_DETACH_SLOT1_DELTA))=(\d+)$",
            serial, re.MULTILINE)}
        self.assertGreater(values["LOIMI_MAP_SLOT0_DELTA"], 0)
        self.assertEqual(values["LOIMI_MAP_SLOT0_SWITCH_DELTA"], 0)
        self.assertGreater(values["LOIMI_MAP_SLOT1_DELTA"], 0)
        self.assertEqual(values["LOIMI_MAP_POST_DETACH_SLOT0_DELTA"], 0)
        self.assertEqual(values["LOIMI_MAP_POST_DETACH_SLOT1_DELTA"], 0)
        self.assertIn("LOIMI_STAGE_STATIC_EXIT=0", serial)
        self.assertIn("LOIMI_STAGE_INTEGRATION_EXIT=0", serial)
        self.assertIn("LOIMI_STAGE_BUILD_EXIT=0", serial)
        self.assertIn("LOIMI_VM_RESULT=0", serial)
        reports = []
        decoder = json.JSONDecoder()
        for match in re.finditer(r"\{", serial):
            try:
                candidate, _ = decoder.raw_decode(serial[match.start():])
            except json.JSONDecodeError:
                continue
            if (isinstance(candidate, dict) and candidate.get("slot0_checked") is True
                    and candidate.get("status") == "passed"):
                reports.append(candidate)
        self.assertEqual(len(reports), 1)
        failures = []
        for match in re.finditer(r"\{", serial):
            try:
                candidate, _ = decoder.raw_decode(serial[match.start():])
            except json.JSONDecodeError:
                continue
            if isinstance(candidate, dict) and candidate.get("status") == "failed":
                failures.append(candidate)
        negative = next(report for report in failures if report.get("stage") == "slot0_threshold")
        for key in ("schema_version", "interface", "object", "object_sha256", "object_bytes",
                    "loaded", "attached", "detached", "slot0_checked", "slot1_checked",
                    "post_detach_checked", "maps", "program_info", "link_id"):
            self.assertIn(key, negative)
        self.assertIs(negative["attached"], False)
        self.assertIs(negative["detached"], True)
        manifest = json.loads(Path(os.environ["MAP_PROBE_MANIFEST_PATH"]).read_text(encoding="utf-8"))
        self.assertEqual(reports[0]["object_sha256"], manifest["object_sha256"])
        self.assertEqual(reports[0]["object_bytes"], manifest["object_bytes"])
        self.assertTrue(reports[0]["maps"]["distinct_inner_ids"])
        self.assertNotIn(reports[0]["program_info"]["map_ids"][2],
                         [reports[0]["maps"]["outer_id"], reports[0]["maps"]["slot0_id"],
                          reports[0]["maps"]["slot1_id"]])
        self.assertIn(".rodata.cst4", reports[0]["counting_notes"]["program_map_ids_third"])
        self.assertIn("ARP", reports[0]["counting_notes"]["first_phase_extra_packet"])


if __name__ == "__main__":
    unittest.main()
