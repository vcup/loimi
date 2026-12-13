"""Public CLI contract for verification planning, execution, and evidence."""

import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
VERIFY = ROOT / "tools" / "verify.py"
SPEC = importlib.util.spec_from_file_location("loimi_verify", VERIFY)
verify = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verify)
FIXTURE_INITRAMFS = ROOT / "tests" / "fixtures" / "initramfs.bin"
FIXTURE_MANIFEST = ROOT / "tests" / "fixtures" / "initramfs.manifest.json"
# This is a static VM result fixture, not a build from the working tree.
FIXTURE_SOURCES = json.loads(FIXTURE_MANIFEST.read_text(encoding="utf-8"))["sources"]
PRODUCTION_VERSION = "0.2.0"


def make_inner_guest_wait():
    """Inner guest wait as ``make verify-vm`` actually passes it to the helper.

    Read through the Makefile graph rather than mk/common.mk so a forgotten
    ``$(VERIFY_TIMEOUT)`` in mk/vm.mk cannot pass the budget contract.
    """
    result = subprocess.run(
        ["make", "-n", "verify-vm", "VERIFY_VM_BOOT=kernel", "VERIFY_VM_KERNEL=/boot/vmlinuz",
         "VERIFY_VM_INITRAMFS=/boot/initramfs.img",
         f"VERIFY_VM_SERIAL_LOG={ROOT / 'artifacts' / 'budget-serial.log'}"],
        cwd=ROOT, text=True, capture_output=True, check=False,
    )
    if result.returncode != 0:
        raise AssertionError(result.stderr + result.stdout)
    matches = re.findall(r'--timeout-seconds "?(\d+)"?', result.stdout)
    if not matches:
        raise AssertionError("verify-vm does not pass --timeout-seconds: " + result.stdout)
    return int(matches[-1])


def vm_summary(status="passed"):
    result = {
        "exit_code": 0 if status == "passed" else 1,
        "stages": [
            {"name": "LOIMI_STAGE_STATIC_EXIT", "exit_code": 0, "bit": 1},
            {"name": "LOIMI_STAGE_INTEGRATION_EXIT", "exit_code": 0, "bit": 2},
            {"name": "LOIMI_STAGE_BUILD_EXIT", "exit_code": 0, "bit": 4},
        ],
        "mask": 0, "expected_mask": 0, "valid": status == "passed",
        "errors": [] if status == "passed" else ["failed"],
        "marker": "LOIMI_VM_RESULT=0",
        "marker_contract": "LOIMI_STAGE_STATIC_EXIT,LOIMI_STAGE_INTEGRATION_EXIT,LOIMI_STAGE_BUILD_EXIT,LOIMI_VM_RESULT; failure-mask static=1 integration=2 build=4 success=0",
    }
    return {
        "status": status, "name": "loimi-verify", "uri": "qemu:///system", "boot_mode": "direct",
        "kernel": "/boot/vmlinuz", "initramfs": str(FIXTURE_INITRAMFS), "cmdline": "console=ttyS0",
        "kernel_sha256": "a" * 64,
        "initramfs_sha256": hashlib.sha256(FIXTURE_INITRAMFS.read_bytes()).hexdigest(),
        "build_manifest": str(FIXTURE_MANIFEST),
        "build_manifest_sha256": hashlib.sha256(FIXTURE_MANIFEST.read_bytes()).hexdigest(),
        "build_sources": FIXTURE_SOURCES,
        "stages": {
            "preflight": {"status": "passed"}, "up": {"status": "passed"},
            "run": {"status": status, "result": result},
            "collect": {"status": "passed"}, "down": {"status": "passed", "postcheck": "passed"},
        },
        "cleanup": {"collect": "passed", "down": "passed", "completed": True},
        "partial_cleanup": False,
    }


class VerifyCliTests(unittest.TestCase):
    def setUp(self):
        (ROOT / "artifacts").mkdir(exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=ROOT / "artifacts")
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.config = self.directory / "verification.json"
        self.evidence = self.directory / "evidence"
        self.manifest = self.directory / "review-manifest.json"
        self.bindir = self.directory / "bin"
        self.bindir.mkdir()
        self.fake_make = self.bindir / "make"
        self.fake_make.write_text(f"""#!{sys.executable}
import os, sys
kind = sys.argv[1].removeprefix('verify-')
wrapper = os.environ.get('LOIMI_FAKE_' + kind.upper())
if wrapper:
    os.execv(wrapper, [wrapper, *sys.argv[2:]])
raise SystemExit(127)
""", encoding="utf-8")
        self.fake_make.chmod(0o755)
        self.env = dict(os.environ, PATH=f"{self.bindir}:{os.environ['PATH']}",
                        LOIMI_TEST_REVIEW_MANIFEST=str(self.manifest))
        self.write_config()

    def write_command_wrapper(self, kind, command):
        if command and command[0] != sys.executable:
            code = "raise SystemExit(127)"
        else:
            code = command[2] if len(command) > 2 else "print('ok')"
        wrapper = self.directory / f"make-{kind}"
        wrapper.write_text(f"#!{sys.executable}\n{code}\n", encoding="utf-8")
        wrapper.chmod(0o755)
        self.env[f"LOIMI_FAKE_{kind.upper()}"] = str(wrapper)

    def write_manifest(self):
        self.manifest.write_text("{}", encoding="utf-8")

    def write_config(self, commands=None, required=True):
        self.write_manifest()
        checks = {}
        for kind in ("static", "integration", "build", "vm"):
            default = [sys.executable, "-c", f"import json; print(json.dumps({vm_summary()!r}))"] if kind == "vm" else [sys.executable, "-c", "print('ok')"]
            self.write_command_wrapper(kind, (commands or {}).get(kind, default))
            checks[kind] = {
                "required": required,
                "command": ["make", f"verify-{kind}"],
                "timeout_seconds": 10,
            }
        self.config.write_text(json.dumps({
            "schema_version": 1,
            "checks": checks,
            "review_policy": {
                "manifest": str(self.manifest),
                "require_approved": True,
            },
            "makefile_policy": {"first_class": True, "domains": ["static", "integration", "build", "vm"]},
            "evidence_policy": {
                "format": "json", "directory": str(self.evidence),
                "required_fields": ["schema_version", "status", "checks", "counterexamples", "review", "environment", "policy"],
                "fail_closed": True, "allow_skip": False,
            },
        }), encoding="utf-8")

    def cli(self, *args, env=None):
        return subprocess.run(
            [sys.executable, str(VERIFY), *args], cwd=ROOT, env=env or self.env,
            text=True, capture_output=True, check=False,
        )

    def test_plan_consumes_json_and_orders_domains(self):
        result = self.cli("plan", "--config", str(self.config))
        self.assertEqual(result.returncode, 0, result.stderr)
        plan = json.loads(result.stdout)
        self.assertEqual([item["kind"] for item in plan["checks"]],
                         ["static", "integration", "build", "vm"])
        self.assertTrue(all(item["required"] for item in plan["checks"]))
        self.assertEqual(plan["schema_version"], 1)

    def test_production_budget_keeps_outer_vm_limit_above_inner_guest_wait(self):
        """N-1: an outer limit at or below the inner wait hides a slow guest as a kill."""
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        inner = make_inner_guest_wait()
        outer = document["checks"]["vm"]["timeout_seconds"]
        # tools/libvirt_vm.py keeps 180s for collect/down after the guest wait;
        # tools/verify.py keeps 180s of SIGTERM grace before SIGKILL escalation;
        # the initramfs build that precedes the guest run needs its own margin.
        # The inner wait must also cover the whole guest chain, which since v0.3.0
        # also runs the network-operation and LAN integration suites.
        self.assertGreaterEqual(outer, inner + 180 + 180 + 60,
                                f"outer vm timeout {outer}s must cover inner {inner}s + cleanup graces")
        self.assertGreaterEqual(inner, 2400,
                                f"guest runs static+integration+build, so VERIFY_TIMEOUT={inner} "
                                "must not be weakened below 2400s")
        floors = {"static": 900, "integration": 1800}
        for kind, floor in floors.items():
            self.assertGreaterEqual(document["checks"][kind]["timeout_seconds"], floor,
                                    f"checks.{kind} budget must not be weakened below {floor}s")
        self.assertGreaterEqual(document["checks"]["integration"]["timeout_seconds"],
                                document["checks"]["static"]["timeout_seconds"],
                                "integration must not be budgeted below static")
        plan = json.loads(self.cli("plan", "--config", str(ROOT / "config" / "verification.json")).stdout)
        planned = {item["kind"]: item["timeout_seconds"] for item in plan["checks"]}
        self.assertEqual(planned["vm"], outer)

    def test_run_writes_ordered_evidence_and_report_reads_it(self):
        marker = self.directory / "order.txt"
        commands = {
            kind: [sys.executable, "-c",
                   f"open({str(marker)!r}, 'a').write('{kind}\\n'); import json; print(json.dumps({(vm_summary() if kind == 'vm' else {'status':'passed'})!r}))"]
            for kind in ("static", "integration", "build", "vm")
        }
        self.write_config(commands)
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertEqual([item["status"] for item in evidence["checks"]], ["passed"] * 4)
        self.assertEqual(evidence["environment"]["git_head_status"], "available")
        self.assertRegex(evidence["environment"]["git_head"], r"^[0-9a-f]{40}$")
        self.assertIn("git_status_porcelain", evidence["environment"])
        self.assertIsInstance(evidence["environment"]["git_dirty"], bool)
        self.assertEqual(len(evidence["environment"]["config_sha256"]), 64)
        self.assertEqual(len(evidence["policy"]["sha256"]), 64)
        self.assertEqual(marker.read_text(encoding="utf-8").splitlines(),
                         ["static", "integration", "build", "vm"])
        evidence["environment"]["git_dirty"] = False
        (self.evidence / "evidence.json").write_text(json.dumps(evidence), encoding="utf-8")
        report = self.cli("report", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertEqual(report.returncode, 1, report.stderr)
        self.assertEqual(json.loads(report.stdout)["status"], "blocked")

    def test_required_failure_stops_later_checks_and_fails_closed(self):
        marker = self.directory / "should-not-exist"
        self.write_config({
            "static": [sys.executable, "-c", "raise SystemExit(7)"],
            "integration": [sys.executable, "-c", f"open({str(marker)!r}, 'w').write('bad')"],
        })
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(marker.exists())
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "failed")
        self.assertEqual(evidence["checks"][0]["exit_code"], 7)
        self.assertEqual(evidence["checks"][1]["status"], "not_run")
        evidence["environment"]["git_dirty"] = False
        (self.evidence / "evidence.json").write_text(json.dumps(evidence), encoding="utf-8")
        report = self.cli("report", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertEqual(report.returncode, 1, report.stderr)
        self.assertEqual(json.loads(report.stdout)["status"], "failed")

    def test_missing_dependency_is_unavailable_not_silently_skipped(self):
        self.write_config()
        empty = self.directory / "empty-path"
        empty.mkdir()
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence),
                          env=dict(self.env, PATH=str(empty)))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertEqual(evidence["checks"][0]["status"], "unavailable")
        self.assertIn("dependency", evidence["checks"][0]["reason"])

    def test_vm_make_wrapper_unavailable_json_is_classified(self):
        script = "import json; print(json.dumps({'status':'passed'})); print(json.dumps({'status':'unavailable','reason':'no VM'})); raise SystemExit(1)"
        self.write_config({"vm": [sys.executable, "-c", script]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "unavailable")
        self.assertEqual(evidence["checks"][3]["reason"], "no VM")

    def test_missing_git_is_explicitly_unavailable_in_evidence(self):
        no_git = self.directory / "no-git"
        no_git.mkdir()
        os.symlink(self.fake_make, no_git / "make")
        env = dict(self.env, PATH=str(no_git))
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence), env=env)
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertEqual(evidence["environment"]["git_head_status"], "unavailable")
        self.assertEqual(evidence["environment"]["git_status_status"], "unavailable")
        self.assertIsNone(evidence["environment"]["git_head"])
        self.assertEqual(len(evidence["environment"]["config_sha256"]), 64)

    def test_missing_review_manifest_blocks_signature_but_runs_local_checks(self):
        marker = self.directory / "local-ran"
        self.write_config({"static": [sys.executable, "-c", f"open({str(marker)!r}, 'w').write('yes')"]})
        self.manifest.unlink()
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(marker.exists())
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertEqual(evidence["review"]["status"], "blocked")
        self.assertIn("manifest", evidence["review"]["reason"])

    def test_vm_planned_result_never_passes_even_with_zero_exit(self):
        self.write_config({"vm": [sys.executable, "-c",
                                  "import json; print(json.dumps({'status':'planned','actions':[]}))"]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertEqual(evidence["checks"][3]["status"], "blocked")
        self.assertIn("summary", evidence["checks"][3]["reason"])

    def test_timeout_kills_child_process_group_and_records_cleanup(self):
        child_marker = self.directory / "child-survived"
        script = (
            "import subprocess,sys,time; "
            f"subprocess.Popen([sys.executable,'-c',\"import time;time.sleep(0.8);open({str(child_marker)!r},'w').write('bad')\"]); "
            "time.sleep(10)"
        )
        self.write_config({"static": [sys.executable, "-c", script]})
        document = json.loads(self.config.read_text(encoding="utf-8"))
        document["checks"]["static"]["timeout_seconds"] = 0.2
        self.config.write_text(json.dumps(document), encoding="utf-8")
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "failed")
        self.assertIn("timed out", evidence["checks"][0]["reason"])
        self.assertTrue(evidence["checks"][0]["cleanup"]["process_group_killed"])
        import time
        time.sleep(1.0)
        self.assertFalse(child_marker.exists())

    def test_report_missing_evidence_has_actionable_error(self):
        result = self.cli("report", "--evidence-dir", str(self.directory / "missing"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("evidence.json", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def fresh_report_evidence(self):
        self.write_config()
        head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT,
                              text=True, capture_output=True, check=True).stdout.strip()
        evidence = {
            "schema_version": 1,
            "status": "passed",
            "environment": {
                "config_sha256": hashlib.sha256(self.config.read_bytes()).hexdigest(),
                "git_head": head,
                "git_dirty": False,
            },
        }
        self.evidence.mkdir(exist_ok=True)
        (self.evidence / "evidence.json").write_text(json.dumps(evidence), encoding="utf-8")
        return evidence

    def test_report_rejects_forged_pass_even_if_fresh_and_clean(self):
        self.fresh_report_evidence()
        result = self.cli("report", "--config", str(self.config),
                          "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("production verification config", result.stderr)
        result = self.cli("report", "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)

    def test_report_rejects_stale_config_head_and_dirty_evidence(self):
        mutations = {
            "config_sha256": ("0" * 64, "config_sha256"),
            "git_head": ("0" * 40, "git_head"),
            "git_dirty": (True, "git_dirty"),
        }
        for field, (value, reason) in mutations.items():
            with self.subTest(field=field):
                evidence = self.fresh_report_evidence()
                evidence["environment"][field] = value
                (self.evidence / "evidence.json").write_text(json.dumps(evidence), encoding="utf-8")
                result = self.cli("report", "--config", str(self.config),
                                  "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(reason, result.stderr)
                self.assertNotIn("Traceback", result.stderr)

    def test_failed_check_is_not_masked_by_missing_review(self):
        self.write_config({"static": [sys.executable, "-c", "raise SystemExit(7)"]})
        self.manifest.unlink()
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "failed")
        self.assertEqual(evidence["review"]["status"], "blocked")

    def test_unavailable_vm_is_not_masked_by_missing_review(self):
        script = "import json; print(json.dumps({'status':'unavailable','reason':'no hypervisor'})); raise SystemExit(1)"
        self.write_config({"vm": [sys.executable, "-c", script]})
        self.manifest.unlink()
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "unavailable")
        self.assertEqual(evidence["review"]["status"], "blocked")

    def test_vm_environment_exit_two_without_json_is_blocked(self):
        self.write_config({"vm": [sys.executable, "-c", "raise SystemExit(2)"]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertEqual(evidence["checks"][3]["status"], "blocked")

    def test_external_config_cannot_bypass_production_review_manifest(self):
        env = dict(self.env)
        env.pop("LOIMI_TEST_REVIEW_MANIFEST", None)
        result = subprocess.run(
            [sys.executable, str(VERIFY), "plan", "--config", str(self.config)],
            cwd=ROOT, env=env, text=True, capture_output=True, check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("config/review-manifest.json", result.stderr)

    def test_weakened_policy_invariants_are_rejected(self):
        for mutation in ("required", "allow_skip", "require_approved", "required_fields",
                         "command", "fail_closed", "first_class"):
            with self.subTest(mutation=mutation):
                self.write_config()
                document = json.loads(self.config.read_text(encoding="utf-8"))
                if mutation == "required":
                    document["checks"]["vm"]["required"] = False
                elif mutation == "allow_skip":
                    document["evidence_policy"]["allow_skip"] = True
                elif mutation == "require_approved":
                    document["review_policy"]["require_approved"] = False
                elif mutation == "command":
                    document["checks"]["static"]["command"] = ["make", "verify-other"]
                elif mutation == "fail_closed":
                    document["evidence_policy"]["fail_closed"] = False
                elif mutation == "first_class":
                    document["makefile_policy"]["first_class"] = False
                else:
                    document["evidence_policy"]["required_fields"].remove("review")
                self.config.write_text(json.dumps(document), encoding="utf-8")
                result = self.cli("plan", "--config", str(self.config))
                self.assertNotEqual(result.returncode, 0)

    def test_vm_requires_complete_lifecycle_signature(self):
        variants = [
            {"status": "passed"},
            {**vm_summary(), "stages": {"run": {"status": "passed", "exit_code": 0}}},
            {**vm_summary(), "stages": {**vm_summary()["stages"], "collect": {"status": "failed"}}},
            {**vm_summary(), "status": "failed"},
        ]
        for signature in variants:
            with self.subTest(signature=signature):
                self.write_config({"vm": [sys.executable, "-c", f"import json; print(json.dumps({signature!r}))"]})
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
                self.assertIn(evidence["checks"][3]["status"], ("blocked", "failed"))

    def test_evidence_records_vm_overrides_without_makeflags_leak(self):
        env = dict(self.env, VERIFY_VM_NAME="custom-vm", VERIFY_RUN_ID="run-test", MAKEFLAGS="--silent")
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence), env=env)
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["environment"]["overrides"]["vm"]["VERIFY_VM_NAME"], "custom-vm")
        self.assertEqual(evidence["environment"]["overrides"]["run_id"], "run-test")
        self.assertNotIn("MAKEFLAGS", evidence["environment"]["overrides"]["vm"])

    def test_vm_real_result_shape_and_cleanup_fields_are_strict(self):
        valid = vm_summary()
        self.write_config({"vm": [sys.executable, "-c", f"import json; print(json.dumps({valid!r}))"]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["checks"][3]["status"], "passed")
        for mutation in ("valid", "mask", "completed", "partial", "hash", "source_hash", "stage_exit", "stage_bool", "command",
                         "manifest", "manifest_hash", "manifest_bytes", "bitwise", "mask_bool", "run_exit_bool"):
            with self.subTest(mutation=mutation):
                document = json.loads(json.dumps(valid))
                if mutation == "valid":
                    document["stages"]["run"]["result"].pop("valid")
                elif mutation == "mask":
                    document["stages"]["run"]["result"]["mask"] = 1
                elif mutation == "completed":
                    document["cleanup"]["completed"] = False
                elif mutation == "partial":
                    document["partial_cleanup"] = True
                elif mutation == "stage_exit":
                    document["stages"]["run"]["result"]["stages"][0]["exit_code"] = 1
                elif mutation == "stage_bool":
                    document["stages"]["run"]["result"]["stages"][0]["exit_code"] = False
                elif mutation == "command":
                    document["stages"]["run"]["command"] = "uname -a"
                elif mutation == "manifest":
                    document.pop("build_manifest")
                elif mutation == "manifest_hash":
                    document["build_manifest_sha256"] = "bad"
                elif mutation == "source_hash":
                    document["build_sources"]["init.c"] = "0" * 64
                elif mutation in ("manifest_bytes", "bitwise"):
                    manifest = json.loads(FIXTURE_MANIFEST.read_text(encoding="utf-8"))
                    if mutation == "manifest_bytes":
                        manifest["bytes"] += 1
                    else:
                        manifest["bitwise_deterministic"] = True
                    path = self.directory / "bad-manifest.json"
                    path.write_text(json.dumps(manifest), encoding="utf-8")
                    document["build_manifest"] = str(path)
                    document["build_manifest_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
                elif mutation == "mask_bool":
                    document["stages"]["run"]["result"]["mask"] = False
                elif mutation == "run_exit_bool":
                    document["stages"]["run"]["exit_code"] = False
                else:
                    document["kernel_sha256"] = "bad"
                self.write_config({"vm": [sys.executable, "-c", f"import json; print(json.dumps({document!r}))"]})
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)

    def test_build_manifest_metadata_is_required_and_typed(self):
        mutations = ("output", "build_command", "toolchain", "repository", "head", "dirty",
                     "output_type", "command_type", "toolchain_missing", "head_type", "dirty_type")
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                document = vm_summary()
                manifest = json.loads(FIXTURE_MANIFEST.read_text(encoding="utf-8"))
                if mutation in ("output", "build_command", "toolchain", "repository"):
                    manifest.pop(mutation)
                elif mutation == "head":
                    manifest["repository"].pop("head")
                elif mutation == "dirty":
                    manifest["repository"].pop("dirty")
                elif mutation == "output_type":
                    manifest["output"] = 123
                elif mutation == "command_type":
                    manifest["build_command"] = []
                elif mutation == "toolchain_missing":
                    manifest["toolchain"].pop("gcc")
                elif mutation == "head_type":
                    manifest["repository"]["head"] = "not-a-head"
                else:
                    manifest["repository"]["dirty"] = "yes"
                path = self.directory / "bad-metadata.json"
                path.write_text(json.dumps(manifest), encoding="utf-8")
                document["build_manifest"] = str(path)
                document["build_manifest_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
                self.write_config({"vm": [sys.executable, "-c", f"import json; print(json.dumps({document!r}))"]})
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
                self.assertEqual(evidence["checks"][3]["status"], "blocked")

    def test_vm_image_result_uses_exit_code_without_direct_fields(self):
        document = vm_summary()
        document["boot_mode"] = "image"
        for key in ("kernel", "initramfs", "cmdline", "kernel_sha256", "initramfs_sha256",
                    "build_manifest", "build_manifest_sha256", "build_sources"):
            document.pop(key)
        document["stages"]["run"]["result"] = {"exit_code": 0, "stdout": "ok", "stderr": ""}
        self.write_config({"vm": [sys.executable, "-c", f"import json; print(json.dumps({document!r}))"]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["checks"][3]["status"], "passed")

    def test_nonpassed_evidence_without_counterexamples_gets_one(self):
        self.write_config()
        self.manifest.unlink()
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertTrue(evidence["counterexamples"])


class ReviewTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name) / "repo"
        self.directory = self.temp / "artifacts" / "review"
        (self.directory / "evidence").mkdir(parents=True)
        config = self.temp / "config"
        config.mkdir()
        self.manifest = config / "review-manifest.json"
        self.manifest.write_bytes((ROOT / "config" / "review-manifest.json").read_bytes())
        (self.temp / "VERSION").write_text(PRODUCTION_VERSION + "\n", encoding="utf-8")
        self.commit = b"a" * 40
        self.diff = b"candidate diff\n"
        self.binding = {"version": PRODUCTION_VERSION, "commit": self.commit.decode(),
                        "diff_sha256": hashlib.sha256(self.diff).hexdigest()}
        self.receipt = self.directory / "candidate.json"
        self.write_json(self.receipt, {"schema_version": 1, "commit": self.binding["commit"],
                                      "diff_sha256": self.binding["diff_sha256"],
                                      "created_at": "2026-01-01T00:00:00+00:00"})
        self.trust = None
        self.responses = {
            ("rev-parse", "HEAD"): self.commit,
            ("status", "--porcelain", "--untracked-files=all"): b"",
            ("show", "--no-ext-diff", "--no-textconv", "--format=", "--binary", self.commit.decode(), "--", "."): self.diff,
            ("rev-parse", "--is-shallow-repository"): b"false",
        }
        self.reviews = []
        for i, perspective in enumerate(verify.REVIEW_PERSPECTIVES):
            name = f"evidence/source-{i}.log"
            raw = f"unit-test source fixture {i}\n".encode()
            (self.directory / name).write_bytes(raw)
            review = {"schema_version": 1, "candidate": dict(self.binding), "perspective": perspective,
                      "reviewer": f"reviewer-{i}@example.test", "model": "same/model",
                      "status": "approved", "blockers": 0,
                      "evidence": [{"path": name, "sha256": hashlib.sha256(raw).hexdigest()}]}
            self.reviews.append(review)
            self.write_review(i)

    def write_json(self, path, value):
        path.write_text(json.dumps(value), encoding="utf-8")

    def review_path(self, index):
        return self.directory / f"{verify.REVIEW_PERSPECTIVES[index]}.json"

    def write_review(self, index):
        self.write_json(self.review_path(index), self.reviews[index])

    def evaluate(self):
        actual_run = subprocess.run
        def run(command, **kwargs):
            args = tuple(command[1:])
            if command[0] == "ssh-keygen":
                return actual_run(command, **kwargs)
            if args[0] == "config":
                return subprocess.CompletedProcess([], 0 if self.trust else 1,
                                                   stdout=os.fsencode(self.trust) if self.trust else b"", stderr=b"")
            if args[:2] == ("--no-replace-objects", "log"):
                return subprocess.CompletedProcess([], 0, stdout=b"alice@example.test\nBob <bob@example.test>\n", stderr=b"")
            return subprocess.CompletedProcess([], 0, stdout=self.responses[args], stderr=b"")
        policy = {"manifest": "config/review-manifest.json", "require_approved": True}
        with mock.patch.object(verify, "ROOT", self.temp), mock.patch.object(verify.subprocess, "run", side_effect=run):
            return verify.evaluate_reviews({"review_policy": policy})

    def assert_blocked(self, reason):
        summary = self.evaluate()
        self.assertEqual(summary["status"], "blocked", summary)
        self.assertIn(reason, summary["reason"])

    def test_three_distinct_reviewers_can_use_same_model(self):
        summary = self.evaluate()
        self.assertEqual(summary["status"], "passed", summary["reason"])
        self.assertEqual(summary["candidate"], self.binding)
        self.assertEqual([item["reviewer"] for item in summary["reviews"]],
                         [item["reviewer"] for item in self.reviews])
        self.assertTrue(all(item["signing_key"] is None for item in summary["reviews"]))

    def test_each_perspective_must_return_its_own_attestation(self):
        self.review_path(2).unlink()
        self.assert_blocked("runtime-api-tests.json")
        self.write_json(self.review_path(2), self.reviews[1])
        self.assert_blocked("wrong-perspective")

    def test_contributor_and_coauthor_may_not_approve(self):
        for author in ("alice@example.test", "bob@example.test"):
            with self.subTest(author=author):
                self.reviews[0]["reviewer"] = author
                self.write_review(0)
                self.assert_blocked("cannot approve their own work")

    def test_duplicate_reviewers_cannot_cover_two_perspectives(self):
        self.reviews[1]["reviewer"] = self.reviews[0]["reviewer"]
        self.write_review(1)
        self.assert_blocked("duplicate reviewer")

    def test_review_with_blockers_or_nonapproval_is_not_accepted(self):
        for status, blockers in (("approved", 1), ("approved", False), ("rejected", 0), ("blocked", 0)):
            with self.subTest(status=status, blockers=blockers):
                self.reviews[1].update(status=status, blockers=blockers)
                self.write_review(1)
                self.assert_blocked("zero blockers")

    def test_fresh_receipt_does_not_resurrect_old_review(self):
        for field, stale in (("version", "0.1.0"), ("commit", "b" * 40), ("diff_sha256", "0" * 64)):
            with self.subTest(field=field):
                self.reviews[0]["candidate"] = {**self.binding, field: stale}
                self.write_review(0)
                self.assert_blocked("stale")

    def test_candidate_receipt_must_match_clean_head_and_patch(self):
        head = ("rev-parse", "HEAD")
        status = ("status", "--porcelain", "--untracked-files=all")
        self.responses[head] = b"b" * 40
        self.assert_blocked("stale")
        self.responses[head] = self.commit
        self.responses[status] = b"?? untracked\n"
        self.assert_blocked("clean worktree")
        self.responses[status] = b""
        key = next(key for key in self.responses if key[0] == "show")
        self.responses[key] = b"other patch"
        self.assert_blocked("diff SHA-256")

    def test_receipt_and_version_are_validated(self):
        self.receipt.unlink()
        self.assert_blocked("candidate.json")
        self.write_json(self.receipt, {"schema_version": 1, "commit": [], "diff_sha256": "bad"})
        self.assert_blocked("candidate.commit")
        (self.temp / "VERSION").write_text("wrong", encoding="utf-8")
        self.assert_blocked("semver")

    def test_historical_manifest_is_rejected(self):
        self.write_json(self.manifest, {"schema_version": 1, "reviews": []})
        self.assert_blocked("schema_version must be 2")

    def test_evidence_paths_digests_and_independence(self):
        item = self.reviews[0]["evidence"][0]
        original = item["path"]
        for path in ("../../VERSION", str(self.directory / original), "evidence/missing.log"):
            with self.subTest(path=path):
                item["path"] = path
                self.write_review(0)
                self.assert_blocked("evidence")
        item["path"] = original
        self.write_review(0)
        source = self.directory / original
        source.write_bytes(b"tampered source")
        self.assert_blocked("SHA-256 does not match")
        source.unlink()
        source.symlink_to(self.temp / "VERSION")
        self.assert_blocked("escapes")
        self.reviews[0]["evidence"] = self.reviews[1]["evidence"]
        self.write_review(0)
        self.assert_blocked("identical evidence set")

    @unittest.skipUnless(shutil.which("ssh-keygen"), "OpenSSH not installed")
    def test_optional_ssh_trust_rejects_unsigned_tampered_and_shared_keys(self):
        self.trust = self.temp.parent / "allowed_signers"
        keys = [self.temp.parent / f"review-key-{i}" for i in range(3)]
        for key in keys:
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
        public_keys = [key.with_suffix(".pub").read_text(encoding="utf-8").strip() for key in keys]
        def allow(indices):
            self.trust.write_text("\n".join(f"{review['reviewer']} {public_keys[k]}"
                                           for review, k in zip(self.reviews, indices)) + "\n", encoding="utf-8")
        def sign(index, key):
            self.review_path(index).with_suffix(".json.sig").unlink(missing_ok=True)
            subprocess.run(["ssh-keygen", "-Y", "sign", "-q", "-n", verify.REVIEW_SIGNATURE_NAMESPACE,
                            "-f", str(keys[key]), str(self.review_path(index))], check=True)
        allow([0, 1, 2])
        self.assert_blocked(".sig")
        for i in range(3):
            sign(i, i)
        summary = self.evaluate()
        self.assertEqual(summary["status"], "passed", summary["reason"])
        self.reviews[2]["model"] = "untrusted/edit"
        self.write_review(2)
        self.assert_blocked("invalid review signature")
        allow([0, 1, 0])
        sign(2, 0)
        self.assert_blocked("duplicate reviewer or signing key")


if __name__ == "__main__":
    unittest.main()
