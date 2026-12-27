#!/usr/bin/env python3
"""Contract-shaped fixture gateway for the v0.8.0 WebUI browser gate.

One in-process HTTP server answers the SPA bundle, the management API the 39
views call, the auth/session/CSRF rules of the real gateway, and a bounded SSE
stream. Shapes follow the backend handlers (crates/loimi/src/*.rs) rather than
the older v0.7.0 fixture: every envelope carries schema_version=1, captured_at
and source_revision, and failures use the unified error envelope.

Failure modes are selected per request with a cookie, so one browser session
can load a view in error mode and then recover without a second server:

    /overview?fixture=error     -> sets loimi_fixture=error, serves the SPA
    /overview?fixture=clear     -> clears the cookie
    modes: error | empty | conflict | sampler_off | ok

In error mode every protected API except the auth bootstrap endpoints answers
500 with kind fixture_failure, so implemented views must render their named
error state. In empty mode datasets are empty (not errors). In conflict mode
the write endpoints answer 409 revision_conflict with both revisions. In
sampler_off mode the series/stream endpoints report sampler_not_started.

The module is importable without a server or a browser; browser_test.py starts
it through start_server().
"""
from __future__ import annotations

import json
import re
import threading
import time
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parents[2]
DIST = ROOT / "webui/dist"

TOKEN = "contract-fixture-token"
ADMIN_USERNAME = "admin"
ADMIN_PASSWORD = "fixture-admin-secret-2026"
BOOTSTRAP_TOKEN = "fixture-bootstrap-token-0000000000"
SESSION_COOKIE = "loimi_session"
CSRF_COOKIE = "loimi_csrf"
MODE_COOKIE = "loimi_fixture"
NETNS_INODE = "4026531833"
SOURCE_REVISION = "loimi-0.6.3"
VERSION = "0.6.3"
CAPTURED = "2026-12-18T18:00:00Z"
SAMPLE_MS = 5000
RETENTION_SECS = 43200
MAX_SERIES_WINDOW = 43200
OWNCT_UNOBSERVED = (
    "ownct does not provide a userspace session table: aya 0.16 Ebpf::map() exposes no map fd/info, "
    "loaded_maps() requires CAP_BPF, and a host-wide map scan cannot attribute entries to a netns/WAN pair; "
    "nf_conntrack is out of scope"
)
GAP_VOCAB = ("设计未实现", "尚未核查", "不支持", "暂不可用")
IFACE_MAC = {"lo": None, "eth0": "02:00:00:00:00:02", "eth1": "02:00:00:00:00:03"}
METRICS = [
    ("proxy.traffic_up_bytes", "上传字节", "B"),
    ("proxy.traffic_down_bytes", "下载字节", "B"),
    ("proxy.traffic_udp_up_packets", "UDP 上传包", "包"),
    ("proxy.traffic_udp_down_packets", "UDP 下载包", "包"),
    ("proxy.tcp_sessions", "TCP 会话", "条"),
    ("proxy.udp_sessions", "UDP 会话", "条"),
    ("proxy.probe_success", "探测成功", "次"),
    ("proxy.probe_failure", "探测失败", "次"),
    ("proxy.no_alive", "无可用节点", "次"),
    ("proxy.generation", "运行代", "代"),
    ("proxy.running", "代理运行", ""),
    ("proxy.paused", "代理暂停", ""),
    ("lan.dhcp.discover", "DHCP DISCOVER", "次"),
    ("lan.dhcp.request", "DHCP REQUEST", "次"),
    ("lan.dhcp.offers", "DHCP OFFER", "次"),
    ("lan.dhcp.acks", "DHCP ACK", "次"),
    ("lan.dns.forwarded", "DNS 转发", "次"),
    ("lan.dns.servfail", "DNS SERVFAIL", "次"),
    ("lan.dns.cache_hits", "DNS 缓存命中", "次"),
    ("lan.dns.cache_misses", "DNS 缓存未命中", "次"),
    ("iface.rx_bytes", "接口接收", "B"),
    ("iface.tx_bytes", "接口发送", "B"),
    ("proxy.traffic_up_rate_bytes_per_sec", "上传速率", "B/s"),
    ("proxy.traffic_down_rate_bytes_per_sec", "下载速率", "B/s"),
]
UNOBSERVED_METRICS = [
    ("nat.sessions", "NAT 会话", "条", "ownct_session_table_unobserved"),
    ("nat.bindings", "NAT 绑定", "条", "ownct_session_table_unobserved"),
    ("lan.dns.cache_hit_attribution", "DNS 缓存命中归属", "次", "cache_attribution_unobserved"),
    ("lan.dns.upstream_health", "上游健康", "次", "upstream_health_unobserved"),
]


# ---- time -----------------------------------------------------------------

def now_iso() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def iso_ms(ms: int) -> str:
    return datetime.fromtimestamp(ms / 1000.0, tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def now_ms() -> int:
    return int(time.time() * 1000)


def now_secs() -> int:
    return int(time.time())


# ---- envelopes ------------------------------------------------------------

def failure(stage: str, kind: str, message: str, status: str = "failed",
            outcome: str | None = None, details=None) -> dict:
    body = {
        "schema_version": 1,
        "status": status,
        "stage": stage,
        "kind": kind,
        "captured_at": now_iso(),
        "source_revision": SOURCE_REVISION,
        "error": message,
    }
    if outcome is not None:
        body["outcome"] = outcome
    if details is not None:
        body["details"] = details
    return body


def auth_failure(kind: str, message: str, stage: str = "authentication") -> dict:
    return failure(stage, kind, message)


def ok_doc(**fields) -> dict:
    body = {"schema_version": 1, "captured_at": now_iso(), "source_revision": SOURCE_REVISION}
    body.update(fields)
    return body


# ---- static fixture data --------------------------------------------------

def health() -> dict:
    return {"schema_version": 1, "version": VERSION, "status": "ok",
            "captured_at": now_iso(), "source_revision": SOURCE_REVISION}


def status_doc() -> dict:
    captured = now_iso()
    return {
        "schema_version": 1,
        "version": VERSION,
        "captured_at": captured,
        "source_revision": SOURCE_REVISION,
        "started_at": iso_ms(now_ms() - 3_600_000),
        "uptime_seconds": 3600,
        "network": {"interface_count": 3, "up_count": 2},
        "dns": {
            "upstreams": ["192.0.2.53:53"],
            "last_query": {"name": "example.com", "record_type": "A", "answer_count": 1,
                           "elapsed_ms": 12, "success": True, "error_stage": None},
        },
        "components": [
            {"id": "gateway", "name": "网关", "state": "运行中",
             "reason": "management_api_serving", "observed_at": captured},
            {"id": "network", "name": "网络", "state": "运行中",
             "reason": "interface_inventory_observed", "observed_at": captured},
            {"id": "dns", "name": "DNS", "state": "运行中",
             "reason": "forwarder_running", "observed_at": captured},
            {"id": "lan", "name": "LAN", "state": "运行中",
             "reason": "lan_running", "observed_at": captured},
        ],
    }


def interfaces() -> dict:
    captured = now_iso()
    return ok_doc(interfaces=[
        {"id": "if-lo", "name": "lo", "index": 1, "kind": "loopback", "state": None,
         "link_state": "unknown", "carrier": None, "mac": None, "mtu": 65536,
         "addresses": [{"family": "inet", "address": "127.0.0.1", "prefixlen": 8, "scope": "host"}],
         "observed_at": captured, "iflink": 1, "master": None, "bridge_members": None,
         "netns": NETNS_INODE},
        {"id": "if-eth0", "name": "eth0", "index": 2, "kind": "ethernet", "state": None,
         "link_state": "up", "carrier": True, "mac": IFACE_MAC["eth0"], "mtu": 1500,
         "addresses": [{"family": "inet", "address": "192.0.2.2", "prefixlen": 24, "scope": "global"},
                       {"family": "inet6", "address": "2001:db8::2", "prefixlen": 64, "scope": "global"}],
         "observed_at": captured, "iflink": 2, "master": None, "bridge_members": None,
         "netns": NETNS_INODE},
        {"id": "if-eth1", "name": "eth1", "index": 3, "kind": "ethernet", "state": None,
         "link_state": "up", "carrier": True, "mac": IFACE_MAC["eth1"], "mtu": 1500,
         "addresses": [{"family": "inet", "address": "192.168.50.1", "prefixlen": 24, "scope": "global"}],
         "observed_at": captured, "iflink": 3, "master": None, "bridge_members": None,
         "netns": NETNS_INODE},
    ])


def address_view(address: str, prefixlen: int, scope: str = "universe",
                 origin: str = "显式", owner: str | None = "network") -> dict:
    return {"family": "inet", "address": address, "prefixlen": prefixlen,
            "scope": scope, "origin": origin, "owner": owner}


def interface_config(interface_id: str) -> dict | None:
    captured = now_iso()
    if interface_id == "if-eth0":
        explicit = address_view("192.0.2.10", 24)
        return {
            "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
            "interface_id": "if-eth0", "name": "eth0", "config_revision": "net-7",
            "revision_scope": "network-desired",
            "desired": {"admin_state": "down", "addresses": [explicit]},
            "effective": {"admin_state": "down", "addresses": [explicit]},
            "applied": None,
            "applied_unavailable_reason": "no owner-confirmed apply for this interface",
            "actual": {"admin_state": "up", "addresses": [
                address_view("192.0.2.2", 24, "global", "observed", None),
                {"family": "inet6", "address": "2001:db8::2", "prefixlen": 64,
                 "scope": "global", "origin": "observed", "owner": None}]},
            "writable": {"admin_state": True, "ipv4_add": True, "ipv4_replace": True,
                         "unsupported_reason": "IPv6 write and address deletion are not exposed"},
            "management_binding": {"carries_management": False,
                                   "evidence": "management_listen_address_not_observed_on_interface"},
            "last_operation": None, "active_operation": None,
            "client_requirements": {"min_build": "0.1.0"},
        }
    if interface_id == "if-eth1":
        explicit = address_view("192.168.50.1", 24)
        return {
            "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
            "interface_id": "if-eth1", "name": "eth1", "config_revision": "net-7",
            "revision_scope": "network-desired",
            "desired": {"admin_state": "up", "addresses": [explicit]},
            "effective": {"admin_state": "up", "addresses": [explicit]},
            "applied": {"admin_state": "up", "addresses": [explicit]},
            "applied_unavailable_reason": None,
            "actual": {"admin_state": "up", "addresses": [explicit]},
            "writable": {"admin_state": True, "ipv4_add": True, "ipv4_replace": True,
                         "unsupported_reason": "IPv6 write and address deletion are not exposed"},
            "management_binding": {"carries_management": True,
                                   "evidence": "management_listen_address_observed_on_interface"},
            "last_operation": None, "active_operation": None,
            "client_requirements": {"min_build": "0.1.0"},
        }
    if interface_id == "if-lo":
        explicit = address_view("127.0.0.1", 8, "host")
        return {
            "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
            "interface_id": "if-lo", "name": "lo", "config_revision": "net-7",
            "revision_scope": "network-desired",
            "desired": {"admin_state": "up", "addresses": [explicit]},
            "effective": {"admin_state": "up", "addresses": [explicit]},
            "applied": {"admin_state": "up", "addresses": [explicit]},
            "applied_unavailable_reason": None,
            "actual": {"admin_state": "up", "addresses": [explicit]},
            "writable": {"admin_state": False, "ipv4_add": False, "ipv4_replace": False,
                         "unsupported_reason": "loopback is not writable"},
            "management_binding": {"carries_management": False,
                                   "evidence": "management_listen_address_not_observed_on_interface"},
            "last_operation": None, "active_operation": None,
            "client_requirements": {"min_build": "0.1.0"},
        }
    return None


def lan_plan() -> dict:
    return {
        "interface": "eth1", "gateway": "192.168.50.1", "prefixlen": 24,
        "lan_cidr": "192.168.50.0/24", "pool_start": "192.168.50.10",
        "pool_end": "192.168.50.200", "pool_capacity": 191, "lease_seconds": 3600,
        "offer_seconds": 30, "dns_listen": "192.168.50.1:53",
        "dns_upstreams": ["192.0.2.53:53"], "masquerade": True, "tcx_order": "last",
        "lease_path": "/var/lib/loimi/leases.json",
        "forwarding_state_path": "/run/loimi/forwarding.json",
        "source_validation": "auto", "source_validation_resolved": "rp_filter",
        "wan_interfaces": ["eth0"],
    }


def lan_status(state: str = "运行中", reason: str = "lan_running") -> dict:
    captured = now_iso()
    running = state == "运行中"
    return {
        "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
        "state": state, "reason": reason,
        "plan": lan_plan() if running else None,
        "nat": {
            "state": "运行中" if running else "已停用",
            "reason": "ownct_active: nat_forwarding_owned" if running else "lan_stopped",
            "owned": running, "forwarding": "1" if running else "0",
            "forwarding_owner": "loimi" if running else None,
            "source_validation": "auto", "source_validation_interfaces": ["eth0"],
            "source_validation_strict": True,
            "source_validation_reason": "auto",
        } if running else None,
        "dhcp": {"discover": 3, "request": 2, "decline": 0, "release": 0, "offers": 3,
                 "acks": 2, "naks": 1, "other_server": 0, "malformed": 0,
                 "lease_errors": 0, "quarantined": 0, "silent": 0},
        "dns": {"forwarded": 5, "servfail": 1, "rejected": 2, "tcp_fallback": 0,
                "timeout": 0, "authoritative": 0, "cache_hits": 3, "cache_misses": 1,
                "cache_entries": 4, "cache_capacity": 1024, "upstream_attempts": 6,
                "upstream_failures": 1},
        "leases": {"capacity": 191, "offered": 1, "bound": 2, "quarantined": 0, "free": 188},
        "restored": 1, "book_opened": running,
    }


def lan_config() -> dict:
    return {"schema_version": 1, "captured_at": now_iso(),
            "source_revision": SOURCE_REVISION, "enabled": True,
            "state": "configured", "plan": lan_plan()}


def lan_leases() -> dict:
    captured = now_iso()
    return {
        "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
        "enabled": True, "opened": True,
        "summary": {"capacity": 191, "offered": 1, "bound": 2, "quarantined": 0, "free": 188},
        "leases": [
            {"client": "02:00:00:00:00:03", "address": "192.168.50.10", "state": "bound",
             "hostname": "laptop", "expires_at": now_secs() + 3200, "seconds_remaining": 3200},
            {"client": "02:00:00:00:00:04", "address": "192.168.50.11", "state": "offered",
             "hostname": None, "expires_at": now_secs() + 25, "seconds_remaining": 25},
        ],
    }


def wan_config() -> dict:
    return {"interface": "eth0", "mode": "static", "ipv6": False,
            "address": "192.0.2.2", "gateway": "192.0.2.1"}


# ---- WAN write semantics ---------------------------------------------------

WAN_KEYS = {"interface", "mode", "ipv6", "device", "username", "password",
            "address", "gateway"}
WAN_MODES = ("static", "dhcp", "pppoe")


class WanError(Exception):
    """A WAN write the gateway would refuse with 400 config_wan."""


def redact_wan(wan):
    """The API never reads a PPPoE password back; strip it before replying."""
    if not isinstance(wan, dict):
        return wan
    return {key: value for key, value in wan.items() if key != "password"}


LAN_INTERFACE = "eth1"


def _valid_netdev(name) -> bool:
    return (isinstance(name, str) and 0 < len(name) < 16
            and name not in ("lo", ".", "..") and not name.startswith("-")
            and all(char.isascii() and (char.isalnum() or char in "-_.")
                    for char in name))


def _valid_username(name) -> bool:
    return (isinstance(name, str) and 0 < len(name) <= 253
            and all(char.isascii() and (char.isalnum() or char in "@._+-")
                    for char in name))


def _valid_password(password) -> bool:
    return (isinstance(password, str) and 0 < len(password.encode("utf-8")) <= 254
            and not any(char in password for char in "\r\n\0"))


def merge_wan_config(candidate, old_config, old_password):
    """Validate one single-line WAN write; return (public_config, saved_password).

    Mirrors the managed PPPoE rules: a PPPoE line carries device, username and
    a write-only password; a blank password keeps the saved secret only when
    the saved line was PPPoE, and a first PPPoE configuration has none to
    inherit. Non-PPPoE modes refuse credential fields. The returned public
    config never includes the password. Error text never echoes a secret.
    """
    if candidate is None:
        return None, None
    if not isinstance(candidate, dict):
        raise WanError("invalid WAN configuration or expected value")
    if set(candidate) - WAN_KEYS:
        raise WanError("invalid WAN configuration or expected value")
    interface = candidate.get("interface")
    if not _valid_netdev(interface):
        raise WanError("invalid WAN interface")
    mode = candidate.get("mode", "static")
    if mode not in WAN_MODES:
        raise WanError("invalid WAN mode")
    ipv6 = candidate.get("ipv6", False)
    if not isinstance(ipv6, bool):
        raise WanError("invalid WAN IPv6 flag")
    address = candidate.get("address")
    gateway = candidate.get("gateway")
    if mode == "pppoe":
        device = candidate.get("device")
        username = candidate.get("username")
        password = candidate.get("password")
        if not _valid_netdev(device) or device == interface:
            raise WanError("invalid PPPoE device")
        if device == LAN_INTERFACE:
            raise WanError("wan.device must differ from lan.interface")
        if not _valid_username(username):
            raise WanError("invalid PPPoE username")
        if password is None or password == "":
            if not (isinstance(old_config, dict)
                    and old_config.get("mode") == "pppoe" and old_password):
                raise WanError("invalid PPPoE password")
            password = old_password
        elif not _valid_password(password):
            raise WanError("invalid PPPoE password")
        if address is not None or gateway is not None:
            raise WanError("dynamic WAN cannot specify static address or gateway")
        return {
            "interface": interface, "mode": mode, "ipv6": ipv6,
            "device": device, "username": username,
            "address": None, "gateway": None,
        }, password
    if any(candidate.get(field) is not None
           for field in ("device", "username", "password")):
        raise WanError("WAN credential fields require PPPoE")
    if mode == "static":
        if not isinstance(address, str) or not isinstance(gateway, str):
            raise WanError("static WAN requires address and gateway")
    else:
        if address is not None or gateway is not None:
            raise WanError("dynamic WAN cannot specify static address or gateway")
        address = gateway = None
    return {
        "interface": interface, "mode": mode, "ipv6": ipv6,
        "address": address, "gateway": gateway,
    }, None


def apply_wan_update(raw: dict, old_config, old_password):
    """Apply a single-line PUT/POST body; return (public_config, saved_password).

    The fixture models a single-line WAN. Multi-uplink bodies are refused
    rather than silently dropped; the browser gate exercises multi-uplink
    writes against the real binary (multi_browser.py).
    """
    if not isinstance(raw, dict) or set(raw) - {"expected", "config"}:
        raise WanError("invalid WAN configuration or expected value")
    if "config" not in raw:
        raise WanError("invalid WAN configuration or expected value")
    return merge_wan_config(raw["config"], old_config, old_password)


def wan_status() -> dict:
    captured = now_iso()
    config = redact_wan(Api.wan_config)
    iface = interfaces()["interfaces"][1]
    return {
        "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
        "config": config, "active": config, "uplinks": [], "active_uplinks": [],
        "read_only": False, "restart_required": False, "offline": False,
        "wan": config, "interface": iface,
        "observation": {"address_match": True, "gateway_match": True,
                        "reason": "configured", "captured_at": captured},
    }


def wan_config_doc() -> dict:
    config = redact_wan(Api.wan_config)
    return {"schema_version": 1, "captured_at": now_iso(),
            "source_revision": SOURCE_REVISION, "config": config,
            "active": config, "uplinks": [], "active_uplinks": [],
            "read_only": False, "restart_required": False}


def tcx_chains() -> dict:
    return {"schema_version": 1, "chains": Api.tcx_chains}


def proxy_status() -> dict:
    captured = now_iso()
    return {
        "schema_version": 1, "captured_at": captured, "source_revision": SOURCE_REVISION,
        "running": True, "paused": False, "generation": 3, "nodes": 4,
        "tcp_sessions": 2, "udp_sessions": 1,
        "traffic": {"upload_bytes": 1234567, "download_bytes": 7654321,
                    "udp_upload_packets": 42, "udp_download_packets": 77,
                    "udp_capacity_rejections": 0, "udp_queue_full_drops": 0},
        "last_tcp_end": {"reason": "completed", "upload_bytes": 1000,
                         "download_bytes": 2000, "flushed_upload_bytes": 1000},
        "last_dial_failure": None, "last_chain_failure": None,
        "probe_success": 23, "probe_failure": 2, "no_alive": 0,
        "dns_health_timeouts": 0, "borrowed_dns_routes": 0,
        "subscriptions": [feed_view("来源", "fresh"), feed_view("备用来源", "stale")],
        "recent_decisions": [
            {"sequence": 4, "network": "tcp", "action": "proxy", "result": "connected",
             "reason": None, "domain_source": "dns", "attempts": 1, "borrowed_dns_health": False},
            {"sequence": 5, "network": "udp", "action": "direct", "result": "connected",
             "reason": None, "domain_source": "none", "attempts": 1, "borrowed_dns_health": False},
            {"sequence": 6, "network": "tcp", "action": "reject", "result": "rejected",
             "reason": "policy_denied", "domain_source": "sniff", "attempts": 0,
             "borrowed_dns_health": False},
        ],
        "decisions_evicted": 3,
        "endpoint_cache": {"hits": 12, "misses": 4, "expired": 1, "invalidated": 0},
        "udp_message_too_large": 0, "udp_empty_unsupported": 0,
        "udp_direct_refused": 0, "udp_relay_refused": 0, "tcx_order": "last",
    }


def feed_view(name: str, state: str = "fresh") -> dict:
    stale = state == "stale"
    return {
        "name": name, "refresh_attempts": 5 if not stale else 2,
        "last_refresh": None if stale else {
            "parsed_nodes": 4, "rejected_nodes": 0, "candidate_nodes": 4,
            "published": True, "persisted": True},
        "content_revision": 3, "persisted_revision": 3 if not stale else 1,
        "interval_secs": 3600, "account_blocked": False,
        "last_error": "http_status" if stale else None,
        "last_http_status": 503 if stale else 200,
        "nodes": 0 if stale else 4, "state": state, "cached": stale,
        "fetched_at": now_secs() - (7200 if stale else 60),
        "account": {"remaining_bytes": 10737418240, "expired": False},
        "profile": {"sections": 12, "proxy_groups": 2, "rules": 14,
                    "unavailable_process_rules": 1, "proxy_providers": 1,
                    "rule_providers": 1, "dns": 1},
        "dns_authorized": True, "node_dns_authorized": True,
        "dns_declared": {"hosts": 3, "policies": 1, "nameservers": 2, "fallback": 1,
                         "bootstrap": 1, "proxy": 1, "direct": 1, "enabled": True,
                         "ipv6": False, "use_hosts": True, "use_system_hosts": True,
                         "unsupported": 0},
    }


def groups_doc() -> dict:
    return {
        "schema_version": 1,
        "groups": [
            {"expansion": {"explicit": 3, "expanded": 5, "duplicates": 2, "members": 5,
                           "default_kind": "node"},
             "revision": Api.groups_revision, "subscription": "来源", "group": "线路",
             "members": ["香港-01", "东京-02", "新加坡-03"],
             "selected": Api.selected, "override": Api.selected != "香港-01", "invalid": False},
            {"expansion": {"explicit": 2, "expanded": 2, "duplicates": 0, "members": 2,
                           "default_kind": "node"},
             "revision": Api.groups_revision, "subscription": "来源", "group": "自动",
             "members": ["香港-01", "东京-02"], "selected": "香港-01",
             "override": False, "invalid": False},
        ],
    }


def subscriptions_doc() -> dict:
    return {"schema_version": 1, "revision": Api.sub_revision,
            "subscriptions": list(Api.sub_names)}


def series_values(i: int) -> dict:
    up = 1_000_000 + i * 4096
    return {
        "proxy.traffic_up_bytes": up,
        "proxy.traffic_down_bytes": up * 3,
        "proxy.traffic_udp_up_packets": 10 + i,
        "proxy.traffic_udp_down_packets": 20 + i,
        "proxy.tcp_sessions": 1 + (i % 3),
        "proxy.udp_sessions": 1,
        "proxy.probe_success": 20 + i,
        "proxy.probe_failure": 2,
        "proxy.no_alive": 0,
        "proxy.generation": 3,
        "proxy.running": 1,
        "proxy.paused": 0,
        "lan.dhcp.discover": 3 + (i % 2),
        "lan.dhcp.request": 2,
        "lan.dhcp.offers": 3,
        "lan.dhcp.acks": 2,
        "lan.dns.forwarded": 5 + i,
        "lan.dns.servfail": 1,
        "lan.dns.cache_hits": 3 + i,
        "lan.dns.cache_misses": 1,
        "iface.rx_bytes": 10_000_000 + i * 1024,
        "iface.tx_bytes": 5_000_000 + i * 512,
        "proxy.traffic_up_rate_bytes_per_sec": 4096.0,
        "proxy.traffic_down_rate_bytes_per_sec": 12288.0,
    }


def metric_decls() -> list:
    rows = [{"key": key, "label": label, "unit": unit, "evidence": "observed"}
            for key, label, unit in METRICS]
    for key, label, unit, reason in UNOBSERVED_METRICS:
        rows.append({"key": key, "label": label, "unit": unit, "evidence": "unobserved",
                     "unobserved": True, "reason": reason})
    return rows


def series_doc(window: int, sampler_off: bool = False) -> dict:
    captured = now_iso()
    base = {"schema_version": 1, "captured_at": captured,
            "source_revision": SOURCE_REVISION, "window_secs": window,
            "sample_interval_ms": SAMPLE_MS, "retention_secs": RETENTION_SECS,
            "source": "sampler", "evidence": "observed"}
    if sampler_off:
        base.update({
            "history_started_at": None, "points": [], "gaps": [], "metrics": [],
            "unobserved": {"field": "sampler", "reason": "sampler_not_started"},
            "reason": "sampler_not_started",
        })
        return base
    now = now_ms()
    t0 = now - 11 * SAMPLE_MS
    times = {i: t0 + i * SAMPLE_MS for i in range(12)}
    present = [0, 1, 2, 5, 6, 7, 8, 9, 10, 11]
    points = []
    for sequence, i in enumerate(present, start=1):
        values = series_values(i)
        point = {"captured_at": iso_ms(times[i]), "t_ms": times[i], "sequence": sequence,
                 "since_previous_ms": SAMPLE_MS, "values": values}
        if i == 5:
            values.pop("proxy.traffic_down_bytes", None)
            point["errors"] = {"proxy.traffic_down_bytes": "counter_unavailable"}
        points.append(point)
    base.update({
        "history_started_at": iso_ms(times[0]),
        "points": points,
        "gaps": [{"start": iso_ms(times[2] + SAMPLE_MS), "end": iso_ms(times[5]),
                  "start_ms": times[2] + SAMPLE_MS, "end_ms": times[5],
                  "reason": "sampler_missed", "missing": 2}],
        "metrics": metric_decls(),
        "unobserved": [{"field": key, "reason": reason}
                       for key, _label, _unit, reason in UNOBSERVED_METRICS],
    })
    return base


def snapshot_doc(sequence: int) -> dict:
    captured = now_iso()
    return {
        "schema_version": 1, "id": str(sequence), "sequence": sequence,
        "captured_at": captured, "source_revision": SOURCE_REVISION,
        "age_ms": 0, "stale": False,
        "values": series_values(11),
        "unobserved": [{"field": key, "reason": reason}
                       for key, _label, _unit, reason in UNOBSERVED_METRICS],
    }


def overview_doc() -> dict:
    captured = now_iso()
    lan = lan_status()
    proxy = proxy_status()
    status = status_doc()
    return {
        "schema_version": 1, "captured_at": captured,
        "source_revision": SOURCE_REVISION, "evidence": "observed",
        "history": {"persisted": False, "started_at": iso_ms(now_ms() - 60_000),
                    "samples": 10, "retention_secs": RETENTION_SECS,
                    "sample_interval_ms": SAMPLE_MS},
        "blocks": {
            "proxy": {
                "evidence": "observed", "captured_at": captured,
                "running": proxy["running"], "paused": proxy["paused"],
                "generation": proxy["generation"], "tcp_sessions": proxy["tcp_sessions"],
                "udp_sessions": proxy["udp_sessions"],
                "probe_success": proxy["probe_success"], "probe_failure": proxy["probe_failure"],
                "no_alive": proxy["no_alive"], "nodes": proxy["nodes"],
                "subscriptions": proxy["subscriptions"],
                "traffic_up_bytes": proxy["traffic"]["upload_bytes"],
                "traffic_down_bytes": proxy["traffic"]["download_bytes"],
                "traffic_udp_up_packets": proxy["traffic"]["udp_upload_packets"],
                "traffic_udp_down_packets": proxy["traffic"]["udp_download_packets"],
                "last_dial_failure": proxy["last_dial_failure"],
                "last_tcp_end": proxy["last_tcp_end"],
            },
            "lan": {
                "evidence": "observed", "captured_at": captured,
                "state": lan["state"], "reason": lan["reason"], "plan": lan["plan"],
                "nat": lan["nat"], "dhcp": lan["dhcp"], "leases": lan["leases"],
                "restored": lan["restored"], "book_opened": lan["book_opened"],
            },
            "interfaces": {
                "evidence": "observed", "captured_at": captured,
                "count": 3, "names": ["lo", "eth0", "eth1"], "netns": NETNS_INODE,
                "rx_bytes_total": 12_000_000, "tx_bytes_total": 6_000_000,
            },
            "wan": {
                "evidence": "observed", "captured_at": captured,
                "interface": "eth0", "mode": "static",
                "config": redact_wan(Api.wan_config), "active": redact_wan(Api.wan_config),
                "uplinks": [], "active_uplinks": [], "read_only": False,
                "restart_required": False, "offline": False,
                "observation": {"address_match": True, "gateway_match": True,
                                "reason": "configured", "captured_at": captured},
            },
            "routing": {
                "evidence": "observed", "captured_at": captured, "source": "rtnetlink",
                "rule_count": 4, "table_count": 3, "families": ["inet", "inet6"],
                "tables": [
                    {"family": "inet", "table": "main", "table_id": 254, "routes": 3},
                    {"family": "inet", "table": "local", "table_id": 255, "routes": 2},
                    {"family": "inet6", "table": "main", "table_id": 254, "routes": 2},
                ],
            },
            "nat": {
                "evidence": "unobserved", "unobserved": True, "captured_at": captured,
                "reason": OWNCT_UNOBSERVED, "attach_count": 2,
                "attachments": ["eth0 inet ingress (ifindex 2, verified true)",
                                "eth1 inet ingress (ifindex 3, verified true)"],
            },
            "dns": {
                "evidence": "observed", "captured_at": captured, "state": "运行中",
                "forwarded": 5, "servfail": 1, "rejected": 2, "timeout": 0,
                "cache_hits": 3, "cache_misses": 1, "cache_entries": 4,
                "cache_capacity": 1024, "upstream_attempts": 6, "upstream_failures": 1,
                "authoritative": 0, "tcp_fallback": 0,
                "upstreams": ["192.0.2.53:53"], "listen": "192.168.50.1:53",
                "cache_hit_attribution": "unobserved",
                "cache_hit_attribution_reason": "cache_attribution_unobserved",
                "upstream_health": "unobserved",
                "upstream_health_reason": "upstream_health_unobserved",
                "cache_classification": "unobserved",
                "cache_classification_reason": "cache_classification_unobserved",
            },
            "sampler": {
                "evidence": "observed", "captured_at": captured,
                "started_at": iso_ms(now_ms() - 60_000), "sample_interval_ms": SAMPLE_MS,
                "retention_secs": RETENTION_SECS, "samples": 10,
                "persisted": True, "env_ignored": [],
            },
        },
    }


def routes_doc(destination: str | None, source: str | None) -> dict:
    captured = now_iso()
    rules = [
        {"family": "inet", "priority": 0, "table": "local", "table_id": 255,
         "table_name": "local", "action": "lookup", "src": None, "dst": None,
         "iif": None, "oif": None, "fwmark": None, "fwmask": None, "goto": None,
         "protocol": None, "flags": [], "flags_bits": 0},
        {"family": "inet", "priority": 100, "table": "main", "table_id": 254,
         "table_name": "main", "action": "lookup", "src": None, "dst": "192.0.2.0/24",
         "iif": "eth0", "oif": None, "fwmark": None, "fwmask": None, "goto": None,
         "protocol": None, "flags": [], "flags_bits": 0},
        {"family": "inet", "priority": 32766, "table": "main", "table_id": 254,
         "table_name": "main", "action": "lookup", "src": None, "dst": None,
         "iif": None, "oif": None, "fwmark": None, "fwmask": None, "goto": None,
         "protocol": None, "flags": [], "flags_bits": 0},
        {"family": "inet6", "priority": 32766, "table": "main", "table_id": 254,
         "table_name": "main", "action": "lookup", "src": None, "dst": None,
         "iif": None, "oif": None, "fwmark": None, "fwmask": None, "goto": None,
         "protocol": None, "flags": [], "flags_bits": 0},
    ]
    tables = [
        {"family": "inet", "table": "main", "table_id": 254, "table_name": "main",
         "routes": [
             {"family": "inet", "table": "main", "table_name": "main", "dst": "default",
              "prefixlen": 0, "gateway": "192.0.2.1", "dev": "eth0", "ifindex": 2,
              "metric": 100, "protocol": "static", "scope": "universe", "type": "unicast",
              "prefsrc": "192.0.2.2", "multipath_hops": [], "nexthop_id": None,
              "expires_secs": None},
             {"family": "inet", "table": "main", "table_name": "main", "dst": "192.0.2.0",
              "prefixlen": 24, "gateway": None, "dev": "eth0", "ifindex": 2,
              "metric": 100, "protocol": "kernel", "scope": "link", "type": "unicast",
              "prefsrc": None, "multipath_hops": [], "nexthop_id": None,
              "expires_secs": None},
             {"family": "inet", "table": "main", "table_name": "main", "dst": "192.168.50.0",
              "prefixlen": 24, "gateway": None, "dev": "eth1", "ifindex": 3,
              "metric": 100, "protocol": "kernel", "scope": "link", "type": "unicast",
              "prefsrc": None, "multipath_hops": [], "nexthop_id": None,
              "expires_secs": None},
         ]},
        {"family": "inet", "table": "local", "table_id": 255, "table_name": "local",
         "routes": [
             {"family": "inet", "table": "local", "table_name": "local", "dst": "127.0.0.0",
              "prefixlen": 8, "gateway": None, "dev": "lo", "ifindex": 1, "metric": 0,
              "protocol": "kernel", "scope": "host", "type": "unicast", "prefsrc": None,
              "multipath_hops": [], "nexthop_id": None, "expires_secs": None},
             {"family": "inet", "table": "local", "table_name": "local", "dst": "192.0.2.2",
              "prefixlen": 32, "gateway": None, "dev": "eth0", "ifindex": 2, "metric": 0,
              "protocol": "kernel", "scope": "host", "type": "local", "prefsrc": None,
              "multipath_hops": [], "nexthop_id": None, "expires_secs": None},
         ]},
        {"family": "inet6", "table": "main", "table_id": 254, "table_name": "main",
         "routes": [
             {"family": "inet6", "table": "main", "table_name": "main", "dst": "default",
              "prefixlen": 0, "gateway": "fe80::1", "dev": "eth0", "ifindex": 2,
              "metric": 1024, "protocol": "ra", "scope": "universe", "type": "unicast",
              "prefsrc": None, "multipath_hops": [], "nexthop_id": None,
              "expires_secs": None},
             {"family": "inet6", "table": "main", "table_name": "main", "dst": "2001:db8::",
              "prefixlen": 64, "gateway": None, "dev": "eth0", "ifindex": 2,
              "metric": 256, "protocol": "kernel", "scope": "universe", "type": "unicast",
              "prefsrc": None, "multipath_hops": [], "nexthop_id": None,
              "expires_secs": None},
         ]},
    ]
    lookup = {"evidence": "unobserved", "unobserved": True,
              "reason": "destination_not_requested"}
    if destination:
        family = "inet6" if ":" in destination else "inet"
        default = destination in ("192.0.2.10",)
        lookup = {
            "evidence": "derived", "captured_at": captured,
            "destination": destination, "source": source, "family": family,
            "table": "main", "table_id": 254, "table_name": "main",
            "route_type": "unicast", "scope": "global", "protocol": "static",
            "gateway": None if default else "192.0.2.1",
            "dev": "eth0", "prefsrc": "192.0.2.2" if family == "inet" else None,
            "matched_prefixlen": 24 if default else 0,
            "note": "matched 192.0.2.0/24" if default else "matched default route",
        }
    return {
        "schema_version": 1, "captured_at": captured,
        "source_revision": SOURCE_REVISION, "evidence": "observed",
        "source": "rtnetlink", "rules": rules, "tables": tables, "lookup": lookup,
    }


def maintenance_window(win_id: int, line: int, phase: str, cost: int = 0,
                       requested_at: int | None = None, confirmed_at: int | None = None,
                       at: int | None = None, address: str | None = None) -> dict:
    requested_at = requested_at if requested_at is not None else now_secs() - 600
    history = [{"phase": "requested", "at": requested_at}]
    if confirmed_at is not None:
        history.append({"phase": "confirmed", "at": confirmed_at})
    if phase in ("succeeded", "failed", "cancelled", "expired"):
        history.append({"phase": phase, "at": at if at is not None else requested_at + 60})
    return {"id": win_id, "line": line, "cost_cents": cost,
            "requested_at": requested_at, "confirmed_at": confirmed_at,
            "at": at if at is not None else requested_at, "phase": phase,
            "address": address, "history": history}


def maintenance_doc(windows: list) -> dict:
    return {"execution": "external_manual",
            "impact": "sessions on this line may disconnect; address change not guaranteed",
            "timeout_seconds": 900, "per_line_hourly_limit": 2,
            "hourly_budget_cents": 1000, "windows": windows}


# ---- operations -----------------------------------------------------------

def operation(phase: str = "applied", op_id: str = "op-applied", action: str = "admin_up",
              change: dict | None = None, idem: str = "idem-fixture-applied",
              created_at: str | None = None) -> dict:
    created = created_at or now_iso()
    change = change or {"action": action, "admin_up": action == "admin_up"}
    if action.startswith("ipv4"):
        steps = [("persist-desired", "持久化 desired", False),
                 ("ensure-address", "安装 IPv4 地址", False)]
        if action == "ipv4_replace":
            steps.append(("remove-replaced", "移除被替换地址", True))
        steps.append(("readback", "读回内核状态", False))
    else:
        steps = [("persist-desired", "持久化 desired", False),
                 ("set-admin", "设置管理状态", action == "admin_down"),
                 ("readback", "读回内核状态", False)]
    if phase == "applied":
        statuses = ["completed"] * len(steps)
        effects = {"persisted": {"status": "completed", "reason": "desired and operation atomically persisted",
                                 "evidence": ["loimi-state.toml"]},
                   "applied": {"status": "completed", "reason": "kernel state read back",
                               "evidence": ["rtnetlink"]},
                   "actual": {"status": "completed", "reason": "readback matched desired",
                              "evidence": ["rtnetlink"]}}
        error = None
        recovery = {"state": "none", "known_effects": [], "owner_recovery_items": [],
                    "allowed_actions": []}
    elif phase == "needs_recovery":
        statuses = ["completed"] + ["failed"] * (len(steps) - 2) + ["not_started"]
        effects = {"persisted": {"status": "completed", "reason": "desired persisted",
                                 "evidence": ["loimi-state.toml"]},
                   "applied": {"status": "unknown", "reason": "acknowledgement was never received",
                               "evidence": []},
                   "actual": {"status": "unknown", "reason": "readback did not complete",
                              "evidence": []}}
        error = {"stage": "network_apply", "kind": "ack_unknown", "outcome": "ack_unknown",
                 "message": "netlink acknowledgement was never received"}
        recovery = {"state": "needs_recovery",
                    "known_effects": ["persisted desired remains newer than actual"],
                    "owner_recovery_items": ["persisted desired remains newer than actual"],
                    "allowed_actions": ["replan", "manual_takeover_record"]}
    else:
        statuses = ["completed"] + ["unknown"] * (len(steps) - 2) + ["not_started"]
        effects = {"persisted": {"status": "completed", "reason": "desired persisted",
                                 "evidence": ["loimi-state.toml"]},
                   "applied": {"status": "unknown", "reason": "acknowledgement was never received",
                               "evidence": []},
                   "actual": {"status": "unknown", "reason": "readback did not complete",
                              "evidence": []}}
        error = {"stage": "network_apply", "kind": "ack_unknown", "outcome": "ack_unknown",
                 "message": "netlink acknowledgement was never received"}
        recovery = {"state": "needs_recovery",
                    "known_effects": ["inspect actual state; do not compensate an unknown ACK"],
                    "owner_recovery_items": ["inspect actual state; do not compensate an unknown ACK"],
                    "allowed_actions": ["replan", "manual_takeover_record"]}
    return {
        "schema_version": 1, "captured_at": created, "source_revision": SOURCE_REVISION,
        "id": op_id, "plan_id": "plan-fixture", "plan_hash": "fixture-hash",
        "installation_id": "loimi-local", "operation_owner": "network",
        "request_id": "req-" + op_id, "idempotency_key": idem,
        "target": {"kind": "interface", "id": "if-eth0"}, "action": action,
        "input_digest": "fixture-digest", "change": change,
        "revisions": {"base": "net-7", "expected": "net-7", "persisted": "net-7",
                      "applied": "net-7" if phase == "applied" else None,
                      "observed": "net-7" if phase == "applied" else None},
        "phase": phase, "effects": effects,
        "steps": [{"id": step_id, "title": title, "status": statuses[index],
                   "started_at": created, "finished_at": created if statuses[index] == "completed" else None,
                   "irreversible": irreversible, "irreversible_passed": False,
                   "error": error if statuses[index] == "failed" else None}
                  for index, (step_id, title, irreversible) in enumerate(steps)],
        "irreversible_points": [], "warnings": ["补偿只尝试恢复观察到的旧状态，不承诺自动回滚"],
        "error": error,
        "compensation": {"attempted": False, "result": "not_attempted", "residual": []},
        "recovery": recovery,
        "record": {"queryable": True, "persists_across_restart": True,
                   "retention": {"policy": "durable-until-explicit-maintenance", "expires_at": None},
                   "expired": False},
        "created_at": created, "updated_at": created,
        "cli_equivalent": "loimi network apply --plan plan-fixture",
    }


def operation_row(op: dict) -> dict:
    return {"id": op["id"], "phase": op["phase"], "action": op["action"],
            "target": op["target"]["id"], "created_at": op["created_at"],
            "updated_at": op["updated_at"], "idempotency_key": op["idempotency_key"],
            "error": op["error"]["message"] if op["error"] else None}


# ---- fixture state --------------------------------------------------------

class Api:
    """Mutable fixture state, reset before each gate run."""

    configured = True
    username = ADMIN_USERNAME
    password = ADMIN_PASSWORD
    totp_enabled = False
    totp_secret = None
    sessions: dict = {}
    login_calls = 0
    logout_calls = 0
    csrf_failures = 0
    bootstrap_token = BOOTSTRAP_TOKEN
    mode = "ok"
    plan_calls = 0
    plans: dict = {}
    plan_points: dict = {}
    applies: list = []
    apply_bodies: list = []
    reconcile_bodies: list = []
    idempotency: dict = {}
    operations: dict = {}
    reconcile_calls = 0
    groups_revision = 401
    selected = "香港-01"
    select_calls: list = []
    sub_revision = "a" * 64
    sub_counter = 1
    sub_names = ["来源", "备用来源"]
    sub_posts: list = []
    maintenance: list = []
    wan_config = {"interface": "eth0", "mode": "static", "ipv6": False,
                  "address": "192.0.2.2", "gateway": "192.0.2.1"}
    # Saved PPPoE secret. Private to the fixture: readbacks only carry
    # redact_wan(Api.wan_config), so a password can never leak into a response.
    wan_password = None
    wan_apply = {"schema_version": 1, "operation_id": None, "status": "idle"}
    tcx_order = "last"
    tcx_chains = [
        {"interface": "eth0", "direction": "ingress", "revision": "3", "entries": [
            {"program_id": 42, "link_id": 7, "name": "loimi_ingress", "owned": True},
            {"program_id": 43, "link_id": 8, "name": "other_ingress", "owned": False}]},
        {"interface": "eth0", "direction": "egress", "revision": "5", "entries": [
            {"program_id": 44, "link_id": 9, "name": "loimi_egress", "owned": True}]},
    ]
    lan_state = "运行中"
    lan_reason = "lan_running"
    dns_queries = 0

    @classmethod
    def reset(cls):
        cls.configured = True
        cls.username = ADMIN_USERNAME
        cls.password = ADMIN_PASSWORD
        cls.totp_enabled = False
        cls.totp_secret = None
        cls.sessions = {}
        cls.login_calls = 0
        cls.logout_calls = 0
        cls.csrf_failures = 0
        cls.bootstrap_token = BOOTSTRAP_TOKEN
        cls.mode = "ok"
        cls.plan_calls = 0
        cls.plans = {}
        cls.plan_points = {}
        cls.applies = []
        cls.apply_bodies = []
        cls.reconcile_bodies = []
        cls.idempotency = {}
        cls.reconcile_calls = 0
        cls.groups_revision = 401
        cls.selected = "香港-01"
        cls.select_calls = []
        cls.sub_revision = "a" * 64
        cls.sub_counter = 1
        cls.sub_names = ["来源", "备用来源"]
        cls.sub_posts = []
        cls.wan_config = {"interface": "eth0", "mode": "static", "ipv6": False,
                          "address": "192.0.2.2", "gateway": "192.0.2.1"}
        cls.wan_password = None
        cls.wan_apply = {"schema_version": 1, "operation_id": None, "status": "idle"}
        cls.tcx_order = "last"
        cls.tcx_chains = [
            {"interface": "eth0", "direction": "ingress", "revision": "3", "entries": [
                {"program_id": 42, "link_id": 7, "name": "loimi_ingress", "owned": True},
                {"program_id": 43, "link_id": 8, "name": "other_ingress", "owned": False}]},
            {"interface": "eth0", "direction": "egress", "revision": "5", "entries": [
                {"program_id": 44, "link_id": 9, "name": "loimi_egress", "owned": True}]},
        ]
        cls.lan_state = "运行中"
        cls.lan_reason = "lan_running"
        cls.dns_queries = 0
        t = now_secs()
        cls.maintenance = [
            maintenance_window(1, 1, "confirmed", 0, t - 7200, t - 7000, t - 7000),
            maintenance_window(2, 1, "succeeded", 100, t - 5000, t - 4900, t - 4800, "unchanged"),
            maintenance_window(3, 2, "requested", 0, t - 600),
        ]
        cls.operations = {}
        for op in (
            operation("applied", "op-applied", "admin_up", idem="idem-fixture-applied",
                      created_at=iso_ms(now_ms() - 7_200_000)),
            operation("needs_recovery", "op-recovery", "admin_down", idem="idem-fixture-recovery",
                      created_at=iso_ms(now_ms() - 3_600_000)),
            operation("unknown", "op-unknown", "ipv4_add", idem="idem-fixture-unknown",
                      created_at=iso_ms(now_ms() - 1_800_000)),
        ):
            cls.operations[op["id"]] = op
        cls.idempotency = {op["idempotency_key"]: op["id"] for op in cls.operations.values()}

    @classmethod
    def auth_status(cls, authenticated: bool) -> dict:
        return {"schema_version": 1, "configured": cls.configured,
                "setup_required": not cls.configured,
                "bootstrap_available": not cls.configured,
                "authenticated": authenticated,
                **({"username": cls.username} if authenticated else {}),
                "tls": False, "listen": "127.0.0.1:8787"}

    @classmethod
    def operations_list(cls) -> list:
        return sorted(cls.operations.values(),
                      key=lambda op: (op["created_at"], op["id"]), reverse=True)


Api.reset()


# ---- HTTP handler ---------------------------------------------------------

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    # ---- plumbing ----
    def cookie(self, name: str):
        raw = self.headers.get("Cookie", "")
        for part in raw.split(";"):
            key, _, value = part.strip().partition("=")
            if key == name:
                return value
        return None

    def mode(self) -> str:
        return self.cookie(MODE_COOKIE) or Api.mode or "ok"

    def session(self):
        token = self.cookie(SESSION_COOKIE)
        if token is None:
            return None
        return Api.sessions.get(token)

    def origin_ok(self) -> bool:
        origin = self.headers.get("Origin")
        if origin is None:
            return True
        return origin == "http://" + self.headers.get("Host", "")

    def csrf_ok(self, session) -> bool:
        header = self.headers.get("X-loimi-CSRF")
        cookie = self.cookie(CSRF_COOKIE)
        return header is not None and header == session["csrf"] and cookie == session["csrf"]

    def reply(self, code: int, value, cookies=None):
        data = json.dumps(value, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Cache-Control", "no-store")
        for cookie in cookies or ():
            self.send_header("Set-Cookie", cookie)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def body(self):
        length = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(length) if length else b"{}"
        try:
            value = json.loads(raw or b"{}")
        except ValueError:
            return None
        return value if isinstance(value, dict) else None

    def authorize(self, path: str, unsafe: bool):
        authorization = self.headers.get("Authorization", "")
        if authorization.startswith("Bearer "):
            if authorization == "Bearer " + TOKEN:
                return "bearer"
            self.reply(401, auth_failure("unauthorized", "valid Bearer token required"))
            return None
        session = self.session()
        if session is None:
            self.reply(401, auth_failure("unauthorized", "valid Bearer token required"))
            return None
        if unsafe:
            if not self.csrf_ok(session):
                Api.csrf_failures += 1
                self.reply(403, auth_failure("csrf_failed", "missing or invalid CSRF token",
                                             stage="auth_csrf"))
                return None
            if not self.origin_ok():
                Api.csrf_failures += 1
                self.reply(403, auth_failure("origin_invalid", "request origin is not allowed",
                                             stage="auth_csrf"))
                return None
        return session

    def error_mode(self) -> bool:
        if self.mode() == "error":
            self.reply(500, failure("fixture", "fixture_failure", "fixture failure mode"))
            return True
        return False

    # ---- auth endpoints ----
    def auth_login(self, body: dict):
        Api.login_calls += 1
        if not Api.configured:
            self.reply(401, auth_failure("not_configured",
                                         "no administrator account exists; complete setup first",
                                         stage="auth_login"))
            return
        name = str(body.get("username", "")).strip().lower()
        if name != Api.username.lower() or body.get("password") != Api.password:
            self.reply(401, auth_failure("invalid_credentials", "invalid username or password",
                                         stage="auth_login"))
            return
        if Api.totp_enabled:
            code = body.get("totp") or body.get("recovery_code")
            if not code:
                payload = auth_failure("totp_required", "a TOTP code or recovery code is required",
                                       stage="auth_login")
                payload["details"] = {"totp_enabled": True}
                self.reply(401, payload)
                return
            if str(code) != "123456":
                self.reply(401, auth_failure("invalid_credentials", "invalid username or password",
                                             stage="auth_login"))
                return
        token = f"fixture-session-{Api.login_calls:04d}"
        csrf = f"fixture-csrf-{Api.login_calls:04d}"
        expires = "2099-01-01T00:00:00Z"
        Api.sessions[token] = {"csrf": csrf, "id": f"sess-{Api.login_calls}",
                               "username": Api.username, "expires_at": expires,
                               "created_at": now_iso(), "last_seen_at": now_iso()}
        self.reply(200, {"schema_version": 1, "status": "authenticated",
                         "username": Api.username, "csrf_token": csrf,
                         "expires_at": expires, "totp_enabled": Api.totp_enabled},
                   cookies=[
                       f"{SESSION_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200",
                       f"{CSRF_COOKIE}={csrf}; SameSite=Strict; Path=/; Max-Age=43200",
                   ])

    def auth_bootstrap(self, body: dict):
        if Api.configured:
            self.reply(404, auth_failure("bootstrap_unavailable",
                                         "administrator setup is already complete",
                                         stage="auth_bootstrap"))
            return
        if body.get("token") != Api.bootstrap_token:
            self.reply(401, auth_failure("bootstrap_invalid",
                                         "the bootstrap link is invalid or has already been used",
                                         stage="auth_bootstrap"))
            return
        password = str(body.get("password", ""))
        if len(password) < 15:
            self.reply(400, auth_failure("password_too_short",
                                         "password must be at least 15 characters",
                                         stage="auth_bootstrap"))
            return
        Api.configured = True
        Api.username = str(body.get("username", "admin")).strip() or "admin"
        Api.password = password
        self.reply(200, {"schema_version": 1, "status": "created", "username": Api.username})

    def auth_logout(self, session):
        token = self.cookie(SESSION_COOKIE)
        if token:
            Api.sessions.pop(token, None)
        Api.logout_calls += 1
        self.reply(200, {"schema_version": 1, "status": "signed_out"},
                   cookies=[f"{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
                            f"{CSRF_COOKIE}=; SameSite=Strict; Path=/; Max-Age=0"])

    def auth_session_info(self, session) -> dict:
        return {"schema_version": 1, "username": session["username"],
                "csrf_token": session["csrf"], "expires_at": session["expires_at"],
                "totp_enabled": Api.totp_enabled,
                "sessions_count": len(Api.sessions)}

    def auth_sessions(self, session) -> dict:
        rows = []
        current = self.cookie(SESSION_COOKIE)
        for token, row in Api.sessions.items():
            rows.append({"id": row["id"], "created_at": row["created_at"],
                         "last_seen_at": row["last_seen_at"],
                         "expires_at": row["expires_at"], "current": token == current})
        return {"schema_version": 1, "sessions": rows}

    def auth_sessions_revoke(self, session, body: dict):
        current = self.cookie(SESSION_COOKIE)
        if body.get("all") is True:
            targets = [token for token in Api.sessions if token != current]
        elif body.get("id"):
            targets = [token for token, row in Api.sessions.items() if row["id"] == body["id"]]
        else:
            self.reply(400, failure("auth_sessions", "invalid_request", "id or all is required"))
            return
        for token in targets:
            Api.sessions.pop(token, None)
        cookies = []
        if current in targets:
            cookies = [f"{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
                       f"{CSRF_COOKIE}=; SameSite=Strict; Path=/; Max-Age=0"]
        self.reply(200, {"schema_version": 1, "status": "revoked",
                         "revoked_sessions": len(targets)}, cookies=cookies)

    def auth_password(self, session, body: dict):
        if body.get("current_password") != Api.password:
            self.reply(400, failure("auth_password", "invalid_password",
                                    "current password is incorrect"))
            return
        new = str(body.get("new_password", ""))
        if len(new) < 15:
            self.reply(400, failure("auth_password", "password_too_short",
                                    "password must be at least 15 characters"))
            return
        Api.password = new
        current = self.cookie(SESSION_COOKIE)
        revoked = 0
        for token in list(Api.sessions):
            if token != current:
                Api.sessions.pop(token, None)
                revoked += 1
        self.reply(200, {"schema_version": 1, "status": "updated",
                         "revoked_sessions": revoked})

    # ---- GET ----
    def do_GET(self):
        parsed = urlparse(self.path)
        path = parsed.path
        query = parse_qs(parsed.query)
        if path.startswith("/responsive-frame"):
            self.responsive_frame(query)
            return
        if path == "/healthz":
            self.reply(200, health())
            return
        if path.startswith("/api/"):
            self.api_get(path, query)
            return
        self.static(path, query)

    def responsive_frame(self, query):
        try:
            width = int(query.get("width", ["500"])[0])
        except ValueError:
            width = 0
        if width < 320 or width > 500:
            self.send_error(400)
            return
        body = ("<!doctype html><meta charset='utf-8'><style>html,body{margin:0;background:#fff}"
                f"iframe{{width:{width}px;height:900px;border:0}}</style>"
                f"<iframe src='/overview' title='responsive {width}px'></iframe>").encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def static(self, path: str, query):
        root = DIST.resolve()
        target = (DIST / path.lstrip("/")).resolve()
        if root not in target.parents and target != root:
            target = DIST / "index.html"
        if not target.is_file():
            target = DIST / "index.html"
        data = target.read_bytes()
        mime = {".html": "text/html; charset=utf-8", ".js": "text/javascript",
                ".css": "text/css", ".wasm": "application/wasm",
                ".svg": "image/svg+xml", ".png": "image/png"}.get(
                    target.suffix, "application/octet-stream")
        fixture = query.get("fixture", [None])[0]
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Cache-Control", "no-store")
        if target.suffix == ".html" and fixture:
            if fixture == "clear":
                self.send_header("Set-Cookie", f"{MODE_COOKIE}=; Path=/; Max-Age=0")
            else:
                self.send_header("Set-Cookie", f"{MODE_COOKIE}={fixture}; Path=/; Max-Age=3600")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def api_get(self, path: str, query: dict):
        if path == "/api/v1/auth/status":
            self.reply(200, Api.auth_status(self.session() is not None))
            return
        if path == "/api/v1/auth/session":
            session = self.session()
            if session is None:
                self.reply(401, auth_failure("unauthorized", "valid Bearer token required"))
                return
            self.reply(200, self.auth_session_info(session))
            return
        session = self.authorize(path, unsafe=False)
        if session is None:
            return
        if self.error_mode():
            return
        mode = self.mode()
        if path == "/api/v1/status":
            self.reply(200, status_doc())
            return
        if path == "/api/v1/auth/sessions":
            self.reply(200, self.auth_sessions(session))
            return
        if path == "/api/v1/proxy/status":
            doc = proxy_status()
            if mode == "empty":
                doc["subscriptions"] = []
                doc["recent_decisions"] = []
                doc["nodes"] = 0
                doc["tcp_sessions"] = 0
                doc["udp_sessions"] = 0
            self.reply(200, doc)
            return
        if path == "/api/v1/proxy/groups":
            doc = groups_doc()
            if mode == "empty":
                doc["groups"] = []
            self.reply(200, doc)
            return
        if path == "/api/v1/proxy/diagnostics":
            self.reply(200, {"schema_version": 1, "redacted": True, "generation": 3,
                             "running": True, "decisions_evicted": 3,
                             "recent_decisions": proxy_status()["recent_decisions"],
                             "endpoint_cache": proxy_status()["endpoint_cache"]})
            return
        if path == "/api/v1/proxy/subscriptions":
            doc = subscriptions_doc()
            if mode == "empty":
                doc["subscriptions"] = []
            self.reply(200, doc)
            return
        if path == "/api/v1/wan/status":
            self.reply(200, wan_status())
            return
        if path == "/api/v1/wan/config":
            self.reply(200, wan_config_doc())
            return
        if path == "/api/v1/wan/apply":
            self.reply(200, Api.wan_apply)
            return
        if path == "/api/v1/network/interfaces":
            doc = interfaces()
            if mode == "empty":
                doc["interfaces"] = []
            self.reply(200, doc)
            return
        match = re.fullmatch(r"/api/v1/network/interfaces/([^/]+)/config", path)
        if match:
            config = interface_config(match.group(1))
            if config is None:
                self.reply(404, failure("network_observe", "interface_not_found",
                                        "interface not found"))
                return
            self.reply(200, config)
            return
        if path == "/api/v1/operations":
            if "idempotency_key" in query and "limit" in query:
                self.reply(400, failure("request_query", "invalid_query",
                                        "idempotency_key and limit cannot be combined",
                                        outcome="invalid_query"))
                return
            if "idempotency_key" in query:
                key = query["idempotency_key"][0]
                op_id = Api.idempotency.get(key)
                if op_id is None or op_id not in Api.operations:
                    self.reply(404, failure(
                        "operation_lookup", "operation_not_found",
                        "no operation is bound to this idempotency key; this does not prove it was never executed",
                        outcome="operation_not_found"))
                    return
                self.reply(200, Api.operations[op_id])
                return
            limit = 20
            if "limit" in query:
                try:
                    limit = int(query["limit"][0])
                except ValueError:
                    limit = 0
                if not 1 <= limit <= 200:
                    self.reply(400, failure("operation_list", "invalid_request",
                                            "limit must be 1..=200", outcome="invalid_request"))
                    return
            rows = [operation_row(op) for op in Api.operations_list()]
            if mode == "empty":
                rows = []
            self.reply(200, {"schema_version": 1, "captured_at": now_iso(),
                             "source_revision": SOURCE_REVISION, "operations": rows[:limit],
                             "limit": limit, "total": len(rows)})
            return
        match = re.fullmatch(r"/api/v1/operations/([^/]+)", path)
        if match:
            op = Api.operations.get(match.group(1))
            if op is None:
                self.reply(404, failure(
                    "operation_lookup", "operation_not_found",
                    "operation not found; this does not prove it was never executed",
                    outcome="operation_not_found"))
                return
            self.reply(200, op)
            return
        if path == "/api/v1/lan/status":
            self.reply(200, lan_status(Api.lan_state, Api.lan_reason))
            return
        if path == "/api/v1/lan/config":
            self.reply(200, lan_config())
            return
        if path == "/api/v1/lan/leases":
            doc = lan_leases()
            if mode == "empty":
                doc["leases"] = []
                doc["summary"] = {"capacity": 191, "offered": 0, "bound": 0,
                                  "quarantined": 0, "free": 191}
            self.reply(200, doc)
            return
        if path == "/api/v1/lan/tcx-order":
            self.reply(200, {"schema_version": 1, "tcx_order": Api.tcx_order})
            return
        if path == "/api/v1/lan/tcx-chains":
            self.reply(200, tcx_chains())
            return
        if path == "/api/v1/observability/series":
            raw = query.get("window", ["300"])[0]
            window = parse_window(raw)
            if window is None:
                self.reply(400, failure("observability_window", "invalid_window",
                                        "window must be seconds or a duration such as 5m or 1h"))
                return
            if window > MAX_SERIES_WINDOW:
                self.reply(400, failure("observability_window", "window_too_large",
                                        "window exceeds the sampler retention"))
                return
            self.reply(200, series_doc(window, sampler_off=mode == "sampler_off"))
            return
        if path == "/api/v1/observability/overview":
            self.reply(200, overview_doc())
            return
        if path == "/api/v1/observability/routes":
            destination = (query.get("destination", [""])[0] or "").strip() or None
            source = (query.get("source", [""])[0] or "").strip() or None
            if source and not destination:
                self.reply(400, failure("observability_routes", "invalid_query",
                                        "source requires destination"))
                return
            for value in (destination, source):
                if value and not valid_ip(value):
                    self.reply(400, failure("observability_routes", "invalid_query",
                                            "destination must be an IPv4 or IPv6 address"))
                    return
            if destination and source and (":" in destination) != (":" in source):
                self.reply(400, failure("observability_routes", "invalid_query",
                                        "source and destination address families differ"))
                return
            self.reply(200, routes_doc(destination, source))
            return
        if path == "/api/v1/observability/stream":
            self.stream(mode)
            return
        if path == "/api/v1/governance/maintenance":
            self.reply(200, maintenance_doc(list(Api.maintenance)))
            return
        self.reply(404, failure("http_route", "not_found", "no such API route"))

    def stream(self, mode: str):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        events = []
        if mode == "sampler_off":
            events = [{"schema_version": 1,
                       "unobserved": {"field": "sampler", "reason": "sampler_not_started"},
                       "reason": "sampler_not_started"}]
        else:
            events = [snapshot_doc(sequence) for sequence in (11, 12)]
        for index, event in enumerate(events):
            payload = (f"event: snapshot\nid: {index + 1}\nretry: 5000\n"
                       f"data: {json.dumps(event, ensure_ascii=False)}\n\n")
            try:
                self.wfile.write(payload.encode("utf-8"))
                self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError):
                return
            if index + 1 < len(events):
                time.sleep(0.3)

    # ---- POST / PUT ----
    def do_POST(self):
        parsed = urlparse(self.path)
        path = parsed.path
        raw = self.body()
        if raw is None:
            self.reply(400, failure("request_json", "invalid_json", "invalid JSON body"))
            return
        if path in ("/api/v1/auth/login", "/api/v1/auth/bootstrap"):
            if not self.origin_ok():
                Api.csrf_failures += 1
                self.reply(403, auth_failure("origin_invalid", "request origin is not allowed",
                                             stage="auth_csrf"))
                return
            if path.endswith("/bootstrap"):
                self.auth_bootstrap(raw)
            else:
                self.auth_login(raw)
            return
        session = self.authorize(path, unsafe=True)
        if session is None:
            return
        if path == "/api/v1/auth/logout":
            self.auth_logout(session)
            return
        if self.error_mode():
            return
        if path == "/api/v1/auth/sessions/revoke":
            self.auth_sessions_revoke(session, raw)
            return
        if path == "/api/v1/auth/password":
            self.auth_password(session, raw)
            return
        if path == "/api/v1/auth/totp/setup":
            if Api.totp_enabled:
                self.reply(409, failure("auth_totp", "totp_already_enabled",
                                        "TOTP is already enabled"))
                return
            Api.totp_secret = "JBSWY3DPEHPK3PXP"
            self.reply(200, {"schema_version": 1, "secret": Api.totp_secret,
                             "otpauth_uri": "otpauth://totp/loimi:admin?secret=JBSWY3DPEHPK3PXP&issuer=loimi"})
            return
        if path == "/api/v1/auth/totp/confirm":
            if str(raw.get("code", "")) != "123456":
                self.reply(401, failure("auth_totp", "invalid_code", "invalid TOTP code"))
                return
            Api.totp_enabled = True
            self.reply(200, {"schema_version": 1, "status": "enabled",
                             "recovery_codes": ["aaaa-bbbb-cccc", "dddd-eeee-ffff"]})
            return
        if path == "/api/v1/auth/totp/disable":
            if raw.get("password") != Api.password or str(raw.get("code", "")) != "123456":
                self.reply(401, failure("auth_totp", "invalid_credentials",
                                        "password or TOTP code is incorrect"))
                return
            Api.totp_enabled = False
            self.reply(200, {"schema_version": 1, "status": "disabled"})
            return
        if path == "/api/v1/proxy/check":
            name = str(raw.get("name", "")).strip()
            network = raw.get("network")
            if network not in ("tcp", "udp") or not name or "\n" in name:
                self.reply(400, failure("proxy_check", "invalid_request", "invalid check request"))
                return
            if name == "离线节点":
                self.reply(409, failure("proxy_check", "check_unavailable", "check unavailable"))
                return
            self.reply(200, {"network": network, "ok": True})
            return
        if path == "/api/v1/proxy/groups/select":
            expected = raw.get("expected_revision")
            if self.mode() == "conflict" or expected != Api.groups_revision:
                self.reply(409, failure("proxy_select", "revision_conflict",
                                        "group revision changed"))
                return
            group = str(raw.get("group", ""))
            member = raw.get("member")
            known = {row["group"]: row["members"] for row in groups_doc()["groups"]}
            if group not in known or (member is not None and member not in known[group]):
                self.reply(400, failure("proxy_select", "invalid_request",
                                        "invalid subscription, group or member"))
                return
            if member is not None:
                Api.selected = member
            Api.groups_revision += 1
            Api.select_calls.append(dict(raw))
            self.reply(200, groups_doc())
            return
        if path in ("/api/v1/proxy/reload", "/api/v1/proxy/pause", "/api/v1/proxy/resume"):
            if self.mode() == "conflict":
                self.reply(409, failure("proxy_control", "proxy_busy", "proxy busy"))
                return
            self.reply(200, proxy_status())
            return
        if path == "/api/v1/proxy/subscriptions/put":
            if self.mode() == "conflict" or raw.get("expected_revision") != Api.sub_revision:
                self.reply(409, failure("subscription_config", "revision_conflict",
                                        "configuration revision changed"))
                return
            name = str(raw.get("name", "")).strip()
            fragment = raw.get("fragment")
            if not name or not isinstance(fragment, str) or not fragment.strip():
                self.reply(400, failure("subscription_config", "invalid_request",
                                        "invalid subscription change"))
                return
            if name not in Api.sub_names:
                Api.sub_names.append(name)
            Api.sub_counter += 1
            Api.sub_revision = f"{Api.sub_counter:064x}"
            Api.sub_posts.append(dict(raw))
            self.reply(200, subscriptions_doc())
            return
        if path == "/api/v1/proxy/subscriptions/delete":
            if self.mode() == "conflict" or raw.get("expected_revision") != Api.sub_revision:
                self.reply(409, failure("subscription_config", "revision_conflict",
                                        "configuration revision changed"))
                return
            name = raw.get("name")
            if name not in Api.sub_names:
                self.reply(400, failure("subscription_config", "invalid_request",
                                        "invalid subscription change"))
                return
            Api.sub_names = [item for item in Api.sub_names if item != name]
            Api.sub_counter += 1
            Api.sub_revision = f"{Api.sub_counter:064x}"
            Api.sub_posts.append(dict(raw))
            self.reply(200, subscriptions_doc())
            return
        if path == "/api/v1/proxy/subscriptions/refresh":
            name = raw.get("name")
            if not isinstance(name, str) or name not in Api.sub_names:
                self.reply(400, failure("proxy_refresh", "invalid_request",
                                        "invalid subscription name"))
                return
            self.reply(200, {"schema_version": 1, "status": "queued"})
            return
        match = re.fullmatch(r"/api/v1/network/interfaces/([^/]+)/plan", path)
        if match:
            self.plan(match.group(1), raw)
            return
        match = re.fullmatch(r"/api/v1/network/interfaces/([^/]+)/apply", path)
        if match:
            self.apply(match.group(1), raw)
            return
        if path == "/api/v1/network/reconcile":
            Api.reconcile_calls += 1
            Api.reconcile_bodies.append(dict(raw))
            confirm = raw.get("confirm_irreversible") is True
            named = raw.get("confirm_interfaces") or []
            if not isinstance(named, list):
                self.reply(400, failure("network_config", "invalid_input",
                                        "confirm_interfaces must be a list"))
                return
            known = {item["interface_id"] for item in (interface_config(i) for i in
                     ("if-lo", "if-eth0", "if-eth1")) if item is not None}
            unknown = [item for item in named if item not in known]
            if unknown:
                self.reply(400, failure("network_config", "invalid_input",
                                        "confirm_interfaces names unknown interface"))
                return
            # Per-interface confirmation: one confirmed interface never vouches
            # for another. If eth0's desired admin_state is down (the admin_down
            # action), an unconfirmed reconcile reports a named failed operation
            # with zero kernel writes instead of refusing the whole batch.
            operations = []
            failures = []
            config = interface_config("if-eth0")
            needs = config is not None and config["desired"]["admin_state"] == "down"
            if needs and not confirm and "if-eth0" not in named:
                failed = operation("failed", "op-reconcile-if-eth0-1", "reconcile",
                                   created_at=now_iso())
                failed["target"] = {"id": "if-eth0", "name": "eth0", "index": 2}
                failed["error"] = {"kind": "irreversible_unconfirmed",
                                    "message": "if-eth0 has an irreversible step that was not confirmed"}
                failed["effects"] = {"applied": {"status": "not_started"},
                                     "actual": {"status": "not_started"}}
                operations.append(failed)
                failures.append({"interface_id": "if-eth0",
                                 "error": failed["error"]})
            self.reply(200, {"schema_version": 1, "captured_at": now_iso(),
                             "source_revision": SOURCE_REVISION,
                             "operations": operations, "failures": failures})
            return
        if path == "/api/v1/dns/resolve":
            self.dns_resolve(raw)
            return
        if path == "/api/v1/lan/start":
            if Api.lan_state == "运行中":
                self.reply(409, failure("lan_start", "already_started",
                                        "LAN slice is already running"))
                return
            Api.lan_state, Api.lan_reason = "运行中", "lan_running"
            self.reply(200, lan_status())
            return
        if path == "/api/v1/lan/stop":
            if Api.lan_state != "运行中":
                self.reply(409, failure("lan_stop", "already_stopping",
                                        "LAN slice is already stopped"))
                return
            Api.lan_state, Api.lan_reason = "已停用", "lan_stopped"
            self.reply(200, lan_status(Api.lan_state, Api.lan_reason))
            return
        if path == "/api/v1/wan/apply":
            if self.mode() == "conflict":
                self.reply(409, failure("wan_apply", "revision_conflict",
                                        "WAN configuration changed; reload before saving"))
                return
            try:
                config, password = apply_wan_update(
                    raw, Api.wan_config, Api.wan_password)
            except WanError as error:
                self.reply(400, failure("config_wan", "invalid_request", str(error)))
                return
            Api.wan_config, Api.wan_password = config, password
            Api.wan_apply = {"schema_version": 1, "operation_id": 1, "status": "applied"}
            self.reply(202, Api.wan_apply)
            return
        if path == "/api/v1/governance/maintenance":
            self.maintenance(raw)
            return
        self.reply(404, failure("http_route", "not_found", "no such API route"))

    def do_PUT(self):
        parsed = urlparse(self.path)
        path = parsed.path
        raw = self.body()
        if raw is None:
            self.reply(400, failure("request_json", "invalid_json", "invalid JSON body"))
            return
        session = self.authorize(path, unsafe=True)
        if session is None:
            return
        if self.error_mode():
            return
        if path == "/api/v1/lan/tcx-order":
            if self.mode() == "conflict" or raw.get("expected") != Api.tcx_order:
                self.reply(409, failure("tcx_order", "revision_conflict",
                                        "TCX order changed; reload before saving"))
                return
            order = raw.get("tcx_order")
            if order not in ("first", "last"):
                self.reply(400, failure("tcx_order", "invalid_request",
                                        "invalid TCX order"))
                return
            Api.tcx_order = order
            self.reply(200, {"schema_version": 1, "tcx_order": Api.tcx_order})
            return
        if path == "/api/v1/lan/tcx-chains":
            chain = next((c for c in Api.tcx_chains
                          if c["interface"] == raw.get("interface")
                          and c["direction"] == raw.get("direction")), None)
            if chain is None:
                self.reply(400, failure("tcx_chains", "invalid_request",
                                        "invalid TCX chain or position"))
                return
            if self.mode() == "conflict" or raw.get("revision") != chain["revision"]:
                self.reply(409, failure("tcx_chains", "revision_conflict",
                                        "TCX chain changed; reload before moving"))
                return
            position = raw.get("position")
            if not isinstance(position, int) or not 0 <= position < len(chain["entries"]):
                self.reply(400, failure("tcx_chains", "invalid_request",
                                        "invalid TCX chain or position"))
                return
            entry = chain["entries"].pop(position)
            chain["entries"].append(entry)
            chain["revision"] = str(int(chain["revision"]) + 1)
            self.reply(200, tcx_chains())
            return
        if path == "/api/v1/wan/config":
            if self.mode() == "conflict":
                self.reply(409, failure("wan_conflict", "revision_conflict",
                                        "WAN configuration changed; reload before saving"))
                return
            try:
                config, password = apply_wan_update(
                    raw, Api.wan_config, Api.wan_password)
            except WanError as error:
                self.reply(400, failure("config_wan", "invalid_request", str(error)))
                return
            Api.wan_config, Api.wan_password = config, password
            self.reply(200, wan_config_doc())
            return
        match = re.fullmatch(r"/api/v1/network/interfaces/([^/]+)/config", path)
        if match:
            if self.mode() == "conflict":
                self.reply(409, failure("network_cas", "revision_conflict",
                                        "expected net-7, current net-8",
                                        details={"expected_revision": raw.get("expected_revision"),
                                                 "current_revision": "net-8"}))
                return
            config = interface_config(match.group(1))
            if config is None:
                self.reply(404, failure("network_observe", "interface_not_found",
                                        "interface not found"))
                return
            self.reply(200, config)
            return
        self.reply(404, failure("http_route", "not_found", "no such API route"))

    # ---- write handlers ----
    def plan(self, interface_id: str, body: dict):
        Api.plan_calls += 1
        if body.get("interface_id") != interface_id:
            self.reply(400, failure("network_plan", "invalid_request",
                                    "interface_id does not match path"))
            return
        if interface_id not in ("if-eth0", "if-eth1", "if-lo"):
            self.reply(404, failure("network_observe", "interface_not_found",
                                    "interface not found"))
            return
        expected = body.get("expected_revision")
        if self.mode() == "conflict" or expected != "net-7":
            current = interface_config(interface_id)
            self.reply(409, failure("network_cas", "revision_conflict",
                                    "expected net-7, current net-8",
                                    details={"expected_revision": expected,
                                             "current_revision": "net-8",
                                             "current": current}))
            return
        change = body.get("change")
        if not isinstance(change, dict) or change.get("action") not in (
                "admin_up", "admin_down", "ipv4_add", "ipv4_replace"):
            self.reply(410, failure("network_plan", "invalid_request", "invalid change request"))
            return
        action = change["action"]
        if action == "ipv4_add" and not isinstance(change.get("ipv4"), dict):
            self.reply(410, failure("network_plan", "invalid_request",
                                    "IPv4 action requires ipv4"))
            return
        if action == "ipv4_replace" and (not isinstance(change.get("ipv4"), dict)
                                         or not isinstance(change.get("replace_target"), dict)):
            self.reply(410, failure("network_plan", "invalid_request",
                                    "IPv4 replace requires ipv4 and replace_target"))
            return
        irreversible = action in ("admin_down", "ipv4_replace")
        steps = [{"id": "persist-desired", "title": "持久化 desired", "irreversible": False},
                 {"id": "set-admin", "title": "设置管理状态", "irreversible": irreversible},
                 {"id": "readback", "title": "读回内核状态", "irreversible": False}]
        if action.startswith("ipv4"):
            steps = [{"id": "persist-desired", "title": "持久化 desired", "irreversible": False},
                     {"id": "ensure-address", "title": "安装 IPv4 地址", "irreversible": False},
                     {"id": "remove-replaced", "title": "移除被替换地址", "irreversible": irreversible},
                     {"id": "readback", "title": "读回内核状态", "irreversible": False}]
        points = []
        if action == "admin_down":
            points.append({"step_id": "set-admin",
                           "description": "停用接口会中断该接口上的现有通信"})
        if action == "ipv4_replace":
            points.append({"step_id": "remove-replaced",
                           "description": "被替换的旧地址会从内核移除"})
        plan_id = f"plan-{Api.plan_calls}"
        # `stale_plan` models a plan past its advisory 5-minute window: it is
        # still applicable, because apply re-observes and recomputes steps.
        stale = self.mode() == "stale_plan"
        validity = {
            "expires_at": "2020-01-01T00:00:00Z" if stale else "2099-12-31T23:59:59Z",
            "advisory": True,
            "preconditions": ["revision 精确匹配"],
        }
        warnings = ["补偿只尝试恢复观察到的旧状态，不承诺自动回滚"]
        if stale:
            warnings.append("计划超过建议有效期（300 秒）：应用时会重新观察接口并按最新状态重算步骤")
        issued = {
            "schema_version": 1, "captured_at": now_iso(),
            "source_revision": SOURCE_REVISION, "plan_id": plan_id,
            "plan_hash": f"fixture-hash-{plan_id}", "interface_id": interface_id,
            "expected_revision": "net-7", "change": change,
            "steps": steps, "irreversible_points": points,
            "impact": {"scope": "single-interface", "affected": [interface_id],
                       "management_loss_risk": "none",
                       "evidence": "management_listen_address_not_observed_on_interface"},
            "self_lock": {"blocked": False,
                          "reason": "management_listen_address_not_observed_on_interface",
                          "alternative_path": None},
            "expected_revisions": ["net-7"],
            "validity": validity,
            "compensation": "失败时尝试恢复旧管理状态与地址，并再次 readback",
            "warnings": warnings,
        }
        Api.plans[plan_id] = issued
        Api.plan_points[plan_id] = bool(points)
        self.reply(200, issued)

    def apply(self, interface_id: str, body: dict):
        Api.apply_bodies.append(dict(body))
        plan_id = body.get("plan_id")
        if self.mode() == "conflict":
            self.reply(409, failure("network_apply", "revision_conflict",
                                    "expected net-7, current net-8",
                                    details={"expected_revision": body.get("expected_revision"),
                                             "current_revision": "net-8"}))
            return
        plan = Api.plans.get(plan_id)
        if plan is None:
            self.reply(409, failure("network_apply", "plan_not_found",
                                    "plan not found; replan before applying"))
            return
        if plan["interface_id"] != interface_id:
            self.reply(400, failure("network_apply", "invalid_request",
                                    "plan does not belong to this interface"))
            return
        if body.get("expected_revision") not in (None, plan["expected_revision"]):
            self.reply(409, failure("network_apply", "revision_conflict",
                                    "expected_revision does not match plan",
                                    details={"expected_revision": body.get("expected_revision"),
                                             "current_revision": "net-7"}))
            return
        if Api.plan_points.get(plan_id) and body.get("confirm_irreversible") is not True:
            self.reply(409, failure("network_apply", "irreversible_unconfirmed",
                                    "plan declares irreversible points and was not confirmed"))
            return
        key = str(body.get("idempotency_key", ""))
        if not key:
            self.reply(400, failure("network_apply", "invalid_request",
                                    "idempotency_key is required"))
            return
        if key in Api.idempotency:
            self.reply(200, Api.operations[Api.idempotency[key]])
            return
        op_id = f"op-applied-{len(Api.applies) + 1}"
        op = operation("applied", op_id, plan["change"]["action"], change=plan["change"],
                       idem=key, created_at=now_iso())
        op["plan_id"] = plan_id
        # A stale plan is re-observed; the applied operation carries the notice.
        if self.mode() == "stale_plan":
            op["warnings"] = ["计划超过建议有效期（300 秒）：已重新观察接口并按最新状态重算步骤"]
        Api.operations[op_id] = op
        Api.idempotency[key] = op_id
        Api.applies.append({"plan_id": plan_id, "interface_id": interface_id,
                            "idempotency_key": key, "body": dict(body)})
        self.reply(200, op)

    def dns_resolve(self, body: dict):
        Api.dns_queries += 1
        name = str(body.get("name", "")).strip()
        record_type = body.get("record_type")
        if not name or record_type not in ("A", "AAAA"):
            self.reply(400, failure("dns_query", "invalid_request",
                                    "record_type must be A or AAAA and name is required"))
            return
        if name == "fail.example":
            self.reply(502, failure("dns_upstream", "timeout",
                                    "no upstream answered the query"))
            return
        address = "192.0.2.53" if record_type == "A" else "2001:db8::53"
        self.reply(200, {
            "schema_version": 1, "name": name, "record_type": record_type,
            "answers": [{"address": address, "ttl": 30}],
            "upstream": "192.0.2.53:53", "elapsed_ms": 12,
            "captured_at": now_iso(), "source_revision": SOURCE_REVISION,
            "outcome": "noerror", "error": None, "source": "upstream",
            "attempts": [{"upstream": "192.0.2.53:53", "outcome": "noerror",
                          "elapsed_ms": 12}],
        })

    def maintenance(self, body: dict):
        op = body.get("op")
        windows = Api.maintenance
        now = now_secs()
        if op == "status":
            self.reply(200, maintenance_doc(list(windows)))
            return
        if op == "request":
            line = body.get("line")
            cost = body.get("cost_cents")
            if not isinstance(line, int) or line <= 0 or not isinstance(cost, int) \
                    or cost < 0 or cost > 1000:
                self.reply(400, failure("maintenance", "invalid_request",
                                        "invalid maintenance request or transition"))
                return
            if any(w["line"] == line and w["phase"] in ("requested", "confirmed")
                   for w in windows):
                self.reply(409, failure("maintenance", "line_busy",
                                        "line busy or maintenance limit reached"))
                return
            win_id = max((w["id"] for w in windows), default=0) + 1
            window = maintenance_window(win_id, line, "requested", cost, now)
            windows.append(window)
            self.reply(200, maintenance_doc([window]))
            return
        if op in ("confirm", "complete", "cancel"):
            win_id = body.get("id", body.get("window_id"))
            window = next((w for w in windows if w["id"] == win_id), None)
            if window is None:
                self.reply(400, failure("maintenance", "invalid_request",
                                        "invalid maintenance request or transition"))
                return
            if op == "confirm":
                if window["phase"] != "requested" or body.get("authorized") is not True:
                    self.reply(400, failure("maintenance", "invalid_request",
                                            "invalid maintenance request or transition"))
                    return
                window["confirmed_at"] = now
                window["phase"] = "confirmed"
            elif op == "complete":
                if window["phase"] != "confirmed":
                    self.reply(400, failure("maintenance", "invalid_request",
                                            "invalid maintenance request or transition"))
                    return
                window["address"] = body.get("address", "unknown")
                window["phase"] = "succeeded" if body.get("success") is True else "failed"
            else:
                if window["phase"] not in ("requested", "confirmed"):
                    self.reply(400, failure("maintenance", "invalid_request",
                                            "invalid maintenance request or transition"))
                    return
                window["phase"] = "cancelled"
            window["at"] = now
            window["history"].append({"phase": window["phase"], "at": now})
            self.reply(200, maintenance_doc([window]))
            return
        self.reply(400, failure("maintenance", "unsupported_operation",
                                "unsupported operation"))


# ---- helpers used by the handler and the gate -----------------------------

def valid_ip(value: str) -> bool:
    import ipaddress
    try:
        ipaddress.ip_address(value)
    except ValueError:
        return False
    return True


def parse_window(raw: str):
    text = str(raw).strip().lower()
    if text.isdigit():
        value = int(text)
        return value if value > 0 else None
    match = re.fullmatch(r"(\d+)([smh])", text)
    if not match:
        return None
    value = int(match.group(1))
    return value * {"s": 1, "m": 60, "h": 3600}[match.group(2)]


def start_server():
    """Start the fixture on an ephemeral loopback port; returns the server."""
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


if __name__ == "__main__":
    srv = start_server()
    print(f"fixture gateway on http://127.0.0.1:{srv.server_port}")
    try:
        while True:
            time.sleep(1)
    except KeyboardInterrupt:
        srv.shutdown()
