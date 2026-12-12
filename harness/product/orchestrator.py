#!/usr/bin/env python3
"""Orchestrate the v0.3.0 DHCP/DNS/LAN gateway/client/upstream 3-VM scene.

Three owned, direct-boot libvirt domains share two site-local multicast virtual
networks (a libvirt `<interface type='mcast'>` maps to QEMU's
`-netdev socket,mcast=...`):

    gateway  10.13.0.1   eth0=mgmt (static), eth1=LAN 10.14.0.1/24 — `loimi serve`
    client   10.13.0.2   eth0=mgmt (static), eth1=LAN *addressless* -> DHCP lease
    upstream 10.13.0.3   eth0=mgmt only — synthetic authoritative DNS + HTTP fixtures

The management plane (10.13.0.0/24) carries eth0 on all three guests and the
fixtures; the LAN plane (10.14.0.0/24) carries eth1 on gateway and client.

The management plane is static on purpose: it is the out-of-band control and
evidence channel. The LAN plane is what the scene is about:

  * the client's eth1 boots with no address and obtains one (plus its default
    router and its DNS server) from the gateway's DHCPv4 responder, started by
    `POST /api/v1/lan/start`;
  * every LAN DNS query goes to the gateway's transparent forwarder, which
    forwards to the upstream fixture on the management plane;
  * every LAN HTTP request is routed through the gateway to the upstream
    fixture, which reports the peer address it observed. **That observation is
    the profile's proof** (`constants.PROFILES`): under the default `none`
    profile the peer is still the client's lease — the gateway forwarded and
    rewrote nothing — while under the `netfilter` escape hatch it is the
    gateway's own management address. The upstream therefore installs a return
    route for the LAN prefix only under `none`, because that is the profile in
    which the fixture has to answer an address it cannot reach directly;
  * the lease survives a loimi *process* restart (the durable lease book is the
    proof), and `POST /api/v1/lan/stop` makes both LAN paths fail while the
    management plane stays reachable.

The orchestrator owns the three domains, the two per-plane mcast port
allocations, the receipts and the cleanup. It never configures addresses inside
the guests: each role script owns that, so the evidence stays role-attributed.
The NAT profile is chosen by `PRODUCT_NAT_BACKEND` and read through
`constants`, so the orchestrator never re-derives it.

Ownership and cleanup follow the same receipt discipline as tools/libvirt_vm.py:
every domain is created only if its name is absent, a per-domain receipt is
written before mutation, and `down` refuses to delete anything whose identity
does not match the receipt. The orchestrator owns the three domains and the
per-run mcast port allocation (one port per L2 plane).
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import time
import uuid
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parents[2]
HARNESS = ROOT / "harness/product"
sys.path.insert(0, str(HARNESS))
import constants  # noqa: E402

NAME_PATTERN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$")


class SceneError(RuntimeError):
    def __init__(self, message, status="failed"):
        super().__init__(message)
        self.status = status


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def tool_version(*command):
    try:
        result = subprocess.run(command, text=True, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, timeout=10, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise SceneError(f"cannot determine {' '.join(command)} version: {error}", "unavailable")
    if result.returncode != 0:
        raise SceneError(f"cannot determine {' '.join(command)} version: {result.stdout.strip()}",
                         "unavailable")
    return result.stdout.strip()


def source_revision():
    commit = tool_version("git", "-C", str(ROOT), "rev-parse", "HEAD")
    dirty = bool(tool_version("git", "-C", str(ROOT), "status", "--porcelain"))
    return {"commit": commit, "dirty": dirty}


def artifact_binding(path):
    path = Path(path).resolve()
    return {"path": str(path), "sha256": sha256(path), "bytes": path.stat().st_size}


def environment_binding(arguments):
    try:
        initramfs = {}
        for role, path in zip(constants.ROLES, arguments.initramfs):
            image = artifact_binding(path)
            manifest_path = Path(str(image["path"]) + ".manifest.json")
            image["manifest_path"] = str(manifest_path)
            image["manifest_sha256"] = sha256(manifest_path)
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            if manifest.get("role") != role:
                raise SceneError(f"manifest role mismatch for {role}: {manifest_path}")
            if manifest.get("sha256") != image["sha256"] or manifest.get("bytes") != image["bytes"]:
                raise SceneError(f"manifest image binding mismatch for {role}: {manifest_path}")
            if role == "gateway":
                gateway = manifest.get("gateway", {})
                gateway_binding = artifact_binding(ROOT / constants.GATEWAY_BINARY)
                if (gateway.get("binary_sha256") != gateway_binding["sha256"] or
                        gateway.get("binary_bytes") != gateway_binding["bytes"]):
                    raise SceneError(f"manifest gateway binary mismatch: {manifest_path}")
                # The image must have been built for the profile this run is
                # configured with. Both mismatches are refused *before* the
                # scene starts, because each would otherwise surface as a
                # confusing downstream failure:
                #
                # * a `netfilter` config baked into a `none` binary refuses
                #   `lan start` with `nat_backend_not_compiled`;
                # * a `none` config baked into an escape-hatch binary forwards
                #   without rewriting while the image still claims the escape
                #   hatch is available.
                if gateway.get("nat_backend") != constants.NAT_BACKEND:
                    raise SceneError(
                        "manifest gateway nat_backend "
                        f"{gateway.get('nat_backend')!r} != {constants.NAT_BACKEND!r}: "
                        f"rebuild with make product-build PRODUCT_NAT_BACKEND="
                        f"{constants.NAT_BACKEND}")
                if list(gateway.get("nat_features") or []) != list(constants.NAT_FEATURES):
                    raise SceneError(
                        "manifest gateway nat_features "
                        f"{gateway.get('nat_features')!r} != {list(constants.NAT_FEATURES)!r}: "
                        "the baked config and the built feature set must agree")
                if gateway.get("masquerade") is not constants.MASQUERADE:
                    raise SceneError(
                        f"manifest gateway masquerade {gateway.get('masquerade')!r} "
                        f"!= {constants.MASQUERADE!r}")
                modules = gateway.get("netfilter_modules")
                if not isinstance(modules, list) or set(modules) != set(
                        constants.NETFILTER_MODULES):
                    raise SceneError(
                        "manifest netfilter module set does not match the profile's "
                        f"required closure: {modules} != {list(constants.NETFILTER_MODULES)}")
                if constants.REQUIRES_NFT:
                    # The LAN slice shells out to `nft` and cannot own its table
                    # without the netfilter modules. Binding both makes "the image
                    # that ran the LAN slice" an auditable claim rather than a
                    # rebuild-dependent assumption. The default profile needs
                    # neither, and must not be asked to prove it has them.
                    nft = Path(shutil.which("nft") or "/usr/bin/nft")
                    if not nft.is_file():
                        raise SceneError("nft is unavailable; the LAN slice cannot start",
                                         "unavailable")
                    nft_binding = artifact_binding(nft)
                    nft_binding["path"] = str(nft)
                    image["nft"] = nft_binding
                    if gateway.get("nft_sha256") != nft_binding["sha256"]:
                        raise SceneError(f"manifest nft binding mismatch: {manifest_path}")
                elif gateway.get("nft_sha256") is not None:
                    raise SceneError(
                        "manifest binds an nft digest for the forwarding profile: "
                        f"{gateway.get('nft_sha256')!r}; this build has no nftables path")
            initramfs[role] = image
        gateway_binary = ROOT / constants.GATEWAY_BINARY
        return {
            "run_id": os.environ.get("VERIFY_RUN_ID") or os.environ.get("PRODUCT_VM_RUN_ID") or "unbound",
            "source_revision": source_revision(),
            "hypervisor": {
                "libvirt_version": tool_version("virsh", "--version"),
                "qemu_version": tool_version("qemu-system-x86_64", "--version").splitlines()[0],
            },
            "artifacts": {
                "kernel": artifact_binding(arguments.kernel),
                "initramfs": initramfs,
                "gateway_binary": artifact_binding(gateway_binary),
            },
            # The LAN slice's plan, as the gateway is configured with it. Bound
            # here so a changed pool/lease timing cannot silently reuse an
            # evidence run that was collected against a different plan.
            "lan_plan": {
                "interface": "eth1",
                "gateway": constants.GATEWAY_LAN_IP,
                "lan_cidr": str(constants.LAN_SUBNET),
                "pool_start": constants.LAN_POOL_START,
                "pool_end": constants.LAN_POOL_END,
                "lease_seconds": constants.LAN_LEASE_SECONDS,
                "offer_seconds": constants.LAN_OFFER_SECONDS,
                "dns_listen": f"{constants.GATEWAY_LAN_IP}:53",
                "dns_upstreams": [f"{constants.UPSTREAM_IP}:{constants.DNS_PORT}"],
                "masquerade": constants.MASQUERADE,
                # Which backend the scene's gateway config named, which
                # backends its binary contains, and what the upstream fixture
                # must observe. The evidence therefore says *which* datapath
                # produced the peers, so a forwarding run cannot be read as an
                # escape-hatch masquerade result (or the reverse).
                "nat_backend": constants.NAT_BACKEND,
                "compiled_backends": list(constants.COMPILED_BACKENDS),
                "expected_lan_peer": constants.EXPECTED_LAN_PEER,
                "upstream_return_route": (None if constants.UPSTREAM_RETURN_ROUTE is None
                                          else list(constants.UPSTREAM_RETURN_ROUTE)),
                "client_dhcp_mac": constants.CLIENT_DHCP_MAC,
                # The reverse-path policy the baked config states, the ingress it
                # is written on, and the spoof/control identities the probe uses.
                # Binding them here is what keeps "this run proved source
                # validation" from being a claim a later reader has to take on
                # trust: the addresses a forger used are part of the run's
                # environment, so a different probe cannot be substituted after
                # the fact.
                "source_validation": constants.SOURCE_VALIDATION_POLICY,
                "wan_interfaces": [constants.WAN_INGRESS],
                "source_validation_forged": constants.SOURCE_VALIDATION_FORGED_SOURCE,
                "source_validation_control": constants.SOURCE_VALIDATION_CONTROL_SOURCE,
                "source_validation_target": constants.CLIENT_LAN_IP,
                "source_validation_port": constants.SOURCE_VALIDATION_PORT,
                "upstream_forge_route": list(constants.UPSTREAM_FORGE_ROUTE),
            },
        }
    except (OSError, ValueError, KeyError, IndexError) as error:
        raise SceneError(f"cannot bind lifecycle environment: {error}", "unavailable")


def free_mcast_port():
    """Allocate a free UDP port for the mcast socket backend (best-effort)."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("0.0.0.0", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


class Libvirt:
    def __init__(self, uri, dry_run, timeout=30):
        self.uri = uri
        self.dry_run = dry_run
        self.timeout = timeout

    def probe(self, *args):
        if self.dry_run:
            return 0, "", ""
        proc = subprocess.Popen(
            ["virsh", "--connect", self.uri, *args],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
        )
        try:
            stdout, stderr = proc.communicate(timeout=self.timeout)
            return proc.returncode, stdout, stderr
        except subprocess.TimeoutExpired:
            import os
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
            raise SceneError(f"virsh {' '.join(args)} timed out", "unavailable")

    def command(self, *args, check=True):
        rc, stdout, stderr = self.probe(*args)
        if check and rc != 0:
            raise SceneError(f"virsh {' '.join(args)} failed ({rc}): {stderr.strip()}")
        return stdout

    def domains(self):
        return set(self.command("list", "--all", "--name").splitlines())


def domain_xml(name, mcast_port, kernel, initramfs, serial_log, role, lan_mcast_port=None):
    """One direct-boot domain.

    Every role joins the management plane (eth0). LAN roles (gateway, client)
    additionally join the LAN plane (eth1) on a second, distinct multicast
    group/port. Interfaces are declared in order, so eth0 is always the
    management NIC and eth1 the LAN NIC inside the guest.
    """
    interfaces = [
        f"""    <interface type='mcast'>
      <model type='e1000'/>
      <source address='{escape(constants.MCAST_ADDRESS)}' port='{mcast_port}'/>
    </interface>""",
    ]
    if role in constants.LAN_ROLES:
        interfaces.append(f"""    <interface type='mcast'>
      <model type='e1000'/>
      <source address='{escape(constants.MCAST_LAN_ADDRESS)}' port='{lan_mcast_port}'/>
    </interface>""")
    devices = "\n".join(interfaces)
    return f"""<domain type='kvm'>
  <name>{escape(name)}</name>
  <memory unit='MiB'>512</memory>
  <vcpu>1</vcpu>
  <os>
    <type arch='x86_64' machine='pc'>hvm</type>
    <kernel>{escape(str(kernel))}</kernel>
    <initrd>{escape(str(initramfs))}</initrd>
    <cmdline>console=ttyS0 rdinit=/init loimi.role={escape(role)}</cmdline>
  </os>
  <features><acpi/></features>
  <devices>
{devices}
    <serial type='file'>
      <source path='{escape(str(serial_log))}'/>
      <target type='isa-serial' port='0'/>
    </serial>
  </devices>
</domain>
"""


def validate_args(arguments):
    for role in constants.ROLES:
        name = f"{arguments.prefix}-{role}"
        if not NAME_PATTERN.fullmatch(name):
            raise SceneError(f"invalid domain name: {name}")
    if not arguments.uri.startswith("qemu://") or any(c.isspace() for c in arguments.uri):
        raise SceneError("--uri must be an explicit libvirt URI")
    for label in ("kernel",):
        path = getattr(arguments, label)
        if not path.is_file():
            raise SceneError(f"--{label} must name an existing file", "unavailable")
    constants.validate()


def parse_serial_markers(serial_log, expected):
    """Parse one role's complete, ordered marker set from its raw serial log."""
    pattern = re.compile(r"^(LOIMI_PRODUCT_[A-Z0-9_]+)=(\S+)$", re.MULTILINE)
    text = Path(serial_log).read_text(encoding="utf-8", errors="replace")
    found = {}
    order = []
    for match in pattern.finditer(text):
        key, value = match.group(1), match.group(2)
        if key in found:
            raise SceneError(f"duplicate serial marker {key} in {serial_log}")
        if key not in expected:
            raise SceneError(f"unexpected serial marker {key} in {serial_log}")
        found[key] = value
        order.append(key)
    if order == list(expected):
        return found
    if set(expected).issubset(found):
        raise SceneError(f"serial markers out of order: {order}")
    raise SceneError(f"incomplete serial markers in {serial_log}: {order}")


def serial_markers(serial_log, expected, timeout_seconds):
    """Return {marker: value} once the full expected set is present and ordered."""
    deadline = time.monotonic() + timeout_seconds
    while time.monotonic() < deadline:
        if serial_log.is_file():
            try:
                return parse_serial_markers(serial_log, expected)
            except SceneError as error:
                if "incomplete serial markers" not in str(error):
                    raise
        time.sleep(0.2)
    raise SceneError(f"timed out waiting for serial markers from {serial_log}")


def wait_domain_gone(libvirt, name, timeout_seconds):
    deadline = time.monotonic() + timeout_seconds
    while time.monotonic() < deadline:
        if name not in libvirt.domains():
            return True
        time.sleep(0.3)
    return False


def run_checks(arguments, libvirt, serial_dir):
    """Collect per-role markers and merge into a single evidence map."""
    prefix = arguments.prefix
    deadline = time.monotonic() + arguments.timeout_seconds
    collected = {}
    role_serial = {
        "gateway": serial_dir / f"{prefix}-gateway-serial.log",
        "upstream": serial_dir / f"{prefix}-upstream-serial.log",
        "client": serial_dir / f"{prefix}-client-serial.log",
    }
    role_markers = {
        "gateway": constants.markers_for("gateway"),
        "upstream": constants.markers_for("upstream"),
        "client": constants.markers_for("client"),
    }
    for role in constants.ROLES:
        remaining = max(1, int(deadline - time.monotonic()))
        found = serial_markers(role_serial[role], role_markers[role], remaining)
        collected.update(found)
    return collected


def up(arguments, libvirt, receipts):
    """Create and start the three domains."""
    state_dir = arguments.state_dir
    if not arguments.dry_run:
        state_dir.mkdir(parents=True, exist_ok=True)
        arguments.serial_dir.mkdir(parents=True, exist_ok=True)
    initramfs_by_role = {role: path.resolve() for role, path in zip(constants.ROLES, arguments.initramfs)}

    # Allocate the mcast ports once for the whole scene: one per L2 plane.
    mcast_port = arguments.mcast_port or free_mcast_port()
    lan_mcast_port = arguments.lan_mcast_port or free_mcast_port()
    if lan_mcast_port == mcast_port:
        raise SceneError("management and LAN mcast ports must differ")
    written_receipts = []
    adopt_refused = False

    for role in constants.ROLES:
        name = f"{arguments.prefix}-{role}"
        receipt_path = state_dir / f"{name}.json"
        if receipt_path.exists():
            adopt_refused = True
            raise SceneError(f"receipt already exists for {name}; refusing to adopt")
        initramfs = initramfs_by_role[role]
        serial_log = (arguments.serial_dir / f"{name}-serial.log").resolve()
        if serial_log.exists():
            raise SceneError(f"serial log already exists: {serial_log}; refusing to overwrite")
        xml = domain_xml(name, mcast_port, arguments.kernel.resolve(),
                         initramfs, serial_log, role, lan_mcast_port)
        receipt = {
            "schema_version": 1, "task": "loimi-product-scene", "name": name,
            "uri": arguments.uri, "role": role, "boot_mode": "direct",
            "kernel": str(arguments.kernel.resolve()), "initramfs": str(initramfs),
            "cmdline": f"console=ttyS0 rdinit=/init loimi.role={role}",
            "serial_log": str(serial_log), "mcast_port": mcast_port,
            "mcast_address": constants.MCAST_ADDRESS,
            "lan_mcast_port": lan_mcast_port if role in constants.LAN_ROLES else None,
            "lan_mcast_address": constants.MCAST_LAN_ADDRESS if role in constants.LAN_ROLES else None,
            "created_at": utc_now(), "domain_defined": False, "domain_started": False,
            "domain_uuid": None, "resources_created": False,
        }
        if arguments.dry_run:
            print(json.dumps({"status": "planned", "name": name, "role": role,
                              "actions": [["virsh", "--connect", arguments.uri, "define", "<xml>"],
                                          ["virsh", "--connect", arguments.uri, "start", name]]},
                             indent=2))
            continue
        receipt_path.write_text(json.dumps(receipt, indent=2) + "\n")
        written_receipts.append((name, receipt_path, receipt))
        receipts[name] = receipt
        xml_path = state_dir / f"{name}.xml"
        try:
            xml_path.write_text(xml, encoding="utf-8")
            if name in libvirt.domains():
                adopt_refused = True
                raise SceneError(f"domain {name} already exists; refusing to adopt it")
            libvirt.command("define", str(xml_path))
            receipt["domain_defined"] = True
            receipt_path.write_text(json.dumps(receipt, indent=2) + "\n")
            info = libvirt.command("dominfo", name)
            uuid_match = re.search(r"^UUID:\s*(\S+)", info, re.MULTILINE)
            if not uuid_match:
                raise SceneError(f"domain {name} defined but no UUID returned")
            receipt["domain_uuid"] = uuid_match.group(1)
            libvirt.command("start", name)
            receipt["domain_started"] = True
            receipt["resources_created"] = True
            receipt_path.write_text(json.dumps(receipt, indent=2) + "\n")
        except Exception:
            # Never retain receipts for resources this invocation may have created
            # when refusing adoption: roll them back, but preserve pre-existing
            # receipts and partial-failure receipts for explicit recovery.
            candidates = written_receipts if adopt_refused else written_receipts[-1:]
            for owned_name, owned_path, owned_receipt in reversed(candidates):
                try:
                    if owned_receipt["domain_defined"] and owned_name in libvirt.domains():
                        if owned_receipt["domain_started"]:
                            libvirt.command("destroy", owned_name)
                        libvirt.command("undefine", owned_name)
                    if adopt_refused:
                        owned_path.unlink(missing_ok=True)
                        receipts.pop(owned_name, None)
                except (SceneError, OSError):
                    if adopt_refused:
                        raise SceneError(f"failed to roll back adopted-scene receipt {owned_path}")
            raise
        finally:
            xml_path.unlink(missing_ok=True)
        print(json.dumps({"status": "passed", "name": name, "role": role,
                          "domain_uuid": receipt["domain_uuid"], "mcast_port": mcast_port},
                         indent=2))


def receipt_cleanup_plan(receipt, name, uri):
    """Decide how `down` may act on one receipt, or refuse with a named reason.

    Returns `(destroy, undefine)`: `destroy` only when the receipt claims the
    domain was started, `undefine` when it claims the domain was defined.

    A receipt whose `resources_created` is false is a *partial creation*: `up`
    writes the receipt before it mutates anything, then flips
    `domain_defined`/`domain_started`/`resources_created` as each step
    succeeds. A run that died between `define` and `start` therefore leaves an
    own, identity-matching receipt that legitimately describes a defined (but
    never started, never fully created) domain. Refusing to clean that up is
    not safety — it strands a domain this harness created and can only be
    removed by hand.

    What must stay strict is everything that identifies the domain and what may
    be destroyed:
      * `task`/`name`/`uri` must match this scene, so a foreign receipt is never
        touched;
      * `domain_uuid` must be present and valid, and is re-checked against the
        live domain before any mutation;
      * `domain_defined` must be true for `undefine` to be allowed;
      * `destroy` additionally requires `domain_started` (or a live "running"
        state, checked by the caller), because destroying a domain the receipt
        does not claim we started would be a destructive guess.
    """
    if not isinstance(receipt, dict):
        raise SceneError(f"receipt is not an object for {name}; refusing deletion")
    identity = {"task": "loimi-product-scene", "name": name, "uri": uri}
    mismatched = [key for key, value in identity.items()
                  if receipt.get(key) != value]
    if mismatched:
        raise SceneError(
            f"receipt identity mismatch for {name} ({', '.join(mismatched)}); "
            "refusing deletion")
    flags = {key: receipt.get(key) for key in
             ("domain_defined", "domain_started", "resources_created")}
    if not all(isinstance(value, bool) for value in flags.values()):
        raise SceneError(
            f"receipt lifecycle flags malformed for {name}: {flags}; "
            "refusing deletion")
    if not flags["domain_defined"]:
        if flags["domain_started"] or flags["resources_created"]:
            raise SceneError(
                f"receipt claims resources without domain_defined for {name}: "
                f"{flags}; refusing deletion")
        # Nothing was defined, so there is nothing libvirt-side to remove; the
        # receipt itself is stale and may be dropped by the caller.
        return False, False
    if flags["resources_created"] != flags["domain_started"]:
        # `up` sets both in the same step (`start` succeeded); a receipt that
        # has one without the other cannot be trusted to describe a real state.
        raise SceneError(
            f"receipt lifecycle flags are contradictory for {name}: {flags}; "
            "refusing deletion")
    try:
        uuid.UUID(receipt.get("domain_uuid", ""))
    except (ValueError, TypeError, AttributeError):
        raise SceneError(f"receipt UUID missing or invalid for {name}; refusing deletion")
    return flags["domain_started"], True


def down(arguments, libvirt, receipts):
    """Destroy and undefine the three owned domains, then remove receipts."""
    deleted = []
    for role in constants.ROLES:
        name = f"{arguments.prefix}-{role}"
        receipt_path = arguments.state_dir / f"{name}.json"
        if not receipt_path.exists():
            continue
        receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        destroy, undefine = receipt_cleanup_plan(receipt, name, arguments.uri)
        recorded_uuid = (uuid.UUID(receipt["domain_uuid"])
                         if undefine else None)
        if arguments.dry_run:
            print(json.dumps({"status": "planned", "name": name, "action": "down",
                              "destroy": destroy, "undefine": undefine,
                              "resources_created": receipt.get("resources_created")}))
            continue
        if name in libvirt.domains():
            info = libvirt.command("dominfo", name)
            uuid_match = re.search(r"^UUID:\s*(\S+)", info, re.MULTILINE)
            try:
                live_uuid = uuid.UUID(uuid_match.group(1)) if uuid_match else None
            except ValueError:
                live_uuid = None
            if live_uuid != recorded_uuid:
                raise SceneError(f"domain UUID mismatch for {name}; refusing deletion")
            running = bool(re.search(r"^State:\s*running", info,
                                     re.MULTILINE | re.IGNORECASE))
            if running and not destroy:
                # The receipt does not claim we started it, so destroying it
                # would be a guess about somebody else's boot. Refuse instead.
                raise SceneError(
                    f"domain {name} is running but its receipt does not claim "
                    "domain_started; refusing deletion")
            if running:
                libvirt.command("destroy", name)
            if undefine:
                libvirt.command("undefine", name)
            deleted.append(name)
        receipt_path.unlink()
    print(json.dumps({"status": "passed", "deleted": deleted}))


def lifecycle(arguments):
    validate_args(arguments)
    libvirt = Libvirt(arguments.uri, arguments.dry_run, arguments.virsh_timeout)
    receipts = {}
    evidence = {}
    original_exit = 0
    environment = {}
    try:
        if not arguments.dry_run:
            arguments.state_dir.mkdir(parents=True, exist_ok=True)
        environment = environment_binding(arguments)
        up(arguments, libvirt, receipts)
        if arguments.dry_run:
            return 0
        client_serial = arguments.serial_dir / f"{arguments.prefix}-client-serial.log"
        # Wait for each role to print its own marker set; the client is the
        # scene's authoritative cross-VM reporter and exits last.
        found = run_checks(arguments, libvirt, arguments.serial_dir)
        # Verify every marker value is True.
        active_markers = constants.active_markers()
        failures = [m for m, v in found.items() if m in active_markers and v != "True"]
        if failures:
            raise SceneError(f"scene checks failed: {failures}")
        evidence = {"status": "passed", "markers": found,
                    "profile": {
                        "backend": constants.NAT_BACKEND,
                        "masquerade": constants.MASQUERADE,
                        "compiled_backends": list(constants.COMPILED_BACKENDS),
                        "expected_lan_peer": constants.EXPECTED_LAN_PEER,
                        "upstream_return_route": (
                            None if constants.UPSTREAM_RETURN_ROUTE is None
                            else list(constants.UPSTREAM_RETURN_ROUTE)),
                        # The reverse-path policy the run's gateway was configured
                        # with. Part of the profile record because it is a *claim
                        # this run makes*, not a build detail: a summary that
                        # omitted it could be re-read as evidence for a slice that
                        # never asked for the check at all.
                        "source_validation": constants.SOURCE_VALIDATION_POLICY,
                        "wan_interfaces": [constants.WAN_INGRESS],
                    },
                    "gateway": f"{arguments.prefix}-gateway",
                    "client": f"{arguments.prefix}-client",
                    "upstream": f"{arguments.prefix}-upstream",
                    "mcast_address": constants.MCAST_ADDRESS,
                    "mcast_port": receipts[f"{arguments.prefix}-gateway"]["mcast_port"],
                    "lan_mcast_address": constants.MCAST_LAN_ADDRESS,
                    "lan_mcast_port": receipts[f"{arguments.prefix}-gateway"]["lan_mcast_port"],
                    "serial_dir": str(arguments.serial_dir),
                    "environment": environment}
    except (SceneError, KeyboardInterrupt) as error:
        original_exit = 1
        evidence = {"status": getattr(error, "status", "failed"), "reason": str(error)}
    finally:
        try:
            down(arguments, libvirt, receipts)
        except SceneError as error:
            if evidence.get("status") == "passed":
                evidence = {**evidence, "status": "blocked",
                            "reason": f"cleanup failed: {error}"}
            original_exit = original_exit or 1
        # Persist the summary for the post-run evidence gate, regardless of
        # pass/fail. Dry-run plans nothing, so it writes no summary either.
        if not arguments.dry_run:
            summary_path = arguments.state_dir / "lifecycle-summary.json"
            summary_path.write_text(json.dumps(evidence, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(evidence, indent=2, ensure_ascii=False))
    return original_exit


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    for action in ("up", "down", "lifecycle"):
        p = sub.add_parser(action)
        p.add_argument("--prefix", default="loimi-product")
        p.add_argument("--uri", required=True)
        p.add_argument("--kernel", type=Path, required=True)
        p.add_argument("--state-dir", type=Path, required=True)
        p.add_argument("--serial-dir", type=Path, required=True)
        p.add_argument("--initramfs", nargs=3, type=Path, required=True,
                       metavar=("GATEWAY", "CLIENT", "UPSTREAM"))
        p.add_argument("--mcast-port", type=int, default=None)
        p.add_argument("--lan-mcast-port", type=int, default=None)
        p.add_argument("--timeout-seconds", type=int, default=300)
        p.add_argument("--virsh-timeout", type=float, default=30)
        p.add_argument("--dry-run", action="store_true")
    return parser


def main(argv=None):
    parser = build_parser()
    arguments = parser.parse_args(argv)
    try:
        if arguments.action == "lifecycle":
            return lifecycle(arguments)
        libvirt = Libvirt(arguments.uri, arguments.dry_run, arguments.virsh_timeout)
        receipts = {}
        if arguments.action == "up":
            up(arguments, libvirt, receipts)
        elif arguments.action == "down":
            down(arguments, libvirt, receipts)
        return 0
    except (SceneError, json.JSONDecodeError, ET.ParseError) as error:
        print(json.dumps({"status": getattr(error, "status", "failed"),
                          "reason": str(error)}, indent=2, ensure_ascii=False))
        return 1


if __name__ == "__main__":
    sys.exit(main())
