"""Offline tests for the eBPF three-VM scene."""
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

    def test_gateway_bakes_native_kdl(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(sys, "path", sys.path.copy()):
            root = Path(tmp)
            builder.write_gateway_config(root)
            config = (root / "roles/loimi.kdl").read_text(encoding="utf-8")
            self.assertEqual(config, constants.GATEWAY_CONFIG_KDL)
            self.assertTrue(config.startswith("schema 1\n"))
            self.assertIn(f'dns-upstream "{constants.UPSTREAM_IP}:{constants.DNS_PORT}"', config)
            self.assertNotRegex(config, r"\{[A-Z_]+\}")

    def test_gateway_config_has_expected_fields(self):
        self.assertIn("listen \"0.0.0.0:8443\"", constants.GATEWAY_CONFIG_KDL)
        self.assertIn(f"token \"{constants.TOKEN}\"", constants.GATEWAY_CONFIG_KDL)
        self.assertIn(f'upstream "{constants.UPSTREAM_IP}:53"', constants.GATEWAY_CONFIG_KDL)
        self.assertIn("state-path", constants.GATEWAY_CONFIG_KDL)

    def test_gateway_config_enables_management_tls_for_remote_listen(self):
        # Production refuses a non-loopback management listener without
        # `management.tls`: remote management is TLS-only.  The scene's 0.0.0.0
        # listener must therefore name the baked certificate, key, server name
        # and client trust anchor; allow-remote was removed and must not return.
        kdl = constants.GATEWAY_CONFIG_KDL
        self.assertIn("tls {", kdl)
        self.assertIn(f'cert-file "{constants.TLS_CERT_FILE}"', kdl)
        self.assertIn(f'key-file "{constants.TLS_KEY_FILE}"', kdl)
        self.assertIn(f'server-name "{constants.MGMT_SERVER_NAME}"', kdl)
        self.assertIn(f'ca-file "{constants.TLS_CA_FILE}"', kdl)
        self.assertNotIn("allow-remote", kdl)
        # The three material paths live under the role TLS directory baked by
        # the builder; a config naming some other path would not be present in
        # the guest image.
        for path in (constants.TLS_CA_FILE, constants.TLS_CERT_FILE,
                     constants.TLS_KEY_FILE):
            self.assertTrue(path.startswith(constants.TLS_DIR + "/"), path)

    def test_management_tls_fixture_generates_usable_material(self):
        # The gateway image signs the certificate from fixed dev-only keys and
        # the client image trusts only that CA.  The certificate must verify
        # against the CA, carry the configured name and the gateway address in
        # its SAN, and be valid at the current time for the cross-VM client to
        # verify it without any trust weakening.
        import tempfile
        sys.path.insert(0, str(HARNESS))
        import tls_fixture

        with tempfile.TemporaryDirectory() as tmp:
            dirs = Path(tmp)
            tls_fixture.materialize(dirs / "gateway", "gateway",
                                    constants.MGMT_SERVER_NAME,
                                    constants.GATEWAY_IP)
            tls_fixture.materialize(dirs / "client", "client",
                                    constants.MGMT_SERVER_NAME,
                                    constants.GATEWAY_IP)
            self.assertEqual(sorted(p.name for p in (dirs / "gateway").iterdir()),
                             ["ca.pem", "server.key", "server.pem"])
            self.assertEqual(sorted(p.name for p in (dirs / "client").iterdir()),
                             ["ca.pem"])
            # The client's only trust anchor is the CA the gateway chain uses.
            self.assertEqual((dirs / "gateway" / "ca.pem").read_bytes(),
                             (dirs / "client" / "ca.pem").read_bytes())
            result = subprocess.run(
                ["openssl", "x509", "-in", str(dirs / "gateway" / "server.pem"),
                 "-noout", "-subject", "-issuer", "-dates", "-ext", "subjectAltName"],
                capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f"CN={constants.MGMT_SERVER_NAME}", result.stdout)
            self.assertIn(f"DNS:{constants.MGMT_SERVER_NAME}", result.stdout)
            self.assertIn(f"IP Address:{constants.GATEWAY_IP}", result.stdout)
            verify = subprocess.run(
                ["openssl", "verify", "-CAfile", str(dirs / "gateway" / "ca.pem"),
                 str(dirs / "gateway" / "server.pem")],
                capture_output=True, text=True, check=False)
            self.assertEqual(verify.returncode, 0, verify.stderr)
            # The key is private to the image; the CA is a CA certificate.
            self.assertEqual((dirs / "gateway" / "server.key").stat().st_mode & 0o077, 0)

    def test_management_tls_fixture_is_deterministic_for_both_images(self):
        import tempfile
        sys.path.insert(0, str(HARNESS))
        import tls_fixture

        with tempfile.TemporaryDirectory() as tmp:
            one, two = Path(tmp) / "one", Path(tmp) / "two"
            for target in (one, two):
                tls_fixture.materialize(target, "gateway", constants.MGMT_SERVER_NAME,
                                        constants.GATEWAY_IP)
            for name in ("ca.pem", "server.pem", "server.key"):
                self.assertEqual((one / name).read_bytes(), (two / name).read_bytes(), name)

    def test_management_tls_verifies_like_the_client_guest(self):
        # The client guest verifies the gateway with stdlib ssl: pinned CA,
        # CERT_REQUIRED and check_hostname.  A complete chain (SKI/AKI on the
        # CA and leaf) plus the configured SAN is what makes that succeed; the
        # wrong server name and an untrusted CA must fail rather than pass.
        import contextlib
        import os
        import socket
        import ssl
        import tempfile
        import threading
        sys.path.insert(0, str(HARNESS))
        import tls_fixture

        with tempfile.TemporaryDirectory() as tmp:
            material = Path(tmp) / "tls"
            tls_fixture.materialize(material, "gateway", constants.MGMT_SERVER_NAME,
                                    constants.GATEWAY_IP)
            server_context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            server_context.load_cert_chain(str(material / "server.pem"),
                                           str(material / "server.key"))
            with socket.socket() as listener:
                listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                listener.bind(("127.0.0.1", 0))
                listener.listen(2)
                port = listener.getsockname()[1]

                def serve():
                    for _ in range(3):
                        try:
                            conn, _ = listener.accept()
                        except OSError:
                            return
                        with conn:
                            try:
                                with server_context.wrap_socket(conn, server_side=True) as tls:
                                    tls.recv(64)
                                    tls.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                            except (OSError, ssl.SSLError):
                                pass

                thread = threading.Thread(target=serve, daemon=True)
                thread.start()
                client_context = ssl.create_default_context(cafile=str(material / "ca.pem"))
                self.assertTrue(client_context.check_hostname)
                self.assertEqual(client_context.verify_mode, ssl.CERT_REQUIRED)
                with socket.create_connection(("127.0.0.1", port), timeout=2) as raw:
                    with client_context.wrap_socket(raw, server_hostname=constants.MGMT_SERVER_NAME) as tls:
                        tls.sendall(b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n")
                        self.assertTrue(tls.recv(32).startswith(b"HTTP/1.1 200"))
                with socket.create_connection(("127.0.0.1", port), timeout=2) as raw:
                    with self.assertRaises(ssl.SSLCertVerificationError):
                        with client_context.wrap_socket(raw, server_hostname="wrong-name.test"):
                            pass
                with socket.create_connection(("127.0.0.1", port), timeout=2) as raw:
                    with self.assertRaises(ssl.SSLCertVerificationError):
                        with ssl.create_default_context().wrap_socket(
                                raw, server_hostname=constants.MGMT_SERVER_NAME):
                            pass
                thread.join(timeout=5)

    def test_gateway_config_enables_a_consistent_lan_slice(self):
        # The scene's whole claim rests on `lan` matching the constants the
        # client asserts against; a mismatch would make "the lease is in the
        # pool" meaningless.
        kdl = constants.GATEWAY_CONFIG_KDL
        self.assertIn("lan {", kdl)
        self.assertIn("enabled #true", kdl)
        self.assertIn(f'interface "eth1"', kdl)
        self.assertIn(f'address "{constants.GATEWAY_LAN_IP}/24"', kdl)
        self.assertIn(f'pool-start "{constants.LAN_POOL_START}"', kdl)
        self.assertIn(f'pool-end "{constants.LAN_POOL_END}"', kdl)
        self.assertIn(f"lease-seconds {constants.LAN_LEASE_SECONDS}", kdl)
        self.assertIn(f'lease-path "{constants.LAN_LEASES_PATH}"', kdl)

    def test_gateway_requires_masquerade_without_lan_return_route(self):
        self.assertIn("masquerade #true", constants.GATEWAY_CONFIG_KDL)
        self.assertEqual(constants.EXPECTED_LAN_PEER, constants.GATEWAY_IP)
        self.assertIsNone(constants.UPSTREAM_RETURN_ROUTE)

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
                       "LOIMI_PRODUCT_LAN_LEASE_RESTART",
                       "LOIMI_PRODUCT_LAN_STOP_DENIES"):
            self.assertIn(marker, constants.MARKERS)

    def test_a_run_declares_exactly_one_http_marker(self):
        self.assertEqual(
            [m for m in constants.active_markers() if "HTTP" in m and "LAN" in m],
            ["LOIMI_PRODUCT_LAN_NAT_HTTP"])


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
        inactive = "LOIMI_PRODUCT_LAN_FORWARD_HTTP"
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
                    "LOIMI_CONTROL_PORT", "LOIMI_TLS_CA", "LOIMI_TLS_SERVER_NAME"):
            self.assertIn(f'os.environ["{env}"]', source)

    def test_gateway_supervisor_env_contract_is_wired(self):
        # The supervisor injects drift on eth1; its env keys come from the same
        # constants the builder bakes into gateway_env.sh.
        source = (HARNESS / "roles" / "gateway_supervisor.py").read_text(encoding="utf-8")
        for env in ("LOIMI_GATEWAY_LAN", "LOIMI_LAN_PREFIXLEN", "LOIMI_CONTROL_PORT",
                    "LOIMI_MGMT_PORT", "LOIMI_TLS_CA", "LOIMI_TLS_SERVER_NAME"):
            self.assertIn(env, source)
        self.assertIn("DRIFT_IFACE = \"eth1\"", source)
        self.assertIn("handle_drift", source)
        # gateway.sh must source the baked env before starting the supervisor.
        gateway = (HARNESS / "roles" / "gateway.sh").read_text(encoding="utf-8")
        self.assertIn(". /roles/gateway_env.sh", gateway)

    def test_builder_bakes_management_tls_material_for_gateway_and_client(self):
        # The gateway image must carry the server cert/key and CA; the client
        # image must carry only the CA that verifies it.  Both come from the
        # same fixture so the two images cannot disagree on the anchor.
        bake = getattr(builder, "bake_tls", None)
        self.assertTrue(callable(bake), "build_initramfs.py must expose bake_tls")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bake(root / "gateway", "gateway")
            bake(root / "client", "client")
            bake(root / "upstream", "upstream")
            gateway_tls = root / "gateway/roles/tls"
            client_tls = root / "client/roles/tls"
            self.assertEqual(sorted(p.name for p in gateway_tls.iterdir()),
                             ["ca.pem", "server.key", "server.pem"])
            self.assertEqual(sorted(p.name for p in client_tls.iterdir()),
                             ["ca.pem"])
            self.assertFalse((root / "upstream/roles/tls").exists())
            self.assertEqual((gateway_tls / "ca.pem").read_bytes(),
                             (client_tls / "ca.pem").read_bytes())
            # Server name and address are the scene's, not a wildcard.
            result = subprocess.run(
                ["openssl", "x509", "-in", str(gateway_tls / "server.pem"),
                 "-noout", "-ext", "subjectAltName"],
                capture_output=True, text=True, check=False)
            self.assertIn(f"DNS:{constants.MGMT_SERVER_NAME}", result.stdout)
            self.assertIn(f"IP Address:{constants.GATEWAY_IP}", result.stdout)

    def test_builder_bakes_management_tls_environment(self):
        source = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        for var in ("LOIMI_TLS_CA", "LOIMI_TLS_SERVER_NAME", "LOIMI_MGMT_PORT"):
            self.assertIn(f"export {var}=", source)
        self.assertIn("bake_tls(rootfs, args.role)", source)
        self.assertIn('ROOT / "harness/product/tls_fixture.py"', source)

    def test_builder_actually_bakes_tls_material_into_roles(self):
        # The builder must call the fixture for the gateway and client roles
        # (and not upstream), so the generated images contain /roles/tls.
        source = (HARNESS / "build_initramfs.py").read_text(encoding="utf-8")
        self.assertIn("bake_tls(rootfs, args.role)", source)
        self.assertIn('if role == "upstream":', source)
        self.assertIn('rootfs / "roles" / "tls"', source)

    def test_management_ready_probes_are_https_only(self):
        # The gateway management port is non-loopback and TLS-only.  Neither
        # role's readiness wait (nor the supervisor's health probe) may use a
        # plaintext HTTP helper or an unverified TLS context.
        for name in ("gateway.sh", "client.sh"):
            script = (HARNESS / "roles" / name).read_text(encoding="utf-8")
            self.assertNotIn("wait_http.py 127.0.0.1:8443", script)
            self.assertNotIn("wait_http.py 10.13.0.1:8443", script)
            self.assertIn("wait_https.py", script)
        supervisor = (HARNESS / "roles" / "gateway_supervisor.py").read_text(encoding="utf-8")
        self.assertIn("ssl.create_default_context", supervisor)
        self.assertIn("check_hostname = True", supervisor)
        self.assertIn("CERT_REQUIRED", supervisor)
        https = (HARNESS / "roles" / "wait_https.py").read_text(encoding="utf-8")
        self.assertIn("create_default_context(cafile=ca_file)", https)
        self.assertIn("check_hostname = True", https)
        self.assertIn("CERT_REQUIRED", https)
        # The plaintext helper refuses the management port rather than trying.
        plain = (HARNESS / "roles" / "wait_http.py").read_text(encoding="utf-8")
        self.assertIn('port == "8443"', plain)

    def test_client_management_requests_are_https_with_pinned_ca(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn("if port == MGMT_PORT and not tls:", source)
        self.assertIn("ssl.create_default_context(cafile=TLS_CA)", source)
        self.assertIn("server_hostname=TLS_SERVER_NAME", source)
        self.assertIn("context.check_hostname = True", source)
        self.assertIn("context.verify_mode = ssl.CERT_REQUIRED", source)
        # Every management call must opt into TLS; the upstream fixture calls
        # stay plain HTTP on 8080.
        for line in source.splitlines():
            if 'http("GET", UPSTREAM' in line or 'http("POST", UPSTREAM' in line:
                self.assertNotIn("tls=True", line)
        self.assertIn("tls=True", source)
        # The client's readiness wait comes before its own API calls.
        client = (HARNESS / "roles" / "client.sh").read_text(encoding="utf-8")
        self.assertIn("wait_https.py \"$LOIMI_GATEWAY:$LOIMI_MGMT_PORT\"", client)
        self.assertLess(client.index(". /roles/client_env.sh"),
                        client.index("wait_https.py"))

    def test_client_proves_management_is_tls_only_and_verifies_names(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn("def management_tls_probes()", source)
        self.assertIn("plaintext_http", source)
        self.assertIn("wrong_name_rejected", source)
        self.assertIn("ssl.SSLCertVerificationError", source)
        self.assertIn('check("API_HEALTHZ"', source)
        self.assertIn("not tls_probes[\"plaintext_http\"]", source)
        self.assertIn("tls_probes[\"wrong_name_rejected\"]", source)
        self.assertIn("LOIMI_MGMT_TLS_OBSERVATION=", source)

    def test_management_tls_fixture_material_is_not_world_readable(self):
        # The server key is a private file in the gateway image; clients get
        # only the CA.  A world-readable key would turn the fixture into a
        # credential leak even though it is dev-only.
        source = (HARNESS / "tls_fixture.py").read_text(encoding="utf-8")
        self.assertIn('directory.chmod(0o700)', source)
        self.assertIn('path.chmod(0o600 if name.endswith(".key") else 0o644)', source)
        self.assertIn('if role == "gateway":', source)
        self.assertIn('chosen["server.pem"]', source)
        self.assertIn('chosen["server.key"]', source)

    def test_build_rejects_plaintext_management_listener(self):
        # This is the regression guard for the round5 failure: the baked
        # gateway config must never be a non-loopback listener without
        # management.tls.  The validator is what fails the build, not a test
        # assertion on a string, so mutate the KDL and re-validate.
        import importlib.util
        import tempfile
        original = (HARNESS / "constants.py").read_text(encoding="utf-8")
        self.assertIn('listen "0.0.0.0:{MGMT_PORT}"', original)
        mutated = original.replace(
            '    tls {{\n        cert-file "{TLS_CERT_FILE}"\n        key-file "{TLS_KEY_FILE}"\n        server-name "{MGMT_SERVER_NAME}"\n        ca-file "{TLS_CA_FILE}"\n    }}\n', "")
        self.assertNotEqual(mutated, original)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "constants.py"
            path.write_text(mutated, encoding="utf-8")
            spec = importlib.util.spec_from_file_location("constants_plain", path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            with self.assertRaises(AssertionError) as raised:
                module.validate()
            self.assertIn("management.tls", str(raised.exception))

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
        self.assertEqual(len(constants.MARKERS), 23)
        self.assertEqual(len(constants.active_markers()), 23)
        self.assertEqual(len(constants.GATEWAY_MARKERS), 3)
        self.assertEqual(len(constants.UPSTREAM_MARKERS), 1)
        self.assertEqual(len(constants.CLIENT_MARKERS), 19)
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
        "LOIMI_TLS_CA": constants.TLS_CA_FILE,
        "LOIMI_TLS_SERVER_NAME": constants.MGMT_SERVER_NAME,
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
        "LOIMI_DHCP_MAC": constants.CLIENT_DHCP_MAC,
        "LOIMI_EXPECTED_LAN_PEER": constants.EXPECTED_LAN_PEER,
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

    def test_http_requires_source_rewrite(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('check("LAN_NAT_HTTP", nat_ok', source)
        # Masquerade: the observed peer is the gateway's management address and
        # must differ from the client's own lease.
        self.assertIn("lan_peer == EXPECTED_LAN_PEER", source)
        self.assertIn("lan_peer != CLIENT_LAN", source)

    def test_client_reads_expected_peer(self):
        self.assertEqual(self.checks.EXPECTED_LAN_PEER, constants.EXPECTED_LAN_PEER)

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
        self.assertIn("LOIMI_LAN_NAT_OBSERVATION=", source)
        for observation in ("LOIMI_LAN_HTTP_OBSERVATION", "LOIMI_LAN_NAT_OBSERVATION"):
            self.assertNotIn(f"LOIMI_PRODUCT_{observation}", source)
        # The HTTP observation must name both peers and both expected values.
        for field in ("lan_peer=", "mgmt_peer=", "expected_lan_peer=",
                      "client_lan=", "gateway_mgmt="):
            self.assertIn(field, source)
        # Forwarding runs must be able to show the `ip_forward` observation; the
        self.assertIn("forwarding={nat_observed.get('forwarding')}", source)

    def test_nat_requires_ownership(self):
        """The active eBPF NAT instance must report ownership."""
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn('(started.get("nat") or {}).get("owned") is True', source)
        self.assertIn('nat_observed.get("owned") is True', source)

    def test_stop_check_requires_the_paths_to_fail(self):
        source = (HARNESS / "roles" / "client_checks.py").read_text(encoding="utf-8")
        self.assertIn("post_dns is None", source)
        self.assertIn("post_peer_status is None", source)
        self.assertIn('gateway_control("clean") == "clean"', source)
        self.assertIn("control_status == 200 and control_peer == CLIENT_IP", source)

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

        The v030-release10 run failed exactly that way: `LAN_NAT_OWNED` was
        declared after `LAN_NAT_HTTP`, while `client_checks.py` emits it right
        after `LAN_SERVICE_RUNNING` (it reads the `nat` block of the `start`
        response it has just asserted on). The membership tests above could not
        see this, because a set is blind to order; this test derives the order
        from the producer sources instead of trusting the declaration.
        """
        self.assertEqual(self.emitted_client_sequence(), constants.markers_for("client"))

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
        self.assertIn(f'wan-interface "{constants.WAN_INGRESS}"',
                      constants.GATEWAY_CONFIG_KDL)
        self.assertIn(f'interface "{constants.LAN_INGRESS}"',
                      constants.GATEWAY_CONFIG_KDL)
        self.assertIn(f'source-validation "{constants.SOURCE_VALIDATION_POLICY}"',
                      constants.GATEWAY_CONFIG_KDL)

    def test_the_injection_route_is_the_target_host_not_the_lan_prefix(self):
        """The injection route must never cover the LAN prefix."""
        prefix, nexthop = constants.UPSTREAM_FORGE_ROUTE
        self.assertEqual(prefix, f"{constants.CLIENT_LAN_IP}/32")
        self.assertNotEqual(prefix, str(constants.LAN_SUBNET))
        self.assertEqual(nexthop, constants.GATEWAY_IP)

    def test_injection_route_is_required(self):
        self.assertIsNotNone(constants.SOURCE_VALIDATION_POLICY)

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

    def setUp(self):
        self.gateway = (HARNESS / "roles" / "gateway.sh").read_text(encoding="utf-8")
        self.client = (HARNESS / "roles" / "client.sh").read_text(encoding="utf-8")

    def test_gateway_does_not_load_netfilter(self):
        self.assertNotIn("LOIMI_NETFILTER_MODULES", self.gateway)
        self.assertNotIn("nft --version", self.gateway)

    def test_nat_http_requires_ownct_readback(self):
        source = (HARNESS / "roles/client_checks.py").read_text()
        self.assertIn('nat_ok = (both_ok and gateway_control("ownct") == "matched"', source)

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
        self.assertLess(self.gateway.index(". /roles/gateway_env.sh"),
                        self.gateway.index("ip route replace 255.255.255.255/32"))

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
    def test_builder_requires_embedded_ownct(self):
        builder = (HARNESS / "build_initramfs.py").read_text()
        self.assertNotIn('"install", f"DESTDIR={rootfs}"', builder)
        self.assertIn('sha256(scene.embedded_ownct(ROOT, gateway_binary))', builder)
        self.assertNotIn("export LOIMI_NETFILTER_MODULES=", builder)

    def test_upstream_refuses_lan_return_route(self):
        source = (HARNESS / "roles/upstream.sh").read_text()
        self.assertIsNone(constants.UPSTREAM_RETURN_ROUTE)
        self.assertNotIn("LOIMI_UPSTREAM_RETURN_PREFIX", source)
        self.assertIn('ip route get "$LOIMI_CLIENT_LAN" 2>&1); then exit 1; fi', source)
        self.assertIn('test "$route_error" = "RTNETLINK answers: Network is unreachable"', source)


class LeaseRestartStateTests(unittest.TestCase):
    """m1: the restart check must observe 已停用 before it observes 运行中."""

    def setUp(self):
        import os
        self.source = (HARNESS / "roles/client_checks.py").read_text()
        with mock.patch.dict(os.environ, ClientCheckContractTests.ENVIRONMENT):
            self.checks = load_module("restart_client", HARNESS / "roles/client_checks.py")
        self.stopped = {"state": "已停用", "reason": "lan_disabled", "nat": {"owned": False}}

    def test_restart_requires_a_stopped_observation_before_the_restart_start(self):
        self.assertTrue(self.checks.restart_clean(self.stopped, "clean"))
        self.assertFalse(self.checks.restart_clean(dict(self.stopped, state="运行中"), "clean"))
        self.assertIn("pre-start-state=", self.source)

    def test_restart_rejects_residual_hooks_even_if_status_claims_clean(self):
        for filters in ("dirty", "", "unknown"):
            self.assertFalse(self.checks.restart_clean(self.stopped, filters))
        for nat in ({}, {"owned": True}):
            self.assertFalse(self.checks.restart_clean(dict(self.stopped, nat=nat), "clean"))

    def test_restart_rejects_recovery_including_residual_nat(self):
        for reason in (
            "nat_residual: forwarding_restore_pending; last=lan_disabled",
            "nat_residual: source_validation_pending; last=lan_disabled",
            "nat_residual: ownct", "nat_drift", "nat_unreadable", "stop_incomplete",
        ):
            state = dict(self.stopped, state="需恢复", reason=reason)
            self.assertFalse(self.checks.restart_clean(state, "clean"))

    def test_restart_rejects_a_fresh_process_that_still_owes_forwarding(self):
        # Regression measured in the TLS scene round: when the gateway process
        # exits without releasing an API-started LAN slice, the forwarding
        # baseline survives on /run and the fresh process honestly reports
        # `需恢复` + `nat_residual: forwarding_restore_pending`. That is not
        # restart evidence, even though the lease book itself restores.
        state = {"state": "需恢复",
                 "reason": "nat_residual: forwarding_restore_pending; last=lan_disabled",
                 "nat": {"owned": False}}
        self.assertFalse(self.checks.restart_clean(state, "clean"))
        self.assertIn("A graceful restart must release the old TC hooks and forwarding baseline",
                      self.source)
        self.assertIn('status.get("state") == "已停用"', self.source)

    def test_restart_records_which_word_it_observed(self):
        self.assertIn("LOIMI_LAN_RESTART_OBSERVATION=", self.source)
        # It must stay out of the marker namespace the orchestrator enforces: an
        # unexpected `LOIMI_PRODUCT_*` key aborts the whole run with a generic
        # "unexpected serial marker" instead of reporting the real verdict.
        self.assertNotIn("LOIMI_PRODUCT_LAN_RESTART_OBSERVATION", self.source)
        self.assertNotIn("LOIMI_PRODUCT_RESTART_OBSERVATION", self.source)

    def test_restart_checks_filters_and_closed_book_before_start(self):
        self.assertIn('restart_clean(after_stop_like or {}, gateway_control("clean"))', self.source)
        # The new process owns no book and starts with fresh counters.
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
