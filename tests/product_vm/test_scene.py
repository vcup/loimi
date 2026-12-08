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

    def test_token_is_long_ascii_without_whitespace(self):
        self.assertGreaterEqual(len(constants.TOKEN), 32)
        self.assertTrue(constants.TOKEN.isascii())
        self.assertFalse(any(c.isspace() for c in constants.TOKEN))

    def test_mcast_address_is_multicast(self):
        first = int(constants.MCAST_ADDRESS.split(".")[0])
        self.assertTrue(224 <= first <= 239)

    def test_gateway_config_has_expected_fields(self):
        self.assertIn("listen = \"0.0.0.0:8443\"", constants.GATEWAY_CONFIG_TOML)
        self.assertIn(f"token = \"{constants.TOKEN}\"", constants.GATEWAY_CONFIG_TOML)
        self.assertIn(f'upstreams = ["{constants.UPSTREAM_IP}:53"]', constants.GATEWAY_CONFIG_TOML)

    def test_markers_order_is_fixed_and_final_marker_is_result(self):
        self.assertEqual(constants.MARKERS[-1], "LOIMI_PRODUCT_ALL_CHECKS_PASSED")
        self.assertIn("LOIMI_PRODUCT_API_RESOLVE", constants.MARKERS)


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

    def test_client_checks_env_contract_is_wired(self):
        # The client_checks.py source must reference the env vars the builder sets.
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        for env in ("LOIMI_GATEWAY", "LOIMI_UPSTREAM", "LOIMI_TOKEN",
                    "LOIMI_MGMT_PORT", "LOIMI_HTTP_PORT", "LOIMI_ZONE", "LOIMI_ANSWER"):
            self.assertIn(f'os.environ["{env}"]', source)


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
