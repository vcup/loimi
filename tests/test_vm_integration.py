"""Real lifecycle -> make verify-vm -> verify.py signing integration."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class VmSigningIntegrationTests(unittest.TestCase):
    def test_real_lifecycle_is_accepted_by_verify_schema(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "artifacts") as temporary:
            directory = Path(temporary)
            bindir = directory / "bin"
            bindir.mkdir()
            kernel = directory / "vmlinuz"
            initramfs = directory / "initramfs"
            kernel.write_bytes(b"kernel")
            initramfs.write_bytes(b"initramfs")
            manifest = Path(str(initramfs) + ".manifest.json")
            manifest.write_text(json.dumps({
                "schema_version": 1, "output": str(initramfs),
                "build_command": ["python3", "harness/vm/build_initramfs.py"],
                "toolchain": {"python": "Python 3.14", "gcc": "gcc 15", "make": "GNU Make 4.4"},
                "repository": {"head": None, "dirty": True},
                "sha256": hashlib.sha256(initramfs.read_bytes()).hexdigest(),
                "bytes": initramfs.stat().st_size,
                "sources": {name: hashlib.sha256((ROOT / "harness" / "vm" / name).read_bytes()).hexdigest()
                            for name in ("init.c", "build_initramfs.py")},
                "bitwise_deterministic": False,
            }), encoding="utf-8")
            serial = directory / "serial.log"
            state = directory / "state"
            evidence = directory / "evidence"
            virsh_log = directory / "virsh.log"
            fake_virsh = bindir / "virsh"
            fake_virsh.write_text(f"""#!{sys.executable}
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with open({str(virsh_log)!r}, 'a') as stream:
    stream.write(json.dumps(args) + '\\n')
state = Path(os.environ['FAKE_STATE'])
gone = Path(os.environ['FAKE_STATE'] + '.gone')
started = Path(os.environ['FAKE_STATE'] + '.started')
if 'define' in args:
    gone.unlink(missing_ok=True); started.touch(); print('ok')
elif 'start' in args:
    Path(os.environ['FAKE_SERIAL']).write_text('LOIMI_STAGE_STATIC_EXIT=0\\nLOIMI_STAGE_INTEGRATION_EXIT=0\\nLOIMI_STAGE_BUILD_EXIT=0\\nLOIMI_VM_RESULT=0\\n')
elif 'dominfo' in args:
    if gone.exists() or not started.exists():
        print('Domain not found', file=sys.stderr); raise SystemExit(1)
    print('Name: loimi-integration\\nState: running\\nUUID: 11111111-2222-3333-4444-555555555555')
elif 'undefine' in args:
    gone.touch(); started.unlink(missing_ok=True); print('deleted')
elif 'list' in args:
    if '--name' in args and started.exists() and not gone.exists(): print('loimi-integration')
else:
    print('ok')
""", encoding="utf-8")
            fake_virsh.chmod(0o755)

            wrappers = {}
            for kind, payload in {
                "static": "print('ok')",
                "integration": "import json; print(json.dumps({'status':'passed','counterexamples':[],'method':'exhaustive enumeration with independent priority-table oracle','coverage':{'outcome_vectors':1296,'transitions':1296,'differential':{'enabled':True,'vectors':1296,'mismatches':0}},'invariants':{'required_failure_stops_execution':True,'any_failure_fails_evidence':True,'skip_not_allowed':True,'model_matches_real_runner':True,'differential_enabled':True}}))",
                "build": "print('ok')",
            }.items():
                wrapper = directory / f"make-{kind}"
                wrapper.write_text(f"#!{sys.executable}\n{payload}\n", encoding="utf-8")
                wrapper.chmod(0o755)
                wrappers[kind] = wrapper
            fake_make = bindir / "make"
            fake_make.write_text(f"""#!{sys.executable}
import os, sys
kind = sys.argv[1].removeprefix('verify-')
if kind == 'vm':
    args = ['/usr/bin/make', 'verify-vm',
            'VERIFY_VM_BOOT=kernel', 'VERIFY_VM_NAME=loimi-integration',
            'VERIFY_VM_KERNEL={kernel}', 'VERIFY_VM_INITRAMFS={initramfs}',
            'VERIFY_VM_SERIAL_LOG={serial}', 'VERIFY_VM_STATE_DIR={state}',
            'VERIFY_VM_EVIDENCE_DIR={evidence}']
    os.execv(args[0], args)
wrapper = os.environ['FAKE_' + kind.upper()]
os.execv(wrapper, [wrapper])
""", encoding="utf-8")
            fake_make.chmod(0o755)

            report = directory / "review.md"
            report.write_text("# Approved\n", encoding="utf-8")
            manifest = directory / "review.json"
            models = ["workbuddy/minimax-m4", "workbuddy/step-5",
                      "deepseek-official/deepseek-flash", "deepseek-official/deepseek-v4-pro"]
            manifest.write_text(json.dumps({"schema_version": 1, "reviews": [
                {"model": model, "reviewer": "integration-reviewer", "status": "approved",
                 "blockers": 0, "report": str(report)} for model in models
            ]}), encoding="utf-8")
            config = json.loads((ROOT / "config" / "verification.json").read_text(encoding="utf-8"))
            config["review_policy"]["manifest"] = str(manifest)
            config["evidence_policy"]["directory"] = str(evidence)
            config_path = directory / "verification.json"
            config_path.write_text(json.dumps(config), encoding="utf-8")
            env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}",
                       LOIMI_TEST_REVIEW_MANIFEST=str(manifest),
                       FAKE_STATIC=str(wrappers["static"]), FAKE_INTEGRATION=str(wrappers["integration"]),
                       FAKE_BUILD=str(wrappers["build"]), FAKE_STATE=str(state / "loimi-integration.json"),
                       FAKE_SERIAL=str(serial))
            result = subprocess.run(
                [sys.executable, str(ROOT / "tools" / "verify.py"), "run", "--config", str(config_path),
                 "--evidence-dir", str(evidence)], cwd=ROOT, env=env,
                text=True, capture_output=True, timeout=120, check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            signed = json.loads((evidence / "evidence.json").read_text(encoding="utf-8"))
            self.assertEqual([item["status"] for item in signed["checks"]], ["passed"] * 4)
            self.assertEqual(signed["status"], "blocked")
            self.assertEqual(signed["environment"]["overrides"]["review_manifest_override"], str(manifest))
            self.assertTrue((evidence / "loimi-integration" / "serial.log").is_file())


if __name__ == "__main__":
    unittest.main()
