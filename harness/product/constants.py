#!/usr/bin/env python3
"""Fixed scenario constants for the v0.3.0 DHCP/DNS/forwarding 3-VM scene.

Single source of truth shared by build_initramfs.py (which bakes these into each
role initramfs) and orchestrator.py (which generates the domain XML and allocates
the per-run multicast groups).  Everything here is a synthetic test fixture, not a
product default: the addresses live in RFC1918 private ranges, the token is a
dev-only fixture secret, and the mcast groups are site-local.

Two L2 networks are modeled as two site-local multicast groups:
  - the management plane (10.13.0.0/24) carries eth0 on all three guests and the
    upstream DNS/HTTP fixtures;
  - the LAN plane (10.14.0.0/24) carries eth1 on gateway and client only.

v0.3.0 replaces the static client LAN address with a real DHCP lease:

  - the client's eth1 boots **addressless** and obtains 10.14.0.100/24, the
    default gateway and the DNS server from the gateway through DHCPv4
    DISCOVER/OFFER/REQUEST/ACK run by `loimi lan start`;
  - every LAN lookup the client makes is a real DNS query to the gateway's
    transparent forwarder on 10.14.0.1:53, which forwards to the upstream
    fixture on the management plane;
  - every LAN HTTP request the client makes is routed through 10.14.0.1 to the
    upstream fixture on 10.13.0.3:8080. **What the fixture observes there is the
    profile's proof** (see `PROFILES`): under the default `none` profile the
    source address is still the client's lease, so the packet was forwarded and
    nothing rewrote it, which is why the upstream needs a return route through
    the gateway; under the `netfilter` escape hatch the source is the gateway's
    management address, so masquerade rewrote it;
  - the lease survives a `loimi` process restart (the durable lease book is the
    proof), and stopping the LAN slice makes both paths fail.

The management plane stays static on purpose: it is the out-of-band control
path the harness uses to drive the gateway API, so a broken LAN slice must not
take the evidence channel down with it.
"""
from __future__ import annotations

import ipaddress
import os
import re

# --- Management-plane Layer-3 plan (static addressing, no DHCP) --------------
SUBNET = ipaddress.ip_network("10.13.0.0/24")          # RFC1918 private
GATEWAY_IP = "10.13.0.1"                                # runs `loimi serve`
CLIENT_IP = "10.13.0.2"                                 # DNS/HTTP + management client
UPSTREAM_IP = "10.13.0.3"                               # synthetic DNS + HTTP fixture
DNS_ANSWER = "10.13.0.200"                              # loimi.test -> A record

# --- LAN-plane Layer-3 plan ----------------------------------------------------
# gateway eth1 boots with no address. In v0.2.0 the client configured it through
# the management API; in v0.3.0 the gateway itself owns 10.14.0.1/24 when
# `loimi lan start` runs, because the same service that serves DHCP needs the
# address to bind DNS and to be the default router. The client's eth1 boots
# addressless and takes a lease from the pool.
LAN_SUBNET = ipaddress.ip_network("10.14.0.0/24")       # RFC1918 private
GATEWAY_LAN_IP = "10.14.0.1"                            # LAN slice gateway + DNS
CLIENT_LAN_IP = "10.14.0.100"                           # expected DHCP lease (pool_start)

# DHCP pool. The pool is deliberately small-but-not-single so the scene can
# assert the client got *an* address in range and that the lease book reports
# capacity and free counts a reader can reason about.
LAN_POOL_START = "10.14.0.100"
LAN_POOL_END = "10.14.0.109"
LAN_LEASE_SECONDS = 3600                                # one hour, inside [60, 604800]
LAN_OFFER_SECONDS = 120
LAN_LEASES_PATH = "/run/loimi/leases.toml"              # tmpfs in the guest
# The namespace's forwarding ownership record. One per network namespace, not per
# slice: `net.ipv4.ip_forward` is a single sysctl, so the record that says whose
# pre-state it must return to is namespace-global (see
# `crates/loimi-core/src/lan/forwarding.rs`). It lives next to the lease file on
# tmpfs, and the config below names it explicitly instead of relying on the default.
LAN_FORWARDING_STATE_PATH = "/run/loimi/forwarding.toml"

# The gateway's LAN-side DNS names are answered from the upstream fixture zone.
LAN_ZONE = "loimi.test"
# LAN HTTP fixture: reached from the client only through the gateway (NAT).
LAN_HTTP_PORT = 8080
# The gateway's LAN ingress. Named once, because the WAN ingress must never be
# this interface: strict reverse-path filtering on the LAN side would drop the
# traffic the slice exists to forward (a routed LAN client's reverse path leaves
# through the WAN side). The baked `[lan]` config uses the literal `eth1`; this
# constant is what the guests and the tests compare against.
LAN_INGRESS = "eth1"

# --- Source-address validation fixtures (audit P0-A) --------------------------
# The gateway's untrusted ingress. In this topology it is also the management
# uplink: both the harness and the upstream fixture reach the gateway there, so a
# datagram whose *source* claims to be a LAN host but which arrives on this
# interface is exactly the forgery the audit's P0-A is about. `eth1` is the LAN
# ingress and is never made strict — a routed LAN client's reverse path
# legitimately leaves through another interface, so strict there would drop
# traffic that must be forwarded.
WAN_INGRESS = "eth0"
# The policy both profiles state explicitly. `auto` would resolve to the same
# word on this configuration (an ingress is named, §5.5.2 of the LAN design), but
# the scene writes it out so the guest evidence names the policy that ran.
SOURCE_VALIDATION_POLICY = "rp_filter"
# The reason word the status must carry when the check is really in place. This
# is a **prefix** match because the word continues with the interfaces and the
# `conf.all` value it was computed against; the six-word reason vocabulary is
# closed (`source_validation_strict/_drift/_off/_override/_unconfigured/
# _unreadable`), and a reader must branch on it rather than on the policy word.
SOURCE_VALIDATION_STRICT_REASON = "source_validation_strict:"
# The sources the upstream fixture forges. Both are *inside* the LAN prefix, so
# the gateway's reverse-path check for each leaves through `eth1` while the
# datagram arrives on `eth0` — the definition of a spoofed LAN source.
#   * `SOURCE_VALIDATION_FORGED_SOURCE` is outside the DHCP pool (so it is
#     nobody's real lease) and is not the gateway;
#   * the client's own leased address is used as the second forgery, because a
#     spoof of a *live* host is the case where "the reply goes to the victim"
#     makes the attack worth doing.
SOURCE_VALIDATION_FORGED_SOURCE = "10.14.0.200"
SOURCE_VALIDATION_CONTROL_SOURCE = UPSTREAM_IP
# UDP port the client parks a socket on for the injection probe. The datagrams
# carry a per-send sentinel so an arrival can be attributed to its source.
SOURCE_VALIDATION_PORT = 9100
SOURCE_VALIDATION_FORGED_COUNT = 3
SOURCE_VALIDATION_CONTROL_COUNT = 2
# How long the client listens after asking the fixture to inject. The fixture
# sends immediately on receiving the request, so this only has to cover
# forwarding plus scheduling jitter; it is generous because a false "nothing
# arrived" on a slow guest would be a silent pass in the wrong direction.
SOURCE_VALIDATION_WINDOW_SECONDS = 2.0
# The upstream's route to the injection target. Distinct from
# `UPSTREAM_RETURN_ROUTE` on purpose and installed under **both** profiles:
#   * the injection target is one host address, not the LAN prefix, so this route
#     cannot make the *reply* path work under `netfilter` (whose reply is
#     rewritten to the gateway's own on-link address) and therefore cannot mask a
#     broken masquerade — the reason the escape hatch has no prefix route at all;
#   * a raw send needs a next hop to resolve L2 against. Without it the kernel
#     ARPs for the LAN address on the management plane and the frame is never
#     transmitted, which would make "nothing arrived" true for a reason that has
#     nothing to do with the gateway's filtering (measured: the send "succeeds"
#     and the packet is silently never sent).
UPSTREAM_FORGE_ROUTE = (f"{CLIENT_LAN_IP}/32", GATEWAY_IP)

# --- DHCPv4 wire fixtures -----------------------------------------------------
# Fixed client MAC for the synthetic DHCP client baked into the client
# initramfs. A *fixed* locally-administered address makes the DHCP exchange
# reproducible and lets the gateway's lease book evidence be matched against a
# known key. First octet 0x02 has the multicast bit clear, so `parse_frame`
# accepts it.
CLIENT_DHCP_MAC = "02:00:00:00:14:64"
DHCP_SERVER_PORT = 67
DHCP_CLIENT_PORT = 68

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

# --- NAT backend profiles ----------------------------------------------------
# One scene, two profiles, selected by `PRODUCT_NAT_BACKEND`:
#
#   * `none` (**default**) — the released configuration: a binary built without
#     any NAT implementation. The gateway forwards (`net.ipv4.ip_forward`) and
#     rewrites nothing (`[lan].masquerade = false`), so the upstream fixture must
#     still observe the client's own LAN address. That observation is the proof
#     that the path is *forwarding*, not NAT: the gateway is the router, and the
#     upstream needs a return route through it (`10.14.0.0/24 via 10.13.0.1`)
#     exactly because no address was rewritten.
#   * `netfilter` — the escape hatch and comparison profile: built with
#     `--features nat-netfilter`, names `nat_backend = "netfilter"` with
#     `masquerade = true`, and the same fixture observes the *gateway's*
#     management address instead.
#
# The profile decides the config, the build feature set, the gateway payload
# (netfilter modules and `nft` are baked only for the escape hatch), the
# upstream's return route and what the client asserts. Everything is derived
# from this one table so the two sides of the evidence cannot disagree.
#
# A mismatch fails closed in both directions:
#   * config names `netfilter` but the binary has no feature -> the gateway
#     refuses `start` with `nat_backend_not_compiled`, so the scene fails at the
#     `lan start` step instead of silently routing un-NATed traffic;
#   * the binary reports a backend other than the profile's name -> the client's
#     `LOIMI_PRODUCT_LAN_NAT_BACKEND` marker fails, and `environment_binding`
#     refuses the gateway manifest before the run starts.
PROFILES = ("none", "netfilter")
PROFILE_FROM_ENV = "PRODUCT_NAT_BACKEND"
DEFAULT_PROFILE = "none"


class NatProfile:
    """One NAT profile's facts, fixed at import time from the environment.

    A plain class (not a dataclass) so this module keeps zero non-stdlib imports
    and stays importable by the guest, the builder and the tests alike.
    """

    def __init__(self, backend, masquerade, features, compiled_backends,
                 netfilter_modules, requires_nft, expected_lan_peer):
        self.backend = backend
        self.masquerade = masquerade
        self.features = tuple(features)
        self.compiled_backends = tuple(compiled_backends)
        self.netfilter_modules = tuple(netfilter_modules)
        self.requires_nft = requires_nft
        self.expected_lan_peer = expected_lan_peer

    def __repr__(self):
        return (f"NatProfile(backend={self.backend!r}, masquerade={self.masquerade}, "
                f"features={self.features}, requires_nft={self.requires_nft})")


def profile_for(backend):
    """The fixed facts of one profile, or a named refusal for an unknown one."""
    if backend == "none":
        return NatProfile(
            backend="none",
            masquerade=False,
            features=(),
            compiled_backends=("none",),
            netfilter_modules=(),
            requires_nft=False,
            # No rewriting: the upstream sees the client's leased LAN address,
            # which only a forwarding gateway can have routed to it.
            expected_lan_peer=CLIENT_LAN_IP,
        )
    if backend == "netfilter":
        return NatProfile(
            backend="netfilter",
            masquerade=True,
            features=("nat-netfilter",),
            compiled_backends=("none", "netfilter"),
            netfilter_modules=NETFILTER_MODULES_ESCAPE_HATCH,
            requires_nft=True,
            # Masquerade rewrites the source to the gateway's egress address.
            expected_lan_peer=GATEWAY_IP,
        )
    raise AssertionError(
        f"{PROFILE_FROM_ENV}={backend!r} is not a scene profile; expected one of "
        f"{PROFILES}")


# Kernel modules the LAN slice needs beyond the e1000 NIC driver. The gateway's
# nftables ownership code shells out to `nft`, which loads netfilter modules on
# demand *only if they are reachable*; in a direct-boot guest there is no
# /lib/modules tree and no udev, so the gateway role must insmod them itself,
# in dependency order. `nft` loads `nf_tables` (built as a module here) for any
# command, so the whole chain is required before the first API call, not just
# before the first rule. Order comes from `modprobe --show-depends nft_masq`.
#
# The set is a **profile fact** (`NETFILTER_MODULES` above is the profile's
# value): a `none` build contains no NAT implementation, so its image bakes no
# netfilter module at all and must still start the slice. Keeping the escape
# hatch's closure here as the named expectation lets the builder assert the
# per-profile set instead of discovering it at `lan start`.
NETFILTER_MODULES_ESCAPE_HATCH = (
    "nf_defrag_ipv4.ko.zst",
    "nf_defrag_ipv6.ko.zst",
    "nf_conntrack.ko.zst",
    "nf_tables.ko.zst",
    "nf_nat.ko.zst",
    "nft_chain_nat.ko.zst",
    "nft_masq.ko.zst",
)

PROFILE = profile_for(os.environ.get(PROFILE_FROM_ENV) or DEFAULT_PROFILE)

NAT_BACKEND = PROFILE.backend
MASQUERADE = PROFILE.masquerade
COMPILED_BACKENDS = PROFILE.compiled_backends
NAT_FEATURES = PROFILE.features
NETFILTER_MODULES = PROFILE.netfilter_modules
REQUIRES_NFT = PROFILE.requires_nft
# The peer the upstream fixture must observe for the LAN-routed request: the
# client's leased address under `none` (forwarding), the gateway's management
# address under `netfilter` (masquerade).
EXPECTED_LAN_PEER = PROFILE.expected_lan_peer

# The upstream's return route, `(prefix, nexthop)` or `None`.
#
# Forwarding has a consequence NAT hides: the upstream fixture receives packets
# whose *source* is still `10.14.0.100`, and it is single-homed on the management
# plane (`10.13.0.3/24`). Without a route back to the LAN prefix it can only
# answer to `10.13.0.0/24`, so the reply is dropped by the gateway and the scene
# would look like a broken forwarder. The nexthop is the gateway's *management*
# address, because that is the L2 the upstream shares with it. The escape hatch
# needs no such route — masquerade makes the reply address the gateway's own
# management address.
UPSTREAM_RETURN_ROUTE = (None if MASQUERADE else (str(LAN_SUBNET), GATEWAY_IP))

# Where the gateway binary for *this* profile lives.
#
# Both profiles build the same cargo package with different features, so cargo
# writes both to `target/release/loimi`: building the other profile silently
# replaces this one's binary. That is not a hypothetical — the default-profile
# evidence of `v030-release11` was invalidated by exactly that when the escape
# hatch was rebuilt, and the evidence gate correctly refused it
# (`manifest gateway binary mismatch`). A per-profile copy makes each run's
# binary an artifact of record instead of a mutable build output: `make
# product-build` copies the fresh build here, and the builder, the orchestrator
# and the gate all bind *this* path.
GATEWAY_BINARY = f"target/product-vm/{PROFILE.backend}/loimi"

# loimi guest configuration (baked into the gateway initramfs).
#
# `[lan]` is enabled from the start: the LAN slice is configured but *not*
# running, so `GET /api/v1/lan/status` reports 已停用 / lan_disabled until the
# scene calls `POST /api/v1/lan/start`. That distinction is part of the
# evidence: "configured but stopped" must not be reported as "healthy".
#
# `lease_path` is on tmpfs because the guests have no durable disk; the scene's
# restart evidence is therefore a *loimi process* restart, which is exactly the
# recovery path the slice owns (the lease file is re-read by the new process).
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

[lan]
enabled = true
interface = "eth1"
address = "{GATEWAY_LAN_IP}/{LAN_SUBNET.prefixlen}"
pool_start = "{LAN_POOL_START}"
pool_end = "{LAN_POOL_END}"
lease_path = "{LAN_LEASES_PATH}"
# The forwarding ownership record is one per network namespace, not per slice:
# `net.ipv4.ip_forward` is a single sysctl, so two slices are two writers of one
# resource. Naming it explicitly keeps the guest's evidence paths readable and
# pins the path this image is baked with, rather than relying on the default.
forwarding_state_path = "{LAN_FORWARDING_STATE_PATH}"
lease_seconds = {LAN_LEASE_SECONDS}
offer_seconds = {LAN_OFFER_SECONDS}
dns_upstreams = ["{UPSTREAM_IP}:{DNS_PORT}"]
masquerade = {"true" if MASQUERADE else "false"}
nat_backend = "{NAT_BACKEND}"
# Source validation, stated explicitly in both profiles. `auto` would resolve to
# `rp_filter` here anyway (an ingress is named), but the scene pins the words so
# the guest's evidence names the policy that ran instead of the one it inherited.
# eth0 is the management/uplink plane; eth1 is the LAN ingress, which this build
# never makes strict (a routed LAN client's reverse path leaves elsewhere).
source_validation = "{SOURCE_VALIDATION_POLICY}"
wan_interface = ["{WAN_INGRESS}"]
"""

# Marker contract. Each marker is printed by the role that produces that
# evidence: gateway/upstream print their own readiness; the client prints the
# cross-VM checks (L2, upstream HTTP, loimi management API, the v0.2
# write-configuration round trips, and the v0.3 DHCP/DNS/NAT paths) and exits
# last with LOIMI_VM_RESULT=0. The orchestrator waits for each role's own
# markers in that role's serial log, in order, and the evidence gate reparses
# the raw logs and requires the key set to equal MARKERS exactly.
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
    # NOTE: the v0.2.0 write-configuration markers (LAN_API_CONFIG,
    # LAN_API_OPERATION, LAN_API_CAS, LAN_READBACK, LAN_API_RESTART,
    # LAN_API_RECOVERY) were removed in v0.3.0 together with the code that
    # printed them: this scene no longer exercises the network-write path, so
    # keeping them in the contract would make the marker set unachievable (the
    # orchestrator would wait for markers nobody emits and the run could never
    # pass). The write path keeps its own coverage in `tests/product` and its
    # own recorded KVM runs; see docs/research/v0.2.0-multi-vm.md.
    #
    # --- v0.3.0 DHCP / DNS / forwarding evidence -------------------------
    # The LAN slice reaches 运行中 and its plan projection matches the
    # configuration the client is about to consume.
    "LOIMI_PRODUCT_LAN_SERVICE_RUNNING",
    # The NAT observation names the backend this build was supposed to run and
    # lists the compiled set. Naming the backend is what keeps the two profiles
    # from impersonating each other: a `netfilter` escape-hatch run and a
    # `none` forwarding run assert *different* expected names, so one profile's
    # serial can never be presented as the other's evidence.
    #
    # **Order is the contract, not just membership.** `client_checks.py` emits
    # this immediately after `LAN_SERVICE_RUNNING` (it reads the `nat` block of
    # the `start` response it has just asserted on) and before the DHCP checks.
    # The v030-release10 run failed on exactly that mismatch — the declaration
    # listed it after `LAN_NAT_HTTP` — because the contract was pinned as a set
    # in `test_every_declared_marker_has_a_producer` and never as a sequence.
    "LOIMI_PRODUCT_LAN_NAT_BACKEND",
    # The client's eth1 was addressless, then received an address in the pool
    # with the gateway as router and as DNS server, through real DHCPv4.
    "LOIMI_PRODUCT_LAN_DHCP_LEASE",
    # The acquired address is exactly the one the gateway's lease book reports,
    # and the book is durable on disk.
    "LOIMI_PRODUCT_LAN_DHCP_BOOK",
    # A DNS query sent to the leased DNS server resolves the upstream zone.
    "LOIMI_PRODUCT_LAN_DNS_RESOLVE",
    # HTTP to the upstream fixture succeeds **only through the gateway**, and the
    # source address the fixture observed is the one the profile predicts.
    #
    # * `LAN_NAT_HTTP` (declared here; the escape hatch's name) — masquerade
    #   rewrote the source, so the fixture observes the gateway's management
    #   address. The proof is the *difference* between the LAN peer and the
    #   management-plane peer.
    # * `LAN_FORWARD_HTTP` (the default profile's name, substituted by
    #   `markers_for`) — nothing rewrote the source, so the fixture observes the
    #   client's own leased LAN address, a prefix it does not share and can only
    #   answer through the gateway's return route. The proof is that the exchange
    #   completed at all with an unchanged source.
    #
    # The two names are alternatives at the *same* position in the sequence, and
    # a run declares exactly one. Keeping the names distinct (rather than one
    # marker whose meaning depends on the profile) is what stops a forwarding
    # serial from being presented as masquerade evidence: the marker name itself
    # states which claim was proved. `markers_for` removes the inactive one.
    "LOIMI_PRODUCT_LAN_NAT_HTTP",
    "LOIMI_PRODUCT_LAN_FORWARD_HTTP",
    # Source-address validation (the audit's P0-A) is **really in place**, proved
    # from outside the gateway in three parts:
    #
    #   1. the status observation says so — `source_validation_strict=true`,
    #      `source_validation_resolved="rp_filter"` and a reason starting with
    #      `source_validation_strict:` — rather than the refusal words
    #      (`_override`, `_unconfigured`, `_off`, `_drift`, `_unreadable`) that
    #      mean the kernel value is not what the configuration asked for;
    #   2. the upstream fixture tries to deliver datagrams whose **source** is a
    #      LAN address of this topology while they arrive on the gateway's WAN
    #      ingress, and the client receives **none** of them;
    #   3. at the same time the legitimate LAN client still reaches the fixture
    #      (its HTTP exchange above already went through the gateway) and a
    #      control datagram carrying a *real* WAN source **is** delivered — so
    #      "nothing arrived" cannot be satisfied by a client that listens wrong,
    #      a fixture that sends nothing, or a gateway that dropped everything.
    #
    # The marker is deliberately *not* a boolean about one observation: applying
    # `rp_filter` and reporting success would be the "protection I do not have"
    # shape the repo forbids, so this one requires all three parts at once.
    "LOIMI_PRODUCT_LAN_SOURCE_VALIDATION",
    # The lease is still the same after a loimi process restart (durable book).
    "LOIMI_PRODUCT_LAN_LEASE_RESTART",
    # After `loimi lan stop` the same DNS and HTTP paths fail and the gateway
    # reports 已停用, i.e. stopping the slice really removes the service.
    "LOIMI_PRODUCT_LAN_STOP_DENIES",
    "LOIMI_PRODUCT_ALL_CHECKS_PASSED",
]
MARKERS = GATEWAY_MARKERS + UPSTREAM_MARKERS + CLIENT_MARKERS

ROLE_MARKERS = {
    "gateway": GATEWAY_MARKERS,
    "upstream": UPSTREAM_MARKERS,
    "client": CLIENT_MARKERS,
}


def markers_for(role):
    """The serial markers this profile's `role` emits, in emission order.

    Only the client differs by profile. `CLIENT_MARKERS` declares *both* HTTP
    alternatives at the same position because the declaration is the union the
    gate and the manifests reason about; a run's contract contains exactly one:

    * escape hatch — `LAN_NAT_HTTP`, proving masquerade by two *differing*
      observed peers, which only an address-rewriting backend can produce;
    * default — `LAN_FORWARD_HTTP`, proving the source address was left alone
      (the fixture observes the client's own lease, a prefix it can only answer
      through the gateway's return route).

    Dropping the inactive name here (rather than leaving both) is what makes
    `parse_serial_markers` satisfiable: it requires the emitted sequence to equal
    this list exactly, so a contract carrying an alternative nobody prints could
    never pass.
    """
    markers = list(ROLE_MARKERS[role])
    if role == "client":
        inactive = ("LOIMI_PRODUCT_LAN_FORWARD_HTTP" if MASQUERADE
                    else "LOIMI_PRODUCT_LAN_NAT_HTTP")
        markers = [marker for marker in markers if marker != inactive]
    return markers


def active_markers():
    """Every marker this run must see, in `MARKERS` order."""
    active = set(markers_for("gateway")) | set(markers_for("upstream")) | set(
        markers_for("client"))
    return [marker for marker in MARKERS if marker in active]

ROLES = ("gateway", "client", "upstream")

# LAN-plane roles: the gateway and client each carry a second NIC on the LAN
# plane; the upstream stays single-homed on the management plane.
LAN_ROLES = ("gateway", "client")



def validate() -> None:
    """Fail fast on internal inconsistency; called by build, orchestrator, tests."""
    for host in (GATEWAY_IP, CLIENT_IP, UPSTREAM_IP, DNS_ANSWER):
        if ipaddress.ip_address(host) not in SUBNET:
            raise AssertionError(f"{host} is outside {SUBNET}")
    for host in (GATEWAY_LAN_IP, CLIENT_LAN_IP, LAN_POOL_START, LAN_POOL_END):
        if ipaddress.ip_address(host) not in LAN_SUBNET:
            raise AssertionError(f"{host} is outside {LAN_SUBNET}")
    if len({GATEWAY_IP, CLIENT_IP, UPSTREAM_IP, DNS_ANSWER}) != 4:
        raise AssertionError("scenario addresses must be distinct")
    if GATEWAY_LAN_IP == CLIENT_LAN_IP:
        raise AssertionError("LAN addresses must be distinct")
    if SUBNET.overlaps(LAN_SUBNET):
        raise AssertionError("management and LAN planes must not overlap")
    # The DHCP plan must be internally consistent with the core's own rules:
    # the pool must be inside the subnet, must not contain the gateway or the
    # network/broadcast addresses, must be ordered, and must hold >= 2 leases.
    network, broadcast = LAN_SUBNET.network_address, LAN_SUBNET.broadcast_address
    for label, host in (("LAN_POOL_START", LAN_POOL_START), ("LAN_POOL_END", LAN_POOL_END)):
        address = ipaddress.ip_address(host)
        if address in (network, broadcast):
            raise AssertionError(f"{label} {host} is the network or broadcast address")
        if address == ipaddress.ip_address(GATEWAY_LAN_IP):
            raise AssertionError(f"{label} {host} is the gateway address")
    pool_start, pool_end = (ipaddress.ip_address(LAN_POOL_START),
                            ipaddress.ip_address(LAN_POOL_END))
    if pool_start > pool_end:
        raise AssertionError("LAN pool_start must not be greater than pool_end")
    if int(pool_end) - int(pool_start) + 1 < 2:
        raise AssertionError("LAN pool must hold at least two addresses")
    if not (pool_start <= ipaddress.ip_address(CLIENT_LAN_IP) <= pool_end):
        raise AssertionError("the expected client lease must be inside the LAN pool")
    if not 60 <= LAN_LEASE_SECONDS <= 7 * 24 * 3600:
        raise AssertionError("LAN lease_seconds must be inside [60, 604800]")
    if not 30 <= LAN_OFFER_SECONDS <= min(3600, LAN_LEASE_SECONDS):
        raise AssertionError("LAN offer_seconds must be inside [30, min(3600, lease)]")
    if not LAN_LEASES_PATH.startswith("/"):
        raise AssertionError("LAN lease_path must be absolute")
    if LAN_ZONE != UPSTREAM_ZONE:
        raise AssertionError("the LAN zone must be the zone the upstream fixture answers")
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
    if DHCP_SERVER_PORT != 67 or DHCP_CLIENT_PORT != 68:
        raise AssertionError("DHCP ports are fixed by the protocol")
    # The synthetic client MAC must be a valid Ethernet unicast address: the
    # gateway rejects all-zero and multicast (low bit of the first octet) MACs,
    # so a fixture with either would make every DHCP frame `malformed`.
    mac_octets = [int(part, 16) for part in CLIENT_DHCP_MAC.split(":")]
    if len(mac_octets) != 6:
        raise AssertionError("client DHCP MAC must have six octets")
    if any(not 0 <= octet <= 0xFF for octet in mac_octets):
        raise AssertionError("client DHCP MAC octets out of range")
    if mac_octets == [0] * 6 or mac_octets[0] & 1:
        raise AssertionError("client DHCP MAC must be non-zero and unicast")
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
    # The source-validation fixtures have to describe a *spoof* or the probe
    # proves nothing. Three conditions, each of which would silently turn the
    # marker into "the fixture sent something nobody could distinguish":
    #   * the WAN ingress is not the LAN ingress (strict is written on the WAN
    #     side, and strict on the LAN side would drop legitimate traffic);
    #   * every forged source is inside the LAN prefix (a WAN-prefix source would
    #     be a *legitimate* source for that ingress and get through by design);
    #   * the forged source is nobody's real address (the gateway or a pool
    #     address) and is not the upstream's own (that is the control).
    if WAN_INGRESS == LAN_INGRESS:
        raise AssertionError(
            "the WAN ingress must not be the LAN ingress: strict reverse-path "
            "filtering on the LAN side would drop the traffic this slice forwards")
    if WAN_INGRESS == "lo":
        raise AssertionError("loopback carries no forwarded traffic")
    forged_sources = (SOURCE_VALIDATION_FORGED_SOURCE, CLIENT_LAN_IP)
    for source in forged_sources:
        if ipaddress.ip_address(source) not in LAN_SUBNET:
            raise AssertionError(
                f"forged source {source} is outside {LAN_SUBNET}: a WAN-prefix source "
                "arriving on the WAN ingress is legitimate and would be forwarded")
        if source == GATEWAY_LAN_IP:
            raise AssertionError(f"forged source {source} is the gateway itself")
    if SOURCE_VALIDATION_CONTROL_SOURCE not in (
            UPSTREAM_IP, GATEWAY_IP, CLIENT_IP):
        raise AssertionError(
            "the control source must be a real management-plane address of this scene, "
            "so that 'the control arrived' says the path works rather than that "
            "anything with any source arrives")
    if ipaddress.ip_address(SOURCE_VALIDATION_CONTROL_SOURCE) in LAN_SUBNET:
        raise AssertionError(
            "the control source must be outside the LAN prefix, or it is a forgery too")
    if not (SOURCE_VALIDATION_FORGED_COUNT >= 2 and SOURCE_VALIDATION_CONTROL_COUNT >= 1):
        raise AssertionError(
            "the probe needs at least two forgeries (one per spoofed source) and at "
            "least one control")
    if not 0.5 <= SOURCE_VALIDATION_WINDOW_SECONDS <= 10.0:
        raise AssertionError(
            "the injection window must be long enough to survive guest scheduling "
            "jitter and short enough that a run cannot hang")
    forge_prefix, forge_nexthop = UPSTREAM_FORGE_ROUTE
    if ipaddress.ip_network(forge_prefix) != ipaddress.ip_network(
            f"{CLIENT_LAN_IP}/32"):
        raise AssertionError(
            f"the injection route {forge_prefix} must be the injection target's own "
            "host address, not the LAN prefix: a prefix route would also fix the "
            "reply path under the escape hatch and mask a broken masquerade")
    if forge_nexthop != GATEWAY_IP:
        raise AssertionError(
            f"the injection next hop {forge_nexthop} must be the gateway's "
            "management address (the L2 the upstream shares with it)")
    if SOURCE_VALIDATION_POLICY not in ("rp_filter", "auto"):
        raise AssertionError(
            f"source_validation policy {SOURCE_VALIDATION_POLICY!r} is not one this "
            "scene pins explicitly")
    if not SOURCE_VALIDATION_STRICT_REASON.startswith("source_validation_"):
        raise AssertionError(
            "the strict reason prefix must belong to the closed reason vocabulary")
    # Profile facts must stay mutually consistent, or the two profiles could
    # describe each other's evidence. A rewriting backend without masquerade is
    # the pair core's own config validation refuses; a forwarding profile that
    # still baked the escape hatch's modules would be an image claiming a
    # capability it does not have.
    if MASQUERADE != (NAT_BACKEND == "netfilter"):
        raise AssertionError(
            f"profile {NAT_BACKEND!r} masquerade={MASQUERADE} is inconsistent")
    if NAT_BACKEND not in COMPILED_BACKENDS or COMPILED_BACKENDS[0] != "none":
        raise AssertionError(
            f"profile {NAT_BACKEND!r} compiled_backends={COMPILED_BACKENDS} must "
            "contain its own backend and start with 'none'")
    if list(NETFILTER_MODULES) != (list(NETFILTER_MODULES_ESCAPE_HATCH)
                                   if NAT_BACKEND == "netfilter" else []):
        raise AssertionError(
            f"profile {NAT_BACKEND!r} netfilter module set {NETFILTER_MODULES} does "
            "not match its backend")
    if REQUIRES_NFT != bool(NETFILTER_MODULES):
        raise AssertionError("requires_nft must agree with the baked module set")
    if NAT_FEATURES != (("nat-netfilter",) if NAT_BACKEND == "netfilter" else ()):
        raise AssertionError(f"profile {NAT_BACKEND!r} feature set {NAT_FEATURES} is inconsistent")
    lan_peers = {GATEWAY_LAN_IP, CLIENT_LAN_IP, GATEWAY_IP, CLIENT_IP}
    if EXPECTED_LAN_PEER not in lan_peers:
        raise AssertionError(
            f"expected LAN peer {EXPECTED_LAN_PEER} is not one of the scenario hosts")
    expected_peer = (GATEWAY_IP if MASQUERADE else CLIENT_LAN_IP)
    if EXPECTED_LAN_PEER != expected_peer:
        raise AssertionError(
            f"profile {NAT_BACKEND!r} LAN peer {EXPECTED_LAN_PEER} != {expected_peer}")
    # The upstream's return route is what makes forwarding (no NAT) work: it
    # must point at the gateway, be the LAN prefix, and exist only when nothing
    # rewrites the source address.
    if UPSTREAM_RETURN_ROUTE is not None:
        if MASQUERADE:
            raise AssertionError(
                "the escape-hatch profile must not install an upstream return route: "
                "masquerade rewrites the source, so a static route would mask a NAT break")
        if UPSTREAM_RETURN_ROUTE != (str(LAN_SUBNET), GATEWAY_IP):
            raise AssertionError(
                f"upstream return route {UPSTREAM_RETURN_ROUTE} must be "
                f"({LAN_SUBNET}, {GATEWAY_IP})")
    elif not MASQUERADE:
        raise AssertionError(
            "the forwarding profile needs an upstream return route, or the reply to "
            "the un-rewritten LAN source address has nowhere to go")
    for role in ("gateway", "client"):
        if not set(markers_for(role)) <= set(MARKERS):
            raise AssertionError(f"profile markers for {role} are not in MARKERS")


if __name__ == "__main__":
    validate()
    print("scenario constants valid")
