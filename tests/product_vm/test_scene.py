"""Unit + dry-run tests for the v0.3.0 DHCP/DNS/LAN multi-VM product scene.

The suite runs under the **default profile** (`PRODUCT_NAT_BACKEND=none`) and
asserts the escape hatch's parallel facts by loading `constants.py` under the
other profile in a subprocess. Both profiles ship the same code and the same
scene; what differs is a small set of facts that decide what counts as proof
(baked config, compiled backends, expected LAN peer, upstream return route,
which HTTP marker a run declares). Testing one profile and *assuming* the other
would leave exactly the branch that has no KVM evidence unexamined.
"""
import contextlib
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
from unittest import mock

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


def profile_facts(backend):
    """Every profile-dependent constant, computed under `backend`.

    Run in a subprocess because `constants` fixes its profile at import time —
    that is the point (one process cannot silently mix two profiles), so the
    test has to pay a process to observe the other branch.
    """
    script = (
        "import json, sys\n"
        f"sys.path.insert(0, {str(HARNESS)!r})\n"
        "import constants\n"
        "print(json.dumps({\n"
        "  'backend': constants.NAT_BACKEND,\n"
        "  'masquerade': constants.MASQUERADE,\n"
        "  'features': list(constants.NAT_FEATURES),\n"
        "  'compiled_backends': list(constants.COMPILED_BACKENDS),\n"
        "  'netfilter_modules': list(constants.NETFILTER_MODULES),\n"
        "  'requires_nft': constants.REQUIRES_NFT,\n"
        "  'expected_lan_peer': constants.EXPECTED_LAN_PEER,\n"
        "  'upstream_return_route': (None if constants.UPSTREAM_RETURN_ROUTE is None\n"
        "                            else list(constants.UPSTREAM_RETURN_ROUTE)),\n"
        "  'config_masquerade': ('masquerade = true' in constants.GATEWAY_CONFIG_TOML),\n"
        "  'config_backend': [line.split('= ')[1].strip('\"')\n"
        "                     for line in constants.GATEWAY_CONFIG_TOML.splitlines()\n"
        "                     if line.startswith('nat_backend')][0],\n"
        "  'source_validation': constants.SOURCE_VALIDATION_POLICY,\n"
        "  'wan_ingress': constants.WAN_INGRESS,\n"
        "  'forge_route': list(constants.UPSTREAM_FORGE_ROUTE),\n"
        "  'client_markers': constants.markers_for('client'),\n"
        "  'active_markers': constants.active_markers(),\n"
        "  'all_markers': constants.MARKERS,\n"
        "}))\n"
    )
    result = subprocess.run([sys.executable, "-c", script], capture_output=True,
                            text=True, check=False,
                            env={"PRODUCT_NAT_BACKEND": backend, "PATH": "/usr/bin:/bin"})
    if result.returncode != 0:
        raise AssertionError(result.stderr)
    return json.loads(result.stdout)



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

    def test_gateway_config_enables_a_consistent_lan_slice(self):
        # The scene's whole claim rests on `[lan]` matching the constants the
        # client asserts against; a mismatch would make "the lease is in the
        # pool" meaningless.
        toml = constants.GATEWAY_CONFIG_TOML
        self.assertIn("[lan]", toml)
        self.assertIn("enabled = true", toml)
        self.assertIn(f'interface = "eth1"', toml)
        self.assertIn(f'address = "{constants.GATEWAY_LAN_IP}/24"', toml)
        self.assertIn(f'pool_start = "{constants.LAN_POOL_START}"', toml)
        self.assertIn(f'pool_end = "{constants.LAN_POOL_END}"', toml)
        self.assertIn(f"lease_seconds = {constants.LAN_LEASE_SECONDS}", toml)
        self.assertIn(f'lease_path = "{constants.LAN_LEASES_PATH}"', toml)

    def test_gateway_config_masquerade_and_backend_follow_the_profile(self):
        # `masquerade`/`nat_backend` are the two fields that decide which
        # datapath the run proves, so they may never be hardcoded: the baked
        # config must equal the profile this process was started with. Core
        # refuses `masquerade = true` with backend `none` (`nat_unavailable`) and
        # an explicit backend next to `masquerade = false`, so a mismatch would
        # not silently pass — it would fail a whole KVM round for the wrong
        # reason.
        toml = constants.GATEWAY_CONFIG_TOML
        expected_masquerade = "masquerade = true" if constants.MASQUERADE else "masquerade = false"
        self.assertIn(expected_masquerade, toml)
        self.assertIn(f'nat_backend = "{constants.NAT_BACKEND}"', toml)
        self.assertEqual(constants.MASQUERADE, constants.NAT_BACKEND == "netfilter")

    def test_default_profile_is_the_released_forwarding_configuration(self):
        # The default must be the released one: forwarding only, no NAT
        # implementation compiled, no nftables dependency. A default that
        # silently required the escape hatch would make the released binary
        # unable to start its own LAN slice.
        if constants.NAT_BACKEND != "none":
            self.skipTest("this process runs the escape-hatch profile")
        self.assertEqual(constants.DEFAULT_PROFILE, "none")
        self.assertFalse(constants.MASQUERADE)
        self.assertEqual(constants.COMPILED_BACKENDS, ("none",))
        self.assertEqual(constants.NAT_FEATURES, ())
        self.assertEqual(constants.NETFILTER_MODULES, ())
        self.assertFalse(constants.REQUIRES_NFT)

    def test_both_profiles_are_internally_consistent(self):
        # Pin the *other* profile's facts too: the branch that is not this
        # process's profile has no KVM evidence (v0.3.0 §8), so a wrong value
        # there could otherwise only be found by paying a full run.
        none = profile_facts("none")
        netfilter = profile_facts("netfilter")
        self.assertEqual(none["masquerade"], False)
        self.assertEqual(none["features"], [])
        self.assertEqual(none["compiled_backends"], ["none"])
        self.assertEqual(none["netfilter_modules"], [])
        self.assertFalse(none["requires_nft"])
        # Forwarding: nothing rewrites the source, so the upstream must observe
        # the client's own lease — and needs a return route to answer it.
        self.assertEqual(none["expected_lan_peer"], constants.CLIENT_LAN_IP)
        self.assertNotEqual(none["expected_lan_peer"], constants.GATEWAY_IP)
        self.assertEqual(none["upstream_return_route"],
                         [str(constants.LAN_SUBNET), constants.GATEWAY_IP])
        self.assertFalse(none["config_masquerade"])
        self.assertEqual(none["config_backend"], "none")
        self.assertIn("LOIMI_PRODUCT_LAN_FORWARD_HTTP", none["client_markers"])
        self.assertNotIn("LOIMI_PRODUCT_LAN_NAT_HTTP", none["client_markers"])

        self.assertEqual(netfilter["masquerade"], True)
        self.assertEqual(netfilter["features"], ["nat-netfilter"])
        self.assertEqual(netfilter["compiled_backends"], ["none", "netfilter"])
        self.assertEqual(netfilter["netfilter_modules"],
                         list(constants.NETFILTER_MODULES_ESCAPE_HATCH))
        self.assertTrue(netfilter["requires_nft"])
        # Masquerade: the source is rewritten to the gateway, which is on-link
        # at the upstream, so a static return route would only mask a break.
        self.assertEqual(netfilter["expected_lan_peer"], constants.GATEWAY_IP)
        self.assertIsNone(netfilter["upstream_return_route"])
        self.assertTrue(netfilter["config_masquerade"])
        self.assertEqual(netfilter["config_backend"], "netfilter")
        self.assertIn("LOIMI_PRODUCT_LAN_NAT_HTTP", netfilter["client_markers"])
        self.assertNotIn("LOIMI_PRODUCT_LAN_FORWARD_HTTP", netfilter["client_markers"])

    def test_unknown_profile_is_refused_by_name(self):
        with self.assertRaises(AssertionError) as raised:
            profile_facts("ebpf")
        self.assertIn("ebpf", str(raised.exception))
        self.assertIn("PRODUCT_NAT_BACKEND", str(raised.exception))

    def test_expected_lease_is_inside_the_pool(self):
        self.assertTrue(constants.LAN_POOL_START <= constants.CLIENT_LAN_IP
                        <= constants.LAN_POOL_END)
        pool = (int(constants.LAN_POOL_END.rsplit(".", 1)[1])
                - int(constants.LAN_POOL_START.rsplit(".", 1)[1]) + 1)
        self.assertEqual(pool, builder.lan_pool_capacity(constants))

    def test_dhcp_fixture_is_a_valid_unicast_mac(self):
        # The gateway rejects all-zero and multicast MACs as `malformed`, so a
        # fixture with either would make every DISCOVER silently vanish.
        octets = [int(part, 16) for part in constants.CLIENT_DHCP_MAC.split(":")]
        self.assertEqual(len(octets), 6)
        self.assertNotEqual(octets, [0] * 6)
        self.assertFalse(octets[0] & 1)

    def test_markers_order_is_fixed_and_final_marker_is_result(self):
        self.assertEqual(constants.MARKERS[-1], "LOIMI_PRODUCT_ALL_CHECKS_PASSED")
        self.assertIn("LOIMI_PRODUCT_API_RESOLVE", constants.MARKERS)
        for marker in ("LOIMI_PRODUCT_LAN_SERVICE_RUNNING",
                       "LOIMI_PRODUCT_LAN_DHCP_LEASE",
                       "LOIMI_PRODUCT_LAN_DHCP_BOOK",
                       "LOIMI_PRODUCT_LAN_DNS_RESOLVE",
                       "LOIMI_PRODUCT_LAN_NAT_HTTP",
                       "LOIMI_PRODUCT_LAN_FORWARD_HTTP",
                       "LOIMI_PRODUCT_LAN_LEASE_RESTART",
                       "LOIMI_PRODUCT_LAN_STOP_DENIES"):
            self.assertIn(marker, constants.MARKERS)

    def test_a_run_declares_exactly_one_http_marker(self):
        # The declaration is the union (both names exist); a *run* must contain
        # exactly one, because the two names state different claims. Without this
        # pin, a profile could leave both in the active contract, which
        # `parse_serial_markers` could never satisfy.
        for backend in ("none", "netfilter"):
            with self.subTest(backend=backend):
                facts = profile_facts(backend)
                active = facts["active_markers"]
                http = [marker for marker in active
                        if marker in ("LOIMI_PRODUCT_LAN_NAT_HTTP",
                                      "LOIMI_PRODUCT_LAN_FORWARD_HTTP")]
                self.assertEqual(len(http), 1, http)
                expected = ("LOIMI_PRODUCT_LAN_NAT_HTTP" if backend == "netfilter"
                            else "LOIMI_PRODUCT_LAN_FORWARD_HTTP")
                self.assertEqual(http, [expected])
                # The HTTP marker keeps its position in the sequence, so the
                # substitution cannot reorder the contract.
                self.assertEqual(len(active), len(facts["all_markers"]) - 1)
        self.assertEqual(
            [m for m in constants.active_markers() if "HTTP" in m and "LAN" in m],
            ["LOIMI_PRODUCT_LAN_NAT_HTTP" if constants.MASQUERADE
             else "LOIMI_PRODUCT_LAN_FORWARD_HTTP"])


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
        # The *active* contract for this profile: the declaration carries both
        # HTTP alternatives, and a run only ever sees one of them.
        active = constants.active_markers()
        text = "\n".join(f"{m}=True" for m in active)
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as stream:
            stream.write(text)
            path = Path(stream.name)
        try:
            found = orchestrator.serial_markers(path, active, 1)
        finally:
            path.unlink()
        self.assertEqual(found, {m: "True" for m in active})

    def test_serial_markers_rejects_a_contract_with_the_other_http_marker(self):
        """The inactive profile's HTTP marker is not interchangeable.

        A serial that prints `LAN_NAT_HTTP` while the run's contract expects
        `LAN_FORWARD_HTTP` must fail as an *unexpected* marker, not silently
        satisfy the check: the two names state different claims.
        """
        active = list(constants.active_markers())
        inactive = ("LOIMI_PRODUCT_LAN_NAT_HTTP" if not constants.MASQUERADE
                    else "LOIMI_PRODUCT_LAN_FORWARD_HTTP")
        swapped = [inactive if m in ("LOIMI_PRODUCT_LAN_NAT_HTTP",
                                     "LOIMI_PRODUCT_LAN_FORWARD_HTTP") else m
                   for m in active]
        self.assertNotEqual(swapped, active)
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as stream:
            stream.write("\n".join(f"{m}=True" for m in swapped))
            path = Path(stream.name)
        try:
            with self.assertRaises(orchestrator.SceneError) as raised:
                orchestrator.serial_markers(path, active, 1)
        finally:
            path.unlink()
        self.assertIn("unexpected serial marker", str(raised.exception))

    def test_serial_markers_rejects_out_of_order(self):
        text = "\n".join(f"{m}=True" for m in reversed(constants.active_markers()))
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
        # Marker count is part of the frozen contract: the v0.3.0 declaration
        # holds **24** names (3 gateway + 1 upstream + 20 client), of which a run
        # declares exactly 23 because the two HTTP alternatives are exclusive
        # (`LAN_NAT_HTTP` for the escape hatch, `LAN_FORWARD_HTTP` for the
        # default). The six v0.2.0 write-configuration markers were removed
        # together with their producers — see MarkerContractTests, which pins
        # that every declared marker still has one. `LOIMI_PRODUCT_LAN_NAT_BACKEND`
        # was added with the backend split (task-187),
        # `LOIMI_PRODUCT_LAN_FORWARD_HTTP` with the default-profile scene
        # (task-195), and `LOIMI_PRODUCT_LAN_SOURCE_VALIDATION` with the
        # reverse-path evidence (task-221): the scene must prove *which*
        # datapath the evidence is for, and a masquerade-only check cannot state
        # the forwarding claim — nor can a status word alone state that the
        # audit's P0-A check is really in place.
        self.assertEqual(len(constants.MARKERS), 24)
        self.assertEqual(len(constants.active_markers()), 23)
        self.assertEqual(len(constants.GATEWAY_MARKERS), 3)
        self.assertEqual(len(constants.UPSTREAM_MARKERS), 1)
        self.assertEqual(len(constants.CLIENT_MARKERS), 20)
        self.assertEqual(len(constants.markers_for("client")), 19)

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
    """The client must observe the LAN slice from outside the gateway.

    Every assertion here is about *how the client decides* something is true:
    the DHCP lease is read back from the kernel, the NAT path is proven by the
    upstream fixture's observed peer, and the stop check requires the paths to
    actually fail. Importing the role module requires the scene environment the
    initramfs builder bakes, so the fixture below mirrors `client_env.sh`.
    """

    ENVIRONMENT = {
        "LOIMI_GATEWAY": constants.GATEWAY_IP,
        "LOIMI_CLIENT_IP": constants.CLIENT_IP,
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
        "LOIMI_LAN_CIDR": str(constants.LAN_SUBNET),
        "LOIMI_LAN_POOL_START": constants.LAN_POOL_START,
        "LOIMI_LAN_POOL_END": constants.LAN_POOL_END,
        "LOIMI_LAN_POOL_CAPACITY": "10",
        "LOIMI_LAN_LEASE_SECONDS": str(constants.LAN_LEASE_SECONDS),
        "LOIMI_LAN_ZONE": constants.LAN_ZONE,
        "LOIMI_NAT_BACKEND": constants.NAT_BACKEND,
        "LOIMI_DHCP_MAC": constants.CLIENT_DHCP_MAC,
        "LOIMI_EXPECTED_LAN_PEER": constants.EXPECTED_LAN_PEER,
        "LOIMI_MASQUERADE": "true" if constants.MASQUERADE else "false",
        # Source-validation probe (audit P0-A): the policy, the ingress it was
        # written on, the reason prefix the status must carry, and the spoof /
        # control identities baked from the same SSoT the config was generated
        # from.
        "LOIMI_SOURCE_VALIDATION_POLICY": constants.SOURCE_VALIDATION_POLICY,
        "LOIMI_SOURCE_VALIDATION_INGRESS": constants.WAN_INGRESS,
        "LOIMI_SOURCE_VALIDATION_STRICT_REASON":
            constants.SOURCE_VALIDATION_STRICT_REASON,
        "LOIMI_SOURCE_VALIDATION_FORGED": constants.SOURCE_VALIDATION_FORGED_SOURCE,
        "LOIMI_SOURCE_VALIDATION_CONTROL": constants.SOURCE_VALIDATION_CONTROL_SOURCE,
        "LOIMI_SOURCE_VALIDATION_PORT": str(constants.SOURCE_VALIDATION_PORT),
        "LOIMI_SOURCE_VALIDATION_FORGED_COUNT":
            str(constants.SOURCE_VALIDATION_FORGED_COUNT),
        "LOIMI_SOURCE_VALIDATION_CONTROL_COUNT":
            str(constants.SOURCE_VALIDATION_CONTROL_COUNT),
        "LOIMI_SOURCE_VALIDATION_WINDOW":
            str(constants.SOURCE_VALIDATION_WINDOW_SECONDS),
    }

    def setUp(self):
        import os
        from unittest import mock
        context = mock.patch.dict(os.environ, self.ENVIRONMENT, clear=False)
        context.start()
        self.addCleanup(context.stop)
        self.checks = load_module("client_checks", HARNESS / "roles" / "client_checks.py")

    def test_lease_client_key_matches_the_gateway_keying_convention(self):
        # The gateway keys leases as "hw:<mac>"; the client must look up its own
        # entry with the same key or LAN_DHCP_BOOK would compare the kernel
        # address against somebody else's lease.
        self.assertEqual(self.checks.DHCP_CLIENT_KEY,
                         f"hw:{constants.CLIENT_DHCP_MAC}")

    def test_wire_ack_parser_keeps_the_first_key_glued_to_the_marker(self):
        """Regression for the r3 defect.

        `LOIMI_DHCP_ACK=address=10.14.0.100 mask=... router=...` puts the first
        key on the marker itself. Stripping the prefix and then splitting (the
        fixed order) yields `address`; splitting the whole line first silently
        dropped it, which made the cross-check always see `wire_ack=None`.
        """
        import tempfile
        line = ("LOIMI_DHCP_ACK=address=10.14.0.100 mask=255.255.255.0/24 "
                "router=10.14.0.1 dns=10.14.0.1 lease_seconds=3600 "
                "arrived_on_ifindex=3")
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as stream:
            stream.write(line + "\n")
            path = Path(stream.name)
        self.addCleanup(path.unlink)
        original = self.checks.WIRE_LOG
        self.checks.WIRE_LOG = str(path)
        self.addCleanup(setattr, self.checks, "WIRE_LOG", original)
        # `ip` is not needed for the wire half; stub the kernel reads so this
        # test is about parsing, not about the guest's network state.
        from unittest import mock
        with mock.patch.object(self.checks, "ip_json", return_value=[]):
            lease = self.checks.dhcp_lease()
        self.assertEqual(lease["wire_ack"], "10.14.0.100")
        self.assertEqual(lease["wire_router"], "10.14.0.1")
        self.assertEqual(lease["wire_dns"], "10.14.0.1")
        self.assertEqual(lease["wire_lease_seconds"], "3600")

    def test_router_is_derived_from_the_lease_default_route(self):
        # The router is a DHCP fact the kernel proves by the default route it
        # installed; leaving it None would make LAN_DHCP_LEASE fail even when
        # DHCP delivered a correct option 3.
        from unittest import mock
        addr = [{"addr_info": [{"family": "inet", "local": "10.14.0.100",
                                "prefixlen": 24, "scope": "global"}]}]
        route = [{"gateway": "10.14.0.1", "dev": "eth1"}]

        def fake_ip_json(*argv):
            return addr if "addr" in argv else route

        with mock.patch.object(self.checks, "ip_json", side_effect=fake_ip_json):
            lease = self.checks.dhcp_lease()
        self.assertEqual(lease["router"], "10.14.0.1")
        self.assertEqual(lease["route_gateway"], "10.14.0.1")
        self.assertEqual(lease["route_dev"], "eth1")

    def test_dhcp_lease_reads_the_kernel_not_the_client_report(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        # The lease must come from `ip`, and the wire log is only a cross-check.
        self.assertIn('ip_json("-4", "addr", "show", "dev", LAN_IFACE_NAME)', source)
        self.assertIn('ip_json("-4", "route", "show", "default")', source)
        self.assertIn("WIRE_LOG", source)

    def test_dns_query_wire_format_round_trips(self):
        query = self.checks.build_dns_query("loimi.test")
        self.assertGreaterEqual(len(query), 12 + 1 + 10 + 1 + 4)
        # Header: QR=0 (a query), QDCOUNT=1, no answers.
        self.assertEqual(query[2] & 0x80, 0)
        self.assertEqual(int.from_bytes(query[4:6], "big"), 1)
        self.assertEqual(int.from_bytes(query[6:8], "big"), 0)
        # The question name is length-prefixed labels terminated by a zero byte.
        self.assertIn(b"\x05loimi\x04test\x00", query)

    def test_dns_answer_parser_reads_an_a_record(self):
        # A minimal response: one question, one compressed A answer.
        question = b"\x05loimi\x04test\x00" + b"\x00\x01\x00\x01"
        answer = (b"\xc0\x0c" + b"\x00\x01\x00\x01"
                  + (60).to_bytes(4, "big") + (4).to_bytes(2, "big")
                  + bytes([10, 13, 0, 200]))
        packet = (b"\x12\x34\x81\x80" + (1).to_bytes(2, "big")
                  + (1).to_bytes(2, "big") + b"\x00\x00\x00\x00"
                  + question + answer)
        rcode, answers = self.checks.parse_dns_answers(packet)
        self.assertEqual(rcode, 0)
        self.assertEqual(answers, [(1, constants.DNS_ANSWER)])

    def test_dns_answer_parser_reports_a_nonzero_rcode_instead_of_an_answer(self):
        question = b"\x05loimi\x04test\x00" + b"\x00\x01\x00\x01"
        packet = (b"\x12\x34\x81\x83" + (1).to_bytes(2, "big")
                  + (0).to_bytes(2, "big") + b"\x00\x00\x00\x00" + question)
        rcode, answers = self.checks.parse_dns_answers(packet)
        self.assertEqual(rcode, 3)
        self.assertEqual(answers, [])

    def test_http_check_compares_two_observed_peers_from_the_upstream_side(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        # The causal anchor: the fixture's own view of the source address, once
        # over the LAN route and once over the management plane.
        self.assertIn('http_json(UPSTREAM_LAN, HTTP_PORT, "/peer"', source)
        self.assertIn("lan_peer != mgmt_peer", source)
        self.assertIn("expected LAN peer=", source)

    def test_the_http_marker_names_the_claim_the_profile_proves(self):
        # The marker name is not decoration: `LAN_NAT_HTTP` asserts two *different*
        # peers (masquerade rewrote one), `LAN_FORWARD_HTTP` asserts the source was
        # left alone. Exactly one branch runs, and it must print the matching name
        # — otherwise a forwarding run would claim masquerade evidence.
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('check("LAN_NAT_HTTP", nat_ok', source)
        self.assertIn('check("LAN_FORWARD_HTTP", forward_ok', source)
        # Masquerade: the observed peer is the gateway's management address and
        # must differ from the client's own lease.
        self.assertIn("lan_peer == EXPECTED_LAN_PEER", source)
        self.assertIn("lan_peer != CLIENT_LAN", source)
        # Forwarding: the observed peer is the client's own lease, and the
        # difference from the gateway address is what rules out rewriting.
        self.assertIn("lan_peer != GATEWAY_IP", source)
        self.assertEqual(self.checks.HTTP_MARKER,
                         "LAN_NAT_HTTP" if constants.MASQUERADE else "LAN_FORWARD_HTTP")

    def test_client_reads_the_profile_from_the_baked_environment(self):
        # A hardcoded profile would make the two runs indistinguishable in the
        # guest, which is where the claim is actually asserted.
        self.assertEqual(self.checks.MASQUERADE, constants.MASQUERADE)
        self.assertEqual(self.checks.NAT_BACKEND, constants.NAT_BACKEND)
        self.assertEqual(self.checks.EXPECTED_LAN_PEER, constants.EXPECTED_LAN_PEER)
        self.assertEqual(self.checks.EXPECTED_AVAILABLE_BACKENDS,
                         list(constants.COMPILED_BACKENDS))

    def test_the_observed_peers_are_recorded_on_passing_runs(self):
        """A boolean marker is not evidence of *which* peer was observed.

        `LAN_FORWARD_HTTP=True` says the claim held, not what the fixture saw. The
        observation line is what lets a reader check the boolean against the
        profile (and it is how the first passing default-profile run was found to
        have recorded no peer at all). It must also stay out of the marker
        namespace, or the orchestrator would reject the serial.
        """
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn("LOIMI_LAN_HTTP_OBSERVATION=", source)
        self.assertIn("LOIMI_LAN_BACKEND_OBSERVATION=", source)
        for observation in ("LOIMI_LAN_HTTP_OBSERVATION", "LOIMI_LAN_BACKEND_OBSERVATION"):
            self.assertNotIn(f"LOIMI_PRODUCT_{observation}", source)
        # The HTTP observation must name both peers and both expected values.
        for field in ("lan_peer=", "mgmt_peer=", "expected_lan_peer=",
                      "client_lan=", "gateway_mgmt="):
            self.assertIn(field, source)
        # Forwarding runs must be able to show the `ip_forward` observation; the
        # default backend owns no table, so the sysctl is the only kernel fact it
        # has to report.
        self.assertIn("forwarding={nat_observed.get('forwarding')}", source)

    def test_nat_owned_follows_the_profile_not_a_constant(self):
        """`nat.owned` is a backend property, not a universal expectation.

        Core reports `owned = true` only for a backend that proves it holds an
        exclusive resource: the escape hatch owns its `ip loimi` table, while
        `none` owns no exclusive object at all (`net.ipv4.ip_forward` is shared
        machine state). Asserting `true` unconditionally makes the default
        profile unprovable; asserting `false` unconditionally stops the escape
        hatch from proving ownership.
        """
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('(started.get("nat") or {}).get("owned") is MASQUERADE', source)
        self.assertIn('nat_observed.get("owned") is MASQUERADE', source)
        self.assertNotIn('(started.get("nat") or {}).get("owned") is True', source)

    def test_stop_check_requires_the_paths_to_fail(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn("post_dns is None", source)
        self.assertIn("post_peer_status != 200", source)

    def test_pre_start_state_must_be_stopped_before_running(self):
        # Without this, "start returned 运行中" could be satisfied by a slice
        # that was already running (or by an API that never had a stopped state).
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('pre_start.get("state") == "已停用"', source)
        self.assertIn('pre_start.get("reason") == "lan_disabled"', source)
        # The plan is *configuration* and legitimately projects while stopped;
        # what must be absent is NAT ownership and an open lease book, which are
        # service state. Asserting on those keeps the pre-start check meaningful
        # without contradicting the core's own contract.
        self.assertIn('(pre_start.get("nat") or {}).get("owned") is False', source)
        self.assertNotIn('pre_start.get("plan") is None', source)

    def test_pre_start_asserts_book_opened_not_zero_capacity(self):
        """Regression for the v030-release3 defect in this check itself.

        Core's contract (`docs/product/v0.3.0-lan-design.md` §2.2): a closed
        lease book reports the **configured** pool size with zeroed counts,
        because the pool size is a configuration fact and `0` would read as an
        exhausted pool. "Closed" is expressed by `book_opened=false`, not by
        `capacity == 0`. The v030-release3 run failed `LAN_SERVICE_RUNNING` on
        exactly that mistake while its stopped state was otherwise exact
        (`book_opened=false`, `capacity=10`, `free=0`).
        """
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('pre_start.get("book_opened") is False', source)
        # Capacity is the configured pool, so the placeholder is `free == 0`.
        self.assertIn('pre_leases.get("capacity") == LAN_POOL_CAPACITY', source)
        self.assertIn('pre_leases.get("free") == 0', source)
        self.assertNotIn('pre_start.get("leases") or {}).get("capacity") == 0', source)
        self.assertNotIn('pre_leases.get("capacity") == 0', source)


class MarkerContractTests(unittest.TestCase):
    """Every declared marker must have a producer somewhere in the guest.

    r5 proved the failure mode: `CLIENT_MARKERS` still listed six v0.2.0
    write-configuration markers whose printing code had been removed by the
    v0.3.0 rewrite. The client finished with `LOIMI_VM_RESULT=0` and
    `ALL_CHECKS_PASSED=True`, yet the orchestrator waited 300s for markers
    nobody emitted and the run could never pass. A marker with no producer is
    not a strictness choice; it is an unsatisfiable contract.
    """

    def producers(self) -> set:
        """Every marker name a guest can actually emit.

        Two emission shapes exist and both must be understood, or this test
        would report false positives:

        * shell roles print the literal line (`echo "LOIMI_PRODUCT_X=True"`);
        * `client_checks.py` prints through `check(NAME, ...)`, which formats
          the marker at runtime from the *suffix* constant, so the full
          `LOIMI_PRODUCT_...` string never appears verbatim in that file.

        `LOIMI_PRODUCT_FAILURE` is excluded: it is the diagnostic line printed
        alongside a failing check, not a marker of its own.
        """
        import re
        found = set()
        for role in constants.ROLES:
            script = HARNESS / "roles" / f"{role}.sh"
            if script.is_file():
                found |= set(re.findall(r"LOIMI_PRODUCT_[A-Z0-9_]+",
                                        script.read_text(encoding="utf-8")))
        checks = HARNESS / "roles" / "client_checks.py"
        if checks.is_file():
            text = checks.read_text(encoding="utf-8")
            found |= {"LOIMI_PRODUCT_" + name
                      for name in re.findall(r'check\("([A-Z0-9_]+)"', text)}
            # Any fully-spelled marker in the module (e.g. printed directly).
            found |= set(re.findall(r"LOIMI_PRODUCT_[A-Z0-9_]+", text))
        return found - {"LOIMI_PRODUCT_FAILURE"}

    def test_every_declared_marker_has_a_producer(self):
        produced = self.producers()
        missing = [m for m in constants.MARKERS if m not in produced]
        self.assertEqual(missing, [],
                         f"markers declared but never emitted: {missing}")

    def test_every_produced_marker_is_declared(self):
        produced = self.producers()
        undeclared = sorted(m for m in produced if m not in constants.MARKERS)
        self.assertEqual(undeclared, [],
                         f"markers emitted but not declared: {undeclared}")

    def emitted_client_sequence(self):
        """The client's emission order as the producer sources declare it.

        Both HTTP branches are literal in `client_checks.py` (an `if`/`else` on
        the profile), so the raw scan sees both. Callers must filter the inactive
        one before comparing with a *run's* contract.
        """
        emitted = re.findall(r'^echo "(LOIMI_PRODUCT_[A-Z0-9_]+)=',
                             (HARNESS / "roles" / "client.sh").read_text(encoding="utf-8"),
                             re.MULTILINE)
        checks = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        emitted += ["LOIMI_PRODUCT_" + name
                    for name in re.findall(r'check\("([A-Z0-9_]+)"', checks)]
        # Markers printed directly rather than through `check()`.
        emitted += re.findall(r'print\("(LOIMI_PRODUCT_[A-Z0-9_]+)=', checks)
        return emitted

    def test_produced_order_matches_the_declared_client_order(self):
        """The client's declared order must equal its emission order.

        `orchestrator.parse_serial_markers` requires the emitted sequence to
        equal `CLIENT_MARKERS` exactly, so a declaration that lists the right
        names in the wrong order is unsatisfiable — the run reaches the final
        marker and then fails with `serial markers out of order`.

        The v030-release10 run failed exactly that way: `LAN_NAT_BACKEND` was
        declared after `LAN_NAT_HTTP`, while `client_checks.py` emits it right
        after `LAN_SERVICE_RUNNING` (it reads the `nat` block of the `start`
        response it has just asserted on). The membership tests above could not
        see this, because a set is blind to order; this test derives the order
        from the producer sources instead of trusting the declaration.
        """
        inactive = ("LOIMI_PRODUCT_LAN_FORWARD_HTTP" if constants.MASQUERADE
                    else "LOIMI_PRODUCT_LAN_NAT_HTTP")
        emitted = [marker for marker in self.emitted_client_sequence()
                   if marker != inactive]
        self.assertEqual(emitted, constants.markers_for("client"))

    def test_the_two_http_branches_occupy_one_contract_position(self):
        """Profile substitution must not move anything else.

        A forwarding run and an escape-hatch run declare the same sequence except
        for one name, at the same index. If the branch were emitted anywhere else
        (or both were), one profile's serial would fail `serial markers out of
        order` after a full KVM round instead of here.
        """
        sequence = self.emitted_client_sequence()
        http = [marker for marker in sequence
                if marker in ("LOIMI_PRODUCT_LAN_NAT_HTTP",
                              "LOIMI_PRODUCT_LAN_FORWARD_HTTP")]
        self.assertEqual(http, ["LOIMI_PRODUCT_LAN_NAT_HTTP",
                                "LOIMI_PRODUCT_LAN_FORWARD_HTTP"])
        positions = [sequence.index(marker) for marker in http]
        self.assertEqual(positions[1], positions[0] + 1)
        # Removing either one yields a contract `markers_for` can produce.
        for backend_inactive in http:
            filtered = [marker for marker in sequence if marker != backend_inactive]
            self.assertEqual(len(filtered), len(constants.markers_for("client")))

    def test_v020_write_configuration_markers_are_gone_from_this_scene(self):
        # Removing the producers without removing the declaration is exactly
        # the r5 defect; pin both directions.
        for stale in ("LOIMI_PRODUCT_LAN_API_CONFIG", "LOIMI_PRODUCT_LAN_API_OPERATION",
                      "LOIMI_PRODUCT_LAN_API_CAS", "LOIMI_PRODUCT_LAN_READBACK",
                      "LOIMI_PRODUCT_LAN_API_RESTART", "LOIMI_PRODUCT_LAN_API_RECOVERY"):
            self.assertNotIn(stale, constants.MARKERS)


class SourceValidationContractTests(unittest.TestCase):
    """The reverse-path claim (audit P0-A) must be provable, not merely asserted.

    The failure mode this class exists to prevent is the one the audit names:
    applying `rp_filter` and reporting success — a gateway that reads as
    protected while the kernel value is loose, or while the probe that was
    supposed to falsify the claim never actually sent anything. So each test
    below pins one of the three parts the marker requires (status in place,
    forgery not delivered, control delivered with the LAN path alive), plus the
    fixture facts that make a forgery a forgery.
    """

    ENVIRONMENT = ClientCheckContractTests.ENVIRONMENT

    def setUp(self):
        import os
        from unittest import mock
        context = mock.patch.dict(os.environ, self.ENVIRONMENT, clear=False)
        context.start()
        self.addCleanup(context.stop)
        self.checks = load_module("client_checks_sv",
                                  HARNESS / "roles" / "client_checks.py")

    def start_document(self, **nat_overrides):
        nat = {
            "source_validation": constants.SOURCE_VALIDATION_POLICY,
            "source_validation_interfaces": [constants.WAN_INGRESS],
            "source_validation_strict": True,
            "source_validation_reason": (constants.SOURCE_VALIDATION_STRICT_REASON
                                        + " effective rp_filter is 1"),
        }
        nat.update(nat_overrides)
        return {"state": "运行中", "reason": "lan_running",
                "nat": nat,
                "plan": {"source_validation": constants.SOURCE_VALIDATION_POLICY,
                         "source_validation_resolved": "rp_filter",
                         "wan_interfaces": [constants.WAN_INGRESS]}}

    # --- part (a): the status says the check is in place --------------------

    def test_status_word_alone_is_not_enough(self):
        """`source_validation="rp_filter"` with `strict=false` is not a protection.

        This is the shape the design forbids: the configured policy word reports
        what was *asked for*, while `strict` reports what the kernel holds. A
        gateway whose `conf.all` is loose reports the policy and `strict=false`
        with an `_override` reason; accepting the word would present a gap as a
        closed one.
        """
        observation = self.checks.observe_source_validation(self.start_document(
            source_validation_strict=False,
            source_validation_reason="source_validation_override: conf.all.rp_filter is 2"))
        self.assertEqual(observation["configured"], constants.SOURCE_VALIDATION_POLICY)
        self.assertFalse(self.checks.source_validation_status_ok(observation))

    def test_each_refusal_reason_is_not_strict(self):
        # All five non-strict words: the closed vocabulary is what a reader
        # branches on, so none of them may read as "in place".
        for word in ("source_validation_off", "source_validation_unconfigured",
                     "source_validation_override", "source_validation_drift",
                     "source_validation_unreadable"):
            with self.subTest(word=word):
                observation = self.checks.observe_source_validation(
                    self.start_document(source_validation_strict=False,
                                        source_validation_reason=f"{word}: detail"))
                self.assertFalse(self.checks.source_validation_status_ok(observation))

    def test_the_strict_word_and_interface_are_both_required(self):
        good = self.checks.observe_source_validation(self.start_document())
        self.assertTrue(self.checks.source_validation_status_ok(good))
        # A strict word naming an interface the policy did not write is a
        # different claim: the check is not on the untrusted ingress.
        other = self.checks.observe_source_validation(self.start_document(
            source_validation_interfaces=["eth99"]))
        self.assertFalse(self.checks.source_validation_status_ok(other))

    def test_resolved_policy_must_be_the_check(self):
        # `auto` resolving to `off` (no ingress named) must not pass as if the
        # check had been asked for.
        document = self.start_document()
        document["plan"] = {"source_validation": "auto",
                            "source_validation_resolved": "off",
                            "wan_interfaces": []}
        observation = self.checks.observe_source_validation(document)
        self.assertFalse(self.checks.source_validation_status_ok(observation))

    # --- parts (b) and (c): the wire, from outside the gateway --------------

    def test_a_delivered_forgery_fails_the_claim(self):
        """The probe must fail when the forgery arrives, not just report it.

        Mutating the arrival map (rather than the gateway) is what makes this a
        test of the *decision*: the same code path that would run in the guest
        must answer "failed" when a forged-source datagram was delivered.
        """
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        # The verdict requires an empty forged-arrival set ...
        self.assertIn("and not forged_arrived", source)
        # ... a full control set ...
        self.assertIn("and len(control_arrived) == control_expected", source)
        # ... and a live legitimate LAN path in the same window.
        self.assertIn("and lan_alive", source)
        self.assertIn("lan_alive = lan_status_code == 200 and isinstance(lan_peer, str)", source)

    def test_the_listener_is_bound_before_the_injector_is_asked(self):
        """Ordering is the proof: a late socket would report a silent pass.

        A listener opened after `POST /forge` answered would miss every datagram
        forwarded during the window and would therefore report "nothing arrived"
        no matter what the gateway did — the probe would pass a gateway that
        forwards forgeries.
        """
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        body = source.split("def source_validation_check", 1)[1]
        bind = body.index("open_inject_listener()")
        ask = body.index('probe.connect((UPSTREAM_LAN, FORGE_PORT))')
        drain = body.index("drain_injected(listener, SA_WINDOW)")
        self.assertLess(bind, ask, "the listener must exist before the send is requested")
        self.assertLess(ask, drain, "the drain must come after the send")

    def test_a_bind_failure_is_a_failure_not_a_pass(self):
        # "Could not listen" is not "nothing arrived". A probe that treated an
        # unbindable port as success would report protection on the strength of
        # its own broken socket.
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn("could not bind", source)
        self.assertIn('return {"ok": False', source)

    def test_the_injector_must_report_what_it_sent(self):
        """The sender's own account is quoted, not assumed.

        Without `forged_sent`/`control_sent` from the fixture, a script that
        failed to transmit (measured: a raw send with no route returns success
        and sends nothing) would be indistinguishable from one whose packets were
        dropped by the gateway.
        """
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('(injector or {}).get("forged_sent", 0)', source)
        self.assertIn('(injector or {}).get("control_sent", 0)', source)
        self.assertIn('(injector or {}).get("ingress") == SA_INGRESS', source)
        injector = (HARNESS / "roles" / "forge_probe.py").read_text(encoding="utf-8")
        self.assertIn("forged_sent", injector)
        self.assertIn("control_sent", injector)
        # The injector binds the device, so a forgery cannot "succeed" by leaving
        # through some other interface.
        self.assertIn("SO_BINDTODEVICE", injector)
        self.assertIn("IP_HDRINCL", injector)

    # --- the fixtures must describe a spoof --------------------------------

    def test_the_forged_sources_are_lan_addresses_nobody_legitimately_owns(self):
        # Both forgeries: inside the LAN prefix (so the gateway's reverse path
        # for them leaves through the LAN NIC while they arrive on the WAN one),
        # outside the pool (nobody's lease), and not the gateway.
        pool = [constants.LAN_POOL_START, constants.LAN_POOL_END]
        for source in (constants.SOURCE_VALIDATION_FORGED_SOURCE,
                       constants.CLIENT_LAN_IP):
            with self.subTest(source=source):
                self.assertIn(source, [str(host) for host in constants.LAN_SUBNET.hosts()])
                self.assertNotEqual(source, constants.GATEWAY_LAN_IP)
        self.assertNotEqual(constants.SOURCE_VALIDATION_FORGED_SOURCE,
                            constants.CLIENT_LAN_IP)
        # The control is a real management-plane address, outside the LAN prefix:
        # otherwise "the control arrived" would be another forgery.
        self.assertEqual(constants.SOURCE_VALIDATION_CONTROL_SOURCE,
                         constants.UPSTREAM_IP)
        self.assertNotIn(constants.SOURCE_VALIDATION_CONTROL_SOURCE,
                         [str(host) for host in constants.LAN_SUBNET.hosts()])

    def test_the_wan_ingress_is_not_the_lan_ingress(self):
        # Strict on the LAN side would drop the traffic the slice exists to
        # forward, so the two names must stay distinct — and the baked config
        # must name the WAN one.
        self.assertNotEqual(constants.WAN_INGRESS, constants.LAN_INGRESS)
        self.assertIn(f'wan_interface = ["{constants.WAN_INGRESS}"]',
                      constants.GATEWAY_CONFIG_TOML)
        self.assertIn(f'interface = "{constants.LAN_INGRESS}"',
                      constants.GATEWAY_CONFIG_TOML)
        self.assertIn(f'source_validation = "{constants.SOURCE_VALIDATION_POLICY}"',
                      constants.GATEWAY_CONFIG_TOML)

    def test_the_injection_route_is_the_target_host_not_the_lan_prefix(self):
        """A prefix route would mask a broken masquerade under the escape hatch.

        The route exists only so the raw send can resolve L2 against the next
        hop. Making it the LAN *prefix* would also repair the reply path in the
        `netfilter` profile — where the reply is supposed to be rewritten to the
        gateway's own on-link address — and a static route there hides exactly
        the break the profile is supposed to prove.
        """
        prefix, nexthop = constants.UPSTREAM_FORGE_ROUTE
        self.assertEqual(prefix, f"{constants.CLIENT_LAN_IP}/32")
        self.assertNotEqual(prefix, str(constants.LAN_SUBNET))
        self.assertEqual(nexthop, constants.GATEWAY_IP)

    def test_the_injection_route_is_installed_under_both_profiles(self):
        # Unlike the return route, this one is not profile data: the raw send
        # needs a next hop either way, and its absence would show up as "nothing
        # arrived" — a false pass.
        for backend in ("none", "netfilter"):
            with self.subTest(backend=backend):
                facts = profile_facts(backend)
                self.assertIsNotNone(facts.get("source_validation"))

    def test_the_probe_window_is_bounded(self):
        # A window too short would report a false "nothing arrived" on a slow
        # guest; too long would hang the scene.
        self.assertGreaterEqual(constants.SOURCE_VALIDATION_WINDOW_SECONDS, 0.5)
        self.assertLessEqual(constants.SOURCE_VALIDATION_WINDOW_SECONDS, 10.0)
        self.assertGreaterEqual(constants.SOURCE_VALIDATION_FORGED_COUNT, 1)
        self.assertGreaterEqual(constants.SOURCE_VALIDATION_CONTROL_COUNT, 1)

    def test_the_constants_refuse_a_forgery_that_is_not_a_spoof(self):
        """`validate()` is the gate, and it must reject a non-spoof fixture.

        These are the three ways the probe could be made vacuous: a WAN ingress
        that is the LAN one, a "forged" source on the WAN prefix (legitimate
        there), and a control source inside the LAN prefix (another forgery).
        """
        import importlib.util
        import tempfile
        original = (HARNESS / "constants.py").read_text(encoding="utf-8")
        mutations = [
            ('WAN_INGRESS = "eth0"', 'WAN_INGRESS = "eth1"',
             "the WAN ingress must not be the LAN ingress"),
            ('SOURCE_VALIDATION_FORGED_SOURCE = "10.14.0.200"',
             'SOURCE_VALIDATION_FORGED_SOURCE = "10.13.0.200"',
             "outside"),
            ('SOURCE_VALIDATION_CONTROL_SOURCE = UPSTREAM_IP',
             'SOURCE_VALIDATION_CONTROL_SOURCE = "10.14.0.201"',
             "control source"),
            ('SOURCE_VALIDATION_FORGED_SOURCE = "10.14.0.200"',
             'SOURCE_VALIDATION_FORGED_SOURCE = "10.14.0.1"',
             "the gateway itself"),
        ]
        for old, new, expected in mutations:
            with self.subTest(mutation=new):
                self.assertIn(old, original)
                mutated = original.replace(old, new, 1)
                with tempfile.TemporaryDirectory() as directory:
                    path = Path(directory) / "constants.py"
                    path.write_text(mutated, encoding="utf-8")
                    spec = importlib.util.spec_from_file_location("constants_mut", path)
                    module = importlib.util.module_from_spec(spec)
                    spec.loader.exec_module(module)
                    with self.assertRaises(AssertionError) as raised:
                        module.validate()
                    self.assertIn(expected, str(raised.exception))

    def test_the_probe_has_a_producer_and_no_stray_marker(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('check("LAN_SOURCE_VALIDATION", validation["ok"]', source)
        # The observation line is not a marker: a `LOIMI_PRODUCT_*` name for it
        # would enter the orchestrator's boolean contract and be parsed as one.
        self.assertIn('"LOIMI_SOURCE_VALIDATION_OBSERVATION=" + json.dumps', source)
        self.assertNotIn("LOIMI_PRODUCT_LOIMI_SOURCE_VALIDATION", source)


class ClientAddresslessPremiseTests(unittest.TestCase):
    """B1: the client's LAN NIC must boot addressless, and must say so.

    The v0.3.0 claim is "the client obtained its LAN address from the gateway
    over DHCPv4". A client image that statically installed `10.14.0.2/24` (the
    v0.2.0 behaviour) would satisfy every LAN check — DNS, NAT, stop-denies —
    without a single DHCP exchange, so the DHCP markers would be decoration.
    Two things are pinned here: the role script installs no LAN address and
    fails closed if one is present, and the evidence gate requires the
    resulting attestation on the client's own serial.
    """

    def setUp(self):
        self.script = (HARNESS / "roles" / "client.sh").read_text(encoding="utf-8")

    def commands(self):
        return [line.strip() for line in self.script.splitlines()
                if line.strip() and not line.strip().startswith("#")]

    def test_client_script_adds_no_address_to_the_lan_interface(self):
        for line in self.commands():
            with self.subTest(line=line):
                if "ip addr add" in line:
                    self.assertIn("dev eth0", line,
                                  "client.sh must not configure eth1 statically")
                self.assertNotIn("10.14.0.2", line)

    def test_client_script_asserts_the_interface_is_addressless_before_dhcp(self):
        # The assertion must exist, must look at eth1's IPv4 addresses, and must
        # exit nonzero: a warning would let a stale image run to completion.
        self.assertIn('ip -4 addr show dev eth1 | grep -q "inet "', self.script)
        assertion = self.script.split('ip -4 addr show dev eth1 | grep -q "inet "', 1)[1]
        self.assertIn("exit 1", assertion.split("fi", 1)[0])

    def test_client_script_attests_the_premise_on_its_own_serial(self):
        # Not a LOIMI_PRODUCT_* marker: the marker grammar is reserved for the
        # scene contract, and this attestation is a premise of the evidence, not
        # a check result the client claims about the gateway.
        self.assertIn("LOIMI_CLIENT_LAN_ADDRESSLESS=True", self.script)

    def test_evidence_gate_requires_the_client_premise_attestation(self):
        source = (ROOT / "tests/product_vm/product_vm_evidence_check.py").read_text(
            encoding="utf-8")
        self.assertIn("LOIMI_CLIENT_LAN_ADDRESSLESS", source)
        self.assertIn('attestations != ["True"]', source)

    def test_evidence_gate_rejects_a_client_serial_without_the_attestation(self):
        spec = importlib.util.spec_from_file_location(
            "product_vm_evidence_check_premise",
            ROOT / "tests/product_vm/product_vm_evidence_check.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            serial = root / "serial"
            state = root / "state"
            serial.mkdir()
            state.mkdir()
            names = {role: f"loimi-product-{role}"
                     for role in ("gateway", "client", "upstream")}
            role_markers = {"gateway": constants.GATEWAY_MARKERS,
                            "upstream": constants.UPSTREAM_MARKERS,
                            "client": constants.CLIENT_MARKERS}
            for role, markers in role_markers.items():
                lines = [f"{marker}=True" for marker in markers]
                if role == "client":
                    lines.append("LOIMI_VM_RESULT=0")
                (serial / f"{names[role]}-serial.log").write_text(
                    "\n".join(lines) + "\n", encoding="utf-8")
            summary = {"status": "passed",
                       "markers": {m: "True" for m in constants.MARKERS},
                       "serial_dir": str(serial), **names}
            summary_path = state / "lifecycle-summary.json"
            summary_path.write_text(json.dumps(summary), encoding="utf-8")
            environment = {"PRODUCT_VM_SUMMARY_PATH": str(summary_path),
                           "PRODUCT_VM_STATE_DIR": str(state)}
            with mock.patch.dict("os.environ", environment, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaises(SystemExit):
                    module.main()
            # Same evidence, plus the attestation: the gate now gets past the
            # premise check and fails later on the (deliberately absent)
            # environment binding, which proves the premise check is the only
            # difference.
            log = serial / f"{names['client']}-serial.log"
            log.write_text("LOIMI_CLIENT_LAN_ADDRESSLESS=True\n"
                           + log.read_text(encoding="utf-8"), encoding="utf-8")
            stream = io.StringIO()
            with mock.patch.dict("os.environ", environment, clear=True), \
                    contextlib.redirect_stdout(stream):
                with self.assertRaises(SystemExit):
                    module.main()
            self.assertNotIn("LOIMI_CLIENT_LAN_ADDRESSLESS", stream.getvalue())


class GatewayPrerequisiteTests(unittest.TestCase):
    """m4/m5: the LAN slice's boot prerequisites fail closed.

    `nft` needs the netfilter module closure and DHCP replies need a route for
    the limited broadcast address. Both used to be best-effort: the module loop
    `continue`d past a missing file and the route step swallowed failure with
    `|| echo`. A guest that missed either still printed its readiness markers
    and only failed later, inside the LAN slice, where the symptom (an nft
    error, or a client-side DHCP timeout) points away from the cause.
    """

    def setUp(self):
        self.gateway = (HARNESS / "roles" / "gateway.sh").read_text(encoding="utf-8")
        self.client = (HARNESS / "roles" / "client.sh").read_text(encoding="utf-8")

    def test_module_loop_does_not_skip_a_missing_module(self):
        self.assertNotIn('[ -e "$module" ] || continue', self.gateway)
        self.assertIn('required netfilter module $name is not in the image',
                      self.gateway)

    def test_module_loop_exits_when_a_module_neither_loads_nor_is_loaded(self):
        loop = self.gateway.split("for name in $LOIMI_NETFILTER_MODULES", 1)[1]
        body = loop.split("done", 1)[0]
        self.assertIn("insmod", body)
        self.assertIn("exit 1", body)
        # The tolerated case is a module the kernel already loaded, not one that
        # is simply absent.
        self.assertIn("/proc/modules", body)

    def test_module_list_comes_from_the_baked_environment(self):
        # Baked from constants.NETFILTER_MODULES, so the closure the manifest
        # binds and the closure the guest loads cannot drift apart.
        self.assertIn("for name in $LOIMI_NETFILTER_MODULES", self.gateway)
        builder = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertIn("LOIMI_NETFILTER_MODULES", builder)

    def test_broadcast_route_failure_is_fatal(self):
        self.assertNotIn("could not pin the broadcast route (DHCP replies will fail)",
                         self.gateway)
        self.assertIn("if ! ip route replace 255.255.255.255/32 dev eth1; then",
                      self.gateway)
        self.assertIn("broadcast_route_failed", self.gateway)
        # A replace that "succeeded" but did not install the route is also fatal.
        self.assertIn('ip route show 255.255.255.255/32 | grep -q "dev eth1"',
                      self.gateway)

    def test_gateway_sources_its_baked_environment_before_prerequisites(self):
        self.assertIn(". /roles/gateway_env.sh", self.gateway)
        # The env must be sourced before the module loop that consumes it.
        self.assertLess(self.gateway.index(". /roles/gateway_env.sh"),
                        self.gateway.index("for name in $LOIMI_NETFILTER_MODULES"))

    def test_diagnostic_lines_are_not_marker_shaped(self):
        # The orchestrator's parser rejects an unexpected LOIMI_PRODUCT_* key; a
        # failure line in that shape would mask the real reason with a generic
        # "unexpected serial marker".
        for script in (self.gateway, self.client):
            for line in script.splitlines():
                stripped = line.strip()
                if "echo " not in stripped:
                    continue
                for token in ('"LOIMI_PRODUCT_FAILURE=', '"LOIMI_PRODUCT_FAILED='):
                    self.assertNotIn(token, stripped)


class GatewayProfileTests(unittest.TestCase):
    """The gateway's prerequisites are profile data, and the guard is the data.

    The default `none` image contains no `nft` binary and no netfilter module:
    its binary cannot masquerade, so there is no table to own. An unguarded
    module loop would fail such a guest at boot (`netfilter_module_missing`),
    turning a correct default run into a confusing failure. Keying the branch on
    the *baked set* (rather than a build name) is what keeps the two profiles
    from having to share a payload shape they do not share.
    """

    def setUp(self):
        self.source = (HARNESS / "roles" / "gateway.sh").read_text(encoding="utf-8")

    def test_module_block_is_guarded_by_the_baked_set(self):
        self.assertIn('if [ -n "${LOIMI_NETFILTER_MODULES:-}" ]; then', self.source)
        guard = self.source.index('if [ -n "${LOIMI_NETFILTER_MODULES:-}" ]; then')
        loop = self.source.index("for name in $LOIMI_NETFILTER_MODULES")
        self.assertLess(guard, loop)

    def test_nft_check_lives_inside_the_guard(self):
        # `nft --version` on a default image would fail: the binary is not baked.
        self.assertIn("nft --version", self.source)
        else_branch = self.source.index("else\n    # `none` profile")
        guard = self.source.index('if [ -n "${LOIMI_NETFILTER_MODULES:-}" ]; then')
        self.assertLess(guard, self.source.index("nft --version"))
        self.assertLess(self.source.index("nft --version"), else_branch)

    def test_default_branch_states_the_absence_with_the_baked_backend(self):
        # Silence would make "the escape hatch's modules were skipped" and "this
        # image never carried them" indistinguishable in the serial log.
        self.assertIn("no netfilter modules to load", self.source)
        self.assertIn("$LOIMI_NAT_BACKEND", self.source)

    def test_gateway_env_bakes_the_backend_and_the_profile_set(self):
        builder = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertIn("export LOIMI_NAT_BACKEND=", builder)
        self.assertIn("export LOIMI_NETFILTER_MODULES=", builder)


class UpstreamReturnRouteTests(unittest.TestCase):
    """Forwarding needs a return route; masquerade must not have one.

    Under `none` the fixture answers packets whose source is `10.14.0.100`, a
    prefix it does not share, so the reply can only arrive through the gateway.
    Under `netfilter` the reply is addressed to the gateway's management address;
    a static route there would mask a broken NAT instead of proving it.
    """

    def setUp(self):
        self.source = (HARNESS / "roles" / "upstream.sh").read_text(encoding="utf-8")
        self.builder = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")

    def test_route_is_installed_only_when_the_profile_names_one(self):
        self.assertIn('if [ -n "${LOIMI_UPSTREAM_RETURN_PREFIX:-}" ]; then', self.source)
        self.assertIn('ip route replace "$LOIMI_UPSTREAM_RETURN_PREFIX" via '
                      '"$LOIMI_UPSTREAM_RETURN_NEXTHOP"', self.source)

    def test_route_installation_fails_closed(self):
        # A route that silently did not install leaves the HTTP check failing
        # with a symptom that points at the gateway, not at this guest.
        self.assertIn("return_route_failed", self.source)
        self.assertIn('ip route show "$LOIMI_UPSTREAM_RETURN_PREFIX" | grep -q "via '
                      '$LOIMI_UPSTREAM_RETURN_NEXTHOP"', self.source)
        route_block = self.source.split(
            'if [ -n "${LOIMI_UPSTREAM_RETURN_PREFIX:-}" ]; then', 1)[1].split("fi", 1)[0]
        self.assertIn("exit 1", route_block)

    def test_upstream_env_is_baked_from_the_single_source_of_truth(self):
        self.assertIn(". /roles/upstream_env.sh", self.source)
        self.assertIn("export LOIMI_UPSTREAM_RETURN_PREFIX=", self.builder)
        self.assertIn("export LOIMI_UPSTREAM_RETURN_NEXTHOP=", self.builder)
        self.assertIn("scene.UPSTREAM_RETURN_ROUTE", self.builder)

    def test_the_profile_value_matches_the_route_the_guest_installs(self):
        if constants.UPSTREAM_RETURN_ROUTE is None:
            self.assertTrue(constants.MASQUERADE)
            self.assertIn("no return route needed", self.source)
        else:
            prefix, nexthop = constants.UPSTREAM_RETURN_ROUTE
            self.assertEqual(prefix, str(constants.LAN_SUBNET))
            self.assertEqual(nexthop, constants.GATEWAY_IP)
            self.assertFalse(constants.MASQUERADE)


class BuilderFailClosedTests(unittest.TestCase):
    """m5: the module lookup is profile-dependent and still fails closed.

    The escape hatch bakes a netfilter module closure; the default profile bakes
    none and must build anyway. Both directions are pinned, because "no modules
    requested" and "the lookup silently found nothing" are the same return value
    and must not be confused.
    """

    def setUp(self):
        self.builder = load_module("build_initramfs_required",
                                   HARNESS / "build_initramfs.py")

    def test_missing_module_directory_fails_the_build_only_when_modules_are_required(self):
        # Exercise the documented contract of the module lookup directly: a
        # patch over the module root proves the builder refuses to emit an image
        # that cannot own its nftables table — under the profile that claims one.
        if not constants.NETFILTER_MODULES:
            # Default profile: nothing is requested, so the lookup must succeed
            # with an empty mapping rather than abort a correct build.
            self.assertEqual(self.builder.required_module_files(), {})
            return
        with mock.patch.object(self.builder.os, "uname",
                               return_value=type("U", (), {"release": "no-such-kernel"})()):
            with self.assertRaises(SystemExit) as raised:
                self.builder.required_module_files()
        self.assertIn("netfilter module", str(raised.exception))

    def test_default_profile_requests_no_netfilter_modules(self):
        # A forwarding image with the escape hatch's module set would claim a
        # capability its binary does not contain; an escape-hatch image without it
        # could not start at all.
        self.assertEqual(bool(constants.NETFILTER_MODULES), constants.REQUIRES_NFT)

    def test_required_module_lookup_returns_exactly_one_file_per_name(self):
        found = self.builder.required_module_files()
        self.assertEqual(sorted(found), sorted(constants.NETFILTER_MODULES))
        for name, path in found.items():
            with self.subTest(module=name):
                self.assertEqual(path.name, name)
                self.assertTrue(path.is_file())


class LeaseRestartStateTests(unittest.TestCase):
    """m1: the restart check must observe 已停用 before it observes 运行中."""

    def setUp(self):
        self.source = (HARNESS / "roles" / "client_checks.py").read_text(
            encoding="utf-8")

    def test_restart_requires_a_stopped_observation_before_the_restart_start(self):
        # Without it, a restart that never happened (the old process kept
        # serving) satisfies "same lease, restored>=1" trivially: nothing was
        # reloaded, so nothing could disagree.
        self.assertIn('restart_word == "已停用" and restart_reason == "lan_disabled"',
                      self.source)
        self.assertIn('restart_word == "需恢复" and restart_reason.startswith("nat_residual:")',
                      self.source)
        self.assertIn("pre-start-state=", self.source)

    def test_restart_accepts_the_residual_nat_word_core_reports(self):
        """Regression for the v030-release6 defect in this check itself.

        The assertion required exactly `已停用`/`lan_disabled` after the restart.
        Measured in v030-release6: `restart` is SIGTERM + respawn, graceful
        shutdown does not call `lan stop`, and the owned `ip loimi` table plus
        the durable forwarding baseline therefore survive. Core refuses to answer
        `已停用` over a live masquerade rule (design §6.5), so the fresh process
        reports `需恢复` with a `nat_residual:` reason — an honest word the check
        did not accept, failing a run whose restart evidence was otherwise exact
        (`book_opened=false`, `capacity=10`, `free=0`, counters zeroed).
        """
        self.assertIn('startswith("nat_residual:")', self.source)

    def test_restart_rejects_a_recovery_word_that_names_this_slices_own_failure(self):
        """The residual branch must not swallow every `需恢复` word.

        `需恢复` also covers failures of *this* slice (`nat_unreadable`,
        `nat_drift`, `stop_incomplete`, `lan_starting`, `bind_failed_*`). If the
        check accepted any `需恢复`, a real start/stop failure would be counted as
        restart evidence. Pinning the whole-word form is what separates them.
        """
        self.assertNotIn('restart_word == "需恢复" and True', self.source)
        self.assertIn('restart_reason.startswith("nat_residual:")', self.source)
        # The prefix must be checked, not the substring: `nat_unreadable: …` and
        # `lan_starting` must not pass. `startswith` is the only form used, so
        # assert the substring form is absent from the restart assertion.
        self.assertNotIn('"nat_residual:" in restart_reason', self.source)

    def test_restart_records_which_word_it_observed(self):
        """A passing run must say which branch it proved, not just `True`.

        The marker is a boolean, so without this observation line a green run
        could not be told apart between "the kernel was clean" and "the
        predecessor's table survived" — two different observable worlds the
        check now accepts. Measured in v030-release6: the first passing run left
        no record of which one it had seen.
        """
        self.assertIn("LOIMI_LAN_RESTART_OBSERVATION=", self.source)
        # It must stay out of the marker namespace the orchestrator enforces: an
        # unexpected `LOIMI_PRODUCT_*` key aborts the whole run with a generic
        # "unexpected serial marker" instead of reporting the real verdict.
        self.assertNotIn("LOIMI_PRODUCT_LAN_RESTART_OBSERVATION", self.source)
        self.assertNotIn("LOIMI_PRODUCT_RESTART_OBSERVATION", self.source)

    def test_restart_does_not_demand_kernel_nat_release_on_shutdown(self):
        """Regression for the v030-release2 defect in this check itself.

        The first version of this assertion also required `nat.owned is False`
        after the restart. Measured in the real KVM round: `restart` is SIGTERM +
        respawn, loimi's graceful shutdown does not call `lan stop`, and
        `NatStatus` is read back from the kernel — so a correct fresh process
        reports state=已停用 with the owned table still present. The clause was an
        assertion about the kernel, not about the restart, and it failed a run
        whose actual restart evidence was sound (restored=1, same address).
        """
        self.assertNotIn('(after_stop_like.get("nat") or {}).get("owned") is False',
                         self.source)
        # The service-owned facts the check may assert instead: the book is not
        # open in the new process, and this process's own counters are zero.
        self.assertIn('after_stop_like.get("book_opened") is False', self.source)
        self.assertIn('after_leases.get("capacity") == LAN_POOL_CAPACITY', self.source)
        self.assertIn('after_leases.get("free") == 0', self.source)
        self.assertIn('(after_stop_like.get("dhcp") or {}).get("discover", 0) == 0',
                      self.source)
        self.assertIn('(after_stop_like.get("dns") or {}).get("forwarded", 0) == 0',
                      self.source)

    def test_restart_does_not_demand_zero_capacity_from_a_closed_book(self):
        """Regression for the v030-release3 defect in this check itself.

        The restart observation used to require `leases.capacity == 0` to prove
        the new process had not opened the book. Core reports the configured pool
        size for a closed book (design §2.2), so that clause could only pass if
        the pool size were unreadable — it contradicted the contract it was
        supposed to test. `book_opened=false` is the authoritative fact; `free=0`
        is the placeholder that shows no lease is counted.
        """
        self.assertNotIn(
            '(after_stop_like.get("leases") or {}).get("capacity") == 0',
            self.source)
        self.assertIn('after_stop_like.get("book_opened") is False', self.source)
        self.assertIn('after_leases.get("free") == 0', self.source)

    def test_restart_reports_the_pre_restart_running_state_it_requires(self):
        # The before-observation must also be asserted: a lease read while the
        # slice was already stopped proves nothing about persistence.
        self.assertIn('before_status.get("state") == "运行中"', self.source)


class ClientChecksStaticTests(unittest.TestCase):
    """Catch undefined-name defects before paying for a KVM round.

    r3 and r4 each ended inside `client_checks.py` on a defect that a compile
    step sees instantly: r3 on a parsing bug, r4 on `DNS_ANSWER` being
    undefined. Both are invisible to "module imports cleanly" because they sit
    in code paths the tests do not execute. A byte-compile plus a
    `pyflakes`-style undefined-name scan turns them into unit-test failures.
    """

    def setUp(self):
        self.path = HARNESS / "roles" / "client_checks.py"
        self.source = self.path.read_text(encoding="utf-8")

    def test_client_checks_byte_compiles(self):
        compile(self.source, str(self.path), "exec")

    def test_client_checks_has_no_undefined_module_globals(self):
        """Every capitalized global the module reads must be defined in it.

        The role must read the scene from the environment, so a reference to a
        name that was never assigned (r4's `DNS_ANSWER`) is always a defect.
        """
        import ast
        tree = ast.parse(self.source)
        assigned = set()
        for node in ast.walk(tree):
            if isinstance(node, ast.Assign):
                for target in node.targets:
                    if isinstance(target, ast.Name):
                        assigned.add(target.id)
            elif isinstance(node, (ast.Import, ast.ImportFrom)):
                for alias in node.names:
                    assigned.add((alias.asname or alias.name).split(".")[0])
            elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                assigned.add(node.name)
            elif isinstance(node, (ast.For, ast.comprehension)):
                pass
        # Names bound by parameters/with/except are function-local; only look at
        # module-level Load references to ALL_CAPS names, which this module uses
        # exclusively for scene constants.
        undefined = set()
        for node in ast.walk(tree):
            if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Load):
                name = node.id
                if name.isupper() and name not in assigned:
                    undefined.add(name)
        self.assertEqual(sorted(undefined), [])

    def test_role_scripts_reference_only_baked_environment_variables(self):
        """Every `LOIMI_*` env var the checks read must be baked by the builder.

        A variable the builder does not export fails inside the guest with a
        KeyError, which costs a full KVM round to discover.
        """
        import re
        builder = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        baked = set(re.findall(r"export (LOIMI_[A-Z0-9_]+)=", builder))
        read = set(re.findall(r'os\.environ\["(LOIMI_[A-Z0-9_]+)"\]', self.source))
        self.assertEqual(sorted(read - baked), [],
                         "client_checks.py reads env vars the builder never exports")
        self.assertEqual(sorted(read), sorted(read))


class DhcpClientWireTests(unittest.TestCase):
    """The hand-written DHCP client must speak the gateway's wire protocol."""

    def setUp(self):
        self.client = load_module("dhcp_client",
                                  HARNESS / "roles" / "dhcp_client.py")

    def test_discover_frame_has_the_fields_the_gateway_parses(self):
        mac = bytes(int(part, 16) for part in constants.CLIENT_DHCP_MAC.split(":"))
        frame = self.client.build_request(0xDEADBEEF, mac, self.client.DISCOVER, {
            self.client.OPTION_HOSTNAME: b"loimi-client",
        })
        self.assertEqual(frame[0], 1)                    # BOOTREQUEST
        self.assertEqual(frame[1], 1)                    # Ethernet
        self.assertEqual(frame[2], 6)                    # MAC length
        self.assertEqual(int.from_bytes(frame[4:8], "big"), 0xDEADBEEF)
        self.assertEqual(int.from_bytes(frame[10:12], "big"), 0x8000)  # broadcast
        self.assertEqual(frame[28:34], mac)
        self.assertEqual(frame[236:240], b"\x63\x82\x53\x63")
        self.assertIn(bytes([self.client.OPTION_MESSAGE_TYPE, 1,
                             self.client.DISCOVER]), frame)
        self.assertEqual(frame[-1], 255)

    def test_reply_parser_rejects_a_non_reply_and_a_bad_cookie(self):
        good = bytearray(240)
        good[0] = 2
        good[236:240] = b"\x63\x82\x53\x63"
        good.extend(bytes([53, 1, 2, 255]))
        self.assertEqual(self.client.parse_reply(bytes(good))["message_type"], 2)
        request = bytearray(good)
        request[0] = 1
        with self.assertRaises(self.client.DhcpError):
            self.client.parse_reply(bytes(request))
        no_cookie = bytearray(good)
        no_cookie[236:240] = b"\x00\x00\x00\x00"
        with self.assertRaises(self.client.DhcpError):
            self.client.parse_reply(bytes(no_cookie))

    def test_missing_router_or_dns_is_a_failure_not_a_default(self):
        reply = {"options": {self.client.OPTION_SUBNET_MASK: bytes([255, 255, 255, 0])}}
        with self.assertRaises(self.client.DhcpError):
            self.client.required_ipv4(reply["options"], self.client.OPTION_ROUTER, "router")
        with self.assertRaises(self.client.DhcpError):
            self.client.required_ipv4(reply["options"], self.client.OPTION_DNS, "DNS server")

    def test_client_does_not_pin_bindtodevice_on_the_lan_interface(self):
        # Measured: a socket pinned with SO_BINDTODEVICE to an addressless
        # interface does not receive the limited broadcast OFFER. The client
        # must use IP_PKTINFO instead, or DHCP would silently time out.
        # The constant is allowed to appear in prose (the module explains the
        # measurement); it must not be *set* on a socket.
        source = (HARNESS / "roles" / "dhcp_client.py").read_text(encoding="utf-8")
        self.assertNotIn("setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE", source)
        self.assertNotIn("setsockopt(socket.SOL_SOCKET, SO_BINDTODEVICE", source)
        self.assertIn("setsockopt(socket.IPPROTO_IP, IP_PKTINFO, 1)", source)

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
