#!/usr/bin/env python3
"""Fixed scenario constants for the v0.1.0 gateway/client/upstream 3-VM product scene.

Single source of truth shared by build_initramfs.py (which bakes these into each
role initramfs) and orchestrator.py (which generates the domain XML and allocates
the per-run multicast group).  Everything here is a synthetic test fixture, not a
product default: the addresses live in the TEST-NET-3 documentation range, the
token is a dev-only fixture secret, and the mcast group is site-local.
"""
from __future__ import annotations

import ipaddress
import re

# --- Layer-3 plan (static addressing, no DHCP) -------------------------------
SUBNET = ipaddress.ip_network("10.13.0.0/24")          # TEST-NET-3
GATEWAY_IP = "10.13.0.1"                                # runs `loimi serve`
CLIENT_IP = "10.13.0.2"                                 # DNS/HTTP + management client
UPSTREAM_IP = "10.13.0.3"                               # synthetic DNS + HTTP fixture
DNS_ANSWER = "10.13.0.200"                              # loimi.test -> A record

# --- Service ports -----------------------------------------------------------
MGMT_PORT = 8443                                        # loimi management API
HTTP_PORT = 8080                                        # upstream HTTP fixture
DNS_PORT = 53                                           # upstream DNS fixture
UPSTREAM_ZONE = "loimi.test"                            # zone the DNS fixture answers

# --- Multicast virtual network (shared L2 hub across the three QEMU guests) --
# A libvirt <interface type='mcast'> maps to QEMU's -netdev socket,mcast=ADDR:PORT.
# All three VMs join the same (address, port); the port is allocated per run by
# the orchestrator so concurrent runs cannot cross-contaminate.
MCAST_ADDRESS = "239.255.42.42"                         # site-local scope (239.255.0.0/16)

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
"""

# Serial marker names. Each is printed by the role that produces that evidence:
# gateway/upstream print their own readiness; the client prints the cross-VM
# checks (L2, upstream HTTP, loimi management API) and exits last with
# LOIMI_VM_RESULT=0. The orchestrator waits for each role's own markers in that
# role's serial log, in order.
GATEWAY_MARKERS = [
    "LOIMI_PRODUCT_GATEWAY_IFACE_UP",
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
    "LOIMI_PRODUCT_ALL_CHECKS_PASSED",
]
MARKERS = GATEWAY_MARKERS + UPSTREAM_MARKERS + CLIENT_MARKERS

ROLES = ("gateway", "client", "upstream")


def validate() -> None:
    """Fail fast on internal inconsistency; called by build, orchestrator, tests."""
    for host in (GATEWAY_IP, CLIENT_IP, UPSTREAM_IP, DNS_ANSWER):
        if ipaddress.ip_address(host) not in SUBNET:
            raise AssertionError(f"{host} is outside {SUBNET}")
    if len({GATEWAY_IP, CLIENT_IP, UPSTREAM_IP, DNS_ANSWER}) != 4:
        raise AssertionError("scenario addresses must be distinct")
    if not ipaddress.ip_address(MCAST_ADDRESS).is_multicast:
        raise AssertionError(f"{MCAST_ADDRESS} is not multicast")
    if not re.fullmatch(r"[ -~]{32,}", TOKEN) or any(c.isspace() for c in TOKEN):
        raise AssertionError("fixture token must be >= 32 printable ASCII, no whitespace")
    if not 0 < MGMT_PORT < 65536 or not 0 < HTTP_PORT < 65536:
        raise AssertionError("ports out of range")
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


if __name__ == "__main__":
    validate()
    print("scenario constants valid")
