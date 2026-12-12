"""Public CLI contract for verification planning, execution, and evidence."""

import hashlib
import importlib.util
import json
import os
import re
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
FIXTURE_SOURCES = {
    name: hashlib.sha256((ROOT / "harness" / "vm" / name).read_bytes()).hexdigest()
    for name in ("init.c", "build_initramfs.py")
}
PRODUCTION_VERSION = "0.2.0"
# Production requires a single review route: one Flash reviewer carrying several
# independent, heterogeneously prompted perspectives. Other routes stay known but
# optional, so the gate must not silently depend on them.
FLASH = "deepseek-official/deepseek-flash"
FLASH_ROUTE = [FLASH]
OPTIONAL_REVIEW_MODELS = ["workbuddy/minimax-m4", "workbuddy/step-5",
                          "deepseek-official/deepseek-v4-pro"]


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


def formal_summary():
    return {
        "status": "passed", "counterexamples": [],
        "method": "exhaustive enumeration with independent priority-table oracle",
        "coverage": {"outcome_vectors": 1296, "transitions": 1296,
                     "differential": {"enabled": True, "vectors": 1296, "mismatches": 0}},
        "invariants": {"required_failure_stops_execution": True,
                       "any_failure_fails_evidence": True,
                       "skip_not_allowed": True, "model_matches_real_runner": True,
                       "differential_enabled": True},
    }


def vm_summary(status="passed"):
    result = {
        "exit_code": 0 if status == "passed" else 1,
        "stages": [
            {"name": "LOIMI_STAGE_STATIC_EXIT", "exit_code": 0, "bit": 1},
            {"name": "LOIMI_STAGE_FORMAL_EXIT", "exit_code": 0, "bit": 2},
            {"name": "LOIMI_STAGE_BUILD_EXIT", "exit_code": 0, "bit": 4},
        ],
        "mask": 0, "expected_mask": 0, "valid": status == "passed",
        "errors": [] if status == "passed" else ["failed"],
        "marker": "LOIMI_VM_RESULT=0",
        "marker_contract": "LOIMI_STAGE_STATIC_EXIT,LOIMI_STAGE_FORMAL_EXIT,LOIMI_STAGE_BUILD_EXIT,LOIMI_VM_RESULT; failure-mask static=1 formal=2 build=4 success=0",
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

    def write_manifest(self, reviews=None):
        models = [
            "workbuddy/minimax-m4", "workbuddy/step-5",
            "deepseek-official/deepseek-flash", "deepseek-official/deepseek-v4-pro",
        ]
        report = self.directory / "review.md"
        report.write_text("# review\n", encoding="utf-8")
        self.manifest.write_text(json.dumps({
            "schema_version": 1,
            "reviews": reviews if reviews is not None else [
                {"model": model, "reviewer": "reviewer", "status": "approved",
                 "blockers": 0, "report": str(report) + "#review"} for model in models
            ],
        }), encoding="utf-8")

    def required_review(self, reviews):
        """The single entry the configured required route depends on."""
        return next(review for review in reviews if review["model"] in FLASH_ROUTE)

    def write_config(self, commands=None, required=True, required_review_models=None,
                     independent_review=None):
        self.write_manifest()
        # Known routes stay broad so optional dispatch is exercised; the required
        # subset mirrors production, where only Flash is mandatory.
        known_review_models = [
            "workbuddy/minimax-m4", "workbuddy/step-5",
            "deepseek-official/deepseek-flash", "deepseek-official/deepseek-v4-pro",
        ]
        required_review_models = required_review_models or list(FLASH_ROUTE)
        checks = {}
        for kind in ("static", "formal", "build", "vm"):
            default = [sys.executable, "-c", f"import json; print(json.dumps({vm_summary()!r}))"] if kind == "vm" else (
                [sys.executable, "-c", f"import json; print(json.dumps({formal_summary()!r}))"] if kind == "formal"
                else [sys.executable, "-c", "print('ok')"])
            self.write_command_wrapper(kind, (commands or {}).get(kind, default))
            checks[kind] = {
                "required": required,
                "command": ["make", f"verify-{kind}"],
                "timeout_seconds": 10,
            }
        self.config.write_text(json.dumps({
            "schema_version": 1,
            "models": {
                "frontend_design": {"provider": "workbuddy", "model": "minimax-m4"},
                "implementation": {"provider": "workbuddy", "model": "step-5"},
                "independent_review": [
                    {"provider": model.split("/", 1)[0], "model": model.split("/", 1)[1]}
                    for model in (independent_review or known_review_models)
                ],
            },
            "required_review_models": required_review_models,
            "checks": checks,
            "review_policy": {
                "manifest": str(self.manifest),
                "required_models": required_review_models,
                "require_approved": True,
            },
            "makefile_policy": {"first_class": True, "domains": ["static", "formal", "build", "vm"]},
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
                         ["static", "formal", "build", "vm"])
        self.assertTrue(all(item["required"] for item in plan["checks"]))
        self.assertEqual(plan["schema_version"], 1)

    def test_production_config_requires_flash_only(self):
        """One Flash route must carry every review perspective; others stay optional."""
        result = self.cli("plan", "--config", str(ROOT / "config" / "verification.json"))
        self.assertEqual(result.returncode, 0, result.stderr)
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        self.assertEqual(document["required_review_models"], FLASH_ROUTE)
        self.assertEqual(document["review_policy"]["required_models"],
                         document["required_review_models"])
        known = {
            f"{route['provider']}/{route['model']}"
            for route in document["models"]["independent_review"]
        }
        self.assertEqual(known, {FLASH, *OPTIONAL_REVIEW_MODELS})

    def test_optional_review_models_do_not_gate_production_policy(self):
        """A rejected/absent optional route must neither block nor weaken the Flash gate."""
        report = self.directory / "optional.md"
        report.write_text("# optional route\n", encoding="utf-8")
        reviews = [{"model": FLASH, "reviewer": "flash-reviewer", "status": "approved",
                    "blockers": 0, "report": str(report)}]
        reviews += [{"model": model, "reviewer": "optional-reviewer", "status": "rejected",
                     "blockers": 3, "report": str(report)}
                    for model in OPTIONAL_REVIEW_MODELS]
        self.write_manifest(reviews)
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        document["review_policy"]["manifest"] = str(self.manifest)
        summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "passed", summary["reason"])
        self.assertEqual(summary["required_models"], FLASH_ROUTE)

    def test_flash_only_policy_still_blocks_when_flash_is_not_approved(self):
        for mutation in ("rejected", "missing", "blockers", "duplicate"):
            with self.subTest(mutation=mutation):
                report = self.directory / "flash.md"
                report.write_text("# flash route\n", encoding="utf-8")
                review = {"model": FLASH, "reviewer": "flash-reviewer",
                          "status": "approved", "blockers": 0, "report": str(report)}
                reviews = [review]
                if mutation == "rejected":
                    reviews[0]["status"] = "rejected"
                elif mutation == "missing":
                    reviews = []
                elif mutation == "blockers":
                    reviews[0]["blockers"] = 1
                else:
                    reviews.append(dict(review))
                self.write_manifest(reviews)
                document = json.loads((ROOT / "config" / "verification.json")
                                      .read_text(encoding="utf-8"))
                document["review_policy"]["manifest"] = str(self.manifest)
                summary = verify.evaluate_reviews(document)
                self.assertEqual(summary["status"], "blocked")
                self.assertEqual(summary["required_models"], FLASH_ROUTE)

    def test_production_budget_keeps_outer_vm_limit_above_inner_guest_wait(self):
        """N-1: an outer limit at or below the inner wait hides a slow guest as a kill."""
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        inner = make_inner_guest_wait()
        outer = document["checks"]["vm"]["timeout_seconds"]
        # tools/libvirt_vm.py keeps 180s for collect/down after the guest wait;
        # tools/verify.py keeps 180s of SIGTERM grace before SIGKILL escalation;
        # the initramfs build that precedes the guest run needs its own margin.
        # The inner wait must also cover the whole guest chain, which since v0.3.0
        # runs two formal models (network-operation and LAN) before the oracle.
        self.assertGreaterEqual(outer, inner + 180 + 180 + 60,
                                f"outer vm timeout {outer}s must cover inner {inner}s + cleanup graces")
        self.assertGreaterEqual(inner, 2400,
                                f"guest runs static+formal+build, so VERIFY_TIMEOUT={inner} "
                                "must not be weakened below 2400s")
        floors = {"static": 900, "formal": 1800}
        for kind, floor in floors.items():
            self.assertGreaterEqual(document["checks"][kind]["timeout_seconds"], floor,
                                    f"checks.{kind} budget must not be weakened below {floor}s")
        self.assertGreaterEqual(document["checks"]["formal"]["timeout_seconds"],
                                document["checks"]["static"]["timeout_seconds"],
                                "the v0.3.0 formal chain must not be budgeted below static")
        plan = json.loads(self.cli("plan", "--config", str(ROOT / "config" / "verification.json")).stdout)
        planned = {item["kind"]: item["timeout_seconds"] for item in plan["checks"]}
        self.assertEqual(planned["vm"], outer)

    def test_production_review_manifest_declares_candidate_version(self):
        manifest = json.loads((ROOT / "config" / "review-manifest.json").read_text(encoding="utf-8"))
        self.assertIn("candidate_version", manifest)
        self.assertRegex(manifest["candidate_version"], r"^\d+\.\d+\.\d+$")
        self.assertEqual(manifest["candidate_receipt"], "artifacts/review/candidate.json")

    def test_live_production_manifest_binding_tracks_release_version(self):
        """The live manifest may pass only when its approvals name the shipping version."""
        manifest = json.loads((ROOT / "config" / "review-manifest.json").read_text(encoding="utf-8"))
        version = (ROOT / "VERSION").read_text(encoding="utf-8").strip()
        summary = verify.evaluate_reviews({"review_policy": {
            "manifest": "config/review-manifest.json", "required_models": [],
            "require_approved": True}})
        self.assertEqual(summary["candidate_version"], manifest["candidate_version"])
        self.assertEqual(summary["release_version"], version)
        if manifest["candidate_version"] != version:
            self.assertEqual(summary["status"], "blocked")
            self.assertIn("candidate_version", summary["reason"])
            self.assertIsNone(summary["candidate"])
        else:
            self.assertNotIn("candidate_version", summary["reason"] or "")

    def test_required_review_models_accept_known_nonempty_subset(self):
        """Any known non-empty subset stays legal; production just picks Flash alone."""
        required = [FLASH, "workbuddy/step-5"]
        self.write_config(required_review_models=required)
        reviews = json.loads(self.manifest.read_text(encoding="utf-8"))["reviews"]
        for review in reviews:
            if review["model"] == "deepseek-official/deepseek-v4-pro":
                review["status"] = "blocked"
        self.write_manifest(reviews)
        plan = self.cli("plan", "--config", str(self.config))
        self.assertEqual(plan.returncode, 0, plan.stderr)
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["review"]["status"], "passed", evidence["review"]["reason"])
        self.assertEqual(evidence["review"]["required_models"], required)
        self.assertEqual(evidence["required_review_models"], required)

    def test_run_writes_ordered_evidence_and_report_reads_it(self):
        marker = self.directory / "order.txt"
        commands = {
            kind: [sys.executable, "-c",
                   f"open({str(marker)!r}, 'a').write('{kind}\\n'); import json; print(json.dumps({(vm_summary() if kind == 'vm' else formal_summary() if kind == 'formal' else {'status':'passed'})!r}))"]
            for kind in ("static", "formal", "build", "vm")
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
                         ["static", "formal", "build", "vm"])
        evidence["environment"]["git_dirty"] = False
        (self.evidence / "evidence.json").write_text(json.dumps(evidence), encoding="utf-8")
        report = self.cli("report", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertEqual(report.returncode, 1, report.stderr)
        self.assertEqual(json.loads(report.stdout)["status"], "blocked")

    def test_required_failure_stops_later_checks_and_fails_closed(self):
        marker = self.directory / "should-not-exist"
        self.write_config({
            "static": [sys.executable, "-c", "raise SystemExit(7)"],
            "formal": [sys.executable, "-c", f"open({str(marker)!r}, 'w').write('bad')"],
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

    def test_formal_counterexamples_are_preserved_in_evidence(self):
        script = "import json; print(json.dumps({'status':'failed','counterexamples':[{'invariant':'demo'}]})); raise SystemExit(1)"
        self.write_config({"formal": [sys.executable, "-c", script]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["counterexamples"], [{"invariant": "demo"}])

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

    def test_review_rejection_missing_model_and_blockers_all_block(self):
        for mutation in ("rejected", "missing", "blockers"):
            with self.subTest(mutation=mutation):
                self.write_config()
                reviews = json.loads(self.manifest.read_text(encoding="utf-8"))["reviews"]
                target = self.required_review(reviews)
                if mutation == "rejected":
                    target["status"] = "rejected"
                elif mutation == "missing":
                    reviews.pop(reviews.index(target))
                else:
                    target["blockers"] = 1
                self.write_manifest(reviews)
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
                self.assertEqual(evidence["status"], "blocked")
                self.assertEqual(evidence["review"]["status"], "blocked")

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

    def test_report_accepts_fresh_clean_evidence(self):
        self.fresh_report_evidence()
        result = self.cli("report", "--config", str(self.config),
                          "--evidence-dir", str(self.evidence))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["status"], "passed")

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

    def test_duplicate_review_models_fail_closed(self):
        self.write_config()
        reviews = json.loads(self.manifest.read_text(encoding="utf-8"))["reviews"]
        reviews.append(dict(reviews[0]))
        self.write_manifest(reviews)
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["status"], "blocked")
        self.assertIn("duplicate", evidence["review"]["reason"])

    def test_illegal_review_status_and_report_paths_fail_closed(self):
        for mutation in ("status", "empty-report", "traversal", "outside-report", "directory", "blockers"):
            with self.subTest(mutation=mutation):
                self.write_config()
                reviews = json.loads(self.manifest.read_text(encoding="utf-8"))["reviews"]
                if mutation == "status":
                    reviews[0]["status"] = "maybe"
                elif mutation == "empty-report":
                    reviews[0]["report"] = ""
                elif mutation == "traversal":
                    reviews[0]["report"] = "../../etc/passwd"
                elif mutation == "outside-report":
                    reviews[0]["report"] = "/etc/passwd"
                elif mutation == "directory":
                    reviews[0]["report"] = str(self.directory)
                else:
                    reviews[0]["blockers"] = -1
                self.write_manifest(reviews)
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
                self.assertEqual(evidence["status"], "blocked")

    def test_illegal_status_blocks_even_when_approval_not_required(self):
        self.write_config()
        document = json.loads(self.config.read_text(encoding="utf-8"))
        document["review_policy"]["require_approved"] = False
        self.config.write_text(json.dumps(document), encoding="utf-8")
        reviews = json.loads(self.manifest.read_text(encoding="utf-8"))["reviews"]
        reviews[0]["status"] = "maybe"
        self.write_manifest(reviews)
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("require_approved", result.stderr)

    def test_pending_reviewer_and_missing_anchor_fail_closed(self):
        for mutation in ("reviewer", "anchor"):
            with self.subTest(mutation=mutation):
                self.write_config()
                reviews = json.loads(self.manifest.read_text(encoding="utf-8"))["reviews"]
                if mutation == "reviewer":
                    reviews[0]["reviewer"] = "pending"
                else:
                    reviews[0]["report"] = str(self.directory / "review.md") + "#missing"
                self.write_manifest(reviews)
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
                self.assertEqual(evidence["status"], "blocked")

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

    def test_formal_requires_complete_passing_signature(self):
        valid = formal_summary()
        variants = [
            {"status": "passed"},
            {**valid, "method": "smoke test"},
            {**valid, "coverage": {"outcome_vectors": 1, "transitions": 1,
                                   "differential": {"enabled": True, "vectors": 1, "mismatches": 0}}},
            {**valid, "coverage": {**valid["coverage"], "differential": {"enabled": False, "vectors": 1296, "mismatches": 0}}},
            {**valid, "invariants": {"required_failure_stops_execution": True}},
        ]
        for signature in variants:
            with self.subTest(signature=signature):
                self.write_config({"formal": [sys.executable, "-c", f"import json; print(json.dumps({signature!r}))"]})
                result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
                self.assertNotEqual(result.returncode, 0)
                evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
                self.assertIn(evidence["checks"][1]["status"], ("blocked", "failed"))

    def test_formal_minimal_forgery_is_rejected(self):
        forged = {"status": "passed", "counterexamples": []}
        self.write_config({"formal": [sys.executable, "-c", f"import json; print(json.dumps({forged!r}))"]})
        result = self.cli("run", "--config", str(self.config), "--evidence-dir", str(self.evidence))
        self.assertNotEqual(result.returncode, 0)
        evidence = json.loads((self.evidence / "evidence.json").read_text(encoding="utf-8"))
        self.assertEqual(evidence["checks"][1]["status"], "blocked")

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
        for mutation in ("valid", "mask", "completed", "partial", "hash", "stage_exit", "stage_bool", "command",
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

    def version_label(self, candidate_version):
        """Anchor prefix that names the approved release, e.g. 0.2.0 -> v020-."""
        core = candidate_version if isinstance(candidate_version, str) else "0.0.0"
        core = core.split("-", 1)[0].split("+", 1)[0]
        return "v" + core.replace(".", "") + "-"

    def production_review(self, commit, diff, candidate_version=PRODUCTION_VERSION,
                          report=None, anchor=None, report_body=None):
        """Evaluate the fixed manifest path in an isolated production-shaped root."""
        root = self.directory / "production"
        config = root / "config"
        config.mkdir(parents=True, exist_ok=True)
        (root / "VERSION").write_text(PRODUCTION_VERSION + "\n", encoding="utf-8")
        label = self.version_label(candidate_version or "0.0.0")
        report_path = report or f"docs/research/v{candidate_version}-review-record.md"
        report_anchor = anchor if anchor is not None else f"{label}step5"
        report_target = root / report_path
        report_target.parent.mkdir(parents=True, exist_ok=True)
        body = report_body if report_body is not None else (
            f"## {label}step5\n\napproved by step-5\n")
        report_target.write_text(body, encoding="utf-8")
        manifest = config / "review-manifest.json"
        manifest.write_text(json.dumps({
            "schema_version": 1,
            "candidate_version": candidate_version,
            "candidate_receipt": "artifacts/review/candidate.json",
            "reviews": [{
                "model": "workbuddy/step-5", "reviewer": "reviewer",
                "status": "approved", "blockers": 0,
                "report": f"{report_path}#{report_anchor}" if report_anchor else report_path,
            }],
        }), encoding="utf-8")
        receipt = root / "artifacts" / "review" / "candidate.json"
        receipt.parent.mkdir(parents=True, exist_ok=True)
        receipt.write_text(json.dumps({
            "schema_version": 1, "commit": commit, "diff_sha256": diff,
            "created_at": "2026-01-01T00:00:00+00:00",
        }), encoding="utf-8")
        document = {"review_policy": {"manifest": "config/review-manifest.json",
                                      "required_models": [], "require_approved": True}}
        return root, document

    def git_result(self, stdout):
        return subprocess.CompletedProcess([], 0, stdout=stdout, stderr=b"")

    def evaluate_candidate(self, commit, diff, head=None, dirty=b"", actual_diff=b"candidate diff\n",
                           candidate_version=PRODUCTION_VERSION, report=None, anchor=None,
                           report_body=None):
        root, document = self.production_review(commit, diff, candidate_version,
                                                report=report, anchor=anchor,
                                                report_body=report_body)
        responses = {
            ("rev-parse", "HEAD"): self.git_result((head or commit).encode("ascii")),
            ("status", "--porcelain", "--untracked-files=all"): self.git_result(dirty),
        }
        self.git_commands = []
        def run(command, **kwargs):
            self.git_commands.append(command)
            if command[1] == "show":
                return self.git_result(actual_diff)
            return responses[tuple(command[1:])]
        with mock.patch.object(verify, "ROOT", root), mock.patch.object(verify.subprocess, "run", side_effect=run):
            return verify.evaluate_reviews(document)

    def test_production_review_candidate_valid_clean_head_and_diff(self):
        commit = "a" * 40
        diff = b"candidate diff\n"
        summary = self.evaluate_candidate(commit, hashlib.sha256(diff).hexdigest(), actual_diff=diff)
        self.assertEqual(summary["status"], "passed", summary["reason"])
        self.assertEqual(summary["candidate_version"], PRODUCTION_VERSION)
        self.assertEqual(summary["release_version"], PRODUCTION_VERSION)
        self.assertEqual(summary["candidate_validation"]["actual_diff_sha256"], hashlib.sha256(diff).hexdigest())
        self.assertFalse(summary["candidate_validation"]["dirty"])
        diff_command = next(command for command in self.git_commands if command[1] == "show")
        self.assertEqual(diff_command[7:], [
            "--", ".", ":(exclude)config/review-manifest.json",
            ":(exclude)docs/product/v0.1.0-release-record.md",
            ":(exclude)docs/research/v0.1.0-review-record.md",
        ])

    def test_production_review_candidate_rejects_stale_commit(self):
        commit = "a" * 40
        summary = self.evaluate_candidate(commit, hashlib.sha256(b"candidate diff\n").hexdigest(), head="b" * 40)
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("stale", summary["reason"])

    def test_production_review_candidate_rejects_dirty_worktree(self):
        commit = "a" * 40
        summary = self.evaluate_candidate(commit, hashlib.sha256(b"candidate diff\n").hexdigest(),
                                          dirty=b"?? untracked-evidence\n")
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("clean worktree", summary["reason"])
        self.assertTrue(summary["candidate_validation"]["dirty"])

    def test_production_review_candidate_rejects_diff_mismatch(self):
        summary = self.evaluate_candidate("a" * 40, "0" * 64, actual_diff=b"different diff\n")
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("diff SHA-256", summary["reason"])

    def test_stale_candidate_version_blocks_before_candidate_identity(self):
        """Approvals for an older release must not sign the current candidate."""
        for version in ("0.1.0", "0.3.0", "1.0.0"):
            with self.subTest(candidate_version=version):
                commit = "a" * 40
                diff = b"candidate diff\n"
                summary = self.evaluate_candidate(commit, hashlib.sha256(diff).hexdigest(),
                                                  actual_diff=diff, candidate_version=version)
                self.assertEqual(summary["status"], "blocked")
                self.assertIn("candidate_version", summary["reason"])
                self.assertIn(version, summary["reason"])
                self.assertIn(PRODUCTION_VERSION, summary["reason"])
                self.assertIsNone(summary["candidate"])
                self.assertIsNone(summary["candidate_validation"])

    def test_review_report_path_and_anchor_must_name_candidate_version(self):
        """The approved version must appear in both the report path and the anchor."""
        commit = "a" * 40
        diff = b"candidate diff\n"
        digest = hashlib.sha256(diff).hexdigest()

        valid = self.evaluate_candidate(commit, digest, actual_diff=diff)
        self.assertEqual(valid["status"], "passed", valid["reason"])
        self.assertEqual(valid["version_anchor_label"], "v020-")

        mutations = {
            "old-report-path": {"report": "docs/research/v0.1.0-review-record.md",
                                "anchor": "v020-step5"},
            "old-anchor": {"report": None, "anchor": "v010-step5"},
            "missing-anchor": {"report": None, "anchor": ""},
            "bare-anchor": {"report": None, "anchor": "step5"},
            "other-version-anchor": {"report": None, "anchor": "v030-step5"},
        }
        for name, override in mutations.items():
            with self.subTest(mutation=name):
                anchor = override["anchor"]
                body = "# review\n\n## step5\n\napproved\n"
                if anchor:
                    body = f"# review\n\n## {anchor}\n\napproved\n"
                summary = self.evaluate_candidate(
                    commit, digest, actual_diff=diff, report=override["report"],
                    anchor=anchor, report_body=body)
                self.assertEqual(summary["status"], "blocked", name)
                if name == "old-report-path":
                    self.assertIn("report path", summary["reason"])
                    self.assertIn("v0.2.0", summary["reason"])
                elif name == "old-anchor":
                    self.assertIn("anchor must start with v020-", summary["reason"])
                    self.assertIn("v0.2.0", summary["reason"])
                elif name == "missing-anchor":
                    self.assertIn("anchor", summary["reason"])
                else:
                    self.assertIn("anchor", summary["reason"])

    def test_bumping_candidate_version_alone_cannot_reuse_older_approvals(self):
        """Reproduces M-C: a manifest editing only candidate_version must stay blocked."""
        commit = "a" * 40
        diff = b"candidate diff\n"
        root, document = self.production_review(
            commit, hashlib.sha256(diff).hexdigest(), candidate_version="0.1.0",
            report="docs/research/v0.1.0-review-record.md", anchor="v010-step5",
            report_body="# review\n\n## v010-step5\n\napproved for 0.1.0\n")
        path = root / "config" / "review-manifest.json"
        manifest = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(manifest["reviews"][0]["report"],
                         "docs/research/v0.1.0-review-record.md#v010-step5")
        manifest["candidate_version"] = PRODUCTION_VERSION
        path.write_text(json.dumps(manifest), encoding="utf-8")
        responses = {
            ("rev-parse", "HEAD"): self.git_result(commit.encode("ascii")),
            ("status", "--porcelain", "--untracked-files=all"): self.git_result(b""),
        }

        def run(command, **kwargs):
            if command[1] == "show":
                return self.git_result(diff)
            return responses[tuple(command[1:])]

        with mock.patch.object(verify, "ROOT", root), \
                mock.patch.object(verify.subprocess, "run", side_effect=run):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertEqual(summary["candidate_version"], PRODUCTION_VERSION)
        self.assertEqual(summary["release_version"], PRODUCTION_VERSION)
        self.assertIn("report path", summary["reason"])
        self.assertIn("v0.2.0", summary["reason"])

    def test_version_anchor_label_is_derived_from_candidate_version(self):
        for version, label in (("0.2.0", "v020-"), ("0.1.0", "v010-"),
                               ("1.10.3", "v1103-"), ("0.2.0-rc.1", "v020-")):
            with self.subTest(version=version, label=label):
                self.assertEqual(verify._version_anchor_label(version), label)

    def test_version_binding_rejects_lookalike_version_tokens_in_report_path(self):
        """A longer/looser token such as v0.2.01 must not satisfy the v0.2.0 binding."""
        commit = "a" * 40
        diff = b"candidate diff\n"
        for report in ("docs/research/v0.2.01-review-record.md",
                       "docs/research/v00.2.0-review-record.md",
                       "docs/research/review-record-v0.2.0x.md"):
            with self.subTest(report=report):
                summary = self.evaluate_candidate(
                    commit, hashlib.sha256(diff).hexdigest(), actual_diff=diff,
                    report=report, anchor="v020-step5",
                    report_body="# review\n\n## v020-step5\n\napproved\n")
                self.assertEqual(summary["status"], "blocked")
                self.assertIn("report path", summary["reason"])

    def test_version_bound_anchor_must_still_exist_in_the_report(self):
        """A v020- prefixed anchor is necessary but not sufficient; it must resolve."""
        commit = "a" * 40
        diff = b"candidate diff\n"
        summary = self.evaluate_candidate(
            commit, hashlib.sha256(diff).hexdigest(), actual_diff=diff,
            anchor="v020-absent", report_body="# review\n\n## v020-step5\n\napproved\n")
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("anchor is missing", summary["reason"])

    def test_missing_or_malformed_candidate_version_fails_closed(self):
        for candidate_version in (None, "", "0.2", "0.2.0.1", "v0.2.0", 2, True, ["0.2.0"]):
            with self.subTest(candidate_version=candidate_version):
                commit = "a" * 40
                diff = b"candidate diff\n"
                summary = self.evaluate_candidate(commit, hashlib.sha256(diff).hexdigest(),
                                                  actual_diff=diff, candidate_version=candidate_version)
                self.assertEqual(summary["status"], "blocked")
                self.assertIn("candidate_version", summary["reason"])

    def test_older_approved_manifest_cannot_pass_newer_release(self):
        """A v0.1.0 approved manifest stays blocked while VERSION is v0.2.0."""
        root, document = self.production_review("a" * 40, "0" * 64, candidate_version="0.1.0")
        self.assertEqual((root / "VERSION").read_text(encoding="utf-8").strip(), PRODUCTION_VERSION)
        with mock.patch.object(verify, "ROOT", root):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertEqual(summary["candidate_version"], "0.1.0")
        self.assertEqual(summary["release_version"], PRODUCTION_VERSION)
        self.assertIn("stale", summary["reason"])

    def test_unreadable_version_file_blocks_review(self):
        root, document = self.production_review("a" * 40, "0" * 64)
        (root / "VERSION").unlink()
        with mock.patch.object(verify, "ROOT", root):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("VERSION", summary["reason"])

    def test_malformed_release_version_blocks_review(self):
        root, document = self.production_review("a" * 40, "0" * 64)
        (root / "VERSION").write_text("not-a-version\n", encoding="utf-8")
        with mock.patch.object(verify, "ROOT", root):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("semver", summary["reason"])

    def test_production_review_candidate_rejects_malformed_receipt(self):
        for receipt in ({}, {"commit": "HEAD", "diff_sha256": "0" * 64},
                        {"commit": "a" * 40, "diff_sha256": "not-a-digest"}):
            with self.subTest(receipt=receipt):
                root, document = self.production_review("a" * 40, "0" * 64)
                path = root / "artifacts" / "review" / "candidate.json"
                value = json.loads(path.read_text(encoding="utf-8"))
                value.update(receipt)
                path.write_text(json.dumps(value), encoding="utf-8")
                with mock.patch.object(verify, "ROOT", root):
                    summary = verify.evaluate_reviews(document)
                self.assertEqual(summary["status"], "blocked")
                self.assertIn("candidate", summary["reason"])

    def test_production_review_candidate_receipt_is_required(self):
        root, document = self.production_review("a" * 40, "0" * 64)
        (root / "artifacts" / "review" / "candidate.json").unlink()
        with mock.patch.object(verify, "ROOT", root):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("receipt", summary["reason"])

    def test_production_review_manifest_requires_fixed_candidate_receipt(self):
        root, document = self.production_review("a" * 40, "0" * 64)
        path = root / "config" / "review-manifest.json"
        value = json.loads(path.read_text(encoding="utf-8"))
        value["candidate_receipt"] = "artifacts/other.json"
        path.write_text(json.dumps(value), encoding="utf-8")
        with mock.patch.object(verify, "ROOT", root):
            summary = verify.evaluate_reviews(document)
        self.assertEqual(summary["status"], "blocked")
        self.assertIn("candidate_receipt", summary["reason"])

    def test_test_manifest_override_does_not_require_candidate(self):
        self.write_config()
        with mock.patch.object(verify, "ROOT", ROOT):
            summary = verify.evaluate_reviews({
                "review_policy": {"manifest": str(self.manifest), "required_models": [],
                                  "require_approved": True},
            })
        self.assertEqual(summary["status"], "passed", summary["reason"])
        self.assertIsNone(summary["candidate"])
        self.assertIsNone(summary["candidate_version"])
        self.assertIsNone(summary["release_version"])

    def test_invalid_required_review_subsets_are_rejected_by_plan(self):
        flash = "deepseek-official/deepseek-flash"
        minimax = "workbuddy/minimax-m4"
        pro = "deepseek-official/deepseek-v4-pro"
        mutations = ("empty", "unknown", "not-known", "policy-mismatch", "duplicate-required")
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                self.write_config()
                document = json.loads(self.config.read_text(encoding="utf-8"))
                if mutation == "empty":
                    document["required_review_models"] = []
                    document["review_policy"]["required_models"] = []
                elif mutation == "unknown":
                    document["required_review_models"] = ["other/model"]
                    document["review_policy"]["required_models"] = ["other/model"]
                elif mutation == "not-known":
                    document["models"]["independent_review"] = [
                        route for route in document["models"]["independent_review"]
                        if f"{route['provider']}/{route['model']}" != pro
                    ]
                    document["required_review_models"] = [pro]
                    document["review_policy"]["required_models"] = [pro]
                elif mutation == "policy-mismatch":
                    document["required_review_models"] = [flash]
                    document["review_policy"]["required_models"] = [flash, minimax]
                else:
                    document["required_review_models"] = [flash, flash]
                    document["review_policy"]["required_models"] = [flash]
                self.config.write_text(json.dumps(document), encoding="utf-8")
                result = self.cli("plan", "--config", str(self.config))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("required_review_models", result.stderr)

    def test_invalid_review_contract_is_rejected_by_plan(self):
        document = json.loads(self.config.read_text(encoding="utf-8"))
        document["required_review_models"] = ["wrong/model"]
        self.config.write_text(json.dumps(document), encoding="utf-8")
        result = self.cli("plan", "--config", str(self.config))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("required_review_models", result.stderr)


if __name__ == "__main__":
    unittest.main()
