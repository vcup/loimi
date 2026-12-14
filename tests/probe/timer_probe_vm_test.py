"""VM-only manifest, generic lifecycle, and real bpf_timer evidence."""
import hashlib
import json
import os
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class TimerProbeVmTests(unittest.TestCase):
    def test_manifest_binds_sources_and_run_id_artifacts(self):
        manifest_path = Path(os.environ["TIMER_PROBE_MANIFEST_PATH"])
        self.assertTrue(manifest_path.is_file())
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        output = Path(manifest["output"])
        self.assertEqual(manifest["sha256"], hashlib.sha256(output.read_bytes()).hexdigest())
        self.assertEqual(manifest["bytes"], output.stat().st_size)
        self.assertIs(manifest["bitwise_deterministic"], False)
        self.assertEqual(set(manifest["repository"]), {"head", "dirty"})
        required_sources = {
            "Cargo.toml", "Cargo.lock", "probes/Cargo.toml", "probes/Cargo.lock",
            "Makefile", "mk/probes/timer.mk", "mk/common.mk",
            "harness/timer-probe/vm.sh", "harness/timer-probe/build_initramfs.py",
            "harness/probe/toolchain.sh",
            "probes/loimi-timer-probe/Cargo.toml", "probes/loimi-timer-probe/src/main.rs",
            "probes/loimi-timer-probe/src/cli.rs", "probes/loimi-timer-probe/src/runner.rs",
            "probes/loimi-timer-probe/src/inspect.rs",
            "probes/loimi-timer-probe-ebpf/Cargo.toml", "probes/loimi-timer-probe-ebpf/src/main.rs",
            "probes/loimi-timer-probe-init/Cargo.toml", "probes/loimi-timer-probe-init/src/main.rs",
            "probes/loimi-probe-init/Cargo.toml", "probes/loimi-probe-init/src/lib.rs",
        }
        self.assertTrue(required_sources.issubset(manifest["sources"]),
                        required_sources - set(manifest["sources"]))
        object_path = ROOT / "target/probes/bpfel-unknown-none/release/loimi-timer-probe-ebpf"
        self.assertEqual(manifest["object_sha256"], hashlib.sha256(object_path.read_bytes()).hexdigest())
        self.assertEqual(manifest["object_bytes"], object_path.stat().st_size)
        self.assertEqual(manifest["packed_object_sha256"], manifest["object_sha256"])
        self.assertEqual(manifest["packed_object_bytes"], manifest["object_bytes"])
        self.assertEqual(manifest["serial_markers"], [
            "LOIMI_TIMER_UNINITIALISED_DELTA", "LOIMI_TIMER_START_CONTROL",
            "LOIMI_TIMER_GROWTH_DELTA", "LOIMI_TIMER_FREEZE_DELTA",
            "LOIMI_TIMER_REARM_GROWTH_DELTA", "LOIMI_TIMER_REARM_FREEZE_DELTA",
            "LOIMI_TIMER_FAILURE_CLEANUP_DELTA", "LOIMI_TIMER_POST_DETACH_DELTA",
            "LOIMI_TIMER_DETAIL",
            "LOIMI_STAGE_STATIC_EXIT", "LOIMI_STAGE_INTEGRATION_EXIT",
            "LOIMI_STAGE_BUILD_EXIT", "LOIMI_VM_RESULT",
        ])
        for relative, expected in manifest["sources"].items():
            with self.subTest(source=relative):
                self.assertEqual(hashlib.sha256((ROOT / relative).read_bytes()).hexdigest(), expected)

    def test_generic_lifecycle_passed_and_cleaned_up(self):
        summary = json.loads(Path(os.environ["TIMER_PROBE_SUMMARY_PATH"]).read_text(encoding="utf-8"))
        self.assertEqual(summary["status"], "passed")
        self.assertEqual(summary["boot_mode"], "direct")
        self.assertTrue(summary["cleanup"]["completed"])
        self.assertFalse(summary["partial_cleanup"])
        self.assertEqual(summary["stages"]["run"]["result"]["mask"], 0)
        manifest = json.loads(Path(os.environ["TIMER_PROBE_MANIFEST_PATH"]).read_text(encoding="utf-8"))
        self.assertEqual(summary["object_sha256"], manifest["object_sha256"])
        self.assertEqual(summary["object_bytes"], manifest["object_bytes"])
        evidence = Path(summary["stages"]["collect"]["evidence_dir"])
        receipt = json.loads((evidence / "vm-receipt.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["object_sha256"], manifest["object_sha256"])
        self.assertEqual(receipt["object_bytes"], manifest["object_bytes"])
        self.assertEqual(receipt["build_manifest_sha256"], summary["build_manifest_sha256"])

    def test_serial_proves_uninitialised_growth_cancel_freeze_and_detach(self):
        summary = json.loads(Path(os.environ["TIMER_PROBE_SUMMARY_PATH"]).read_text(encoding="utf-8"))
        evidence = Path(summary["stages"]["collect"]["evidence_dir"])
        serial = (evidence / "serial.log").read_text(encoding="utf-8")
        values = {name: int(value) for name, value in re.findall(
            r"^(LOIMI_TIMER_(?:UNINITIALISED_DELTA|START_CONTROL|GROWTH_DELTA|FREEZE_DELTA|REARM_GROWTH_DELTA|REARM_FREEZE_DELTA|FAILURE_CLEANUP_DELTA|POST_DETACH_DELTA))=(\d+)$",
            serial, re.MULTILINE)}
        self.assertEqual(values["LOIMI_TIMER_UNINITIALISED_DELTA"], 0)
        self.assertEqual(values["LOIMI_TIMER_START_CONTROL"], 2)
        self.assertGreater(values["LOIMI_TIMER_GROWTH_DELTA"], 0)
        self.assertEqual(values["LOIMI_TIMER_FREEZE_DELTA"], 0)
        self.assertGreater(values["LOIMI_TIMER_REARM_GROWTH_DELTA"], 0)
        self.assertEqual(values["LOIMI_TIMER_REARM_FREEZE_DELTA"], 0)
        self.assertEqual(values["LOIMI_TIMER_FAILURE_CLEANUP_DELTA"], 0)
        self.assertEqual(values["LOIMI_TIMER_POST_DETACH_DELTA"], 0)
        for marker in ("LOIMI_STAGE_STATIC_EXIT=0", "LOIMI_STAGE_INTEGRATION_EXIT=0",
                       "LOIMI_STAGE_BUILD_EXIT=0", "LOIMI_VM_RESULT=0"):
            self.assertIn(marker, serial)
        reports, failures = [], []
        decoder = json.JSONDecoder()
        for match in re.finditer(r"\{", serial):
            try:
                candidate, _ = decoder.raw_decode(serial[match.start():])
            except json.JSONDecodeError:
                continue
            if not isinstance(candidate, dict):
                continue
            if candidate.get("status") == "passed" and candidate.get("freeze_checked") is True:
                reports.append(candidate)
            if candidate.get("status") == "failed":
                failures.append(candidate)
        self.assertEqual(len(reports), 1)
        self.assertEqual(len(failures), 1)
        negative = next(report for report in failures if report.get("stage") == "injected_failure")
        for key in ("schema_version", "interface", "object", "object_sha256", "object_bytes",
                    "loaded", "attached", "detached", "start_checked", "uninitialised_checked",
                    "growth_checked", "freeze_checked", "post_detach_checked", "maps",
                    "program_info", "link_id"):
            self.assertIn(key, negative)
        self.assertIs(negative["attached"], False)
        self.assertIs(negative["detached"], True)
        self.assertIs(negative["failure_cleanup"]["checked"], True)
        self.assertIs(negative["failure_cleanup"]["stop_acknowledged"], True)
        self.assertEqual(negative["failure_cleanup"]["control_after"], 3)
        self.assertEqual(negative["failure_cleanup"]["traffic"]["generated"], True)
        self.assertGreaterEqual(negative["failure_cleanup"]["observed_ms"], 800)
        self.assertEqual(negative["failure_cleanup"]["delta"], 0)
        self.assertGreater(negative["start"]["ticks"], 0)
        manifest = json.loads(Path(os.environ["TIMER_PROBE_MANIFEST_PATH"]).read_text(encoding="utf-8"))
        self.assertEqual(reports[0]["object_sha256"], manifest["object_sha256"])
        self.assertEqual(reports[0]["object_sha256"], manifest["packed_object_sha256"])
        self.assertEqual(reports[0]["object_bytes"], manifest["packed_object_bytes"])
        self.assertEqual(negative["object_sha256"], manifest["packed_object_sha256"])
        receipt = json.loads((evidence / "vm-receipt.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["object_sha256"], manifest["packed_object_sha256"])
        self.assertEqual(receipt["object_bytes"], manifest["packed_object_bytes"])
        self.assertEqual(reports[0]["maps"]["timer_value_size"], 24)
        self.assertEqual(reports[0]["maps"]["ticks_offset"], 16)
        self.assertEqual(reports[0]["freeze"]["delta"], 0)
        self.assertIs(reports[0]["rearm_checked"], True)
        self.assertGreaterEqual(reports[0]["rearm"]["growth_delta"], 1)
        self.assertEqual(reports[0]["rearm"]["freeze_delta"], 0)
        self.assertEqual(reports[0]["post_detach"]["delta"], 0)
        self.assertGreaterEqual(reports[0]["growth"]["delta"], 1)
        expected = reports[0]["growth"]["expected_ticks"]
        self.assertGreaterEqual(reports[0]["growth"]["delta"], expected * 0.5)
        self.assertLessEqual(reports[0]["growth"]["delta"], expected * 1.5 + 2)
        self.assertIn(reports[0]["maps"]["timer_id"], reports[0]["program_info"]["map_ids"])
        self.assertIn(reports[0]["maps"]["control_id"], reports[0]["program_info"]["map_ids"])


if __name__ == "__main__":
    unittest.main()
