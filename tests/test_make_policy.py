"""Makefile public targets, dependency graph, and thin wrapper contract."""

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

# Budget contract shared by mk/common.mk (inner guest wait), mk/vm.mk (the value
# actually handed to the VM helper) and config/verification.json (outer limit).
# tools/libvirt_vm.py reserves a 180s cleanup grace after the guest wait and
# tools/verify.py allows 180s of SIGTERM grace before escalating to SIGKILL, so
# the outer limit must cover the guest run, the graceful cleanup and the
# initramfs build that precede it.  See docs/verification-orchestration.md §3.
INNER_GUEST_FLOOR_SECONDS = 2400
CLEANUP_GRACE_SECONDS = 180
OUTER_ESCALATION_GRACE_SECONDS = 180
INITRAMFS_BUILD_ALLOWANCE_SECONDS = 60
OUTER_FLOOR_SECONDS = {"static": 900, "integration": 1800, "build": 120}


def budget_violations(checks, inner_seconds):
    """Return named violations of the inner/outer VM timeout budget.

    The inner wait must cover the guest stages (static + integration + build) and the
    outer limit must let that wait expire and its cleanup finish before the
    orchestrator starts killing process groups.  An outer limit at or below the
    inner wait turns a slow guest into an unobservable kill instead of a named
    timeout with preserved evidence, which is exactly how N-1 failed.
    """
    violations = []
    vm_outer = checks.get("vm", {}).get("timeout_seconds")
    required = (inner_seconds + CLEANUP_GRACE_SECONDS + OUTER_ESCALATION_GRACE_SECONDS
                + INITRAMFS_BUILD_ALLOWANCE_SECONDS)
    if not isinstance(vm_outer, (int, float)) or isinstance(vm_outer, bool):
        violations.append("checks.vm.timeout_seconds must be a number")
    elif vm_outer < required:
        violations.append(
            f"checks.vm.timeout_seconds={vm_outer} must be >= {required} "
            f"(inner {inner_seconds}s + cleanup {CLEANUP_GRACE_SECONDS}s "
            f"+ escalation {OUTER_ESCALATION_GRACE_SECONDS}s "
            f"+ initramfs {INITRAMFS_BUILD_ALLOWANCE_SECONDS}s)")
    if inner_seconds < INNER_GUEST_FLOOR_SECONDS:
        violations.append(
            f"inner VERIFY_TIMEOUT={inner_seconds} must be >= {INNER_GUEST_FLOOR_SECONDS}s "
            "for the guest static+integration+build stages")
    for kind, floor in OUTER_FLOOR_SECONDS.items():
        value = checks.get(kind, {}).get("timeout_seconds")
        if not isinstance(value, (int, float)) or isinstance(value, bool):
            violations.append(f"checks.{kind}.timeout_seconds must be a number")
        elif value < floor:
            violations.append(f"checks.{kind}.timeout_seconds={value} must be >= {floor}s")
    return violations


def makefile_inner_timeout(root=ROOT):
    """Inner guest wait as the Makefile actually hands it to the VM helper."""
    result = subprocess.run(
        ["make", "-n", "verify-vm", "VERIFY_VM_BOOT=kernel",
         "VERIFY_VM_KERNEL=/boot/vmlinuz", f"VERIFY_VM_INITRAMFS=/boot/initramfs.img",
         "VERIFY_VM_SERIAL_LOG=/tmp/loimi-budget-serial.log"],
        cwd=root, env=isolated_env(), text=True, capture_output=True, check=False,
    )
    if result.returncode != 0:
        raise AssertionError(result.stderr + result.stdout)
    matches = re.findall(r'--timeout-seconds "?(\d+)"?', result.stdout)
    if not matches:
        raise AssertionError("verify-vm does not pass --timeout-seconds: " + result.stdout)
    return int(matches[-1])


def isolated_env(env=None):
    source = dict(os.environ if env is None else env)
    for key in ("MAKEFLAGS", "MFLAGS", "MAKELEVEL", "VERIFY_RUN_ID"):
        source.pop(key, None)
    return source


class MakePolicyTests(unittest.TestCase):
    def make(self, *arguments):
        return subprocess.run(["make", *arguments], cwd=ROOT, env=isolated_env(),
                              text=True, capture_output=True, check=False)

    def test_public_completion_and_internal_targets(self):
        result = self.make("-pRn")
        self.assertEqual(result.returncode, 0, result.stderr)
        names = set(re.findall(r"^([a-z][a-z0-9-]*):", result.stdout, re.MULTILINE))
        expected = set("help help-all build test check accept verify verify-all "
                       "version major minor patch dev release clean".split())
        self.assertEqual(names, expected)
        # Zsh scans literal rules, independently of Make’s .PHONY database.
        source = (ROOT / "Makefile").read_text(encoding="utf-8")
        rules = re.findall(r"^([a-z][a-z0-9 -]*):", source, re.MULTILINE)
        self.assertEqual(expected, set(" ".join(rules).split()))
        self.assertEqual(self.make("-n", "product-test").returncode, 0)
        plan = self.make("-n", "test")
        self.assertEqual(plan.returncode, 0, plan.stderr)
        self.assertIn("-p loimi-core -p loimi", plan.stdout)
        self.assertIn("isolated_pd_routes", plan.stdout)
        self.assertNotIn("--test network_config", plan.stdout)

    def test_verify_all_help_describes_all_five_layers(self):
        result = self.make("help-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(
            "make verify-all        Run generic, version, product, WebUI and 3-VM verification",
            result.stdout,
        )

    def test_verify_all_orders_all_five_layers(self):
        result = self.make("-n", "verify-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        layers = (
            "verify.py run",                    # generic
            "tools/version.py --root . check",  # version
            "cargo test --locked -p loimi-core -p loimi",
            "python3 tools/parallel_tests.py -s tests/webui -v",  # WebUI
            "python3 tools/parallel_tests.py -s tests/product_vm -p 'test_*.py' -v",  # 3-VM product
        )
        positions = []
        for layer in layers:
            with self.subTest(layer=layer):
                self.assertIn(layer, result.stdout)
                positions.append(result.stdout.index(layer))
        self.assertEqual(positions, sorted(positions))

    def test_short_help_lists_daily_commands(self):
        overview = self.make("help")
        self.assertEqual(overview.returncode, 0, overview.stderr)
        self.assertLessEqual(len(overview.stdout.splitlines()), 12)
        for target in ("build", "test", "check", "accept", "verify-all", "release", "help-all"):
            self.assertIn(target, overview.stdout.split())

    def test_help_discovers_every_verification_domain(self):
        result = self.make("help-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        for target in ("verify", "verify-plan", "verify-static", "verify-integration",
                       "verify-build", "verify-vm", "verify-vm-down", "verify-policy", "verify-report", "clean"):
            self.assertIn(target, result.stdout)
        for variable in ("VERIFY_VM_BOOT", "VERIFY_VM_IMAGE", "VERIFY_VM_KERNEL",
                         "VERIFY_VM_INITRAMFS", "VERIFY_VM_SERIAL_LOG", "VERIFY_VM_STATE_DIR"):
            self.assertIn(variable, result.stdout)

    def test_verify_plan_is_json_with_required_domains(self):
        result = self.make("verify-plan")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(result.stdout.startswith("{"), repr(result.stdout[:200]) + repr(result.stderr))
        plan = json.loads(result.stdout)
        self.assertEqual(plan["order"], ["static", "integration", "build", "vm"])
        self.assertTrue(all(check["required"] for check in plan["checks"]))

    def test_verify_dependency_graph_plans_before_running(self):
        result = self.make("-n", "verify")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertLess(result.stdout.index("check_policy.py"), result.stdout.index("verify.py plan"))
        self.assertLess(result.stdout.index("verify.py plan"), result.stdout.index("verify.py run"))

    def test_local_static_integration_build_graphs_are_executable(self):
        for target in ("verify-static", "verify-integration", "verify-build", "verify-policy", "verify-docs"):
            with self.subTest(target=target):
                result = self.make("-n", target)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)

    def test_direct_kernel_vm_graph_uses_no_disk_or_guest_agent(self):
        result = self.make("-n", "verify-vm", "VERIFY_VM_BOOT=kernel",
                           "VERIFY_VM_KERNEL=/boot/vmlinuz", "VERIFY_VM_INITRAMFS=/boot/initramfs",
                           "VERIFY_VM_SERIAL_LOG=/tmp/loimi-serial.log")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--boot-mode direct", result.stdout)
        self.assertIn('--kernel "/boot/vmlinuz"', result.stdout)
        self.assertIn('--initramfs "/boot/initramfs"', result.stdout)
        self.assertNotIn("vol-create-as", result.stdout)
        self.assertNotIn("--pool", result.stdout)

    def test_image_mode_missing_image_fails_before_preflight(self):
        result = self.make("verify-vm", "VERIFY_VM_BOOT=image", "VERIFY_VM_IMAGE=")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("VERIFY_VM_IMAGE", result.stderr)
        self.assertNotIn("libvirt_vm.py preflight", result.stdout)

    def test_clean_runs_vm_down_before_removing_evidence(self):
        result = self.make("-n", "clean")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("clean_verification.py", result.stdout)
        self.assertNotIn("rm -rf", result.stdout)

    def test_vm_down_if_present_is_safe_without_receipt(self):
        with tempfile.TemporaryDirectory() as temporary:
            result = subprocess.run(
                [sys.executable, str(ROOT / "tools" / "libvirt_vm.py"), "down",
                 "--name", "loimi-test", "--uri", "qemu:///system", "--if-present",
                 "--state-dir", temporary], cwd=ROOT, text=True, capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["status"], "passed")

    def test_clean_preserves_evidence_when_vm_down_is_unavailable(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            # Never run a destructive recipe in the real checkout. Exercise the
            # actual receipt discovery path even with a repo-local TMPDIR.
            for name in ("Makefile", "mk", "tools"):
                (directory / name).symlink_to(ROOT / name)
            evidence = directory / "evidence"
            evidence.mkdir()
            state = evidence / "loimi-test-vm-state"
            state.mkdir()
            (evidence / "keep.txt").write_text("keep", encoding="utf-8")
            (state / "loimi-test.json").write_text(json.dumps({
                "schema_version": 1, "task": "loimi-verification", "name": "loimi-test",
                "uri": "qemu:///system", "boot_mode": "direct", "resources_created": True,
                "domain_created": True, "domain_uuid": "11111111-2222-3333-4444-555555555555",
            }), encoding="utf-8")
            bindir = directory / "bin"
            bindir.mkdir()
            os.symlink("/usr/bin/make", bindir / "make")
            os.symlink(sys.executable, bindir / "python3")
            env = dict(os.environ, PATH=str(bindir))
            result = subprocess.run(
                ["make", "clean", "VERIFY_VM_NAME=loimi-test", "VERIFY_VM_STATE_DIR=" + str(state),
                 "VERIFY_EVIDENCE_DIR=" + str(evidence)],
                cwd=directory, env=env, text=True, capture_output=True, check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("receipt cleanup failed", result.stderr)
            self.assertTrue((evidence / "keep.txt").exists())
            self.assertTrue((state / "loimi-test.json").exists())

    def test_vm_collect_if_present_is_safe_without_receipt(self):
        with tempfile.TemporaryDirectory() as temporary:
            result = subprocess.run(
                [sys.executable, str(ROOT / "tools" / "libvirt_vm.py"), "collect",
                 "--name", "loimi-test", "--uri", "qemu:///system", "--if-present",
                 "--state-dir", temporary, "--evidence-dir", str(Path(temporary) / "evidence")],
                cwd=ROOT, env=isolated_env(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["status"], "passed")

    def test_vm_lifecycle_is_one_shell_and_cleans_after_run_failure(self):
        for marker in (0, 7):
            with self.subTest(marker=marker), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                bindir = directory / "bin"
                bindir.mkdir()
                kernel = directory / "vmlinuz"
                initramfs = directory / "initramfs"
                kernel.write_bytes(b"kernel")
                initramfs.write_bytes(b"initramfs")
                state = directory / "state"
                serial = directory / "serial.log"
                evidence = directory / "evidence"
                log = directory / "virsh.log"
                fake = bindir / "virsh"
                fake.write_text(f"""#!{sys.executable}
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with open({str(log)!r}, 'a') as stream:
    stream.write(json.dumps(args) + '\\n')
state = Path(os.environ['FAKE_STATE'])
gone = Path(os.environ['FAKE_STATE'] + '.gone')
started = Path(os.environ['FAKE_STATE'] + '.started')
if 'define' in args:
    gone.unlink(missing_ok=True)
    started.touch()
    document = json.loads(state.read_text())
    document['domain_uuid'] = '11111111-2222-3333-4444-555555555555'
    document['resources_created'] = True
    state.write_text(json.dumps(document))
elif 'start' in args:
    exit_code = os.environ['FAKE_EXIT']
    if exit_code == '0':
        text = 'LOIMI_STAGE_STATIC_EXIT=0\\nLOIMI_STAGE_INTEGRATION_EXIT=0\\nLOIMI_STAGE_BUILD_EXIT=0\\nLOIMI_VM_RESULT=0\\n'
    else:
        text = 'LOIMI_STAGE_STATIC_EXIT=1\\nLOIMI_STAGE_INTEGRATION_EXIT=1\\nLOIMI_STAGE_BUILD_EXIT=1\\nLOIMI_VM_RESULT=7\\n'
    Path(os.environ['FAKE_SERIAL']).write_text(text)
elif 'dominfo' in args:
    if gone.exists() or not started.exists():
        print('Domain not found', file=sys.stderr)
        raise SystemExit(1)
    print('Name: loimi-test\\nState: running\\nUUID: 11111111-2222-3333-4444-555555555555')
elif 'dumpxml' in args:
    print('<domain/>')
elif 'undefine' in args:
    gone.touch()
    started.unlink(missing_ok=True)
    print('deleted')
elif 'list' in args:
    if '--name' in args and started.exists() and not gone.exists():
        print('loimi-test')
else:
    print('ok')
""", encoding="utf-8")
                fake.chmod(0o755)
                env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}",
                           FAKE_STATE=str(state / "loimi-test.json"), FAKE_SERIAL=str(serial),
                           FAKE_EXIT=str(marker))
                result = subprocess.run(
                    ["make", "verify-vm", "VERIFY_VM_BOOT=kernel", "VERIFY_VM_NAME=loimi-test",
                     f"VERIFY_VM_KERNEL={kernel}", f"VERIFY_VM_INITRAMFS={initramfs}",
                     f"VERIFY_VM_SERIAL_LOG={serial}", f"VERIFY_VM_STATE_DIR={state}",
                     f"VERIFY_VM_EVIDENCE_DIR={evidence}"],
                    cwd=ROOT, env=isolated_env(env), text=True, capture_output=True, check=False,
                )
                summary = json.loads(result.stdout)
                self.assertEqual(summary["kernel"], str(kernel.resolve()))
                self.assertEqual(summary["initramfs"], str(initramfs.resolve()))
                self.assertEqual(len(summary["kernel_sha256"]), 64)
                self.assertEqual(len(summary["initramfs_sha256"]), 64)
                self.assertFalse(summary["partial_cleanup"])
                self.assertTrue(summary["cleanup"]["completed"])
                self.assertEqual(summary["stages"]["down"]["postcheck"], "passed")
                if marker == 0:
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertTrue((evidence / "loimi-test" / "serial.log").is_file())
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("Error 1", result.stderr)
                    self.assertEqual((evidence / "loimi-test" / "serial.log").read_text(encoding="utf-8"),
                                     "LOIMI_STAGE_STATIC_EXIT=1\nLOIMI_STAGE_INTEGRATION_EXIT=1\nLOIMI_STAGE_BUILD_EXIT=1\nLOIMI_VM_RESULT=7\n")
                self.assertFalse((state / "loimi-test.json").exists())
                calls = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
                positions = {name: next(index for index, call in enumerate(calls) if name in call)
                             for name in ("define", "start", "dumpxml", "undefine")}
                self.assertLess(positions["define"], positions["start"])
                self.assertLess(positions["start"], positions["dumpxml"])
                self.assertLess(positions["dumpxml"], positions["undefine"])

    def test_independent_suites_can_overlap(self):
        with tempfile.TemporaryDirectory() as tmp:
            barrier = Path(tmp) / "barrier.py"
            barrier.write_text("import sys, time, pathlib\n"
                               "root = pathlib.Path(__file__).parent\n"
                               "(root / sys.argv[1]).touch()\n"
                               "for _ in range(200):\n"
                               "    if (root / sys.argv[2]).exists(): break\n"
                               "    time.sleep(.01)\n"
                               "else: sys.exit(1)\n")
            result = self.make("-j2", "verify-integration",
                               f"PYTHON=python3 {barrier} python rust",
                               f"CARGO=python3 {barrier} rust python")
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_version_workflow(self):
        self.assertIn("tools/version.py --root . status", self.make("-n", "version").stdout)
        for part in ("major", "minor", "patch", "dev"):
            steps = self.make("-n", part).stdout
            self.assertLess(steps.index(f"bump {part} --commit"), steps.index("tools/review_candidate.py --root ."))
        for old in ("bump", "version-show", "version-bump"):
            self.assertNotEqual(self.make("-n", old).returncode, 0)

    def test_mutating_targets_are_exclusive(self):
        for target in ("major", "minor", "patch", "dev", "review-candidate", "clean", "release"):
            result = self.make("-n", target, "verify")
            self.assertNotEqual(result.returncode, 0, target)
            self.assertIn("standalone", result.stderr)

    def test_integration_runs_both_contract_suites(self):
        result = self.make("-n", "verify-integration")
        self.assertEqual(result.returncode, 0, result.stderr)
        for suite in ("tests/lan_contract", "tests/contracts/Cargo.toml", "network_contract"):
            self.assertIn(suite, result.stdout)

    def test_wrapper_help_shows_make_help(self):
        result = subprocess.run(
            ["bash", str(ROOT / "scripts" / "verify-all.sh"), "--help"],
            cwd=ROOT, env=isolated_env(), text=True, capture_output=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Loimi verification targets", result.stdout)

    def test_kernel_mode_builds_default_initramfs_from_harness_source(self):
        result = self.make("-n", "verify-vm", "VERIFY_VM_BOOT=kernel",
                           "VERIFY_VM_KERNEL=/boot/vmlinuz")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("harness/vm/build_initramfs.py", result.stdout)
        self.assertIn("artifacts/vm/initramfs-", result.stdout)

    def test_default_kernel_session_entry_is_discoverable(self):
        result = self.make("-n", "verify-vm")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("qemu:///session", result.stdout)
        self.assertIn("/usr/lib/modules/", result.stdout)
        self.assertIn("VERIFY_VM_KERNEL must name", result.stdout)

    def test_missing_default_kernel_fails_before_initramfs_build(self):
        result = self.make("verify-vm", "VERIFY_VM_KERNEL=/definitely/missing/kernel")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("VERIFY_VM_KERNEL", result.stderr)
        self.assertNotIn("build_initramfs.py", result.stdout)

    def test_each_make_invocation_has_unique_default_run_paths(self):
        first = self.make("-n", "verify-vm")
        second = self.make("-n", "verify-vm")
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertNotEqual(first.stdout, second.stdout)
        self.assertIn("initramfs-", first.stdout)

    def test_verify_all_is_a_thin_forwarding_wrapper(self):
        result = subprocess.run(
            ["bash", str(ROOT / "scripts" / "verify-all.sh"), "-n"],
            cwd=ROOT, env=isolated_env(), text=True, capture_output=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertLess(result.stdout.index("check_policy.py"), result.stdout.index("verify.py plan"))
        self.assertLess(result.stdout.index("verify.py plan"), result.stdout.index("verify.py run"))

    def test_vm_inner_guest_wait_covers_all_three_guest_stages(self):
        inner = makefile_inner_timeout()
        self.assertGreaterEqual(
            inner, INNER_GUEST_FLOOR_SECONDS,
            f"guest runs static+integration+build, so VERIFY_TIMEOUT={inner} "
            f"cannot be below {INNER_GUEST_FLOOR_SECONDS}s")

    def test_outer_production_budget_covers_inner_wait_and_cleanup(self):
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        violations = budget_violations(document["checks"], makefile_inner_timeout())
        self.assertEqual(violations, [], "; ".join(violations))

    def test_outer_vm_budget_is_strictly_larger_than_inner_wait(self):
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        inner = makefile_inner_timeout()
        outer = document["checks"]["vm"]["timeout_seconds"]
        self.assertGreater(outer, inner,
                           f"outer vm timeout {outer}s must exceed the inner wait {inner}s")
        self.assertGreaterEqual(outer - inner, CLEANUP_GRACE_SECONDS,
                                "the outer limit must leave room for the 180s cleanup grace")

    def test_budget_contract_rejects_regressions(self):
        document = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
        inner = makefile_inner_timeout()

        def mutated(kind, value):
            clone = json.loads(json.dumps(document["checks"]))
            clone[kind]["timeout_seconds"] = value
            return clone

        cases = {
            "outer below inner plus cleanup": (mutated("vm", inner + 60), inner,
                                               "checks.vm.timeout_seconds"),
            "outer equal to inner": (mutated("vm", inner), inner, "checks.vm.timeout_seconds"),
            "outer ignores initramfs allowance": (mutated("vm", inner + 180 + 180), inner,
                                                  "checks.vm.timeout_seconds"),
            "inner shortened": (document["checks"], 600, "inner VERIFY_TIMEOUT=600"),
            "inner at the old 1200s": (document["checks"], 1200, "inner VERIFY_TIMEOUT=1200"),
            "static budget weakened": (mutated("static", 120), inner, "checks.static.timeout_seconds"),
            "integration budget weakened": (mutated("integration", 120), inner, "checks.integration.timeout_seconds"),
            "integration back at the old 900s": (mutated("integration", 900), inner,
                                            "checks.integration.timeout_seconds"),
            "build budget weakened": (mutated("build", 10), inner, "checks.build.timeout_seconds"),
        }
        for label, (checks, inner_seconds, expected) in cases.items():
            with self.subTest(label):
                violations = budget_violations(checks, inner_seconds)
                self.assertTrue(any(expected in item for item in violations),
                                f"{label}: expected {expected!r} in {violations}")

    def test_help_documents_the_inner_wait_knob(self):
        result = self.make("help-all")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("VERIFY_TIMEOUT", result.stdout)


if __name__ == "__main__":
    unittest.main()
