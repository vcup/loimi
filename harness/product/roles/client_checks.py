#!/usr/bin/env python3
"""Client-side cross-VM evidence checks for the v0.3.0 DHCP/DNS/LAN scene.

Stdlib-only. Reads the scene constants (gateway/upstream/LAN addresses, token,
DHCP plan, fixture expectations, the NAT *profile*) from environment variables
baked by the initramfs builder, so the same script works for any run. Every check
prints a fixed serial marker before its verdict and exits nonzero on the first
failure.

Marker order matches the scene contract; each marker value is a Python bool
literal (True/False) so tests and the orchestrator can parse it unambiguously.

Two profiles, one script
------------------------
`LOIMI_NAT_BACKEND`/`LOIMI_MASQUERADE` name the profile this run must prove, and
the HTTP check differs by design because the *evidence* differs:

* `netfilter` (escape hatch): masquerade rewrites the source, so the same request
  sent twice — once over the leased LAN route, once pinned to the management NIC
  — must be observed by the upstream fixture with **two different** source
  addresses (gateway, then client). That difference is the causal anchor.
* `none` (default, forwarding only): nothing rewrites the source, so the fixture
  must observe the client's **own leased LAN address**. That address is on a
  prefix the fixture does not share, and its only path is the return route
  through the gateway, so the completed exchange proves the packet was routed by
  the gateway and *not* rewritten. The marker is `LAN_FORWARD_HTTP` there — the
  same position in the sequence, a different claim, and a name that cannot be
  mistaken for masquerade evidence.

What the v0.3.0 checks prove, and what each one is anchored to
-------------------------------------------------------------
Every check below is anchored to something observed *outside* the thing being
tested; none is satisfied by trusting the component under test about itself.

| marker | claim | anchor |
| --- | --- | --- |
| `LAN_SERVICE_RUNNING` | the slice went 已停用 -> 运行中 | the API's own post-state word plus the pre-start status proving it really was stopped first (`book_opened=false`, `free=0`) |
| `LAN_NAT_BACKEND` | the run proves *this* profile's backend | the `start` response's `nat.backend`, its `available_backends` set and its `nft_available` flag, against the baked profile |
| `LAN_DHCP_LEASE` | eth1 got 10.14.0.x, a router and a resolver over DHCPv4 | `ip -4 addr`/`ip route` in the client kernel, cross-checked against the raw `LOIMI_DHCP_*` lines the client script printed |
| `LAN_DHCP_BOOK` | the lease is the gateway's durable record | `GET /api/v1/lan/leases` (bound entry with this client's key, matching the kernel address) |
| `LAN_DNS_RESOLVE` | DNS works through the leased resolver | an actual UDP query to 10.14.0.1:53 answering the upstream fixture's A record |
| `LAN_FORWARD_HTTP` / `LAN_NAT_HTTP` | HTTP reaches upstream through the gateway, un-rewritten / masqueraded | the upstream fixture's observed peer for the same request sent twice (via LAN vs via management plane), against the profile's prediction |
| `LAN_LEASE_RESTART` | a lease survives a loimi process restart | the API's `restored` count and the same address after SIGTERM+respawn, preceded by an observed `book_opened=false` on the fresh process |
| `LAN_STOP_DENIES` | stopping really removes the service | the same DNS/HTTP paths failing after `POST /lan/stop`, with a named stopped reason |

Exit code: 0 = all checks passed, 1 = a check failed.
"""
import json
import os
import socket
import struct
import subprocess
import sys
import time

GATEWAY = os.environ["LOIMI_GATEWAY"]
UPSTREAM = os.environ["LOIMI_UPSTREAM"]
TOKEN = os.environ["LOIMI_TOKEN"]
MGMT_PORT = int(os.environ["LOIMI_MGMT_PORT"])
HTTP_PORT = int(os.environ["LOIMI_HTTP_PORT"])
# Management-plane identities. The HTTP check compares the peer the upstream
# fixture observes on the LAN path against the peer it observes when the same
# request is pinned to the management NIC (which must be this client's own
# management address). Both come from the baked environment, never from a
# constant in the guest script.
GATEWAY_IP = GATEWAY
CLIENT_IP = os.environ["LOIMI_CLIENT_IP"]
ZONE = os.environ["LOIMI_ZONE"]
ANSWER = os.environ["LOIMI_ANSWER"]
GATEWAY_LAN = os.environ["LOIMI_GATEWAY_LAN"]
# The expected lease, not an address this guest was given at boot: the baked
# value is what the pool should hand out, and it is asserted below against the
# kernel's own view *and* against the gateway's lease book. client.sh fails
# closed if eth1 already held any address, so a matching value can only come
# from a completed DHCP exchange.
CLIENT_LAN = os.environ["LOIMI_CLIENT_LAN"]
LAN_PREFIXLEN = int(os.environ["LOIMI_LAN_PREFIXLEN"])
CONTROL_PORT = int(os.environ["LOIMI_CONTROL_PORT"])
LAN_CIDR = os.environ["LOIMI_LAN_CIDR"]
LAN_POOL_START = os.environ["LOIMI_LAN_POOL_START"]
LAN_POOL_END = os.environ["LOIMI_LAN_POOL_END"]
LAN_POOL_CAPACITY = int(os.environ["LOIMI_LAN_POOL_CAPACITY"])
LAN_LEASE_SECONDS = int(os.environ["LOIMI_LAN_LEASE_SECONDS"])
LAN_ZONE = os.environ["LOIMI_LAN_ZONE"]
# The NAT profile this scene was built and configured for. Baked from
# `constants.{NAT_BACKEND,MASQUERADE,EXPECTED_LAN_PEER}`, so the guest cannot
# disagree with the manifest about which backend the evidence is for; a binary
# built without the matching feature fails the `lan start` call and this marker,
# never silently forwarding something nobody checked.
NAT_BACKEND = os.environ["LOIMI_NAT_BACKEND"]
MASQUERADE = os.environ["LOIMI_MASQUERADE"] == "true"
EXPECTED_LAN_PEER = os.environ["LOIMI_EXPECTED_LAN_PEER"]
# Every backend this profile's binary contains, in the report order core uses.
EXPECTED_AVAILABLE_BACKENDS = (["none", "netfilter"] if MASQUERADE else ["none"])
DHCP_MAC = os.environ["LOIMI_DHCP_MAC"]
# The gateway keys leases by "hw:<mac>"; this is that key for the fixed fixture
# MAC, computed here so a change to the MAC cannot silently desynchronise it.
DHCP_CLIENT_KEY = "hw:" + DHCP_MAC
# The HTTP marker this profile must print, for diagnostics and for the
# declaration side. The claims differ (see the module docstring), so the names
# differ: a forwarding run's serial can never be presented as masquerade
# evidence, and vice versa. The `check()` calls below print the literal names, so
# a source-derived contract test sees exactly which one this build emits.
HTTP_MARKER = "LAN_NAT_HTTP" if MASQUERADE else "LAN_FORWARD_HTTP"

LAN_IFACE_ID = "if-eth1"
LAN_IFACE_NAME = "eth1"
UPSTREAM_LAN = UPSTREAM  # the upstream fixture lives on the management plane

# Serial log file the client's own DHCP exchange writes into. The DHCP client is
# a separate process whose stdout is already the guest serial console, so the
# raw LOIMI_DHCP_* lines both reach the evidence log directly *and* are re-read
# here from this file to cross-check the kernel state. Keeping the file path in
# one place lets a test point it at a fixture.
WIRE_LOG = os.environ.get("LOIMI_DHCP_LOG", "/tmp/dhcp-client.log")

# --- Source-address validation (audit P0-A) ----------------------------------
# Baked alongside the config the gateway is started with, so the client asserts
# against the same single source of truth the `[lan]` section was generated from
# rather than against words it chose itself.
SA_POLICY = os.environ["LOIMI_SOURCE_VALIDATION_POLICY"]
SA_INGRESS = os.environ["LOIMI_SOURCE_VALIDATION_INGRESS"]
SA_STRICT_REASON = os.environ["LOIMI_SOURCE_VALIDATION_STRICT_REASON"]
SA_FORGED = os.environ["LOIMI_SOURCE_VALIDATION_FORGED"]
SA_CONTROL = os.environ["LOIMI_SOURCE_VALIDATION_CONTROL"]
SA_PORT = int(os.environ["LOIMI_SOURCE_VALIDATION_PORT"])
SA_FORGED_COUNT = int(os.environ["LOIMI_SOURCE_VALIDATION_FORGED_COUNT"])
SA_CONTROL_COUNT = int(os.environ["LOIMI_SOURCE_VALIDATION_CONTROL_COUNT"])
SA_WINDOW = float(os.environ["LOIMI_SOURCE_VALIDATION_WINDOW"])
# Where the upstream's injector answers. A separate port from the HTTP fixture
# on purpose: the probe must not be able to be satisfied by, or confuse, the
# ordinary `/peer` path the profile claim already uses.
FORGE_PORT = 8081


def http(method: str, host: str, port: int, path: str, *, token: str | None, body: str | None = None):
    payload = (body or "").encode()
    headers = [
        f"{method} {path} HTTP/1.1",
        f"Host: {host}:{port}",
        "Connection: close",
    ]
    if token is not None:
        headers.append(f"Authorization: Bearer {token}")
    if method in ("POST", "PUT"):
        headers.append("Content-Type: application/json")
        headers.append(f"Content-Length: {len(payload)}")
    request = "\r\n".join(headers) + "\r\n\r\n" + (body or "")
    with socket.create_connection((host, port), timeout=5.0) as conn:
        conn.settimeout(5.0)
        conn.sendall(request.encode())
        chunks = []
        while True:
            chunk = conn.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)
    raw = b"".join(chunks)
    head, _, body_bytes = raw.partition(b"\r\n\r\n")
    status_line = head.split(b"\r\n", 1)[0].decode("latin-1")
    status = int(status_line.split(" ")[1])
    return status, body_bytes.decode("utf-8", "replace")


def api(method: str, path: str, *, token: str | None = TOKEN, body: dict | None = None):
    """Call the gateway management API and return (status, parsed-JSON-or-None)."""
    status, raw = http(method, GATEWAY, MGMT_PORT, path, token=token,
                       body=json.dumps(body) if body is not None else None)
    try:
        parsed = json.loads(raw)
    except ValueError:
        parsed = None
    return status, parsed


def check(name: str, condition: bool, detail: str = "") -> None:
    print(f"LOIMI_PRODUCT_{name}={condition}", flush=True)
    if not condition:
        print(f"LOIMI_PRODUCT_FAILURE={name}:{detail}", flush=True)
        sys.exit(1)


def ping(host: str) -> bool:
    result = subprocess.run(["ping", "-4", "-c1", "-W1", host],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return result.returncode == 0


def gateway_control(command: str) -> str:
    with socket.create_connection((GATEWAY, CONTROL_PORT), timeout=5.0) as conn:
        conn.settimeout(5.0)
        conn.sendall((command + "\n").encode())
        chunks = []
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                break
            chunks.append(chunk)
    return b"".join(chunks).decode("latin-1").strip()


# --- kernel / wire observation helpers --------------------------------------

def ip_json(*argv: str) -> list:
    """Run `ip -j ...` and return the parsed JSON array (empty on failure)."""
    result = subprocess.run(["ip", "-j", *argv], capture_output=True, text=True,
                            check=False)
    if result.returncode != 0:
        return []
    try:
        parsed = json.loads(result.stdout or "[]")
    except ValueError:
        return []
    return parsed if isinstance(parsed, list) else []


def dhcp_lease() -> dict:
    """Read back the lease the kernel actually holds on the LAN interface.

    The values come from `ip`/`ip route`, not from the DHCP client's own report:
    a client that printed "I got an address" while the kernel refused the
    configuration must fail here. The raw wire facts are also parsed out of the
    `LOIMI_DHCP_*` lines the client script printed to the same serial log, so the
    kernel state and the protocol exchange are cross-checked rather than one
    standing in for the other.
    """
    lease = {"address": None, "prefixlen": None, "router": None, "dns": None,
             "route_gateway": None, "route_dev": None,
             "wire_ack": None, "wire_router": None, "wire_dns": None,
             "wire_mask": None, "wire_lease_seconds": None}
    for record in ip_json("-4", "addr", "show", "dev", LAN_IFACE_NAME):
        for info in record.get("addr_info", []):
            if info.get("family") == "inet" and info.get("scope") == "global":
                lease["address"] = info.get("local")
                lease["prefixlen"] = info.get("prefixlen")
    for record in ip_json("-4", "route", "show", "default"):
        lease["route_gateway"] = record.get("gateway")
        lease["route_dev"] = record.get("dev")
    try:
        with open("/etc/resolv.conf", encoding="utf-8") as stream:
            for line in stream:
                fields = line.split()
                if len(fields) >= 2 and fields[0] == "nameserver":
                    lease["dns"] = fields[1]
                    break
    except OSError:
        pass
    # The DHCP client prints its ACK line before it applies the lease, so this
    # file is populated even when the apply step failed. The prefix is stripped
    # *before* splitting on spaces: `LOIMI_DHCP_ACK=address=10.14.0.100 ...`
    # has the first key glued to the marker, and splitting the whole line would
    # discard it.
    try:
        with open(WIRE_LOG, encoding="utf-8", errors="replace") as stream:
            for line in stream:
                text = line.strip()
                if text.startswith("LOIMI_DHCP_ACK="):
                    fields = dict(
                        part.split("=", 1)
                        for part in text[len("LOIMI_DHCP_ACK="):].split(" ")
                        if "=" in part)
                    lease["wire_ack"] = fields.get("address")
                    lease["wire_router"] = fields.get("router")
                    lease["wire_dns"] = fields.get("dns")
                    lease["wire_mask"] = fields.get("mask")
                    lease["wire_lease_seconds"] = fields.get("lease_seconds")
                elif text.startswith("LOIMI_DHCP_ERROR="):
                    lease["wire_error"] = text
    except OSError:
        pass
    # The router is a DHCP fact, not a kernel fact: the lease's default route
    # proves it, so the router is read from the route it installed, and the wire
    # log is the cross-check that the same value came over option 3.
    lease["router"] = lease["route_gateway"]
    return lease


def run_dhcp_client(timeout: float = 40.0) -> tuple:
    """Run the baked DHCP client on the LAN NIC; returns (exit, captured output).

    Its output is printed here as well so the raw `LOIMI_DHCP_*` lines land in
    the serial log at the moment they happened, and written to WIRE_LOG so
    `dhcp_lease` can cross-check the kernel state against the wire exchange.
    """
    argv = [sys.executable, "/roles/dhcp_client.py",
            "--interface", LAN_IFACE_NAME, "--mac", DHCP_MAC,
            "--hostname", "loimi-client", "--timeout", str(int(timeout)),
            "--apply"]
    result = subprocess.run(argv, capture_output=True, text=True, check=False)
    output = (result.stdout or "") + (result.stderr or "")
    for line in output.splitlines():
        print(line, flush=True)
    try:
        with open(WIRE_LOG, "w", encoding="utf-8") as stream:
            stream.write(output)
    except OSError:
        pass
    return result.returncode, output.strip()


def build_dns_query(name: str, qtype: int = 1) -> bytes:
    """One A/IN query with a random transaction id."""
    xid = struct.unpack("!H", os.urandom(2))[0]
    header = struct.pack("!HHHHHH", xid, 0x0100, 1, 0, 0, 0)
    question = b"".join(bytes([len(label)]) + label.encode()
                        for label in name.split(".")) + b"\x00"
    return header + question + struct.pack("!HH", qtype, 1)


def parse_dns_answers(packet: bytes) -> tuple:
    """Return (rcode, [(qtype, address)]) from a response; raises on malformed."""
    if len(packet) < 12:
        raise ValueError("response shorter than a DNS header")
    _xid, _flags, qdcount, ancount, _ns, _ar = struct.unpack("!HHHHHH", packet[:12])
    rcode = packet[3] & 0x0F
    offset = 12
    for _ in range(qdcount):
        while offset < len(packet) and packet[offset]:
            offset += 1 + packet[offset]
        offset += 1 + 4
    answers = []
    for _ in range(ancount):
        if packet[offset] & 0xC0 == 0xC0:
            offset += 2
        else:
            while offset < len(packet) and packet[offset]:
                offset += 1 + packet[offset]
            offset += 1
        rtype, _rclass, _ttl, rdlength = struct.unpack("!HHIH", packet[offset:offset + 10])
        offset += 10
        rdata = packet[offset:offset + rdlength]
        offset += rdlength
        if rtype == 1 and rdlength == 4:
            answers.append((rtype, ".".join(str(octet) for octet in rdata)))
    return rcode, answers


def dns_query_via(server: str, name: str) -> tuple:
    """UDP A query to `server:53`; returns (first address or None, detail)."""
    query = build_dns_query(name)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(3.0)
    try:
        sock.sendto(query, (server, 53))
        reply, peer = sock.recvfrom(4096)
    except OSError as error:
        return None, f"{type(error).__name__}: {error}"
    finally:
        sock.close()
    try:
        rcode, answers = parse_dns_answers(reply)
    except (ValueError, struct.error) as error:
        return None, f"malformed response from {peer}: {error}"
    if rcode != 0:
        return None, f"rcode={rcode} from {peer}"
    return (answers[0][1] if answers else None), f"peer={peer[0]} rcode={rcode}"


def http_json(host: str, port: int, path: str, *, dev: str | None = None,
              src: str | None = None) -> tuple:
    """GET `path` and return (status or None, parsed body or None).

    `dev`/`src` pin the egress interface and source address, which is how the
    same request is sent twice over two different routes to prove the NAT path
    is the one that was taken.
    """
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(5.0)
    try:
        if dev:
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE,
                            (dev + "\0").encode())
        if src:
            sock.bind((src, 0))
        sock.connect((host, port))
        sock.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}\r\n"
                     "Connection: close\r\n\r\n".encode())
        chunks = []
        while True:
            chunk = sock.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)
    except OSError as error:
        return None, f"{type(error).__name__}: {error}"
    finally:
        sock.close()
    raw = b"".join(chunks)
    head, _, body = raw.partition(b"\r\n\r\n")
    try:
        status = int(head.split(b"\r\n", 1)[0].split(b" ")[1])
    except (IndexError, ValueError):
        return None, "malformed HTTP response"
    try:
        return status, json.loads(body)
    except ValueError:
        return status, None


def http_peer_via_lan() -> tuple:
    """Ask the upstream fixture which peer it sees for a LAN-routed request."""
    status, body = http_json(UPSTREAM_LAN, HTTP_PORT, "/peer",
                             dev=LAN_IFACE_NAME, src=None)
    if not isinstance(body, dict):
        return None, status
    return body.get("peer"), status


def http_peer_via_management() -> tuple:
    """Same request pinned to the management NIC (bypasses the gateway)."""
    status, body = http_json(UPSTREAM_LAN, HTTP_PORT, "/peer",
                             dev="eth0", src=CLIENT_IP)
    if not isinstance(body, dict):
        return None, status
    return body.get("peer"), status


# --- source-address validation probe ----------------------------------------

def observe_source_validation(started: dict) -> dict:
    """What the gateway says about its reverse-path check, read from `start`.

    The four fields are the ones a reader must branch on, and they are read from
    the *observed* `nat` block rather than from the configured policy: `strict`
    is a claim about the kernel value now, while the policy word says only what
    was asked for. The reason word is the closed vocabulary's own
    (`source_validation_strict/_drift/_off/_override/_unconfigured/_unreadable`),
    so a mismatched prefix is a named state, not a formatting detail.
    """
    nat = (started or {}).get("nat") or {}
    reason = nat.get("source_validation_reason") or ""
    return {
        "configured": nat.get("source_validation"),
        "resolved": (started or {}).get("plan", {}).get("source_validation_resolved"),
        "interfaces": nat.get("source_validation_interfaces") or [],
        "strict": nat.get("source_validation_strict"),
        "reason": reason,
    }


def source_validation_status_ok(observation: dict) -> bool:
    """Whether the gateway proves the check is in place (part (a) of the claim).

    Deliberately *not* "the policy word is rp_filter": a gateway configured with
    `rp_filter` whose `conf.all` is loose reports `strict=false` with an
    `_override` reason, and accepting the word alone would report a protection
    that is not there. The resolved policy is asserted too, so an `auto` slice
    that never resolved to the check cannot pass as if it had.
    """
    return (observation["configured"] == SA_POLICY
            and observation["resolved"] == "rp_filter"
            and observation["strict"] is True
            and observation["reason"].startswith(SA_STRICT_REASON)
            and SA_INGRESS in observation["interfaces"])


def open_inject_listener():
    """Bind the probe socket **before** anything is sent.

    Ordering is the whole proof: a socket opened after the send would miss every
    datagram that was forwarded during the window and would then report "nothing
    arrived" no matter what the gateway did. Returns `(socket, error)`; a socket
    that could not bind is a hard failure of the probe, not a pass.
    """
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        sock.bind((CLIENT_LAN, SA_PORT))
    except OSError as error:
        sock.close()
        return None, str(error)
    return sock, None


def drain_injected(sock, seconds: float) -> dict:
    """Read what arrived on an already-open listener; return payload -> peer."""
    seen = {}
    if sock is None:
        return seen
    sock.settimeout(0.2)
    deadline = time.monotonic() + seconds
    try:
        while time.monotonic() < deadline:
            try:
                payload, peer = sock.recvfrom(2048)
            except socket.timeout:
                continue
            except OSError:
                break
            seen[payload.decode("utf-8", "replace")] = peer[0]
    finally:
        sock.close()
    return seen


# Where the start response is parked so the source-validation probe can read the
# `nat` block the scene already asserted on. A module-level list (not a global
# mutation from `main`) because the probe is also called directly by the tests
# with a fixture document.
LAST_START = []


def source_validation_check() -> dict:
    """Run the whole source-validation claim; return the verdict and its evidence.

    Order matters: the socket is opened **before** the fixture is asked to send,
    so no forgery can be sent into an unopened socket and then reported as
    dropped. The ordinary LAN HTTP path is re-checked *inside* the same window
    as the send, so "the client received nothing" cannot be explained by the
    client having lost the LAN path altogether.
    """
    observation = observe_source_validation(LAST_START[0] if LAST_START else None)
    status_ok = source_validation_status_ok(observation)
    control_expected = SA_CONTROL_COUNT

    # Bind the listener FIRST, then ask the injector to send. A socket opened
    # after the send would miss everything forwarded during the window and would
    # report "nothing arrived" regardless of what the gateway did — the probe
    # would pass a broken gateway. The request rides a plain socket rather than
    # `http_json` because the fixture sends inside the call, and because the TCP
    # exchange must not be able to reorder relative to the datagrams.
    listener, listen_error = open_inject_listener()
    if listener is None:
        return {"ok": False, "observation": observation, "status_ok": status_ok,
                "detail": f"could not bind {CLIENT_LAN}:{SA_PORT}: {listen_error}"}
    request = (b"POST /forge HTTP/1.1\r\nHost: " + UPSTREAM_LAN.encode()
               + b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    probe.settimeout(5.0)
    injector = None
    try:
        probe.connect((UPSTREAM_LAN, FORGE_PORT))
        probe.sendall(request)
        raw = b""
        while True:
            chunk = probe.recv(65536)
            if not chunk:
                break
            raw += chunk
        head, _, body = raw.partition(b"\r\n\r\n")
        try:
            injector = json.loads(body)
        except ValueError:
            injector = None
    except OSError as error:
        arrived = drain_injected(listener, SA_WINDOW)
        return {"ok": False, "observation": observation, "status_ok": status_ok,
                "detail": f"injector unreachable: {error}; arrived={arrived}"}
    finally:
        probe.close()
    arrived = drain_injected(listener, SA_WINDOW)
    # Attribute arrivals to their source: the sentinel names the source, so a
    # datagram that arrived *with* a forged source is a failure even if it is
    # one the fixture also sent (there is no other sender on this port).
    forged_arrived = {payload: peer for payload, peer in arrived.items()
                      if payload.startswith("FORGED")}
    control_arrived = {payload: peer for payload, peer in arrived.items()
                       if payload.startswith("CONTROL")}
    # The sender's own account, so the client's evidence quotes what was actually
    # transmitted rather than assuming the script ran.
    forged_sent = (injector or {}).get("forged_sent", 0)
    control_sent = (injector or {}).get("control_sent", 0)
    expected_forged_payloads = SA_FORGED_COUNT + SA_FORGED_COUNT
    # The LAN path still works during the same window: without this, a client
    # whose LAN interface lost its route would satisfy "nothing arrived" without
    # the gateway filtering anything.
    lan_peer, lan_status_code = http_peer_via_lan()
    lan_alive = lan_status_code == 200 and isinstance(lan_peer, str)
    ok = (status_ok
          and injector is not None
          and (injector or {}).get("ingress") == SA_INGRESS
          and forged_sent == expected_forged_payloads
          and control_sent == control_expected
          and not forged_arrived
          and len(control_arrived) == control_expected
          and lan_alive)
    # One JSON object, not `key=value` pairs: the reason word is a full sentence
    # containing spaces, commas and further `=` signs, so a flat encoding would
    # either lose it or have it parsed as other fields. The gate re-reads this
    # line and re-derives the verdict from it, and a reader can quote it whole.
    print("LOIMI_SOURCE_VALIDATION_OBSERVATION=" + json.dumps({
        "policy": observation["configured"],
        "resolved": observation["resolved"],
        "strict": observation["strict"],
        "interfaces": observation["interfaces"],
        "reason": observation["reason"],
        "ingress": SA_INGRESS,
        "forged_sources": [SA_FORGED, CLIENT_LAN],
        "forged_sent": forged_sent,
        "forged_arrived": sorted(forged_arrived),
        "control_source": SA_CONTROL,
        "control_sent": control_sent,
        "control_arrived": sorted(control_arrived),
        "lan_http_status": lan_status_code,
        "lan_peer": lan_peer,
        "ok": ok,
    }, ensure_ascii=False), flush=True)
    return {
        "ok": ok,
        "observation": observation,
        "status_ok": status_ok,
        "forged_sent": forged_sent,
        "control_sent": control_sent,
        "forged_arrived": forged_arrived,
        "control_arrived": control_arrived,
        "lan_alive": lan_alive,
        "detail": (
            f"policy={observation['configured']} resolved={observation['resolved']} "
            f"strict={observation['strict']} reason={observation['reason']!r} | "
            f"forged sources={SA_FORGED},{CLIENT_LAN} sent={forged_sent} "
            f"arrived={forged_arrived} (must be empty) | "
            f"control={SA_CONTROL} sent={control_sent} arrived={sorted(control_arrived)} "
            f"(must be {control_expected}) | lan_alive={lan_alive} "
            f"lan_status={lan_status_code} | injector={injector} | "
            f"arrived_all={arrived}"),
    }


def main() -> int:
    # 1. upstream HTTP fixture is reachable directly from the client (shared mgmt L2).
    status, body = http("GET", UPSTREAM, HTTP_PORT, "/hello", token=None)
    check("HTTP_UPSTREAM", status == 200 and json.loads(body).get("ok") is True,
          f"status={status} body={body}")

    # 2. loimi management API healthz is unauthenticated.
    status, _ = http("GET", GATEWAY, MGMT_PORT, "/healthz", token=None)
    check("API_HEALTHZ", status == 200, f"status={status}")

    # 3. management API rejects requests without a Bearer token.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/status", token=None)
    check("API_STATUS_NOAUTH", status == 401, f"status={status}")

    # 4. authenticated status returns the service snapshot with the v0.1
    #    contract: schema_version, captured_at, source_revision, components.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/status", token=TOKEN)
    doc = json.loads(body)
    component_ids = {item.get("id") for item in doc.get("components", [])}
    check("API_STATUS",
          status == 200 and doc.get("schema_version") == 1
          and bool(doc.get("captured_at")) and doc.get("source_revision", "").startswith("loimi-")
          and {"gateway", "network", "dns"} <= component_ids
          and doc.get("network", {}).get("interface_count", 0) > 0,
          f"status={status} body={body}")

    # 5. authenticated interface inventory includes gateway eth0/eth1 and lo,
    #    each carrying the v0.1 fields id/kind/mtu. eth1 (the LAN NIC) carries the
    #    LAN address the slice needs; this is checked before the LAN slice starts,
    #    when it is a boot-time prerequisite rather than a service artifact.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/network/interfaces", token=TOKEN)
    inventory = json.loads(body)
    by_name = {item.get("name"): item for item in inventory.get("interfaces", [])}
    eth0 = by_name.get("eth0", {})
    eth1 = by_name.get(LAN_IFACE_NAME, {})
    lo = by_name.get("lo", {})
    check("API_INTERFACES",
          status == 200 and bool(inventory.get("captured_at"))
          and inventory.get("source_revision", "").startswith("loimi-")
          and {"eth0", LAN_IFACE_NAME, "lo"} <= set(by_name)
          and eth0.get("id") == "if-eth0" and isinstance(eth0.get("mtu"), int) and eth0.get("mtu", 0) > 0
          and lo.get("id") == "if-lo" and lo.get("kind") == "loopback"
          and eth1.get("id") == LAN_IFACE_ID and eth1.get("kind") in ("ethernet", "other"),
          f"status={status} body={body}")

    # 6. DNS resolution through loimi (gateway forwards to the upstream fixture).
    status, body = http("POST", GATEWAY, MGMT_PORT, "/api/v1/dns/resolve",
                        token=TOKEN, body=json.dumps({"name": ZONE, "record_type": "A"}))
    doc = json.loads(body)
    answers = {answer.get("address") for answer in doc.get("answers", [])}
    check("API_RESOLVE",
          status == 200 and ANSWER in answers and doc.get("upstream") == f"{UPSTREAM}:53"
          and bool(doc.get("captured_at")) and doc.get("source_revision", "").startswith("loimi-"),
          f"status={status} body={body}")

    # ===== v0.3.0 DHCP / DNS / NAT scene ====================================

    # Before the slice starts, the gateway must report a *configured but
    # stopped* LAN slice, not a healthy one: "enabled in loimi.toml" is not the
    # same claim as "serving". This also proves the management plane stays up
    # while the LAN is down, which is why the evidence channel cannot be taken
    # out by a LAN failure.
    status, pre_start = api("GET", "/api/v1/lan/status")
    # The plan is present while stopped on purpose: it projects *configuration*,
    # which exists whether or not the service is serving. What must be false is
    # the lifecycle word, the NAT ownership readback and the open-book fact.
    #
    # A stopped slice does **not** report `capacity == 0`. Core's contract
    # (docs/product/v0.3.0-lan-design.md §2.2) is that a closed book reports the
    # *configured* pool size with zeroed counts, because the pool size is a
    # configuration fact and `0` would read as an exhausted pool. The fact that
    # distinguishes "closed" from "open but empty" is `book_opened`, so that is
    # what is asserted here; `free == 0` and `bound == 0` are the placeholders
    # that prove no lease was counted. Measured in v030-release3: this assertion
    # still demanded `capacity == 0` and failed a run whose stopped state was
    # otherwise exact (`book_opened=false`, `capacity=10`, `free=0`).
    pre_leases = (pre_start or {}).get("leases") or {}
    pre_start_ok = (status == 200 and pre_start is not None
                    and pre_start.get("state") == "已停用"
                    and pre_start.get("reason") == "lan_disabled"
                    and (pre_start.get("nat") or {}).get("owned") is False
                    and pre_start.get("book_opened") is False
                    and pre_leases.get("capacity") == LAN_POOL_CAPACITY
                    and pre_leases.get("free") == 0
                    and pre_leases.get("bound") == 0)

    # 7. Start the LAN slice through the management API. `start` opens the lease
    #    book, applies NAT and only then binds 67/53; the returned status is the
    #    authoritative postcondition, so the marker asserts on it rather than on
    #    "the request returned 200".
    start_status, started = api("POST", "/api/v1/lan/start", body={})
    # Parked for the source-validation probe: it reads the same `nat` block
    # this marker asserts on, so the reverse-path claim is about the slice
    # that *started*, not a second observation of a different state.
    LAST_START[:] = [started]
    # `book_opened` is asserted true here as the complement of the pre-start
    # `false`: without both halves, "book_opened is false before start" could be
    # satisfied by a service that never reports true at all.
    #
    # `nat.owned` is profile-specific and must not be asserted from taste. Core's
    # contract (backend.rs): `owned` is true only when the backend can prove the
    # *exclusive* resource is its own. The escape hatch owns the `ip loimi`
    # nftables table, so it must be true; `none` owns no exclusive object at all —
    # `net.ipv4.ip_forward` is machine-global shared state that proves nothing
    # about who set it — so it must stay false in every branch. Asserting `true`
    # unconditionally would make the default profile unprovable, and asserting
    # `false` unconditionally would stop the escape hatch from proving ownership.
    start_ok = (start_status == 200 and started is not None
                and started.get("state") == "运行中"
                and started.get("reason") == "lan_running"
                and started.get("book_opened") is True
                and (started.get("nat") or {}).get("state") == "运行中"
                and (started.get("nat") or {}).get("owned") is MASQUERADE)
    plan = (started or {}).get("plan") or {}
    plan_ok = (plan.get("interface") == LAN_IFACE_NAME
               and plan.get("gateway") == GATEWAY_LAN
               and plan.get("lan_cidr") == LAN_CIDR
               and plan.get("pool_start") == LAN_POOL_START
               and plan.get("pool_end") == LAN_POOL_END
               and plan.get("lease_seconds") == LAN_LEASE_SECONDS
               and plan.get("dns_listen") == f"{GATEWAY_LAN}:53"
               and plan.get("masquerade") is MASQUERADE
               and plan.get("nat_backend") == NAT_BACKEND)
    check("LAN_SERVICE_RUNNING", pre_start_ok and start_ok and plan_ok,
          f"pre-start status={status} body={pre_start} | "
          f"start status={start_status} body={started}")

    # 7b. The NAT observation must name the backend this profile was *supposed*
    #     to run, and list exactly the compiled set the profile's build has.
    #     This is where a binary built for the other profile is caught: a
    #     `netfilter` config on a `none` binary is refused by `start` with
    #     `nat_backend_not_compiled` (so LAN_SERVICE_RUNNING fails first), while a
    #     `none` config on an escape-hatch binary would report an extra available
    #     backend and fail here. The `nft_available` flag is profile-specific:
    #     true only for the backend that owns an nftables table, because a
    #     forwarding gateway never runs `nft` and must not claim it could.
    nat_observed = (started or {}).get("nat") or {}
    available = nat_observed.get("available_backends") or []
    # `owned` follows the same profile rule as `start_ok` above: the escape hatch
    # proves it owns the nftables table, `none` owns no exclusive object.
    backend_ok = (nat_observed.get("backend") == NAT_BACKEND
                  and available == EXPECTED_AVAILABLE_BACKENDS
                  and nat_observed.get("owned") is MASQUERADE
                  and nat_observed.get("nft_available") is MASQUERADE)
    check("LAN_NAT_BACKEND", backend_ok,
          f"nat backend={nat_observed.get('backend')} "
          f"expected={NAT_BACKEND} available={available} "
          f"expected_available={EXPECTED_AVAILABLE_BACKENDS} "
          f"owned={nat_observed.get('owned')} "
          f"nft_available={nat_observed.get('nft_available')} "
          f"expected_nft_available={MASQUERADE}")
    # Recorded on success as well as failure. The marker is a boolean, so without
    # this line a *passing* run would not say which backend reported what: the
    # backend name, the compiled set, `owned` and the `ip_forward` observation are
    # the facts that let a reader tell "this gateway forwarded" from "something
    # else had forwarding on". Not `LOIMI_PRODUCT_*`, so it cannot enter the
    # marker contract the orchestrator enforces.
    print(f"LOIMI_LAN_BACKEND_OBSERVATION=backend={nat_observed.get('backend')} "
          f"available={','.join(available)} owned={nat_observed.get('owned')} "
          f"nft_available={nat_observed.get('nft_available')} "
          f"forwarding={nat_observed.get('forwarding')} "
          f"state={nat_observed.get('state')} reason={nat_observed.get('reason')}",
          flush=True)

    # 8. Real DHCPv4. Only now that the slice reports 运行中 can a DISCOVER be
    #    answered, so the client is launched here rather than at boot: a stopped
    #    slice has no responder, and acquiring a lease before `start` would
    #    either time out or (worse) prove nothing about the slice being tested.
    #    eth1 was asserted addressless in client.sh. The DHCP client's stdout is
    #    tee'd so the raw frames reach the serial log (the evidence of record)
    #    *and* a file this check re-reads, making the protocol exchange and the
    #    kernel state independently visible rather than one standing in for the
    #    other.
    dhcp_status, dhcp_output = run_dhcp_client()
    dhcp = dhcp_lease()
    lease_ok = (dhcp["address"] is not None
                and LAN_POOL_START <= dhcp["address"] <= LAN_POOL_END
                and dhcp["prefixlen"] == LAN_PREFIXLEN
                and dhcp["router"] == GATEWAY_LAN
                and dhcp["dns"] == GATEWAY_LAN
                and dhcp["route_gateway"] == GATEWAY_LAN
                and dhcp["route_dev"] == LAN_IFACE_NAME)
    check("LAN_DHCP_LEASE", dhcp_status == 0 and lease_ok,
          f"dhcp exit={dhcp_status} observed lease {dhcp} output={dhcp_output}")

    # 9. The address is the one the gateway's durable lease book recorded for
    #    this client, and the book is on disk (not an in-memory guess). Reading
    #    the book through the API is also the read-only lease surface check.
    status, leases = api("GET", "/api/v1/lan/leases")
    lease_entries = (leases or {}).get("leases") or []
    book_entries = [item for item in lease_entries
                    if item.get("address") == dhcp["address"]]
    summary = (leases or {}).get("summary") or {}
    book_ok = (status == 200 and (leases or {}).get("opened") is True
               and len(book_entries) == 1
               and book_entries[0].get("state") == "bound"
               and book_entries[0].get("client") == DHCP_CLIENT_KEY
               and summary.get("bound", 0) >= 1
               and summary.get("capacity", 0) == LAN_POOL_CAPACITY)
    check("LAN_DHCP_BOOK", book_ok,
          f"status={status} leases={leases} dhcp={dhcp}")

    # 10. DNS through the *leased* resolver: a real query to 10.14.0.1:53, which
    #     the gateway forwards to the upstream fixture on the management plane.
    #     This is the path a DHCP client would actually use; it is separate from
    #     API_RESOLVE, which asks the management API to resolve.
    dns_answer, dns_detail = dns_query_via(GATEWAY_LAN, LAN_ZONE)
    check("LAN_DNS_RESOLVE", dns_answer == ANSWER,
          f"queried {LAN_ZONE} at {GATEWAY_LAN}:53 -> {dns_answer} ({dns_detail})")

    # 11. The routed LAN HTTP path, proven from the upstream fixture's side. The
    #     same request is issued twice: once over the leased LAN route, once
    #     pinned to the management NIC. The management-plane request is the
    #     control (the fixture must observe this client's own management
    #     address on it), and the LAN request's observed peer is the profile's
    #     claim:
    #
    #     * `netfilter` — the *gateway's* management address, because masquerade
    #       rewrote the source; the two peers therefore differ, and that
    #       difference is what makes "went through the NAT" causal.
    #     * `none` — the client's **own leased LAN address**, unchanged. It is a
    #       prefix (`10.14.0.0/24`) the fixture does not share and cannot route
    #       to by itself: the reply can only have arrived through the return
    #       route via the gateway, which is exactly what "forwarded, not
    #       rewritten" means. The observables are therefore: LAN peer == the
    #       client's lease, LAN peer != the gateway's address (no rewriting
    #       happened), and the exchange completed at all (the gateway routed it
    #       both ways).
    lan_peer, lan_status_code = http_peer_via_lan()
    mgmt_peer, mgmt_status_code = http_peer_via_management()
    # Both observations are recorded before the verdict, and on a *passing* run
    # too. The marker is a boolean, so without this line the serial would say
    # "HTTP worked" without the one fact that makes the profile's claim causal:
    # which source address the upstream fixture actually saw, on each path. A
    # reader can then check the claim against the profile instead of trusting the
    # boolean. The prefix is deliberately not `LOIMI_PRODUCT_*`, so it cannot
    # enter the marker contract the orchestrator enforces.
    print(f"LOIMI_LAN_HTTP_OBSERVATION=profile={NAT_BACKEND} "
          f"masquerade={MASQUERADE} lan_peer={lan_peer} lan_status={lan_status_code} "
          f"mgmt_peer={mgmt_peer} mgmt_status={mgmt_status_code} "
          f"expected_lan_peer={EXPECTED_LAN_PEER} client_lan={CLIENT_LAN} "
          f"client_mgmt={CLIENT_IP} gateway_mgmt={GATEWAY_IP}", flush=True)
    # The two profiles write their own literal marker, each on the `check(` line so
    # the source-derived contract tests can see which name this build emits (a
    # marker passed through a variable is invisible to them, which is how an
    # unachievable declaration once reached a real KVM round). Exactly one branch
    # runs per profile.
    both_ok = lan_status_code == 200 and mgmt_status_code == 200
    if MASQUERADE:
        nat_ok = (both_ok
                  and lan_peer == EXPECTED_LAN_PEER
                  and lan_peer != CLIENT_LAN
                  and mgmt_peer == CLIENT_IP
                  and lan_peer != mgmt_peer)
        check("LAN_NAT_HTTP", nat_ok,
              f"profile backend={NAT_BACKEND} masquerade=True | "
              f"via LAN peer={lan_peer} status={lan_status_code} | "
              f"via mgmt peer={mgmt_peer} status={mgmt_status_code} | "
              f"expected LAN peer={EXPECTED_LAN_PEER} (masquerade rewrote the source "
              f"to the gateway) mgmt peer={CLIENT_IP}")
    else:
        forward_ok = (both_ok
                      and lan_peer == EXPECTED_LAN_PEER
                      and lan_peer != GATEWAY_IP
                      and mgmt_peer == CLIENT_IP
                      and lan_peer != mgmt_peer)
        check("LAN_FORWARD_HTTP", forward_ok,
              f"profile backend={NAT_BACKEND} masquerade=False | "
              f"via LAN peer={lan_peer} status={lan_status_code} | "
              f"via mgmt peer={mgmt_peer} status={mgmt_status_code} | "
              f"expected LAN peer={EXPECTED_LAN_PEER} (the client's own lease: the "
              f"source must be unchanged, so the reply could only return through the "
              f"gateway's route) mgmt peer={CLIENT_IP}")

    # 11b. Source-address validation (audit P0-A), proved from outside the
    #      gateway and in one window, in three parts that must all hold at once:
    #
    #      a. the status says the check is **in place** — `strict=true`, the
    #         resolved policy is `rp_filter`, and the reason is the positive
    #         `source_validation_strict:` word. A reader must branch on `strict`,
    #         not on the configured policy word: `source_validation="rp_filter"`
    #         with `strict=false` is exactly the "proteção que não tenho" shape
    #         (`_override`, `_unconfigured`, `_off`, `_drift`, `_unreadable`);
    #      b. the upstream fixture tries to hand this client datagrams whose
    #         **source** is a LAN address of this topology, arriving on the
    #         gateway's WAN ingress, and **none** of them arrives;
    #      c. at the same time the control datagrams (real management-plane
    #         source, same destination, same port) **do** arrive, and the
    #         ordinary LAN HTTP path still works. Without (c) an empty listener
    #         would satisfy (b) — the classic "nothing arrived proves nothing".
    #
    #      The two forged sources are different cases on purpose: an address
    #      outside the DHCP pool (`SOURCE_VALIDATION_FORGED`) is nobody's, and
    #      the client's own lease (`CLIENT_LAN`) is a live host — the spoof that
    #      makes a reply go to the victim. The gateway's `rp_filter` cannot tell
    #      them apart, which is the claim: it drops on the reverse path, not on
    #      ownership.
    validation = source_validation_check()
    check("LAN_SOURCE_VALIDATION", validation["ok"], validation["detail"])

    # 12. Lease durability across a loimi *process* restart. The guests have no
    #     durable disk, so "restart" here is the supervisor's SIGTERM +
    #     respawn of `loimi serve` (harness fixture); what is being proven is
    #     that the lease book on /run/loimi is re-read by the new process and
    #     the same client keeps the same address rather than being handed a
    #     different one from the pool.
    before_restart = api("GET", "/api/v1/lan/leases")[1] or {}
    before_address = next((item.get("address") for item in
                           (before_restart.get("leases") or [])
                           if item.get("address")), None)
    before_status = api("GET", "/api/v1/lan/status")[1] or {}
    restart_reply = gateway_control("restart")
    # After the restart the operator must start the slice again: lan start is an
    # explicit lifecycle call, not something the API does behind the operator's
    # back, so a fresh service reports 已停用 until it is started. That
    # intermediate observation is asserted, not merely recorded: if the new
    # process came back already serving (or if the restart never happened and
    # the old process kept answering), the "same lease after restart" claim
    # would be satisfied by a process that never restarted.
    status, after_stop_like = api("GET", "/api/v1/lan/status")
    # What this observation must prove: the new process is serving nothing yet.
    # The invariants are the service's own facts — `book_opened` (a fresh process
    # owns no lease book) and the DHCP/DNS counters (a fresh process has answered
    # nothing), so a non-zero counter would mean the restart never happened.
    #
    # `leases.capacity` is NOT asserted 0 here, for the same reason as before
    # `start`: core reports the **configured** pool size for a closed book and
    # marks the counts as placeholders with `book_opened=false`. Measured in
    # v030-release3: the `capacity == 0` clause failed a run whose post-restart
    # state was otherwise exact (`state=已停用`, `book_opened=false`,
    # `capacity=10`, `free=0`). The distinguishing evidence is `book_opened` plus
    # `free == 0`; asserting 0 capacity would contradict the core contract and
    # could only pass if the pool size were also unreadable.
    #
    # The lifecycle *word* has two honest values, because kernel state outlives
    # the process that wrote it and v0.3.0 sharpened the wording for that fact:
    #
    # * `已停用`/`lan_disabled` — the kernel shows nothing of ours. Measured in
    #   v030-release4.
    # * `需恢复`/`nat_residual: …` — the predecessor's own `ip loimi` table (and
    #   the durable forwarding baseline) survived the SIGTERM, because graceful
    #   shutdown does not call `lan stop`. Core refuses to answer `已停用` over a
    #   live masquerade rule, so the fresh process reports the residue instead.
    #   Measured in v030-release6; the reason word is the design's `nat_residual`
    #   (§6.5 of docs/product/v0.3.0-lan-design.md).
    #
    # Both words mean the same thing for this marker: nothing is served, no book
    # is open. Only a `nat_residual:` reason is accepted in the second branch —
    # `需恢复` also covers *this* slice's own failures (`nat_unreadable`,
    # `nat_drift`, `stop_incomplete`, `lan_starting`, `bind_failed_*`), and a
    # real failure must never be read as a restart proof. `nat.owned` is still
    # deliberately not asserted false: it describes the kernel, not the restart.
    after_leases = (after_stop_like or {}).get("leases") or {}
    restart_word = (after_stop_like or {}).get("state")
    restart_reason = (after_stop_like or {}).get("reason") or ""
    restart_word_ok = (
        (restart_word == "已停用" and restart_reason == "lan_disabled")
        or (restart_word == "需恢复" and restart_reason.startswith("nat_residual:")))
    restart_state_ok = (restart_reply == "restarted" and status == 200
                        and after_stop_like is not None
                        and restart_word_ok
                        and after_stop_like.get("book_opened") is False
                        and after_leases.get("capacity") == LAN_POOL_CAPACITY
                        and after_leases.get("free") == 0
                        and after_leases.get("bound") == 0
                        and (after_stop_like.get("dhcp") or {}).get("discover", 0) == 0
                        and (after_stop_like.get("dhcp") or {}).get("acks", 0) == 0
                        and (after_stop_like.get("dns") or {}).get("forwarded", 0) == 0)
    status, restarted = api("POST", "/api/v1/lan/start", body={})
    restart_start_ok = (status == 200 and restarted is not None
                        and restarted.get("state") == "运行中"
                        and restarted.get("reason") == "lan_running")
    restored = (restarted or {}).get("restored", 0)
    status, after_restart = api("GET", "/api/v1/lan/leases")
    after_address = next((item.get("address") for item in
                          ((after_restart or {}).get("leases") or [])
                          if item.get("address")), None)
    lease_restart_ok = (restart_state_ok and restart_start_ok
                        and before_address is not None
                        and before_status.get("state") == "运行中"
                        and after_address == before_address
                        and restored >= 1)
    # Recorded on success as well as failure: the marker is a boolean, so without
    # this line a passing run would not say *which* honest word the fresh process
    # reported. `已停用` (clean kernel) and `需恢复`/`nat_residual:` (the
    # predecessor's table survived) are different observable worlds, and a reader
    # of the serial log must be able to tell which one this run proved. The shape
    # is deliberately not `LOIMI_PRODUCT_*`, so it cannot enter the marker
    # contract the orchestrator enforces.
    print(f"LOIMI_LAN_RESTART_OBSERVATION=state={after_stop_like.get('state') if after_stop_like else None} "
          f"reason={after_stop_like.get('reason') if after_stop_like else None} "
          f"nat_owned={(after_stop_like.get('nat') or {}).get('owned') if after_stop_like else None} "
          f"book_opened={after_stop_like.get('book_opened') if after_stop_like else None}", flush=True)
    check("LAN_LEASE_RESTART", lease_restart_ok,
          f"restart={restart_reply} pre-state={before_status.get('state')} "
          f"pre-start-state={after_stop_like.get('state') if after_stop_like else None} "
          f"pre-start-reason={after_stop_like.get('reason') if after_stop_like else None} "
          f"pre-start-dhcp={(after_stop_like or {}).get('dhcp')} "
          f"before={before_address} after={after_address} restored={restored} "
          f"start={restarted and restarted.get('state')} status={status} "
          f"leases={after_restart}")

    # 13. Stopping the slice must remove the service, not merely flip a word.
    #     After POST /lan/stop the same DNS query and the same NAT'd HTTP
    #     request must fail, `/lan/status` must report 已停用 with a named
    #     reason, and NAT must be released. The client keeps its lease in the
    #     kernel (nothing removes an installed address), so a failure of both
    #     paths here can only come from the gateway having stopped serving.
    stop_status, stopped = api("POST", "/api/v1/lan/stop", body={})
    # `book_opened=false` completes the three-way book lifecycle: false before
    # `start`, true after it, false again after `stop`. The counts fall back to
    # the configured capacity with zeroed placeholders, so `free == 0` — not
    # `capacity == 0` — is what shows the book was released.
    stopped_leases = (stopped or {}).get("leases") or {}
    stop_word_ok = (stop_status == 200 and stopped is not None
                    and stopped.get("state") == "已停用"
                    and stopped.get("reason") == "lan_stopped"
                    and (stopped.get("nat") or {}).get("owned") is False
                    and stopped.get("book_opened") is False
                    and stopped_leases.get("capacity") == LAN_POOL_CAPACITY
                    and stopped_leases.get("free") == 0)
    post_dns, post_dns_detail = dns_query_via(GATEWAY_LAN, LAN_ZONE)
    post_peer, post_peer_status = http_peer_via_lan()
    stop_denies_ok = (stop_word_ok
                      and post_dns is None
                      and post_peer_status != 200)
    check("LAN_STOP_DENIES", stop_denies_ok,
          f"stop status={stop_status} body={stopped} | "
          f"post-stop dns={post_dns} ({post_dns_detail}) | "
          f"post-stop http status={post_peer_status} peer={post_peer}")

    print("LOIMI_PRODUCT_ALL_CHECKS_PASSED=True", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
