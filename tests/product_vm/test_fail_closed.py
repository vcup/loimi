import contextlib
import hashlib
import importlib.util
import io
import json
import shutil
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


def gateway_manifest(binary=b"gateway", backend=None, nft_sha256=None,
                     netfilter_modules=None, features=None):
    """A gateway manifest shaped exactly like the current profile's builder output.

    The binding refuses a manifest whose profile fields disagree with the
    environment *before* any domain is defined, so a fixture that hardcoded the
    escape hatch's fields would model an image no build of the default profile
    could produce. Every caller here therefore derives the shape from
    `constants`, and the negative tests perturb one field at a time.
    """
    backend = orchestrator.constants.NAT_BACKEND if backend is None else backend
    masquerade = orchestrator.constants.MASQUERADE
    if features is None:
        features = list(orchestrator.constants.NAT_FEATURES)
    if netfilter_modules is None:
        netfilter_modules = list(orchestrator.constants.NETFILTER_MODULES)
    if nft_sha256 is None and orchestrator.constants.REQUIRES_NFT:
        nft = Path(shutil.which("nft") or "/usr/bin/nft")
        nft_sha256 = hashlib.sha256(nft.read_bytes()).hexdigest()
    return {
        "binary_sha256": hashlib.sha256(binary).hexdigest(),
        "binary_bytes": len(binary),
        "nft_sha256": nft_sha256,
        "netfilter_modules": netfilter_modules,
        "nat_backend": backend,
        "masquerade": masquerade,
        "nat_features": features,
    }


class FakeLibvirt:
    def __init__(self, names=(), uuids=None, states=None):
        self.names = set(names)
        self.uuids = uuids or {}
        # Per-domain `dominfo` state word; defaults to running so a test that
        # does not care keeps the "started domain" reading.
        self.states = states or {}
        self.calls = []

    def domains(self):
        return set(self.names)

    def command(self, *args, check=True):
        self.calls.append(args)
        if args[0] == "dominfo":
            self.uuids.setdefault(args[1], str(uuid.uuid4()))
            state = self.states.get(args[1], "running")
            return f"UUID: {self.uuids[args[1]]}\nState: {state}\n"
        if args[0] == "define":
            self.names.add(Path(args[1]).stem.removesuffix(".xml"))
        if args[0] == "undefine":
            self.names.discard(args[1])
        return ""


def receipt(name="loimi-product-gateway", uri="qemu:///session"):
    # Mirrors the receipt `up` writes on a fully successful creation: all three
    # lifecycle flags are set, in the order define -> start -> resources.
    return {
        "schema_version": 1,
        "task": "loimi-product-scene",
        "name": name,
        "uri": uri,
        "domain_uuid": str(uuid.uuid4()),
        "resources_created": True,
        "domain_defined": True,
        "domain_started": True,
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
            # Contradictory flag combinations, each of which cannot describe a
            # domain this harness really created: started without defined,
            # resources without defined, resources without started, started
            # without resources (up sets those two in one step).
            "domain_defined": False,
            "resources_created": False,
            "domain_started_without_defined": False,
            "resources_without_started": False,
            "started_without_resources": False,
        }
        for field, value in broken_values.items():
            with self.subTest(field=field):
                broken = dict(complete)
                if field == "domain_started_without_defined":
                    broken.update(domain_defined=False, resources_created=False)
                elif field == "resources_without_started":
                    broken.update(domain_started=False)
                elif field == "started_without_resources":
                    broken.update(resources_created=False)
                elif value is None:
                    broken.pop(field)
                else:
                    broken[field] = value
                self.write_receipt(broken)
                libvirt = FakeLibvirt([self.name], {self.name: complete["domain_uuid"]})
                with self.assertRaises(orchestrator.SceneError):
                    orchestrator.down(self.arguments, libvirt, {})
                self.assertEqual(libvirt.calls, [])
                self.assertTrue(self.receipt_path.exists())

    def test_down_cleans_up_a_partial_receipt_that_never_started(self):
        """A receipt from a run that died between `define` and `start`.

        `up` writes the receipt before it mutates anything, then flips
        `domain_defined` and `domain_started`/`resources_created`. A crash in
        between leaves an own, identity-matching receipt with
        `resources_created=false` but `domain_defined=true`. `down` must be able
        to undefine that domain — otherwise the harness strands a domain it
        created and only a manual `virsh undefine` can clean up. What it must
        *not* do is destroy a domain the receipt never claims to have started.
        """
        value = receipt()
        value.update(resources_created=False, domain_started=False)
        self.write_receipt(value)
        # The partial domain is defined but shut off: `dominfo` reports it as
        # "shut off", so no destroy is needed or allowed.
        libvirt = FakeLibvirt([self.name], {self.name: value["domain_uuid"]},
                              states={self.name: "shut off"})
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            orchestrator.down(self.arguments, libvirt, {})
        kinds = [call[0] for call in libvirt.calls]
        self.assertIn("undefine", kinds)
        self.assertNotIn("destroy", kinds)
        self.assertNotIn(self.name, libvirt.names)
        self.assertFalse(self.receipt_path.exists())
        self.assertIn('"deleted"', buffer.getvalue())

    def test_down_refuses_to_destroy_a_running_domain_it_never_started(self):
        # Same partial receipt, but the domain is running (e.g. somebody else
        # started it). Destroying it would be a destructive guess, so refuse and
        # leave both the domain and the receipt in place.
        value = receipt()
        value.update(resources_created=False, domain_started=False)
        self.write_receipt(value)
        libvirt = FakeLibvirt([self.name], {self.name: value["domain_uuid"]},
                              states={self.name: "running"})
        with self.assertRaises(orchestrator.SceneError):
            orchestrator.down(self.arguments, libvirt, {})
        kinds = [call[0] for call in libvirt.calls]
        self.assertNotIn("destroy", kinds)
        self.assertNotIn("undefine", kinds)
        self.assertIn(self.name, libvirt.names)
        self.assertTrue(self.receipt_path.exists())

    def test_down_drops_a_receipt_that_never_defined_anything(self):
        # `up` writes the receipt before its first mutation; a crash before
        # `define` leaves domain_defined=false. There is nothing libvirt-side to
        # remove, and keeping the receipt would block every future `up` with
        # "receipt already exists".
        value = receipt()
        value.update(domain_defined=False, domain_started=False,
                     resources_created=False, domain_uuid=None)
        self.write_receipt(value)
        libvirt = FakeLibvirt([], {})
        with contextlib.redirect_stdout(io.StringIO()):
            orchestrator.down(self.arguments, libvirt, {})
        self.assertEqual(libvirt.calls, [])
        self.assertFalse(self.receipt_path.exists())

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
            gateway_binary = root / orchestrator.constants.GATEWAY_BINARY
            gateway_binary.parent.mkdir(parents=True)
            gateway_binary.write_bytes(b"gateway")
            images = []
            for role in orchestrator.constants.ROLES:
                image = root / f"{role}.img"
                image.write_bytes(role.encode())
                manifest = {
                    "role": role, "sha256": hashlib.sha256(image.read_bytes()).hexdigest(),
                    "bytes": image.stat().st_size,
                }
                if role == "gateway":
                    # The gateway manifest binds the profile the image was built
                    # for (backend, masquerade, feature set) and, under the escape
                    # hatch only, the tool and module closure the LAN slice cannot
                    # run without. A manifest that disagreed with the environment
                    # would claim a run it cannot have produced.
                    manifest["gateway"] = gateway_manifest()
                else:
                    manifest["gateway"] = {}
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


SOURCE_VALIDATION_OBSERVATION = "LOIMI_SOURCE_VALIDATION_OBSERVATION="


def source_validation_observation(**overrides):
    """The client's source-validation observation line, as this profile records it.

    Built from `constants` for the same reason the profile record is: the gate
    compares the line against the invoking environment, so a fixture that
    hardcoded a policy or ingress would model a run no build of this profile
    could produce. Overrides exist so the negative tests can perturb one field.
    """
    document = {
        "policy": orchestrator.constants.SOURCE_VALIDATION_POLICY,
        "resolved": "rp_filter",
        "strict": True,
        "interfaces": [orchestrator.constants.WAN_INGRESS],
        "reason": (orchestrator.constants.SOURCE_VALIDATION_STRICT_REASON
                   + " effective rp_filter is 1 on conf." + orchestrator.constants.WAN_INGRESS
                   + ".rp_filter=1 with conf.all 0"),
        "ingress": orchestrator.constants.WAN_INGRESS,
        "forged_sources": [orchestrator.constants.SOURCE_VALIDATION_FORGED_SOURCE,
                           orchestrator.constants.CLIENT_LAN_IP],
        "forged_sent": orchestrator.constants.SOURCE_VALIDATION_FORGED_COUNT * 2,
        "forged_arrived": [],
        "control_source": orchestrator.constants.SOURCE_VALIDATION_CONTROL_SOURCE,
        "control_sent": orchestrator.constants.SOURCE_VALIDATION_CONTROL_COUNT,
        "control_arrived": [f"CONTROL:{orchestrator.constants.SOURCE_VALIDATION_CONTROL_SOURCE}:{index}"
                            for index in range(1,
                                                orchestrator.constants.SOURCE_VALIDATION_CONTROL_COUNT + 1)],
        "lan_http_status": 200,
        "lan_peer": orchestrator.constants.CLIENT_LAN_IP,
        "ok": True,
    }
    document.update(overrides)
    return SOURCE_VALIDATION_OBSERVATION + json.dumps(document)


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
        # The run's contract, not the declaration: the declaration carries both
        # HTTP alternatives and a run sees exactly one.
        self.role_markers = {
            role: orchestrator.constants.markers_for(role)
            for role in orchestrator.constants.ROLES
        }
        self.active_markers = orchestrator.constants.active_markers()
        self.profile = {
            "backend": orchestrator.constants.NAT_BACKEND,
            "masquerade": orchestrator.constants.MASQUERADE,
            "compiled_backends": list(orchestrator.constants.COMPILED_BACKENDS),
            "expected_lan_peer": orchestrator.constants.EXPECTED_LAN_PEER,
            "upstream_return_route": (
                None if orchestrator.constants.UPSTREAM_RETURN_ROUTE is None
                else list(orchestrator.constants.UPSTREAM_RETURN_ROUTE)),
            # The reverse-path policy is part of the profile record, so the
            # fixture that models "the current profile's summary" must carry it
            # too — otherwise every accepted-evidence test would fail on a field
            # the run itself legitimately records.
            "source_validation": orchestrator.constants.SOURCE_VALIDATION_POLICY,
            "wan_interfaces": [orchestrator.constants.WAN_INGRESS],
        }
        for role, markers in self.role_markers.items():
            lines = [f"{marker}=True" for marker in markers]
            if role == "client":
                # Premise attestation + the client-only exit code; the gate
                # requires exactly one of each on the client serial and none
                # on the other roles. The source-validation observation is the
                # non-boolean record the gate re-derives the verdict from, so a
                # "passing" fixture without it models a serial this producer
                # could not have written.
                lines.insert(0, "LOIMI_CLIENT_LAN_ADDRESSLESS=True")
                lines.append(source_validation_observation())
                lines.append("LOIMI_VM_RESULT=0")
            (self.serial / f"{self.names[role]}-serial.log").write_text(
                "\n".join(lines) + "\n", encoding="utf-8")
        self.summary = {
            "status": "passed", "markers": {m: "True" for m in self.active_markers},
            "profile": dict(self.profile),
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
        missing.pop(self.active_markers[0])
        variants.append(missing)
        extra = dict(self.summary["markers"], LOIMI_PRODUCT_UNKNOWN="True")
        variants.append(extra)
        mismatch = dict(self.summary["markers"])
        mismatch[self.active_markers[0]] = "False"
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

    def test_gate_rejects_a_summary_without_a_profile_record(self):
        # Without the record, the same summary could be re-read under the other
        # profile's environment and presented as that profile's evidence.
        self.summary.pop("profile")
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with self.assertRaises(SystemExit) as raised:
            self.run_gate()
        self.assertEqual(raised.exception.code, 1)

    def test_gate_rejects_a_summary_recorded_for_the_other_profile(self):
        other = dict(self.profile)
        other["backend"] = ("netfilter" if self.profile["backend"] == "none"
                            else "none")
        self.summary["profile"] = other
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.run_gate()

    def test_gate_rejects_the_other_profiles_http_marker(self):
        """`LAN_NAT_HTTP` and `LAN_FORWARD_HTTP` are not interchangeable.

        A serial set that proves masquerade says nothing about a forwarding run,
        and the reverse: the gate must reject the other claim outright rather
        than accept a marker it cannot interpret under this profile.
        """
        markers = dict(self.summary["markers"])
        dropped = ("LOIMI_PRODUCT_LAN_FORWARD_HTTP" if self.profile["backend"] == "none"
                   else "LOIMI_PRODUCT_LAN_NAT_HTTP")
        added = ("LOIMI_PRODUCT_LAN_NAT_HTTP" if self.profile["backend"] == "none"
                 else "LOIMI_PRODUCT_LAN_FORWARD_HTTP")
        markers.pop(dropped)
        markers[added] = "True"
        self.summary["markers"] = markers
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.run_gate()

    def test_gate_rejects_a_serial_that_prints_the_other_profiles_http_marker(self):
        markers = self.role_markers["client"]
        inactive = ("LOIMI_PRODUCT_LAN_NAT_HTTP" if self.profile["backend"] == "none"
                    else "LOIMI_PRODUCT_LAN_FORWARD_HTTP")
        active = ("LOIMI_PRODUCT_LAN_FORWARD_HTTP" if self.profile["backend"] == "none"
                  else "LOIMI_PRODUCT_LAN_NAT_HTTP")
        serial = [inactive if marker == active else marker for marker in markers]
        lines = [f"{marker}=True" for marker in serial]
        lines.insert(0, "LOIMI_CLIENT_LAN_ADDRESSLESS=True")
        lines.append("LOIMI_VM_RESULT=0")
        (self.serial / f"{self.names['client']}-serial.log").write_text(
            "\n".join(lines) + "\n", encoding="utf-8")
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.run_gate()

    def prepare_bound_evidence(self):
        """Bind the fixture so the gate gets past the environment comparison.

        Everything the source-validation tests are about happens *before* that
        comparison, so binding it once here keeps each negative test about one
        mutation instead of about fixture plumbing.
        """
        self.summary["environment"] = {"run_id": "run-1"}
        self.env["PRODUCT_VM_PREFIX"] = "loimi-product"
        self.summary_path.write_text(json.dumps(self.summary), encoding="utf-8")
        patcher = mock.patch.object(evidence_check, "expected_environment",
                                    return_value=self.summary["environment"])
        patcher.start()
        self.addCleanup(patcher.stop)

    def client_serial_lines(self):
        path = self.serial / f"{self.names['client']}-serial.log"
        return path.read_text(encoding="utf-8").splitlines()

    def write_client_serial(self, lines):
        path = self.serial / f"{self.names['client']}-serial.log"
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")

    def gate_reason(self):
        """Run the gate and return why it refused (it must refuse).

        `run_gate` captures stdout itself, so the refusal reason is intercepted
        at `fail()` instead of being read back off the console.
        """
        reasons = []

        def capture(message):
            reasons.append(message)
            raise SystemExit(1)

        with mock.patch.object(evidence_check, "fail", side_effect=capture):
            with self.assertRaises(SystemExit) as raised:
                self.run_gate()
        self.assertEqual(raised.exception.code, 1)
        self.assertTrue(reasons, "the gate refused without a reason")
        return reasons[0]

    def replace_observation(self, line):
        lines = [line if candidate.startswith(SOURCE_VALIDATION_OBSERVATION)
                 else candidate for candidate in self.client_serial_lines()]
        self.write_client_serial(lines)

    def test_gate_requires_the_source_validation_observation(self):
        """A boolean marker is not the observation: the gate re-derives the verdict.

        `LAN_SOURCE_VALIDATION=True` says the claim held; the observation line
        says what the kernel and the wire showed. A serial without it cannot state
        which policy ran, on which ingress, or how many forgeries were sent and
        delivered — so the marker would be the only evidence, and the marker is
        produced by the same code that is being tested.
        """
        self.prepare_bound_evidence()
        self.write_client_serial(
            [line for line in self.client_serial_lines()
             if not line.startswith(SOURCE_VALIDATION_OBSERVATION)])
        self.assertIn("exactly one source-validation observation", self.gate_reason())

    def test_gate_rejects_two_observations(self):
        # Two lines would let a failing observation be paired with a passing one.
        self.prepare_bound_evidence()
        self.write_client_serial(self.client_serial_lines()
                                + [source_validation_observation()])
        self.assertIn("exactly one source-validation observation", self.gate_reason())

    def test_gate_rejects_a_non_json_observation(self):
        self.prepare_bound_evidence()
        self.replace_observation(
            SOURCE_VALIDATION_OBSERVATION + "policy=rp_filter strict=True")
        self.assertIn("not JSON", self.gate_reason())

    def test_gate_rejects_an_incomplete_observation(self):
        self.prepare_bound_evidence()
        self.replace_observation(
            SOURCE_VALIDATION_OBSERVATION + json.dumps({"policy": "rp_filter"}))
        self.assertIn("missing fields", self.gate_reason())

    def test_gate_rejects_an_observation_whose_claim_did_not_hold(self):
        """Every self-contradiction the producer could print is refused.

        The producer's own `ok` flag is not trusted: each variant flips one
        recorded field, so the gate has to reach the same verdict from the fields
        the run actually observed rather than from the sentence next to them.
        """
        variants = [
            ({"strict": False}, "configured but not in place"),
            ({"reason": "source_validation_override: conf.all.rp_filter is 2"},
             "not the strict word"),
            ({"resolved": "off"}, "does not resolve to rp_filter"),
            ({"policy": "off"}, "different configured policy"),
            ({"interfaces": ["eth9"]}, "does not name the WAN ingress"),
            ({"forged_arrived": ["FORGED:10.14.0.200:1"]}, "delivered forgery"),
            ({"control_arrived": []}, "every control datagram"),
            ({"lan_http_status": 503}, "legitimate LAN path was not working"),
            ({"ok": False}, "marked not ok"),
            ({"forged_sent": 0}, "every forgery sent"),
        ]
        for overrides, expected in variants:
            with self.subTest(overrides=overrides):
                self.prepare_bound_evidence()
                self.replace_observation(source_validation_observation(**overrides))
                self.assertIn(expected, self.gate_reason())

    def test_gate_accepts_the_observation_this_profile_would_print(self):
        """The positive case: an exact, consistent observation is accepted.

        Without this, every negative test above could be satisfied by a gate that
        rejects all observations, which would be as useless as one that accepts
        them all.
        """
        self.prepare_bound_evidence()
        # The fixture's observation is complete and consistent, so the whole gate
        # must accept the evidence and exit 0 — which is how this test proves the
        # probe check accepted a valid line rather than rejecting all of them.
        with mock.patch.object(evidence_check, "expected_environment",
                               return_value=self.summary["environment"]), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(self.run_gate(), 0)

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


class LanPlanBindingTests(unittest.TestCase):
    """The lifecycle environment must bind the LAN plan the run actually used.

    A DHCP/DNS/NAT evidence run is only meaningful for the pool, lease timings
    and masquerade setting the gateway was configured with. If the plan were not
    bound, a run collected against one pool could be presented as evidence for a
    different one.
    """

    def test_environment_binds_the_lan_plan_from_the_constants(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            kernel = root / "kernel"
            kernel.write_bytes(b"kernel")
            gateway_binary = root / orchestrator.constants.GATEWAY_BINARY
            gateway_binary.parent.mkdir(parents=True)
            gateway_binary.write_bytes(b"gateway")
            images = []
            for role in orchestrator.constants.ROLES:
                image = root / f"{role}.img"
                image.write_bytes(role.encode())
                manifest = {
                    "role": role,
                    "sha256": hashlib.sha256(image.read_bytes()).hexdigest(),
                    "bytes": image.stat().st_size,
                    "gateway": {},
                }
                if role == "gateway":
                    manifest["gateway"] = gateway_manifest()
                Path(str(image) + ".manifest.json").write_text(
                    json.dumps(manifest), encoding="utf-8")
                images.append(image)
            arguments = SimpleNamespace(kernel=kernel, initramfs=images)
            with mock.patch.object(orchestrator, "ROOT", root), \
                    mock.patch.object(orchestrator, "source_revision",
                                      return_value={"commit": "abc", "dirty": False}), \
                    mock.patch.object(orchestrator, "tool_version",
                                      side_effect=["libvirt 1", "QEMU 2"]), \
                    mock.patch.dict("os.environ", {"PRODUCT_VM_RUN_ID": "run-1"}, clear=True):
                bound = orchestrator.environment_binding(arguments)
        plan = bound["lan_plan"]
        self.assertEqual(plan["gateway"], orchestrator.constants.GATEWAY_LAN_IP)
        self.assertEqual(plan["pool_start"], orchestrator.constants.LAN_POOL_START)
        self.assertEqual(plan["pool_end"], orchestrator.constants.LAN_POOL_END)
        self.assertEqual(plan["lease_seconds"], orchestrator.constants.LAN_LEASE_SECONDS)
        self.assertEqual(plan["client_dhcp_mac"], orchestrator.constants.CLIENT_DHCP_MAC)
        self.assertEqual(plan["masquerade"], orchestrator.constants.MASQUERADE)
        # The evidence states which datapath produced it, so a forwarding run
        # cannot be read as an escape-hatch masquerade result (or the reverse).
        self.assertEqual(plan["nat_backend"], orchestrator.constants.NAT_BACKEND)
        self.assertEqual(plan["compiled_backends"],
                         list(orchestrator.constants.COMPILED_BACKENDS))
        self.assertEqual(plan["expected_lan_peer"],
                         orchestrator.constants.EXPECTED_LAN_PEER)
        self.assertEqual(plan["upstream_return_route"],
                         None if orchestrator.constants.UPSTREAM_RETURN_ROUTE is None
                         else list(orchestrator.constants.UPSTREAM_RETURN_ROUTE))
        self.assertEqual(plan["dns_upstreams"],
                         [f"{orchestrator.constants.UPSTREAM_IP}:53"])
        # Forwarding has no rewritten source, so the plan must name the client's
        # own lease as the observed peer and a route for the reply to use.
        if not orchestrator.constants.MASQUERADE:
            self.assertEqual(plan["expected_lan_peer"],
                             orchestrator.constants.CLIENT_LAN_IP)
            self.assertEqual(plan["upstream_return_route"],
                             [str(orchestrator.constants.LAN_SUBNET),
                              orchestrator.constants.GATEWAY_IP])
        else:
            self.assertEqual(plan["expected_lan_peer"],
                             orchestrator.constants.GATEWAY_IP)
            self.assertIsNone(plan["upstream_return_route"])

    def binding_with(self, **gateway_changes):
        """Run `environment_binding` against a fixture whose gateway manifest differs."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            kernel = root / "kernel"
            kernel.write_bytes(b"kernel")
            gateway_binary = root / orchestrator.constants.GATEWAY_BINARY
            gateway_binary.parent.mkdir(parents=True)
            gateway_binary.write_bytes(b"gateway")
            gateway = gateway_manifest()
            gateway.update(gateway_changes)
            images = []
            for role in orchestrator.constants.ROLES:
                image = root / f"{role}.img"
                image.write_bytes(role.encode())
                manifest = {
                    "role": role,
                    "sha256": hashlib.sha256(image.read_bytes()).hexdigest(),
                    "bytes": image.stat().st_size,
                    "gateway": gateway if role == "gateway" else {},
                }
                Path(str(image) + ".manifest.json").write_text(
                    json.dumps(manifest), encoding="utf-8")
                images.append(image)
            arguments = SimpleNamespace(kernel=kernel, initramfs=images)
            with mock.patch.object(orchestrator, "ROOT", root), \
                    mock.patch.object(orchestrator, "source_revision",
                                      return_value={"commit": "abc", "dirty": False}), \
                    mock.patch.object(orchestrator, "tool_version",
                                      side_effect=["libvirt 1", "QEMU 2"]), \
                    mock.patch.dict("os.environ", {"PRODUCT_VM_RUN_ID": "run-1"}, clear=True):
                return orchestrator.environment_binding(arguments)

    def test_gateway_manifest_must_bind_the_profiles_backend(self):
        """A manifest built for the other profile is refused by name.

        This is the mismatch that would otherwise cost a full KVM round: a
        `netfilter` config on a `none` binary is refused at `lan start`, and a
        `none` config on an escape-hatch binary forwards un-rewritten while the
        image claims masquerade was exercised.
        """
        other = "netfilter" if orchestrator.constants.NAT_BACKEND == "none" else "none"
        with self.assertRaises(orchestrator.SceneError) as raised:
            self.binding_with(nat_backend=other)
        self.assertIn("nat_backend", str(raised.exception))

    def test_gateway_manifest_must_bind_the_profiles_feature_set(self):
        other = [] if orchestrator.constants.NAT_FEATURES else ["nat-netfilter"]
        with self.assertRaises(orchestrator.SceneError) as raised:
            self.binding_with(nat_features=other)
        self.assertIn("nat_features", str(raised.exception))
        # A superset is also a mismatch: `nat_features` is what the build asked
        # for, not a capability inventory.
        with self.assertRaises(orchestrator.SceneError):
            self.binding_with(nat_features=list(orchestrator.constants.NAT_FEATURES)
                              + ["nat-netfilter"])

    def test_gateway_manifest_masquerade_must_agree_with_the_profile(self):
        with self.assertRaises(orchestrator.SceneError) as raised:
            self.binding_with(masquerade=not orchestrator.constants.MASQUERADE)
        self.assertIn("masquerade", str(raised.exception))

    def test_gateway_manifest_module_closure_must_equal_the_profiles_set(self):
        # Both directions: an escape-hatch image missing a module did not run the
        # slice; a forwarding image that binds modules claims a capability its
        # binary does not contain.
        if orchestrator.constants.REQUIRES_NFT:
            changed = list(orchestrator.constants.NETFILTER_MODULES[:-1])
        else:
            changed = list(orchestrator.constants.NETFILTER_MODULES_ESCAPE_HATCH)
        with self.assertRaises(orchestrator.SceneError) as raised:
            self.binding_with(netfilter_modules=changed)
        self.assertIn("netfilter module", str(raised.exception))

    def test_gateway_manifest_nft_digest_is_profile_dependent(self):
        if orchestrator.constants.REQUIRES_NFT:
            # A stale digest is as fatal as no digest at all: it would claim the
            # image contains a different `nft` than the one it ran.
            with self.assertRaises(orchestrator.SceneError) as raised:
                self.binding_with(nft_sha256="0" * 64)
            self.assertIn("nft binding mismatch", str(raised.exception))
        else:
            # The default profile has no nftables path, so binding a digest would
            # be a false claim about what the image contains.
            with self.assertRaises(orchestrator.SceneError) as raised:
                self.binding_with(nft_sha256="0" * 64)
            self.assertIn("no nftables path", str(raised.exception))
            # No digest at all is the correct, accepted shape here.
            bound = self.binding_with(nft_sha256=None)
            self.assertIsNone(bound["artifacts"]["initramfs"]["gateway"].get("nft"))
