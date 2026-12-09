"""Unit + dry-run tests for the v0.1.0 multi-VM product scene (no hypervisor)."""
import importlib.util
import io
import json
import re
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HARNESS = ROOT / "harness/product"


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


constants = load_module("constants", HARNESS / "constants.py")
orchestrator = load_module("orchestrator", HARNESS / "orchestrator.py")
builder = load_module("build_initramfs", HARNESS / "build_initramfs.py")


class ConstantsTests(unittest.TestCase):
    def test_scenario_addresses_are_distinct_and_in_subnet(self):
        self.assertEqual(len({constants.GATEWAY_IP, constants.CLIENT_IP,
                              constants.UPSTREAM_IP, constants.DNS_ANSWER}), 4)
        self.assertEqual(constants.GATEWAY_IP.rsplit(".", 1)[0], "10.13.0")
        self.assertEqual(constants.CLIENT_IP.rsplit(".", 1)[0], "10.13.0")
        self.assertEqual(constants.UPSTREAM_IP.rsplit(".", 1)[0], "10.13.0")
        self.assertEqual(constants.DNS_ANSWER.rsplit(".", 1)[0], "10.13.0")

    def test_lan_plane_addresses_are_distinct_and_separate_subnet(self):
        self.assertEqual(constants.GATEWAY_LAN_IP.rsplit(".", 1)[0], "10.14.0")
        self.assertEqual(constants.CLIENT_LAN_IP.rsplit(".", 1)[0], "10.14.0")
        self.assertNotEqual(constants.GATEWAY_LAN_IP, constants.CLIENT_LAN_IP)
        self.assertNotEqual(constants.MCAST_ADDRESS, constants.MCAST_LAN_ADDRESS)

    def test_token_is_long_ascii_without_whitespace(self):
        self.assertGreaterEqual(len(constants.TOKEN), 32)
        self.assertTrue(constants.TOKEN.isascii())
        self.assertFalse(any(c.isspace() for c in constants.TOKEN))

    def test_mcast_address_is_multicast(self):
        for address in (constants.MCAST_ADDRESS, constants.MCAST_LAN_ADDRESS):
            first = int(address.split(".")[0])
            self.assertTrue(224 <= first <= 239)

    def test_gateway_config_has_expected_fields(self):
        self.assertIn("listen = \"0.0.0.0:8443\"", constants.GATEWAY_CONFIG_TOML)
        self.assertIn(f"token = \"{constants.TOKEN}\"", constants.GATEWAY_CONFIG_TOML)
        self.assertIn(f'upstreams = ["{constants.UPSTREAM_IP}:53"]', constants.GATEWAY_CONFIG_TOML)
        self.assertIn("state_path", constants.GATEWAY_CONFIG_TOML)

    def test_markers_order_is_fixed_and_final_marker_is_result(self):
        self.assertEqual(constants.MARKERS[-1], "LOIMI_PRODUCT_ALL_CHECKS_PASSED")
        self.assertIn("LOIMI_PRODUCT_API_RESOLVE", constants.MARKERS)
        self.assertIn("LOIMI_PRODUCT_LAN_API_CONFIG", constants.MARKERS)
        self.assertIn("LOIMI_PRODUCT_LAN_API_RECOVERY", constants.MARKERS)


class DomainXmlTests(unittest.TestCase):
    def test_domain_xml_binds_role_and_mcast(self):
        xml = orchestrator.domain_xml(
            "loimi-product-gateway", 43210, Path("/k"), Path("/i"),
            Path("/s.log"), "gateway")
        self.assertIn("<name>loimi-product-gateway</name>", xml)
        self.assertIn("type='mcast'", xml)
        self.assertIn(f"address='{constants.MCAST_ADDRESS}' port='43210'", xml)
        self.assertIn("loimi.role=gateway", xml)
        self.assertIn("<model type='e1000'/>", xml)
        self.assertIn("<kernel>/k</kernel>", xml)
        self.assertIn("<initrd>/i</initrd>", xml)

    def test_lan_roles_get_second_interface_and_upstream_does_not(self):
        xml = orchestrator.domain_xml(
            "loimi-product-gateway", 43210, Path("/k"), Path("/i"),
            Path("/s.log"), "gateway", lan_mcast_port=43211)
        self.assertIn(f"address='{constants.MCAST_ADDRESS}' port='43210'", xml)
        self.assertIn(f"address='{constants.MCAST_LAN_ADDRESS}' port='43211'", xml)
        self.assertEqual(xml.count("<interface type='mcast'>"), 2)
        upstream_xml = orchestrator.domain_xml(
            "loimi-product-upstream", 43210, Path("/k"), Path("/i"),
            Path("/s.log"), "upstream", lan_mcast_port=43211)
        self.assertEqual(upstream_xml.count("<interface type='mcast'>"), 1)


class OrchestratorUnitTests(unittest.TestCase):
    def test_serial_markers_orders_and_parses(self):
        text = "\n".join(f"{m}=True" for m in constants.MARKERS)
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as stream:
            stream.write(text)
            path = Path(stream.name)
        try:
            found = orchestrator.serial_markers(path, constants.MARKERS, 1)
        finally:
            path.unlink()
        self.assertEqual(found, {m: "True" for m in constants.MARKERS})

    def test_serial_markers_rejects_out_of_order(self):
        text = "\n".join(f"{m}=True" for m in reversed(constants.MARKERS))
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as stream:
            stream.write(text)
            path = Path(stream.name)
        try:
            with self.assertRaises(orchestrator.SceneError):
                orchestrator.serial_markers(path, constants.MARKERS, 1)
        finally:
            path.unlink()

    def test_up_dry_run_plans_three_domains_without_virsh(self):
        class Args:
            prefix = "loimi-product"
            uri = "qemu:///system"
            kernel = Path("/nonexistent-kernel")
            state_dir = None
            serial_dir = None
            initramfs = [Path("/g"), Path("/c"), Path("/u")]
            mcast_port = None
            lan_mcast_port = None
            dry_run = True
        args = Args()
        with tempfile.TemporaryDirectory() as directory:
            args.state_dir = Path(directory) / "state"
            args.serial_dir = Path(directory) / "serial"
            libvirt = orchestrator.Libvirt(args.uri, dry_run=True)
            buffer = io.StringIO()
            with redirect_stdout(buffer):
                orchestrator.up(args, libvirt, {})
            # dry-run never writes receipts
            self.assertFalse(args.state_dir.exists())


class BuilderUnitTests(unittest.TestCase):
    def test_validate_and_manifest_helper_imports(self):
        # build_initramfs.py must import cleanly and expose validate() via constants.
        constants.validate()
        self.assertTrue(callable(builder.sha256))
        self.assertTrue(callable(builder.pack))

    def test_role_scripts_exist(self):
        for role in constants.ROLES:
            self.assertTrue((HARNESS / "roles" / f"{role}.sh").is_file())
        self.assertTrue((HARNESS / "init.sh").is_file())
        self.assertTrue((HARNESS / "poweroff.c").is_file())
        self.assertTrue((HARNESS / "roles" / "gateway_supervisor.py").is_file())

    def test_client_checks_env_contract_is_wired(self):
        # The client_checks.py source must reference the env vars the builder sets.
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        for env in ("LOIMI_GATEWAY", "LOIMI_UPSTREAM", "LOIMI_TOKEN",
                    "LOIMI_MGMT_PORT", "LOIMI_HTTP_PORT", "LOIMI_ZONE", "LOIMI_ANSWER",
                    "LOIMI_GATEWAY_LAN", "LOIMI_CLIENT_LAN", "LOIMI_LAN_PREFIXLEN",
                    "LOIMI_CONTROL_PORT"):
            self.assertIn(f'os.environ["{env}"]', source)

    def test_gateway_supervisor_env_contract_is_wired(self):
        # The supervisor injects drift on eth1; its env keys come from the same
        # constants the builder bakes into gateway_env.sh.
        source = (HARNESS / "roles" / "gateway_supervisor.py").read_text(encoding="utf-8")
        for env in ("LOIMI_GATEWAY_LAN", "LOIMI_LAN_PREFIXLEN", "LOIMI_CONTROL_PORT"):
            self.assertIn(env, source)
        self.assertIn("DRIFT_IFACE = \"eth1\"", source)
        self.assertIn("handle_drift", source)
        # gateway.sh must source the baked env before starting the supervisor.
        gateway = (HARNESS / "roles" / "gateway.sh").read_text(encoding="utf-8")
        self.assertIn(". /roles/gateway_env.sh", gateway)

    def test_builder_clears_stale_scratch_tree_so_run_ids_are_repeatable(self):
        # A successful build leaves artifacts/vm/product-initramfs-build/<stem>
        # behind. Re-running the same VERIFY_RUN_ID must rebuild, not abort; a
        # leftover scratch tree is discarded, while the image and manifest stay
        # the evidence of record.
        source = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertNotIn("work directory already exists", source)
        self.assertIn("shutil.rmtree(work)", source)

    def test_builder_binds_its_own_source_into_the_manifest(self):
        # The builder decides the role payload, baked env and marker order, so
        # editing it without rebuilding must show up as source drift instead of
        # silently reusing a stale image.
        source = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertIn("Path(__file__).resolve(), *role_sources()", source)
        self.assertIn('ROOT / "harness/product/constants.py"', source)
        # Marker count is part of the frozen contract; the scene keeps 20.
        self.assertEqual(len(constants.MARKERS), 20)

    def test_builder_collects_nested_crate_modules_recursively(self):
        # M-A: a shallow `glob("*.rs")` dropped nested modules such as
        # network_config/linux.rs from the gateway manifest.
        source = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertNotIn('.glob("*.rs")', source)
        self.assertIn("*/src/**/*.rs", source)

    def test_builder_binds_the_orchestrator_as_a_runtime_source(self):
        # The orchestrator owns domains, mcast planes, receipts and cleanup for
        # the scene, so a manifest that omits it cannot claim zero drift.
        source = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertIn('ROOT / "harness/product/orchestrator.py"', source)




class ClientCheckContractTests(unittest.TestCase):
    """The client must speak the v0.2 operation contract exactly.

    `ipv4_add`/`ipv4_replace` forbid `admin_up`, so administrative state and
    address installation are two separate plan/apply operations. These tests
    pin the request bodies the guest actually sends; importing the role module
    requires the scene environment baked by the initramfs builder.
    """

    ENVIRONMENT = {
        "LOIMI_GATEWAY": constants.GATEWAY_IP,
        "LOIMI_UPSTREAM": constants.UPSTREAM_IP,
        "LOIMI_TOKEN": constants.TOKEN,
        "LOIMI_MGMT_PORT": str(constants.MGMT_PORT),
        "LOIMI_HTTP_PORT": str(constants.HTTP_PORT),
        "LOIMI_ZONE": constants.UPSTREAM_ZONE,
        "LOIMI_ANSWER": constants.DNS_ANSWER,
        "LOIMI_GATEWAY_LAN": constants.GATEWAY_LAN_IP,
        "LOIMI_CLIENT_LAN": constants.CLIENT_LAN_IP,
        "LOIMI_LAN_PREFIXLEN": str(constants.LAN_SUBNET.prefixlen),
        "LOIMI_CONTROL_PORT": str(constants.CONTROL_PORT),
    }

    def setUp(self):
        import os
        from unittest import mock
        context = mock.patch.dict(os.environ, self.ENVIRONMENT, clear=False)
        context.start()
        self.addCleanup(context.stop)
        self.checks = load_module("client_checks", HARNESS / "roles" / "client_checks.py")

    def test_admin_and_ipv4_operations_are_separate_changes(self):
        admin = self.checks.admin_change(True)
        self.assertEqual(admin["action"], "admin_up")
        self.assertIs(admin["admin_up"], True)
        self.assertIsNone(admin["ipv4"])
        self.assertIsNone(admin["replace_target"])
        add = self.checks.ipv4_add_change(constants.GATEWAY_LAN_IP,
                                         constants.LAN_SUBNET.prefixlen)
        self.assertEqual(add["action"], "ipv4_add")
        # The contract forbids admin_up on IPv4 actions; the field must be
        # present and null, not merely absent from the dict.
        self.assertIn("admin_up", add)
        self.assertIsNone(add["admin_up"])
        self.assertEqual(add["ipv4"], {"address": constants.GATEWAY_LAN_IP,
                                      "prefixlen": constants.LAN_SUBNET.prefixlen})
        self.assertIsNone(add["replace_target"])
        self.assertEqual(add["action"], "ipv4_add")

    def test_plan_body_binds_interface_revision_and_change(self):
        change = self.checks.ipv4_add_change(constants.GATEWAY_LAN_IP, 24)
        body = self.checks.plan_body("if-eth1", "net-7", change)
        self.assertEqual(body, {"interface_id": "if-eth1", "expected_revision": "net-7",
                                "change": change})

    def test_apply_body_confirms_only_when_the_plan_has_irreversible_points(self):
        plain = {"plan_id": "plan-abc", "expected_revision": "net-7", "irreversible_points": []}
        body = self.checks.apply_body(plain, "loimi-v020-lan-admin-1")
        self.assertEqual(body, {"plan_id": "plan-abc", "expected_revision": "net-7",
                                "idempotency_key": "loimi-v020-lan-admin-1"})
        risky = dict(plain, irreversible_points=[{"step_id": "remove-replaced",
                                                  "description": "remove"}])
        confirmed = self.checks.apply_body(risky, "loimi-v020-lan-admin-1")
        self.assertIs(confirmed["confirm_irreversible"], True)

    def test_reconcile_body_carries_explicit_irreversible_confirmation(self):
        self.assertEqual(self.checks.reconcile_body(), {"confirm_irreversible": True})

    def test_legacy_combined_change_is_only_used_for_the_negative_check(self):
        # The combined body is deliberately invalid; it exists so the scene can
        # prove the running gateway rejects it instead of silently accepting.
        combined = self.checks.combined_ipv4_add_change(constants.GATEWAY_LAN_IP, 24)
        self.assertEqual(combined["action"], "ipv4_add")
        self.assertIs(combined["admin_up"], True)
        # Exactly one call site: the negative preflight inside the operation check.
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertEqual(source.count("combined_ipv4_add_change("), 2)  # def + 1 use


class DnsFixtureTests(unittest.TestCase):
    def test_encode_and_decode_name_roundtrip(self):
        dns = load_module("dns_server", HARNESS / "roles" / "dns_server.py")
        name = "loimi.test"
        encoded = dns.encode_name(name)
        decoded, offset = dns.decode_name(encoded, 0)
        self.assertEqual(decoded, name)
        self.assertEqual(offset, len(encoded))

    def test_build_response_for_known_a(self):
        dns = load_module("dns_server", HARNESS / "roles" / "dns_server.py")
        query = b"\x12\x34\x01\x00" + b"\x00\x01" + b"\x00\x00" * 3
        query += dns.encode_name("loimi.test") + (1).to_bytes(2, "big") + (1).to_bytes(2, "big")
        response = dns.build_response(query)
        self.assertEqual(response[0:2], b"\x12\x34")
        # QR+RD+RA, rcode 0
        self.assertEqual(response[2] & 0x80, 0x80)
        self.assertEqual(response[3] & 0x0F, 0)
        ancount = int.from_bytes(response[6:8], "big")
        self.assertEqual(ancount, 1)

    def test_build_response_nxdomain_for_unknown(self):
        dns = load_module("dns_server", HARNESS / "roles" / "dns_server.py")
        query = b"\x12\x34\x01\x00" + b"\x00\x01" + b"\x00\x00" * 3
        query += dns.encode_name("unknown.test") + (1).to_bytes(2, "big") + (1).to_bytes(2, "big")
        response = dns.build_response(query)
        self.assertEqual(response[3] & 0x0F, 3)  # NXDOMAIN


if __name__ == "__main__":
    unittest.main()
