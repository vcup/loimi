"""Safety and lifecycle contract for the libvirt_vm.py public CLI."""

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VM = ROOT / "tools" / "libvirt_vm.py"


class LibvirtVmCliTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.state_dir = self.directory / "state"
        self.image = self.directory / "base.qcow2"
        self.image.write_bytes(b"fixture")

    def cli(self, *args, env=None):
        return subprocess.run(
            [sys.executable, str(VM), *args], cwd=ROOT, env=env,
            text=True, capture_output=True, check=False,
        )

    def identity(self):
        return ["--name", "loimi-test", "--uri", "qemu:///system",
                "--state-dir", str(self.state_dir)]

    def test_up_dry_run_plans_only_owned_resources_without_virsh(self):
        result = self.cli("up", *self.identity(), "--pool", "default",
                          "--image", str(self.image), "--disk-size-gib", "8", "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "planned")
        actions = json.dumps(report["actions"])
        self.assertIn("loimi-test-root.qcow2", actions)
        self.assertIn("virsh", actions)
        self.assertFalse(self.state_dir.exists())

    def test_preflight_dry_run_and_collect_are_non_mutating(self):
        preflight = self.cli("preflight", *self.identity(), "--dry-run")
        self.assertEqual(preflight.returncode, 0, preflight.stderr)
        self.assertIn("list", json.dumps(json.loads(preflight.stdout)["actions"]))
        collect = self.cli("collect", *self.identity(), "--dry-run")
        self.assertEqual(collect.returncode, 0, collect.stderr)
        self.assertEqual(json.loads(collect.stdout)["status"], "planned")

    def test_run_dry_run_accepts_guest_command_without_mutation(self):
        result = self.cli("run", *self.identity(), "--command", "uname -a", "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "planned")
        self.assertEqual(report["command"], "uname -a")
        self.assertFalse(self.state_dir.exists())

    def test_custom_serial_path_is_never_overwritten(self):
        serial = self.directory / "foreign-serial.log"
        serial.write_text("keep", encoding="utf-8")
        result = self.cli("up", *self.identity(), "--boot-mode", "direct",
                          "--kernel", str(self.image), "--initramfs", str(self.image),
                          "--serial-log", str(serial), "--dry-run")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(serial.read_text(encoding="utf-8"), "keep")
        self.assertFalse((self.state_dir / "loimi-test.json").exists())

    def test_missing_identity_is_rejected_even_for_dry_run(self):
        result = self.cli("up", "--dry-run")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--name", result.stderr)
        self.assertIn("--uri", result.stderr)

    def test_missing_virsh_is_unavailable_and_leaves_no_receipt(self):
        env = dict(os.environ, PATH=str(self.directory / "empty-path"))
        result = self.cli("up", *self.identity(), "--pool", "default",
                          "--image", str(self.image), "--disk-size-gib", "8", env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(result.stdout)["status"], "unavailable")
        self.assertFalse((self.state_dir / "loimi-test.json").exists())

    def test_down_refuses_to_delete_without_ownership_receipt(self):
        result = self.cli("down", *self.identity())
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ownership", result.stderr)

    def test_direct_kernel_boot_serial_result_collect_and_cleanup(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        log = self.directory / "virsh.log"
        captured_xml = self.directory / "domain.xml"
        kernel = self.directory / "vmlinuz"
        initramfs = self.directory / "initramfs"
        serial = self.directory / "serial.log"
        kernel.write_bytes(b"kernel")
        initramfs.write_bytes(b"initramfs")
        build_manifest = Path(str(initramfs) + ".manifest.json")
        build_manifest.write_text(json.dumps({
            "schema_version": 1,
            "output": str(initramfs),
            "build_command": ["python3", "harness/vm/build_initramfs.py"],
            "toolchain": {"python": "Python 3.14", "gcc": "gcc 15", "make": "GNU Make 4.4"},
            "repository": {"head": None, "dirty": True},
            "sha256": __import__("hashlib").sha256(initramfs.read_bytes()).hexdigest(),
            "bytes": initramfs.stat().st_size,
            "object_sha256": "b" * 64,
            "object_bytes": 4096,
            "sources": {name: __import__("hashlib").sha256((ROOT / "harness" / "vm" / name).read_bytes()).hexdigest()
                        for name in ("init.c", "build_initramfs.py")} | {
                            "crates/probe/src/lib.rs": "a" * 64,
                        },
            "bitwise_deterministic": False,
        }), encoding="utf-8")
        fake = bindir / "virsh"
        fake.write_text(f"""#!{sys.executable}
import json, os, shutil, sys
from pathlib import Path
args = sys.argv[1:]
with open({str(log)!r}, 'a') as stream:
    stream.write(json.dumps(args) + '\\n')
if any(item.startswith('vol-') for item in args):
    print('direct kernel mode must not use volumes', file=sys.stderr)
    raise SystemExit(1)
state = Path({str(self.state_dir / 'loimi-test.json')!r})
presence = Path(str(state) + '.presence')
if 'define' in args:
    shutil.copyfile(args[args.index('define') + 1], {str(captured_xml)!r})
    presence.write_text(json.dumps({{'domain': True}}))
elif 'dominfo' in args:
    if not presence.exists() or not json.loads(presence.read_text()).get('domain'):
        print('Domain not found', file=sys.stderr)
        raise SystemExit(1)
    print('Id: 1\\nName: loimi-test\\nState: running\\nUUID: 11111111-2222-3333-4444-555555555555')
elif 'undefine' in args:
    presence.write_text(json.dumps({{'domain': False}}))
    print('deleted')
elif 'dumpxml' in args:
    print(Path({str(captured_xml)!r}).read_text())
else:
    print('ok')
""", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        up = self.cli("up", *self.identity(), "--boot-mode", "direct",
                      "--kernel", os.path.relpath(kernel, ROOT),
                      "--initramfs", os.path.relpath(initramfs, ROOT),
                      "--cmdline", "console=ttyS0",
                      "--serial-log", os.path.relpath(serial, ROOT), env=env)
        self.assertEqual(up.returncode, 0, up.stderr)
        receipt = json.loads((self.state_dir / "loimi-test.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["boot_mode"], "direct")
        self.assertEqual(receipt["kernel"], str(kernel.resolve()))
        self.assertEqual(receipt["initramfs"], str(initramfs.resolve()))
        self.assertEqual(receipt["serial_log"], str(serial.resolve()))
        self.assertEqual(receipt["kernel_sha256"], __import__("hashlib").sha256(kernel.read_bytes()).hexdigest())
        self.assertEqual(receipt["initramfs_sha256"], __import__("hashlib").sha256(initramfs.read_bytes()).hexdigest())
        self.assertEqual(receipt["build_manifest"], str(build_manifest))
        self.assertEqual(receipt["build_manifest_sha256"], __import__("hashlib").sha256(build_manifest.read_bytes()).hexdigest())
        self.assertIn("harness/vm/init.c", receipt["build_sources"])
        self.assertIn("harness/vm/build_initramfs.py", receipt["build_sources"])
        self.assertEqual(receipt["build_sources"]["crates/probe/src/lib.rs"], "a" * 64)
        self.assertEqual(json.loads(up.stdout)["build_sources"]["crates/probe/src/lib.rs"], "a" * 64)
        self.assertEqual(receipt["object_sha256"], "b" * 64)
        self.assertEqual(receipt["object_bytes"], 4096)
        self.assertEqual(json.loads(up.stdout)["object_sha256"], "b" * 64)
        self.assertEqual(json.loads(up.stdout)["object_bytes"], 4096)
        self.assertFalse(receipt["volume_created"])
        xml = captured_xml.read_text(encoding="utf-8")
        self.assertIn(f"<kernel>{kernel}</kernel>", xml)
        self.assertIn(f"<initrd>{initramfs}</initrd>", xml)
        self.assertIn("console=ttyS0", xml)
        self.assertIn(str(serial), xml)
        self.assertNotIn("<disk", xml)
        serial.write_text("LOIMI_VM_RESULT=0\n", encoding="utf-8")
        only_final = self.cli("run", *self.identity(), "--timeout-seconds", "1", env=env)
        self.assertNotEqual(only_final.returncode, 0)
        serial.write_text(
            "prefixLOIMI_STAGE_STATIC_EXIT=0\nprefixLOIMI_STAGE_INTEGRATION_EXIT=0\n"
            "prefixLOIMI_STAGE_BUILD_EXIT=0\nprefixLOIMI_VM_RESULT=0\n", encoding="utf-8")
        prefixed = self.cli("run", *self.identity(), "--timeout-seconds", "1", env=env)
        self.assertNotEqual(prefixed.returncode, 0)
        serial.write_text(
            "LOIMI_STAGE_INTEGRATION_EXIT=0\nLOIMI_STAGE_STATIC_EXIT=0\nLOIMI_STAGE_BUILD_EXIT=0\nLOIMI_VM_RESULT=0\n",
            encoding="utf-8")
        reordered = self.cli("run", *self.identity(), "--timeout-seconds", "1", env=env)
        self.assertNotEqual(reordered.returncode, 0)
        serial.write_text(
            "LOIMI_STAGE_STATIC_EXIT=1\nLOIMI_STAGE_INTEGRATION_EXIT=0\nLOIMI_STAGE_BUILD_EXIT=0\nLOIMI_VM_RESULT=0\n",
            encoding="utf-8")
        forged = self.cli("run", *self.identity(), "--timeout-seconds", "1", env=env)
        self.assertNotEqual(forged.returncode, 0)
        serial.write_text(
            "LOIMI_STAGE_STATIC_EXIT=1\nLOIMI_STAGE_INTEGRATION_EXIT=1\nLOIMI_STAGE_BUILD_EXIT=1\nLOIMI_VM_RESULT=7\n",
            encoding="utf-8")
        failed = self.cli("run", *self.identity(), "--timeout-seconds", "1", env=env)
        self.assertNotEqual(failed.returncode, 0)
        self.assertEqual(failed.returncode, 1)
        self.assertTrue(failed.stdout.startswith("{"), failed.stderr)
        self.assertEqual(json.loads(failed.stdout)["result"]["exit_code"], 1)
        serial.write_text(
            "LOIMI_STAGE_STATIC_EXIT=0\nLOIMI_STAGE_INTEGRATION_EXIT=0\nLOIMI_STAGE_BUILD_EXIT=0\nLOIMI_VM_RESULT=0\n",
            encoding="utf-8")
        passed = self.cli("run", *self.identity(), "--timeout-seconds", "1", env=env)
        self.assertEqual(passed.returncode, 0, passed.stderr)
        direct_passed = json.loads(passed.stdout)
        self.assertNotIn("command", direct_passed)
        self.assertEqual(direct_passed["result"]["marker"], "LOIMI_VM_RESULT=0")
        self.assertEqual(direct_passed["marker_contract"],
                         "LOIMI_STAGE_STATIC_EXIT,LOIMI_STAGE_INTEGRATION_EXIT,LOIMI_STAGE_BUILD_EXIT,LOIMI_VM_RESULT; failure-mask static=1 integration=2 build=4 success=0")
        collected = self.cli("collect", *self.identity(), "--evidence-dir", str(self.directory / "evidence"), env=env)
        self.assertEqual(collected.returncode, 0, collected.stderr)
        self.assertEqual((self.directory / "evidence" / "loimi-test" / "serial.log").read_text(encoding="utf-8"),
                         "LOIMI_STAGE_STATIC_EXIT=0\nLOIMI_STAGE_INTEGRATION_EXIT=0\nLOIMI_STAGE_BUILD_EXIT=0\nLOIMI_VM_RESULT=0\n")
        down = self.cli("down", *self.identity(), env=env)
        self.assertEqual(down.returncode, 0, down.stderr)
        calls = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
        self.assertTrue(any("start" in call for call in calls))
        self.assertTrue(any("destroy" in call for call in calls))
        self.assertTrue(any("undefine" in call for call in calls))
        self.assertFalse(any("vol-delete" in call for call in calls))

    def test_partial_volume_creation_is_cleaned_by_receipt(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        log = self.directory / "virsh.log"
        fake = bindir / "virsh"
        fake.write_text(f"""#!{sys.executable}
import json, sys
from pathlib import Path
args = sys.argv[1:]
with open({str(log)!r}, 'a') as stream:
    stream.write(json.dumps(args) + '\\n')
state = Path({str(self.state_dir / 'loimi-test.json')!r})
presence = Path(str(state) + '.presence')
if 'vol-create-as' in args:
    presence.write_text(json.dumps({{'volume': True}}))
    print('created')
elif 'vol-upload' in args:
    print('simulated upload failure', file=sys.stderr)
    raise SystemExit(1)
elif 'vol-info' in args:
    if presence.exists() and json.loads(presence.read_text()).get('volume'):
        print('Key: default/loimi-test-root.qcow2')
    else:
        print('not found', file=sys.stderr)
        raise SystemExit(1)
elif 'vol-delete' in args:
    presence.write_text(json.dumps({{'volume': False}}))
    print('deleted')
elif 'dominfo' in args:
    print('Domain not found', file=sys.stderr)
    raise SystemExit(1)
else:
    print('ok')
""", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        up = self.cli("up", *self.identity(), "--pool", "default", "--image", str(self.image), env=env)
        self.assertNotEqual(up.returncode, 0)
        self.assertTrue((self.state_dir / "loimi-test.json").exists())
        collected = self.cli("collect", *self.identity(), "--if-present",
                             "--evidence-dir", str(self.directory / "evidence"), env=env)
        self.assertEqual(collected.returncode, 0, collected.stderr)
        self.assertFalse((self.directory / "evidence").exists())
        down = self.cli("down", *self.identity(), env=env)
        self.assertEqual(down.returncode, 0, down.stderr)
        self.assertFalse((self.state_dir / "loimi-test.json").exists())
        calls = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
        self.assertTrue(any("vol-delete" in call for call in calls), calls)

    def test_lifecycle_signal_collects_and_cleans_before_exit(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        started = self.directory / "started"
        defined = self.directory / "defined"
        gone = self.directory / "gone"
        serial = self.directory / "serial.log"
        log = self.directory / "virsh.log"
        fake = bindir / "virsh"
        fake.write_text(f"""#!{sys.executable}
import json, sys, time
from pathlib import Path
args = sys.argv[1:]
with open({str(log)!r}, 'a') as stream:
    stream.write(json.dumps(args) + '\\n')
if 'define' in args:
    Path({str(defined)!r}).touch()
    print('ok')
elif 'start' in args:
    Path({str(serial)!r}).write_text('LOIMI_STAGE_STATIC_EXIT=0\\nLOIMI_STAGE_INTEGRATION_EXIT=0\\nLOIMI_STAGE_BUILD_EXIT=0\\nLOIMI_VM_RESULT=7\\n')
    Path({str(started)!r}).touch()
    time.sleep(10)
elif 'dominfo' in args:
    if Path({str(gone)!r}).exists() or not Path({str(defined)!r}).exists():
        print('Domain not found', file=sys.stderr)
        raise SystemExit(1)
    print('Name: loimi-test\\nState: running\\nUUID: 11111111-2222-3333-4444-555555555555')
elif 'undefine' in args:
    Path({str(gone)!r}).touch()
    print('deleted')
elif 'list' in args:
    if '--name' in args and Path({str(defined)!r}).exists() and not Path({str(gone)!r}).exists():
        print('loimi-test')
else:
    print('ok')
""", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        process = subprocess.Popen(
            [sys.executable, str(VM), "lifecycle", *self.identity(), "--boot-mode", "direct",
             "--kernel", str(self.image), "--initramfs", str(self.image),
             "--serial-log", str(self.directory / "serial.log"),
             "--evidence-dir", str(self.directory / "evidence")],
            cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        )
        deadline = time.monotonic() + 5
        while not started.exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertTrue(started.exists())
        os.killpg(process.pid, signal.SIGTERM)
        stdout, stderr = process.communicate(timeout=10)
        self.assertNotEqual(process.returncode, 0)
        summary = json.loads(stdout)
        self.assertEqual(summary["cleanup"]["down"], "passed", summary)
        self.assertFalse((self.state_dir / "loimi-test.json").exists())
        self.assertIn("down", stderr + stdout)

    def test_unknown_create_outcome_retains_receipt_on_cleanup(self):
        for mode in ("image", "direct"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory(dir=self.directory) as temporary:
                state = Path(temporary) / "state"
                bindir = Path(temporary) / "bin"
                bindir.mkdir()
                fake = bindir / "virsh"
                fake.write_text("""#!/bin/sh
if [ "$3" = vol-create-as ] || [ "$3" = define ]; then exit 1; fi
if [ "$3" = list ]; then exit 0; fi
exit 1
""", encoding="utf-8")
                fake.chmod(0o755)
                env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
                identity = ["--name", "loimi-crash", "--uri", "qemu:///system", "--state-dir", str(state)]
                args = ["--pool", "default", "--image", str(self.image)] if mode == "image" else [
                    "--boot-mode", "direct", "--kernel", str(self.image), "--initramfs", str(self.image),
                    "--serial-log", str(Path(temporary) / "serial.log")]
                up = self.cli("up", *identity, *args, env=env)
                self.assertNotEqual(up.returncode, 0)
                receipt = state / "loimi-crash.json"
                self.assertTrue(receipt.exists())
                down = self.cli("down", *identity, env=env)
                self.assertNotEqual(down.returncode, 0)
                self.assertTrue(receipt.exists())

    def test_guest_not_running_is_failed_not_unavailable(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        fake = bindir / "virsh"
        fake.write_text("#!/bin/sh\necho 'domain is not running' >&2\nexit 1\n", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        result = self.cli("preflight", *self.identity(), env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(result.stdout)["status"], "failed")

    def test_virsh_timeout_is_bounded_and_reported(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        fake = bindir / "virsh"
        fake.write_text("#!/bin/sh\nsleep 2\n", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        result = self.cli("preflight", *self.identity(), "--virsh-timeout", "0.1", env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("timed out", result.stderr)

    def test_unreachable_hypervisor_is_unavailable(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        fake = bindir / "virsh"
        fake.write_text("#!/bin/sh\necho 'error: failed to connect to the hypervisor' >&2\nexit 1\n", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        result = self.cli("preflight", *self.identity(), env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(result.stdout)["status"], "unavailable")

    def test_up_then_down_uses_receipt_and_rejects_existing_domain(self):
        bindir = self.directory / "bin"
        bindir.mkdir()
        log = self.directory / "virsh.log"
        fake = bindir / "virsh"
        fake.write_text(f"""#!{sys.executable}
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with open({str(log)!r}, 'a') as stream:
    stream.write(json.dumps(args) + '\\n')
state = Path({str(self.state_dir / 'loimi-test.json')!r})
presence = Path(str(state) + '.presence')
if args and args[0] in ('dominfo', 'dumpxml', 'undefine', 'qemu-agent-command') and '--name' in args:
    print('domain must be positional', file=sys.stderr)
    raise SystemExit(1)
if 'vol-upload' in args and '--volume' in args:
    print('volume option must be --vol', file=sys.stderr)
    raise SystemExit(1)
if '--version' in args:
    print('virsh 10.0')
elif 'list' in args:
    document = json.loads(presence.read_text()) if presence.exists() else {{}}
    if not os.environ.get('FAKE_DOMAIN_ABSENT') and (os.environ.get('FAKE_UNDEFINE_NOOP') or document.get('domain')):
        print('loimi-test')
elif 'vol-create-as' in args:
    document = json.loads(presence.read_text()) if presence.exists() else {{}}
    document['volume'] = True
    presence.write_text(json.dumps(document))
    print('Disk loimi-test-root.qcow2 created')
elif 'vol-info' in args:
    document = json.loads(presence.read_text()) if presence.exists() else {{}}
    if document.get('volume'):
        print('Name: loimi-test-root.qcow2\\nKey: default/loimi-test-root.qcow2')
    else:
        print('storage volume not found', file=sys.stderr)
        raise SystemExit(1)
elif 'define' in args:
    print('Domain loimi-test defined')
    document = json.loads(presence.read_text()) if presence.exists() else {{}}
    document['domain'] = True
    presence.write_text(json.dumps(document))
elif 'start' in args:
    if os.environ.get('FAKE_FAIL_START'):
        print('simulated start failure', file=sys.stderr)
        raise SystemExit(1)
    print('Domain loimi-test started')
elif 'dominfo' in args and 'list' not in args:
    document = json.loads(presence.read_text()) if presence.exists() else {{}}
    if os.environ.get('FAKE_DOMAIN_ABSENT') or not document.get('domain'):
        if os.environ.get('FAKE_DOMAIN_ABSENT'):
            document['domain'] = False
            presence.write_text(json.dumps(document))
        print('Domain not found', file=sys.stderr)
        raise SystemExit(1)
    print('Id: 1\\nName: loimi-test\\nState: running\\nUUID: ' + os.environ.get('FAKE_DOMAIN_UUID', '11111111-2222-3333-4444-555555555555'))
elif 'undefine' in args:
    if not os.environ.get('FAKE_UNDEFINE_NOOP'):
        document = json.loads(presence.read_text())
        document['domain'] = False
        presence.write_text(json.dumps(document))
    print('deleted')
elif 'vol-delete' in args:
    document = json.loads(presence.read_text())
    document['volume'] = False
    presence.write_text(json.dumps(document))
    print('deleted')
elif 'destroy' in args:
    print('deleted')
else:
    print('Name State---------------------------------\\n-----------------------------------------')
""", encoding="utf-8")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}")
        up = self.cli("up", *self.identity(), "--pool", "default",
                      "--image", str(self.image), "--disk-size-gib", "8", env=env)
        self.assertEqual(up.returncode, 0, up.stderr)
        receipt = json.loads((self.state_dir / "loimi-test.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["name"], "loimi-test")
        self.assertEqual(receipt["domain_uuid"], "11111111-2222-3333-4444-555555555555")
        self.assertTrue(receipt["domain_started"])
        duplicate = self.cli("up", *self.identity(), "--pool", "default",
                             "--image", str(self.image), "--disk-size-gib", "8", env=env)
        self.assertNotEqual(duplicate.returncode, 0)
        mismatch_env = dict(env, FAKE_DOMAIN_UUID="aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        mismatch = self.cli("down", *self.identity(), env=mismatch_env)
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertIn("UUID", mismatch.stderr)
        self.assertTrue((self.state_dir / "loimi-test.json").exists())
        down = self.cli("down", *self.identity(), env=env)
        self.assertEqual(down.returncode, 0, down.stderr)
        calls = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
        self.assertTrue(any("vol-delete" in call for call in calls), calls)
        self.assertTrue(any("start" in call for call in calls))
        self.assertTrue(any("destroy" in call for call in calls))
        self.assertLess(calls.index(next(call for call in calls if "destroy" in call)),
                        calls.index(next(call for call in calls if "undefine" in call)))
        self.assertFalse((self.state_dir / "loimi-test.json").exists())
        absent_up = self.cli("up", *self.identity(), "--pool", "default",
                             "--image", str(self.image), "--disk-size-gib", "8", env=env)
        self.assertEqual(absent_up.returncode, 0, absent_up.stderr)
        absent_down = self.cli("down", *self.identity(), env=dict(env, FAKE_DOMAIN_ABSENT="1"))
        self.assertEqual(absent_down.returncode, 0, absent_down.stderr)
        self.assertFalse((self.state_dir / "loimi-test.json").exists())
        noop_up = self.cli("up", *self.identity(), "--pool", "default",
                           "--image", str(self.image), "--disk-size-gib", "8", env=env)
        self.assertEqual(noop_up.returncode, 0, noop_up.stderr)
        noop_down = self.cli("down", *self.identity(), env=dict(env, FAKE_UNDEFINE_NOOP="1"))
        self.assertNotEqual(noop_down.returncode, 0)
        self.assertTrue((self.state_dir / "loimi-test.json").exists())
        recovered = self.cli("down", *self.identity(), env=env)
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        failed_start = self.cli("up", *self.identity(), "--pool", "default",
                                "--image", str(self.image), "--disk-size-gib", "8",
                                env=dict(env, FAKE_FAIL_START="1"))
        self.assertNotEqual(failed_start.returncode, 0)
        retained = json.loads((self.state_dir / "loimi-test.json").read_text(encoding="utf-8"))
        self.assertTrue(retained["domain_created"])
        self.assertFalse(retained["domain_started"])
        recovered = self.cli("down", *self.identity(), env=env)
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertFalse((self.state_dir / "loimi-test.json").exists())


if __name__ == "__main__":
    unittest.main()
