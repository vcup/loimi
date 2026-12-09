#!/usr/bin/env python3
"""Fixed scenario constants for the v0.2.0 dual-NIC gateway/client/upstream 3-VM scene.

Single source of truth shared by build_initramfs.py (which bakes these into each
role initramfs) and orchestrator.py (which generates the domain XML and allocates
the per-run multicast groups).  Everything here is a synthetic test fixture, not a
product default: the addresses live in RFC1918 private ranges, the token is a
dev-only fixture secret, and the mcast groups are site-local.

Two L2 networks are modeled as two site-local multicast groups:
  - the management plane (10.13.0.0/24) carries eth0 on all three guests and the
    upstream DNS/HTTP fixtures;
  - the LAN plane (10.14.0.0/24) carries eth1 on gateway and client only.  The
    gateway's LAN address is configured at runtime through the loimi management
    API (it boots with eth1 administratively up but no address); the client's
    LAN address is static and baked at build time.
"""
from __future__ import annotations

import ipaddress
import re

# --- Management-plane Layer-3 plan (static addressing, no DHCP) --------------
SUBNET = ipaddress.ip_network("10.13.0.0/24")          # RFC1918 private
GATEWAY_IP = "10.13.0.1"                                # runs `loimi serve`
CLIENT_IP = "10.13.0.2"                                 # DNS/HTTP + management client
UPSTREAM_IP = "10.13.0.3"                               # synthetic DNS + HTTP fixture
DNS_ANSWER = "10.13.0.200"                              # loimi.test -> A record

# --- LAN-plane Layer-3 plan ----------------------------------------------------
# gateway eth1 boots with no address and is configured 10.14.0.1/24 up through
# the management API; client eth1 is static 10.14.0.2/24.
LAN_SUBNET = ipaddress.ip_network("10.14.0.0/24")       # RFC1918 private
GATEWAY_LAN_IP = "10.14.0.1"                            # applied at runtime via API
CLIENT_LAN_IP = "10.14.0.2"                             # static on client eth1

# --- Service ports -----------------------------------------------------------
MGMT_PORT = 8443                                        # loimi management API
HTTP_PORT = 8080                                        # upstream HTTP fixture
DNS_PORT = 53                                           # upstream DNS fixture
UPSTREAM_ZONE = "loimi.test"                            # zone the DNS fixture answers
CONTROL_PORT = 8999                                     # harness-only gateway control (restart trigger)

# --- Multicast virtual networks (two L2 planes) -----------------------------
# A libvirt <interface type='mcast'> maps to QEMU's -netdev socket,mcast=ADDR:PORT.
# Guests sharing a (address, port) share one L2.  The management plane carries
# eth0 on all three guests; the LAN plane carries eth1 on gateway and client
# only.  Both ports are allocated per run by the orchestrator so concurrent runs
# cannot cross-contaminate.
MCAST_ADDRESS = "239.255.42.42"                         # mgmt plane (site-local 239.255.0.0/16)
MCAST_LAN_ADDRESS = "239.255.42.43"                     # LAN plane (site-local 239.255.0.0/16)

# --- loimi management fixture -------------------------------------------------
# Dev-only, clearly-labelled fixture secret.  The real product derives this from
# user configuration; this scene hardcodes it so gateway and client can agree
# without an external secret channel.  Length >= 32, ASCII, no whitespace.
TOKEN = "loimi-product-vm-token-0123456789abcdef0123456789"

# loimi guest configuration (baked into the gateway initramfs).
GATEWAY_CONFIG_TOML = f"""\
version = 1

[management]
listen = "0.0.0.0:{MGMT_PORT}"
token = "{TOKEN}"
allow_remote = true

[dns]
upstreams = ["{UPSTREAM_IP}:{DNS_PORT}"]
timeout_ms = 2000

[network]
state_path = "/run/loimi/state.toml"
"""

# Marker contract. Each marker is printed by the role that produces that
# evidence: gateway/upstream print their own readiness; the client prints the
# cross-VM checks (L2, upstream HTTP, loimi management API, and — for v0.2 — the
# dual-NIC write-configuration scene) and exits last with LOIMI_VM_RESULT=0.
# The orchestrator waits for each role's own markers in that role's serial log,
# in order.
GATEWAY_MARKERS = [
    "LOIMI_PRODUCT_GATEWAY_IFACE_UP",
    "LOIMI_PRODUCT_GATEWAY_LAN_IFACE_UP",
    "LOIMI_PRODUCT_GATEWAY_HEALTHZ",
]
UPSTREAM_MARKERS = [
    "LOIMI_PRODUCT_UPSTREAM_IFACE_UP",
]
CLIENT_MARKERS = [
    "LOIMI_PRODUCT_CLIENT_IFACE_UP",
    "LOIMI_PRODUCT_L2_GATEWAY",
    "LOIMI_PRODUCT_L2_UPSTREAM",
    "LOIMI_PRODUCT_HTTP_UPSTREAM",
    "LOIMI_PRODUCT_API_HEALTHZ",
    "LOIMI_PRODUCT_API_STATUS_NOAUTH",
    "LOIMI_PRODUCT_API_STATUS",
    "LOIMI_PRODUCT_API_INTERFACES",
    "LOIMI_PRODUCT_API_RESOLVE",
    "LOIMI_PRODUCT_LAN_API_CONFIG",
    "LOIMI_PRODUCT_LAN_API_OPERATION",
    "LOIMI_PRODUCT_LAN_API_CAS",
    "LOIMI_PRODUCT_LAN_READBACK",
    "LOIMI_PRODUCT_LAN_API_RESTART",
    "LOIMI_PRODUCT_LAN_API_RECOVERY",
    "LOIMI_PRODUCT_ALL_CHECKS_PASSED",
]
MARKERS = GATEWAY_MARKERS + UPSTREAM_MARKERS + CLIENT_MARKERS

ROLES = ("gateway", "client", "upstream")

# LAN-plane roles: the gateway and client each carry a second NIC on the LAN
# plane; the upstream stays single-homed on the management plane.
LAN_ROLES = ("gateway", "client")


def validate() -> None:
    """Fail fast on internal inconsistency; called by build, orchestrator, tests."""
    for host in (GATEWAY_IP, CLIENT_IP, UPSTREAM_IP, DNS_ANSWER):
        if ipaddress.ip_address(host) not in SUBNET:
            raise AssertionError(f"{host} is outside {SUBNET}")
    for host in (GATEWAY_LAN_IP, CLIENT_LAN_IP):
        if ipaddress.ip_address(host) not in LAN_SUBNET:
            raise AssertionError(f"{host} is outside {LAN_SUBNET}")
    if len({GATEWAY_IP, CLIENT_IP, UPSTREAM_IP, DNS_ANSWER}) != 4:
        raise AssertionError("scenario addresses must be distinct")
    if GATEWAY_LAN_IP == CLIENT_LAN_IP:
        raise AssertionError("LAN addresses must be distinct")
    if SUBNET.overlaps(LAN_SUBNET):
        raise AssertionError("management and LAN planes must not overlap")
    for address in (MCAST_ADDRESS, MCAST_LAN_ADDRESS):
        if not ipaddress.ip_address(address).is_multicast:
            raise AssertionError(f"{address} is not multicast")
    if MCAST_ADDRESS == MCAST_LAN_ADDRESS:
        raise AssertionError("management and LAN mcast addresses must differ")
    if not re.fullmatch(r"[ -~]{32,}", TOKEN) or any(c.isspace() for c in TOKEN):
        raise AssertionError("fixture token must be >= 32 printable ASCII, no whitespace")
    if not 0 < MGMT_PORT < 65536 or not 0 < HTTP_PORT < 65536:
        raise AssertionError("ports out of range")
    if not 0 < CONTROL_PORT < 65536 or CONTROL_PORT in (MGMT_PORT, HTTP_PORT):
        raise AssertionError("control port must be valid and distinct")
    if DNS_PORT != 53:
        raise AssertionError("upstream DNS fixture must listen on 53")
    if len(MARKERS) != len(set(MARKERS)):
        raise AssertionError("serial markers must be unique")
    role_markers = [set(GATEWAY_MARKERS), set(UPSTREAM_MARKERS), set(CLIENT_MARKERS)]
    if any(role_markers[i] & role_markers[j]
           for i in range(len(role_markers)) for j in range(i + 1, len(role_markers))):
        raise AssertionError("role marker sets must be disjoint")
    if set(MARKERS) != set().union(*role_markers):
        raise AssertionError("MARKERS must equal the union of role markers")
    if not set(LAN_ROLES) <= set(ROLES):
        raise AssertionError("LAN roles must be a subset of ROLES")


if __name__ == "__main__":
    validate()
    print("scenario constants valid")
