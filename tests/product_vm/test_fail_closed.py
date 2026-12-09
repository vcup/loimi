import contextlib
import hashlib
import importlib.util
import io
import json
import sys
import tempfile
import unittest
import uuid
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness/product"))
import orchestrator  # noqa: E402


SPEC = importlib.util.spec_from_file_location(
    "product_vm_evidence_check", ROOT / "tests/product_vm/product_vm_evidence_check.py")
evidence_check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(evidence_check)


class FakeLibvirt:
    def __init__(self, names=(), uuids=None):
        self.names = set(names)
        self.uuids = uuids or {}
        self.calls = []

    def domains(self):
        return set(self.names)

    def command(self, *args, check=True):
        self.calls.append(args)
        if args[0] == "dominfo":
            self.uuids.setdefault(args[1], str(uuid.uuid4()))
            return f"UUID: {self.uuids[args[1]]}\nState: running\n"
        if args[0] == "define":
            self.names.add(Path(args[1]).stem.removesuffix(".xml"))
        if args[0] == "undefine":
            self.names.discard(args[1])
        return ""


def receipt(name="loimi-product-gateway", uri="qemu:///session"):
    return {
        "schema_version": 1,
        "task": "loimi-product-scene",
        "name": name,
        "uri": uri,
        "domain_uuid": str(uuid.uuid4()),
        "resources_created": True,
        "domain_defined": True,
    }


class IdentityTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.state = Path(self.tmp.name)
        self.name = "loimi-product-gateway"
        self.receipt_path = self.state / f"{self.name}.json"
        self.arguments = SimpleNamespace(
            prefix="loimi-product", uri="qemu:///session", state_dir=self.state,
            dry_run=False)

    def write_receipt(self, value):
        self.receipt_path.write_text(json.dumps(value), encoding="utf-8")

    def test_down_rejects_each_incomplete_identity_field_without_mutation(self):
        complete = receipt()
        broken_values = {
            "task": None,
            "name": "another-domain",
            "uri": "qemu:///system",
            "domain_uuid": None,
            "resources_created": False,
            "domain_defined": False,
        }
        for field, value in broken_values.items():
            with self.subTest(field=field):
                broken = dict(complete)
                if value is None:
                    broken.pop(field)
                else:
                    broken[field] = value
                self.write_receipt(broken)
                libvirt = FakeLibvirt([self.name], {self.name: complete["domain_uuid"]})
                with self.assertRaises(orchestrator.SceneError):
                    orchestrator.down(self.arguments, libvirt, {})
                self.assertEqual(libvirt.calls, [])
                self.assertTrue(self.receipt_path.exists())

    def test_down_dry_run_plans_deletion_without_mutation(self):
        # product-vm-test must never exercise the mutating down branch: a unit
        # test that destroys/undefines a domain is a hypervisor-side-effect
        # hazard. Dry-run still validates identity, then plans without mutating.
        value = receipt()
        self.write_receipt(value)
        libvirt = FakeLibvirt([self.name], {self.name: value["domain_uuid"]})
        self.arguments.dry_run = True
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            orchestrator.down(self.arguments, libvirt, {})
        # Regression guard: a revert to dry_run=False makes libvirt.calls
        # non-empty and removes the receipt, failing these assertions.
        self.assertEqual(libvirt.calls, [])
        self.assertTrue(self.receipt_path.exists())
        self.assertIn('"status": "planned"', buffer.getvalue())
        self.assertIn('"action": "down"', buffer.getvalue())

    def test_down_dry_run_never_spawns_real_virsh(self):
        # The only down path a unit test may reach is dry-run. Use the real
        # Libvirt backend (dry-run) and patch its process spawn: any code path
        # that reaches a real virsh process fails this test.
        value = receipt()
        self.write_receipt(value)
        libvirt = orchestrator.Libvirt("qemu:///session", dry_run=True)
        self.arguments.dry_run = True
        with mock.patch.object(orchestrator.subprocess, "Popen") as popen, \
                contextlib.redirect_stdout(io.StringIO()):
            orchestrator.down(self.arguments, libvirt, {})
        popen.assert_not_called()
        self.assertTrue(self.receipt_path.exists())

    def test_down_rejects_malformed_uuid_and_wrong_live_uuid(self):
        for receipt_uuid, live_uuid in (("not-a-uuid", str(uuid.uuid4())),
                                        (str(uuid.uuid4()), str(uuid.uuid4()))):
            with self.subTest(receipt_uuid=receipt_uuid):
                value = receipt()
                value["domain_uuid"] = receipt_uuid
                self.write_receipt(value)
                libvirt = FakeLibvirt([self.name], {self.name: live_uuid})
                with self.assertRaises(orchestrator.SceneError):
                    orchestrator.down(self.arguments, libvirt, {})
                self.assertNotIn("destroy", [call[0] for call in libvirt.calls])
                self.assertNotIn("undefine", [call[0] for call in libvirt.calls])

    def test_up_later_adopt_refusal_rolls_back_and_removes_new_receipts(self):
        arguments = SimpleNamespace(
            prefix="loimi-product", uri="qemu:///session", state_dir=self.state,
            serial_dir=self.state, dry_run=False, mcast_port=4242, lan_mcast_port=4243,
            kernel=self.state / "kernel", initramfs=[self.state / "gateway",
                                                     self.state / "client",
                                                     self.state / "upstream"])
        (self.state / "kernel").write_bytes(b"kernel")
        for role in ("gateway", "client", "upstream"):
            (self.state / role).write_bytes(role.encode())
        libvirt = FakeLibvirt(["loimi-product-client"],
                              {"loimi-product-client": str(uuid.uuid4())})
        with self.assertRaises(orchestrator.SceneError):
            orchestrator.up(arguments, libvirt, {})
        self.assertFalse(list(self.state.glob("*.json")))
        self.assertNotIn("loimi-product-gateway", libvirt.names)

    def test_up_preserves_preexisting_receipt_on_refusal(self):
        existing = receipt()
        self.write_receipt(existing)
        arguments = SimpleNamespace(
            prefix="loimi-product", uri="qemu:///session", state_dir=self.state,
            serial_dir=self.state, dry_run=False, mcast_port=4242, lan_mcast_port=4243,
            kernel=self.state / "kernel", initramfs=[self.state / "gateway",
                                                     self.state / "client",
                                                     self.state / "upstream"])
        (self.state / "kernel").write_bytes(b"kernel")
        for role in ("gateway", "client", "upstream"):
            (self.state / role).write_bytes(role.encode())
        libvirt = FakeLibvirt([self.name], {self.name: existing["domain_uuid"]})
        with self.assertRaises(orchestrator.SceneError):
            orchestrator.up(arguments, libvirt, {})
        self.assertEqual(json.loads(self.receipt_path.read_text()), existing)


class SerialTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.log = Path(self.tmp.name) / "serial.log"

    def test_serial_parser_rejects_out_of_role_markers(self):
        self.log.write_text(
            "LOIMI_PRODUCT_GATEWAY_IFACE_UP=True\n"
            "LOIMI_PRODUCT_GATEWAY_HEALTHZ=True\n"
            "LOIMI_PRODUCT_CLIENT_IFACE_UP=True\n", encoding="utf-8")
        with self.assertRaises(orchestrator.SceneError):
            orchestrator.serial_markers(self.log, orchestrator.constants.GATEWAY_MARKERS, 1)

    def test_serial_parser_rejects_duplicate_conflicting_markers(self):
        self.log.write_text(
            "LOIMI_PRODUCT_GATEWAY_IFACE_UP=True\n"
            "LOIMI_PRODUCT_GATEWAY_IFACE_UP=False\n"
            "LOIMI_PRODUCT_GATEWAY_HEALTHZ=True\n", encoding="utf-8")
        with self.assertRaises(orchestrator.SceneError):
            orchestrator.serial_markers(self.log, orchestrator.constants.GATEWAY_MARKERS, 1)


class EnvironmentBindingTests(unittest.TestCase):
    def test_binding_covers_artifacts_manifest_binary_versions_and_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            kernel = root / "kernel"
            kernel.write_bytes(b"kernel")
            gateway_binary = root / "target/release/loimi"
            gateway_binary.parent.mkdir(parents=True)
            gateway_binary.write_bytes(b"gateway")
            images = []
            for role in orchestrator.constants.ROLES:
                image = root / f"{role}.img"
                image.write_bytes(role.encode())
                manifest = {
                    "role": role, "sha256": hashlib.sha256(image.read_bytes()).hexdigest(),
                    "bytes": image.stat().st_size,
                    "gateway": {"binary_sha256": hashlib.sha256(b"gateway").hexdigest(),
                                "binary_bytes": 7} if role == "gateway" else {},
                }
                Path(str(image) + ".manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
                images.append(image)
            arguments = SimpleNamespace(kernel=kernel, initramfs=images)
            with mock.patch.object(orchestrator, "ROOT", root), \
                    mock.patch.object(orchestrator, "source_revision",
                                      return_value={"commit": "abc", "dirty": True}), \
                    mock.patch.object(orchestrator, "tool_version",
                                      side_effect=["libvirt 1", "QEMU 2\nmore"]), \
                    mock.patch.dict("os.environ", {"PRODUCT_VM_RUN_ID": "run-1"}, clear=True):
                bound = orchestrator.environment_binding(arguments)
            self.assertEqual(bound["run_id"], "run-1")
            self.assertEqual(bound["source_revision"]["commit"], "abc")
            self.assertEqual(bound["hypervisor"], {"libvirt_version": "libvirt 1",
                                                    "qemu_version": "QEMU 2"})
            self.assertEqual(bound["artifacts"]["kernel"]["bytes"], 6)
            self.assertEqual(bound["artifacts"]["gateway_binary"]["sha256"],
                             hashlib.sha256(b"gateway").hexdigest())
            for role, image in zip(orchestrator.constants.ROLES, images):
                item = bound["artifacts"]["initramfs"][role]
                self.assertEqual(item["sha256"], hashlib.sha256(image.read_bytes()).hexdigest())
                self.assertEqual(item["manifest_sha256"],
                                 hashlib.sha256(Path(str(image) + ".manifest.json").read_bytes()).hexdigest())


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.serial = self.root / "serial"
        self.state = self.root / "state"
        self.serial.mkdir()
        self.state.mkdir()
        self.summary_path = self.state / "lifecycle-summary.json"
        self.names = {role: f"loimi-product-{role}" for role in orchestrator.constants.ROLES}
        self.role_markers = {
            "gateway": orchestrator.constants.GATEWAY_MARKERS,
            "upstream": orchestrator.constants.UPSTREAM_MARKERS,
            "client": orchestrator.constants.CLIENT_MARKERS,
        }
        for role, markers in self.role_markers.items():
            lines = [f"{marker}=True" for marker in markers]
            if role == "client":
                lines.append("LOIMI_VM_RESULT=0")
            (self.serial / f"{self.names[role]}-serial.log").write_text(
                "\n".join(lines) + "\n", encoding="utf-8")
        self.summary = {
            "status": "passed", "markers": {m: "True" for m in orchestrator.constants.MARKERS},
            "serial_dir": str(self.serial), **self.names,
        }
        self.env = {
            "PRODUCT_VM_SUMMARY_PATH": str(self.summary_path),
            "PRODUCT_VM_STATE_DIR": str(self.state),
        }

    def run_gate(self):
        with mock.patch.dict("os.environ", self.env, clear=True), \
                contextlib.redirect_stdout(io.StringIO()):
            return evidence_check.main()

    def test_gate_rejects_missing_extra_or_mismatched_marker_keys(self):
        variants = []
        missing = dict(self.summary["markers"])
        missing.pop(orchestrator.constants.MARKERS[0])
        variants.append(missing)
        extra = dict(self.summary["markers"], LOIMI_PRODUCT_UNKNOWN="True")
        variants.append(extra)
        mismatch = dict(self.summary["markers"])
        mismatch[orchestrator.constants.MARKERS[0]] = "False"
        variants.append(mismatch)
        for markers in variants:
            with self.subTest(keys=set(markers)):
                self.summary["markers"] = markers
                self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
                with self.assertRaises(SystemExit):
                    self.run_gate()

    def test_gate_reparses_each_serial_and_rejects_summary_mismatch(self):
        log = self.serial / f"{self.names['gateway']}-serial.log"
        log.write_text(
            "LOIMI_PRODUCT_GATEWAY_IFACE_UP=True\n"
            "LOIMI_PRODUCT_GATEWAY_HEALTHZ=False\n", encoding="utf-8")
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.run_gate()

    def test_gate_rejects_swapped_or_unbound_environment(self):
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.run_gate()
        self.env.update(PRODUCT_VM_RUN_ID="different-run")
        with self.assertRaises(SystemExit):
            self.run_gate()

    def test_gate_accepts_exact_raw_evidence_and_rejects_rebound_environment(self):
        self.summary["environment"] = {
            "run_id": "run-1", "source_revision": {"commit": "abc", "dirty": True},
            "artifacts": {"kernel": "sha"}}
        self.env["PRODUCT_VM_PREFIX"] = "loimi-product"
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with mock.patch.object(evidence_check, "expected_environment",
                               return_value=self.summary["environment"]):
            self.assertEqual(self.run_gate(), 0)
        with mock.patch.object(evidence_check, "expected_environment",
                               return_value={"run_id": "run-2"}):
            with self.assertRaises(SystemExit):
                self.run_gate()


if __name__ == "__main__":
    unittest.main()
