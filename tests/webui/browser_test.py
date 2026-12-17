#!/usr/bin/env python3
"""Real-browser acceptance for the public WebUI against a contract-shaped API.

Run through `make webui-browser-test`. Requires Selenium 4 and a driven browser:
Firefox or Chrome, selected with LOIMI_WEBUI_BROWSER_KIND (default: whichever
this host can drive).
No production API credentials or host inventory are used.

The report written to `webui/artifacts/browser-report.json` is validated by
`report.validate_report` before it is accepted: a report that does not bind this
run's identity, time window, driven browser/Selenium versions and built bundle
is a failure, not a stale artifact.
"""
from __future__ import annotations

import json
import os
from datetime import datetime, timezone
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

import selenium
from selenium import webdriver
from selenium.webdriver.chrome.options import Options as ChromeOptions
from selenium.webdriver.chrome.service import Service as ChromeService
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.firefox.options import Options as FirefoxOptions
from selenium.webdriver.firefox.service import Service as FirefoxService
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

import report

ROOT = Path(__file__).resolve().parents[2]
DIST = ROOT / "webui/dist"
OUT = ROOT / "webui/artifacts"
CAPTURED = "2026-12-08T12:00:00Z"
REVISION = "loimi-0.1.0"
# Token values from webui/design-tokens.json, resolved through light-dark().
DARK_CANVAS = "rgb(20, 22, 25)"
LIGHT_CANVAS = "rgb(245, 247, 250)"
DARK_TEXT = "rgb(237, 239, 242)"
LIGHT_TEXT = "rgb(20, 23, 27)"
ELAPSED = re.compile(r"已等待 [1-9]\d* 秒 / 上限 10 秒")
SELENIUM_CACHE = Path.home() / ".cache/selenium"
# A real idempotency key is "idem-" + 16 hex + 12 hex = 33 characters. The
# `partial` fixture store charges an entry its name *and* its value and refuses
# anything whose total exceeds this, which is what a store that is nearly full
# does. The page's probe and its lock are two slots of the same length, so the
# probe's answer is only about the lock when that length is equal: a shorter probe
# name is refused one char later than the lock, and a store with exactly that much
# room left answers Ready and then fails the write that matters.
IDEMPOTENCY_KEY_LENGTH = len("idem-") + 16 + 12
UNRESOLVED_KEY_SLOT = "loimi.unresolved_key"
# The LAN unknown-outcome lock's slot. It holds no secret: the stage, the kind, the
# verb this page sent and the observation it was sent against — the four facts a
# refreshed document needs to come back locked and to compare the exit read.
LAN_UNKNOWN_SLOT = "loimi.lan_unknown"
# The throwaway slot the page's storage probe writes. It must be a different slot
# of the same length: the probe removes what it writes, so sharing the lock's slot
# would let a healthy render delete a lock a crashed page left behind.
STORAGE_PROBE_SLOT = "loimi.storage-canary"
# What one unresolved-key entry costs this fixture: name plus value.
KEY_ENTRY_COST = len(UNRESOLVED_KEY_SLOT) + IDEMPOTENCY_KEY_LENGTH
# One character short of a key entry: the key-length write is refused, the
# one-byte fallback the page probes with is not, and the short credential fits.
PARTIAL_QUOTA_LIMIT = KEY_ENTRY_COST - 1
# The refusal the page names its storage state with, per broken-store mode.
STORAGE_STATE = {"missing": "storage_unavailable",
                 "unwritable": "storage_unwritable",
                 "partial": "storage_partial"}


def _cached(pattern: str, override: str | None) -> str | None:
    """Selenium Manager's cache, or an explicit override, or nothing."""
    if override:
        return override
    return str(next(SELENIUM_CACHE.glob(pattern), "") or "") or None


def start_driver():
    """Return (driver, browser kind, binary path, driver path) for the requested browser.

    Selection: LOIMI_WEBUI_BROWSER_KIND=firefox|chrome, else LOIMI_WEBUI_BROWSER
    (which may still be a Firefox binary path), else whichever browser this host
    can actually drive.
    """
    requested = os.environ.get("LOIMI_WEBUI_BROWSER_KIND") or os.environ.get("LOIMI_WEBUI_BROWSER")
    legacy_binary = requested if requested and "/" in requested else None
    kind = "firefox" if legacy_binary else requested
    chrome_binary = _cached("chrome/linux64/*/chrome", os.environ.get("LOIMI_WEBUI_CHROME"))
    chrome_driver = _cached("chromedriver/linux64/*/chromedriver", os.environ.get("LOIMI_WEBUI_CHROMEDRIVER")) \
        or shutil.which("chromedriver")
    firefox_driver_path = shutil.which("geckodriver")
    if kind is None:
        kind = "firefox" if firefox_driver_path else "chrome" if chrome_binary and chrome_driver else "firefox"
    if kind == "firefox":
        options = FirefoxOptions()
        options.add_argument("-headless")
        binary = legacy_binary or os.environ.get("LOIMI_WEBUI_FIREFOX", "/opt/firefox-nightly/firefox")
        if Path(binary).exists():
            options.binary_location = binary
        service = FirefoxService(executable_path=firefox_driver_path) if firefox_driver_path else FirefoxService()
        return webdriver.Firefox(options=options, service=service), kind, str(binary), firefox_driver_path or "selenium-manager"
    if kind == "chrome":
        if not chrome_binary:
            raise SystemExit("no Chrome binary: set LOIMI_WEBUI_CHROME or populate ~/.cache/selenium/chrome")
        if not chrome_driver:
            raise SystemExit("no chromedriver: set LOIMI_WEBUI_CHROMEDRIVER or populate ~/.cache/selenium/chromedriver")
        options = ChromeOptions()
        options.binary_location = chrome_binary
        for flag in ("--headless=new", "--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu"):
            options.add_argument(flag)
        return webdriver.Chrome(options=options, service=ChromeService(executable_path=chrome_driver)), kind, chrome_binary, chrome_driver
    raise SystemExit(f"browser kind must be firefox or chrome, not {requested!r}")


def status():
    return {"schema_version": 1, "version": "0.1.0", "captured_at": CAPTURED,
            "source_revision": REVISION, "components": [
                {"id": "gateway", "name": "gateway", "state": "运行中", "reason": "management_api_serving", "observed_at": CAPTURED},
                {"id": "network", "name": "network", "state": "降级", "reason": "interface_inventory_observed", "observed_at": CAPTURED},
                {"id": "dns", "name": "dns", "state": "未知", "reason": "no_query_observed", "observed_at": CAPTURED}]}


def interfaces():
    return {"schema_version": 1, "captured_at": CAPTURED, "source_revision": REVISION,
            "interfaces": [
                {"id": "if-lo", "name": "lo", "index": 1, "kind": "loopback", "state": None,
                 "link_state": "unknown", "carrier": None, "mac": None, "mtu": 65536,
                 "addresses": [{"family": "inet", "address": "127.0.0.1", "prefixlen": 8, "scope": "host"}],
                 "observed_at": CAPTURED},
                {"id": "if-eth0", "name": "eth0", "index": 2, "kind": "ethernet", "state": None,
                 "link_state": "up", "carrier": True, "mac": "02:00:00:00:00:02", "mtu": 1500,
                 "addresses": [{"family": "inet", "address": "192.0.2.2", "prefixlen": 24, "scope": "global"},
                               {"family": "inet6", "address": "2001:db8::2", "prefixlen": 64, "scope": "global"}],
                 "observed_at": CAPTURED}]}


# data-contract.md §R3: the closed L1 vocabulary. A lease state is an L2 value and
# must never be presented as one of these words.
L1_WORDS = ("运行中", "已停用", "降级", "需恢复", "未知", "未安装", "不支持",
            "暂不可用", "设计未实现", "尚未核查", "交接中", "等待批准")
LAN_CAPTURED = "2026-12-10T08:00:00Z"
LAN_REVISION = "loimi-0.3.0"




# The namespace incarnation's forwarding record: one file per namespace
# *incarnation*, not one per lease book. It is deliberately a different path from
# `lease_path`, because a fixture that served the lease path here would let a page
# pass while printing the pre-global per-slice spelling this build refuses.
#
# The served *name* is the shape this build derives — `forwarding-<inode>-<cookie>`
# — not the inode-only B7 name and not the pre-B7 `forwarding.toml`. That is the
# point of serving it: a page that printed the pre-B7 spelling would look right in
# a fixture that also served it, and wrong on every host. The two numbers are the
# nsfs inode (`/proc/self/ns/net`) and the `SO_NETNS_COOKIE` incarnation, and the
# fixture keeps them in named constants so a check can assert both are present.
NETNS_INODE = "4026531833"
NETNS_COOKIE = "14330"
FORWARDING_STATE_PATH = f"/run/loimi/forwarding-{NETNS_INODE}-{NETNS_COOKIE}.toml"
# The reverse-path record beside it, derived from the same identity. Served rather
# than written inline in one scenario, so a check can compare the two halves.
SOURCE_VALIDATION_STATE_PATH = (
    f"/run/loimi/source-validation-{NETNS_INODE}-{NETNS_COOKIE}.toml")
# The lease digest the record names when this slice owns it. Hex and 16 digits, as
# `lan::identity::lease_digest` produces it, so the page may print it verbatim.
FORWARDING_OWNER = "8f2ac1d4e59b7a03"
# The source-validation pair. `rp_filter` is the *configured* word; whether it is
# effectively strict is a separate served value, because the kernel's effective
# value is `max(conf.<if>, conf.all)` and a per-interface `1` under a
# namespace-wide `2` protects nothing. A fixture that derived one from the other
# would let a page branch on the policy word and still pass.
SOURCE_VALIDATION_RP_FILTER = "rp_filter"
SOURCE_VALIDATION_OFF = "off"
SOURCE_VALIDATION_AUTO = "auto"
WAN_INTERFACES = ["wan0"]
# The owner a *foreign* record names: a different slice's digest.
FOREIGN_OWNER = "d7c40b1a9e356f82"
# B7's namespace words, sharpened by B8. The record is one per namespace
# *incarnation*, and each of these four is a *different* observation from its
# same-namespace sibling: `_foreign` is another slice here (its holder can be
# stopped), `_foreign_namespace` is a record that names another incarnation —
# another namespace, another boot, or the same nsfs inode reused inside one boot
# (only the path can be fixed) — and `_state_no_namespace` is a record that names
# no incarnation at all, because it is a v1 file with no namespace fields or a v2
# file with the B7 pair and no cookie, so no incarnation may claim it.
FORWARDING_FOREIGN_NAMESPACE = "forwarding_foreign_namespace"
SOURCE_VALIDATION_FOREIGN_NAMESPACE = "source_validation_foreign_namespace"
# These two never arrive as a top-level kind: a record with no namespace identity
# is a *codec* failure, so core raises it through the record's generic read failure
# and nests the specific word inside the message. The fixture serves that exact
# shape, because a page that only understood bare kinds would look correct here and
# explain nothing in the field.
FORWARDING_STATE_NO_NAMESPACE = "forwarding_state_no_namespace"
SOURCE_VALIDATION_STATE_NO_NAMESPACE = "source_validation_state_no_namespace"


def lan_plan(masquerade=True,
             source_validation=SOURCE_VALIDATION_RP_FILTER, wan_interfaces=None,
             source_validation_resolved=None):
    """The plan projection: configuration facts, never observations.

    `forwarding_state_path` is configuration too: naming it claims nothing about
    whether the record exists, is readable, or belongs to this slice. Both
    source-validation keys are configuration as well: the policy word is the
    request, and `wan_interfaces=[]` is the named gap `apply` refuses.
    """
    if wan_interfaces is None:
        wan_interfaces = WAN_INTERFACES
    # The configured word and the resolved one are two served facts: `auto` with an
    # ingress resolves to `rp_filter`, `auto` without one resolves to `off`. A
    # fixture that derived the resolved word from the configured one could not serve
    # the `auto` cases at all.
    if source_validation_resolved is None:
        # Resolved from the configuration, never from `/proc`: `auto` follows the
        # ingress list, and an explicit policy resolves to itself.
        source_validation_resolved = (
            SOURCE_VALIDATION_OFF if source_validation == SOURCE_VALIDATION_OFF
            or not wan_interfaces else SOURCE_VALIDATION_RP_FILTER)
    return {"interface": "eth1", "gateway": "10.14.0.1", "prefixlen": 24,
            "lan_cidr": "10.14.0.0/24", "pool_start": "10.14.0.100",
            "pool_end": "10.14.0.120", "pool_capacity": 21,
            "lease_seconds": 600, "offer_seconds": 60,
            "dns_listen": "10.14.0.1:53", "dns_upstreams": ["192.0.2.53:53"],
            "masquerade": masquerade,
            "lease_path": "/var/lib/loimi/leases.toml",
            "forwarding_state_path": FORWARDING_STATE_PATH,
            "source_validation": source_validation,
            "source_validation_resolved": source_validation_resolved,
            "wan_interfaces": list(wan_interfaces)}


def lan_status(state="运行中", reason="lan_running", nat_state="运行中",
               nat_owned=True, plan=True, free=19, bound=2, restored=1,
               quarantined=2, silent=3,
               masquerade=True, nat_reason=None,
               forwarding="1", forwarding_owner="auto",
               source_validation=SOURCE_VALIDATION_RP_FILTER, source_validation_strict=True,
               source_validation_interfaces=None, source_validation_reason="auto",
               source_validation_resolved=None, wan_interfaces=None):
    """`GET /api/v1/lan/status` as `lan_api::LanSurface` projects it.
    """
    if nat_reason is None:
        nat_reason = "ownct_active: nat_forwarding_owned" if masquerade else "nat_forwarding_owned"
    # `forwarding_owner` is the record's owner, not this instance's claim, so it is
    # its own parameter: a page that printed `owned` here, or that rendered `null`
    # as an empty cell, must fail the owner checks. The default follows the reason,
    # because the two are one observation: a `forwarding_*` reason is a record read
    # that produced no owner (foreign record, pre-global file, unreadable record),
    # while every other reason leaves the record naming this slice. `"auto"` is the
    # parameter's default so an explicit `None` is honoured rather than overridden.
    if forwarding_owner == "auto":
        forwarding_owner = None if nat_reason.startswith("forwarding_") else FORWARDING_OWNER
    # Source validation is served as **two** independent values on purpose: the
    # policy word says what was asked for, `strict` says what is in place. A page
    # that branched on the word would pass a fixture that derived one from the
    # other, so neither is derived here. `off` has no epoch interfaces (it made
    # none strict), and a `rp_filter` slice with no usable ingress is the named gap.
    if source_validation_interfaces is None:
        source_validation_interfaces = (
            list(wan_interfaces if wan_interfaces is not None else WAN_INTERFACES)
            if source_validation != SOURCE_VALIDATION_OFF else [])
    if source_validation_reason == "auto":
        # The reason follows the **resolved** policy, not the configured word: `auto`
        # with no ingress resolves to `off`, and core then emits the `off` kind even
        # though the configured word is `auto`. Deriving from the configured word
        # would serve an `auto` slice the wrong reason — the very drift this fixture
        # exists to catch.
        resolved = (source_validation_resolved if source_validation_resolved is not None
                    else lan_plan(source_validation=source_validation,
                                  wan_interfaces=wan_interfaces)
                    ["source_validation_resolved"])
        if resolved == SOURCE_VALIDATION_OFF:
            source_validation_reason = (
                'source_validation_off: lan.source-validation "off" states that this gateway does not '
                'verify source addresses; the reverse-path gap of the public-standard '
                'audit (P0-A) applies')
        elif source_validation_strict:
            source_validation_reason = (
                "source_validation_strict: effective rp_filter is 1 on "
                + ", ".join(f"conf.{name}.rp_filter=1" for name in source_validation_interfaces)
                + " with conf.all 0")
        else:
            source_validation_reason = (
                "source_validation_override: conf.all.rp_filter is 2, so the effective "
                "value is loose whatever the interfaces carry")
    return {
        "schema_version": 1, "captured_at": LAN_CAPTURED, "source_revision": LAN_REVISION,
        "state": state, "reason": reason,
        "plan": lan_plan(masquerade=masquerade,
                         source_validation=source_validation,
                         source_validation_resolved=source_validation_resolved,
                         wan_interfaces=wan_interfaces) if plan else None,
        "nat": None if not plan else {
            "state": nat_state,
            "forwarding": forwarding, "reason": nat_reason,
            "owned": nat_owned,
            "forwarding_owner": forwarding_owner,
            "source_validation": source_validation,
            "source_validation_interfaces": list(source_validation_interfaces),
            "source_validation_strict": source_validation_strict,
            "source_validation_reason": source_validation_reason},
        # Every field core's `DhcpCounters` has, `quarantined` and `silent` included:
        # each is its own fact (a dropped DISCOVER; a REQUEST the server deliberately
        # did not answer under RFC 2131 §4.3.2), not a `nak`, not a `malformed` frame
        # and not a `lease_error`. Both values are parameters, and both are non-zero
        # and absent from `naks`/`malformed`, so a page that printed a constant, a
        # zero placeholder or a neighbour's counter cannot pass.
        "dhcp": {"discover": 3, "request": 2, "decline": 0, "release": 0, "offers": 3,
                 "acks": 2, "naks": 1, "other_server": 0, "malformed": 0,
                 "lease_errors": 0, "quarantined": quarantined, "silent": silent},
        "dns": {"forwarded": 5, "servfail": 1, "rejected": 2, "tcp_fallback": 0, "timeout": 0},
        "leases": {"capacity": 21 if plan else 0, "offered": 0, "bound": bound if plan else 0,
                   "quarantined": 0, "free": free if plan else 0},
        "restored": restored,
    }


def lan_config(enabled=True, plan=True, masquerade=True,
               source_validation=SOURCE_VALIDATION_RP_FILTER, wan_interfaces=None,
               source_validation_resolved=None):
    return {"schema_version": 1, "captured_at": LAN_CAPTURED, "source_revision": LAN_REVISION,
            "enabled": enabled, "state": "configured" if enabled else "disabled",
            "plan": lan_plan(masquerade=masquerade,
                             source_validation=source_validation,
                             source_validation_resolved=source_validation_resolved,
                             wan_interfaces=wan_interfaces) if plan else None}


def lan_leases(opened=True, capacity=21, bound=2, free=19, rows=None):
    if rows is None:
        rows = [
            {"client": "hw:02:00:00:00:00:01", "address": "10.14.0.100", "state": "bound",
             "hostname": "laptop", "expires_at": 1800000000, "seconds_remaining": 600},
            {"client": "hw:02:00:00:00:00:02", "address": "10.14.0.101", "state": "offered",
             "hostname": None, "expires_at": 1800000060, "seconds_remaining": 60},
        ] if opened else []
    return {"schema_version": 1, "captured_at": LAN_CAPTURED, "source_revision": LAN_REVISION,
            "enabled": True, "opened": opened,
            "summary": {"capacity": capacity, "offered": 0, "bound": bound,
                        "quarantined": 0, "free": free},
            "leases": rows}



def config():
    """Interface configuration as the frozen task-73 contract reports it."""
    explicit = {"family": "inet", "address": "192.0.2.2", "prefixlen": 24,
                "scope": "universe", "origin": "显式", "owner": "network"}
    writable = Api.writable or {
        "admin_state": True, "ipv4_add": True, "ipv4_replace": True,
        "unsupported_reason": "IPv6 write and address deletion are not exposed in v0.2.0"}
    return {
        "schema_version": 1, "captured_at": CAPTURED, "source_revision": REVISION,
        "interface_id": "if-eth0", "name": "eth0", "config_revision": "net-7",
        "revision_scope": "network-desired",
        "desired": {"admin_state": "down", "addresses": [dict(explicit)]},
        "effective": {"admin_state": "down", "addresses": [dict(explicit)]},
        "applied": None, "applied_unavailable_reason": "no owner-confirmed apply for this interface",
        "actual": {"admin_state": "up", "addresses": [
            dict(explicit),
            {"family": "inet6", "address": "2001:db8::2", "prefixlen": 64,
             "scope": "universe", "origin": "observed", "owner": None}]},
        "writable": writable,
        "management_binding": {"carries_management": False,
                               "evidence": "management_listen_address_not_observed_on_interface"},
        "last_operation": None, "active_operation": None,
        "client_requirements": {"min_build": "0.1.0"}}


def plan(change):
    irreversible = change["action"] in ("admin_down", "ipv4_replace")
    steps = [{"id": "persist-desired", "title": "持久化 desired", "irreversible": False},
             {"id": "set-admin", "title": "设置管理状态", "irreversible": irreversible},
             {"id": "readback", "title": "读回内核状态", "irreversible": False}]
    if change["action"].startswith("ipv4"):
        steps = [{"id": "persist-desired", "title": "持久化 desired", "irreversible": False},
                 {"id": "ensure-address", "title": "安装 IPv4 地址", "irreversible": False},
                 {"id": "remove-replaced", "title": "移除被替换地址", "irreversible": irreversible},
                 {"id": "readback", "title": "读回内核状态", "irreversible": False}]
    points = []
    if change["action"] == "admin_down":
        points.append({"step_id": "set-admin", "description": "停用接口会中断该接口上的现有通信"})
    if change["action"] == "ipv4_replace":
        points.append({"step_id": "remove-replaced", "description": "被替换的旧地址会从内核移除"})
    return {
        "schema_version": 1, "captured_at": CAPTURED, "source_revision": REVISION,
        "plan_id": f"plan-{Api.plan_calls}", "plan_hash": "fixture-hash",
        "interface_id": "if-eth0", "expected_revision": "net-7", "change": change,
        "steps": steps, "irreversible_points": points,
        "impact": {"scope": "single-interface", "affected": ["if-eth0"],
                   "management_loss_risk": "none", "evidence": "management_listen_address_not_observed_on_interface"},
        "self_lock": {"blocked": False, "reason": "management_listen_address_not_observed_on_interface",
                      "alternative_path": None},
        "expected_revisions": ["net-7"],
        "validity": {"expires_at": "2099-12-09T04:43:44Z", "preconditions": ["revision 精确匹配"]},
        "compensation": "失败时尝试恢复旧管理状态与地址，并再次 readback",
        "warnings": ["补偿只尝试恢复观察到的旧状态，不承诺自动回滚"]}


def operation(phase="applied", op_id="op-fixture", change=None):
    change = change or {"action": "admin_down", "admin_up": False}
    statuses = {
        "applied": ("completed", "completed", "completed"),
        "applying": ("completed", "running", "not_started"),
        "needs_recovery": ("completed", "failed", "unknown"),
        # An ACK that never arrived: the backend marks the operation, the applied
        # and actual effects, and the step that was running all `unknown`.
        "unknown": ("completed", "unknown", "unknown"),
    }[phase]
    recovery = {"state": "none", "known_effects": [], "owner_recovery_items": [], "allowed_actions": []}
    if phase == "needs_recovery":
        # The first known action is deliberately not the one this client can
        # perform: the main action must be chosen by implementability.
        recovery = {"state": "needs_recovery",
                    "known_effects": ["persisted desired remains newer than actual"],
                    "owner_recovery_items": ["persisted desired remains newer than actual"],
                    "allowed_actions": ["manual_takeover_record", "replan"]}
    if phase == "unknown":
        recovery = {"state": "needs_recovery",
                    "known_effects": ["inspect actual state; do not compensate an unknown ACK"],
                    "owner_recovery_items": ["inspect actual state; do not compensate an unknown ACK"],
                    "allowed_actions": ["replan", "manual_takeover_record"]}
    # The step that was running when the acknowledgement was lost.
    active_status = {"applied": "completed", "applying": "running",
                     "needs_recovery": "running", "unknown": "unknown"}[phase]
    active_error = None
    if phase == "unknown":
        active_error = {"stage": "network_link", "kind": "ack_unknown", "outcome": "ack_unknown",
                        "message": "netlink acknowledgement was never received"}
    return {
        "schema_version": 1, "captured_at": CAPTURED, "source_revision": REVISION,
        "id": op_id, "installation_id": "loimi-local", "operation_owner": "network",
        "request_id": f"req-{op_id}", "idempotency_key": "idem-fixture",
        "target": {"kind": "interface", "id": "if-eth0"}, "action": change["action"],
        "input_digest": "fixture-digest", "change": change,
        "revisions": {"base": "net-7", "expected": "net-7", "persisted": "net-8",
                      "applied": "net-8" if phase == "applied" else None,
                      "observed": "net-8" if phase == "applied" else None},
        "phase": phase,
        "effects": {
            "persisted": {"status": statuses[0], "reason": "desired and operation atomically persisted",
                          "evidence": ["loimi-state.toml"]},
            "applied": {"status": statuses[1], "reason": "kernel writes acknowledged", "evidence": ["netlink-ack"]},
            "actual": {"status": statuses[2], "reason": "readback matches desired", "evidence": ["ifindex:2"]}},
        "steps": [
            {"id": "persist-desired", "title": "持久化 desired", "status": "completed",
             "started_at": CAPTURED, "finished_at": CAPTURED, "irreversible": False,
             "irreversible_passed": False, "error": None},
            {"id": "set-admin", "title": "设置管理状态",
             "status": active_status,
             "started_at": CAPTURED, "finished_at": CAPTURED if phase in ("applied", "unknown") else None,
             "irreversible": True, "irreversible_passed": phase == "applied", "error": active_error},
            {"id": "readback", "title": "读回内核状态",
             "status": "completed" if phase == "applied" else "not_started",
             "started_at": CAPTURED if phase == "applied" else None,
             "finished_at": CAPTURED if phase == "applied" else None,
             "irreversible": False, "irreversible_passed": False, "error": None}],
        "irreversible_points": [{"step_id": "set-admin", "description": "停用接口会中断该接口上的现有通信"}],
        "warnings": ["补偿只尝试恢复观察到的旧状态，不承诺自动回滚"],
        "error": active_error,
        "compensation": {"attempted": False, "result": "not_attempted", "residual": []},
        "recovery": recovery,
        "record": {"queryable": True, "persists_across_restart": True,
                   "retention": {"policy": "durable-until-explicit-maintenance", "expires_at": None},
                   "expired": False},
        "created_at": CAPTURED, "updated_at": CAPTURED,
        "cli_equivalent": f"loimi interface operation --id {op_id}"}


def failure(stage, kind, message, status="failed"):
    return {"schema_version": 1, "status": status, "stage": stage, "kind": kind,
            "captured_at": CAPTURED, "source_revision": REVISION, "error": message}


# The record refusals, as `loimi_core::lan::refusal::RECORD_REFUSALS` declares
# them: five named kinds, all `409`, each with its own action and note. They are
# the *second* family of `operator_action` words (the first is the lifecycle's
# `restart_process`), and the fixture serves them from this table rather than
# inventing a shape — a page that passed against a made-up envelope would prove
# nothing about the one the gateway sends.
RECORD_REFUSALS = {
    "forwarding_foreign_namespace": (
        "repair_state_path",
        "the record names another network namespace incarnation, so this gateway "
        "owns no forwarding here and wrote no sysctl; restarting or retrying changes "
        "nothing while the path still names that file. Point lan.forwarding-state-path "
        "at this incarnation's own record or, once you have confirmed nobody owns it, "
        "delete the stale file and start again"),
    "source_validation_foreign_namespace": (
        "repair_state_path",
        "the reverse-path record names another network namespace incarnation, so its "
        "per-interface rp_filter baselines belong to interfaces this gateway never "
        "observed and it wrote no sysctl; retrying changes nothing while the path "
        "still names that file. Point the record at this incarnation's own path or, "
        "once you have confirmed nobody owns it, delete the stale file and start again"),
    "forwarding_state_no_namespace": (
        "delete_stale_record",
        "the record exists and parses but carries no network namespace incarnation, "
        "so no namespace can prove it is its own — including the one it sits in. This "
        "gateway wrote nothing and will refuse again on every retry: read the file, "
        "delete it, make sure net.ipv4.ip_forward holds the value this namespace "
        "should return to, then start again"),
    "source_validation_state_no_namespace": (
        "delete_stale_record",
        "the record exists and parses but carries no network namespace incarnation, so "
        "its per-interface rp_filter baselines belong to no namespace this gateway can "
        "prove it is in. It wrote nothing and will refuse again on every retry: read the "
        "file, delete it, restore conf.<interface>.rp_filter, then start again"),
    "forwarding_legacy_baseline": (
        "delete_legacy_baseline",
        "the file is a pre-global per-slice baseline from a form this build no longer "
        "writes, and it names neither the slice nor the namespace incarnation that "
        "observed it, so it cannot be migrated. Read it first, stop anything that could "
        "still own it, delete it, correct the sysctl if the value it carried is not what "
        "this namespace should return to, then start again"),
}


# The four namespace words core exports (`NAMESPACE_KINDS`) plus the pre-global
# baseline: five rows, two families. The browser loop below serves every one, so a
# page that glossed only the words it happened to know would fail on the fifth.
RECORD_REFUSAL_FAMILIES = (
    "forwarding_foreign_namespace",
    "source_validation_foreign_namespace",
    "forwarding_state_no_namespace",
    "source_validation_state_no_namespace",
    "forwarding_legacy_baseline",
)
# What the page calls each action, and which family each kind belongs to. Both are
# the *page's* words, spelled here so a rename in the UI fails this run instead of
# leaving the operator with an unexplained action.
LAN_RECORD_ACTION_LABELS = {
    "repair_state_path": "修记录路径（repair_state_path）",
    "delete_stale_record": "删除陈旧记录（delete_stale_record）",
    "delete_legacy_baseline": "删除旧式基线（delete_legacy_baseline）",
}
LAN_RECORD_FAMILY_LABELS = {
    "forwarding_foreign_namespace": "命名空间身份拒绝",
    "source_validation_foreign_namespace": "命名空间身份拒绝",
    "forwarding_state_no_namespace": "命名空间身份拒绝",
    "source_validation_state_no_namespace": "命名空间身份拒绝",
    "forwarding_legacy_baseline": "旧式基线拒绝",
}


def record_refusal_failure(kind, action=None, note=None, stage="lan_forwarding"):
    """`409` shaped exactly like `api::ApiError::from_error` for a classified row.

    The status, the kind, the action and the note all come from the classification
    table, so the fixture cannot serve a combination the gateway would never send —
    a refusal with an action but no note, or a `500` for a classified kind.
    """
    declared = RECORD_REFUSALS[kind]
    payload = failure(stage, kind, "classified record refusal")
    payload["details"] = {
        "operator_action": action if action is not None else declared[0],
        "operator_action_note": note if note is not None else declared[1],
    }
    return payload


def unknown_outcome_failure(verb, busy=False):
    """The envelope a lifecycle call answers when its outcome cannot be stated.

    Shaped exactly like `crates/loimi/src/api.rs`:
    `ApiError::unknown_outcome` (503, `kind=outcome_unknown`, `outcome=unknown`,
    `details.status_path` + `details.retry=query_status_first`) and
    `ApiError::in_flight` (409, `kind=lifecycle_busy`). `verdict()` calls both
    `unresolved`; everything else stays `failed`.
    """
    stage = "lan_outcome_unknown"
    kind = "lifecycle_busy" if busy else "outcome_unknown"
    return {
        "schema_version": 1,
        "status": "unresolved",
        "stage": stage,
        "kind": kind,
        "outcome": "unknown",
        "details": {
            "status_path": "/api/v1/lan/status",
            "retry": "query_status_first",
            # Both unresolved envelopes name the one action left, because the
            # blocking worker cannot be cancelled and nothing restarts it.
            "operator_action": "restart_process",
            "operator_action_note": "this slice cannot cancel the blocking lifecycle worker",
        },
        "captured_at": CAPTURED,
        "source_revision": REVISION,
        "error": (f"a `lan {verb}` is still in flight; the slice's outcome is unknown "
                  "until /api/v1/lan/status answers. Do not start another lifecycle call"
                  if busy else
                  f"`lan {verb}` did not answer within 10s, so its outcome is unknown: it "
                  "may still start or stop. Query /api/v1/lan/status and do not retry"),
    }


def storage_breaker(mode: str) -> bytes:
    """An in-document script that makes sessionStorage unusable, per `mode`.

    `missing` removes the store entirely, `unwritable` refuses every write, and
    `partial` charges each entry its name plus its value and refuses one whose
    total exceeds the limit — the shape a store that is nearly full actually has.
    The limit sits one character under a real key entry, so the key-length write is
    refused while the short credential and the probe's one-byte fallback still fit.
    That is the case a short-name or short-value probe would misreport as healthy.
    """
    if mode == "missing":
        return (b"Object.defineProperty(window,'sessionStorage',{configurable:true,"
                b"get(){throw new DOMException('denied','SecurityError');}});")
    if mode == "unwritable":
        return (b"Object.defineProperty(window,'sessionStorage',{configurable:true,value:{"
                b"getItem(){return null;},setItem(){throw new DOMException('quota','QuotaExceededError');},"
                b"removeItem(){},clear(){}}});")
    if mode == "partial":
        return (b"(()=>{const room=new Map();const LIMIT=" + str(PARTIAL_QUOTA_LIMIT).encode() + b";"
                b"const store={getItem(k){return room.has(k)?room.get(k):null;},"
                b"setItem(k,v){const name=String(k);const value=String(v);"
                b"if(name.length+value.length>LIMIT){"
                b"throw new DOMException('quota','QuotaExceededError');}room.set(name,value);},"
                b"removeItem(k){room.delete(k);},clear(){room.clear();}};"
                b"Object.defineProperty(window,'sessionStorage',{configurable:true,get(){return store;}});})();")
    return b""


def storage_write_breaker(key: str) -> bytes:
    """Patch that refuses only writes to `key`, leaving the store otherwise usable.

    This is the ordering the page cannot assume away: the health probe passes, the
    submit is sent, and then the lock it needs cannot be written. A page that
    trusted the earlier probe would come back after a refresh with no lock at all.
    """
    return (b"Storage.prototype.setItem=(function(original,blocked){"
            b"return function(k,v){if(k===blocked){"
            b"throw new DOMException('quota','QuotaExceededError');}"
            b"return original.call(this,k,v);};})(Storage.prototype.setItem,"
            + json.dumps(key).encode() + b");")


class Api:
    sub_enabled = False
    sub_revision = 1
    sub_names = ["来源"]
    sub_posts = []
    sub_fragment = 'subscription "test" { url "https://example.invalid/private"; interval-secs 60; }'

    proxy_reads = 0
    paused = False
    generation = 1
    reject_reload = True

    @staticmethod
    def proxy_status():
        decisions = [
            {"sequence": seq, "network": "tcp", "action": "proxy", "result": "failed",
             "reason": "interrupted", "domain_source": source, "attempts": 1,
             "borrowed_dns_health": seq == 8}
            for seq, source in enumerate(("none", "ambiguous", "dns", "fake_ip", "sniff"), start=4)
        ]
        decisions.append({"sequence": 9, "attempts": 2, "network": "PRIVATE_NETWORK",
                          "action": "PRIVATE_ACTION", "result": "PRIVATE_RESULT",
                          "reason": "PRIVATE_REASON", "domain_source": "PRIVATE_SOURCE"})
        return {"schema_version": 1, "running": True, "paused": Api.paused, "generation": Api.generation, "nodes": 3,
                                 "recent_decisions": decisions, "decisions_evicted": 3,
                                 "endpoint_cache": {"hits": 1, "misses": 2, "expired": 3, "invalidated": 4},
                                 "tcp_sessions": 4, "udp_sessions": 5,
                                 "probe_success": 23, "probe_failure": 2, "no_alive": 4,
                                 "dns_health_timeouts": 6, "borrowed_dns_routes": 3,
                                 "last_tcp_end": {"reason": "completed", "upload_bytes": 9, "download_bytes": 17,
                                                  "flushed_upload_bytes": 1},
                                 "last_dial_failure": {"network": "tcp", "reason": "deadline"},
                                 "last_chain_failure": {"hop": 2, "stage": "handshake"},
                                 "traffic": {"upload_bytes": 0, "download_bytes": 2048,
                                             "udp_upload_packets": 7, "udp_download_packets": 5},
                                 "subscriptions": [{"name": "来源", "nodes": 2, "state": "stale",
                                     "cached": True, "fetched_at": 1704067200,
                                     "account_blocked": True, "interval_secs": 60,
                                     "last_refresh": {"parsed_nodes": 1, "rejected_nodes": 1, "published": False},
                                     "dns_authorized": True, "node_dns_authorized": False,
                                     "dns_declared": {"hosts": 6, "policies": 4, "nameservers": 3,
                                                      "bootstrap": 2, "proxy": 1, "unsupported": 5,
                                                      "use_system_hosts": True, "secret": "DO_NOT_DISPLAY"},
                                     "account": {"used_bytes": 1024, "remaining_bytes": 1024,
                                                 "total_bytes": 2048, "expired": True, "expires_at": 1704153600},
                                     "profile": {"rules": 5, "proxy_groups": 3, "rule_providers": 1,
                                                 "dns": True, "secret": "DO_NOT_DISPLAY"}},
                                     {"name": "未使用", "nodes": 0, "state": "ready",
                                      "account": {"used_bytes": 0, "remaining_bytes": None}},
                                     {"name": "已耗尽", "nodes": 0, "state": "ready", "account_blocked": True,
                                      "account": {"remaining_bytes": 0, "expired": False}},
                                     {"name": "备用来源", "nodes": 1, "state": "ready", "cached": False,
                                      "refresh_attempts": 4, "content_revision": 2, "persisted_revision": 1}]}
    selected = None
    updates = 0
    @classmethod
    def groups(cls):
        return {"schema_version": 1, "groups": [{"subscription": "来源", "group": "线路",
                "revision": 401, "members": ["默认", "备用", "线路三", "线路四"], "selected": cls.selected or "默认",
                "expansion": {"explicit": 2, "expanded": 3, "duplicates": 1, "members": 4, "default_kind": "node"},
                "invalid": False, "override": cls.selected is not None}]}

    mode = "ok"
    interfaces_calls = 0
    plan_calls = 0
    apply_keys: list[str] = []
    # Every apply body as it arrived, so the confirmation on the wire can be read.
    apply_bodies: list[dict] = []
    # plan_id -> whether the plan this fixture issued declares irreversible points.
    plan_points: dict[str, bool] = {}
    # A per-action writability declaration the fixture serves instead of its own.
    writable: dict | None = None
    operation_calls = 0
    # How many reads of an operation still report a non-terminal phase.
    applying_reads = 1
    # ---- v0.3.0 LAN surface ----
    # The lifecycle word the fixture's `/lan/status` reports, and whether `lan`
    # is configured. They are independent on purpose: a configured-but-stopped
    # slice reports 已停用 + lan_disabled, which is the exact case a UI could
    # mistake for "no LAN configured".
    lan_state = "运行中"
    lan_reason = "lan_running"
    lan_enabled = True
    lan_nat_state = "运行中"
    lan_nat_owned = True
    lan_masquerade = True
    lan_nat_reason = "ownct_active: nat_forwarding_owned"
    lan_forwarding = "1"
    # `forwarding_owner` is the owner the namespace's record names, served as its
    # own value: a page that printed `owned` here, or that rendered `None` as an
    # empty cell, must fail the owner checks rather than pass by coincidence.
    lan_forwarding_owner = FORWARDING_OWNER
    # Source validation: the policy word and the strict bit are separate fields, so
    # a scenario can serve "configured for rp_filter but not in place" — the shape a
    # card branching on the word would misreport as protected.
    lan_source_validation = SOURCE_VALIDATION_RP_FILTER
    lan_source_validation_strict = True
    # The resolved word is its own served value: `auto` answers `rp_filter` with a
    # usable ingress and `off` without one, so the plan's two words can disagree.
    lan_source_validation_resolved = SOURCE_VALIDATION_RP_FILTER
    lan_source_validation_interfaces: list[str] | None = None
    lan_source_validation_reason = "auto"
    lan_wan_interfaces = list(WAN_INTERFACES)
    lan_lease_rows = None
    lan_leases_opened = True
    lan_leases_omitted: bool = False
    lan_restored = 1
    # `None` serves a normal `/lan/config`; `"omitted"` a 200 without the
    # observation boundary; `"failed"` a named refusal. Both must fail closed.
    lan_config_mode: str | None = None
    lan_write_calls: list[str] = []
    lan_quarantined = 2
    # RFC 2131 §4.3.2 makes silence a MUST for an unknown INIT-REBOOT client, and
    # RFC 1542 §1.2 says the discard SHOULD be counted. The fixture serves it as a
    # value distinct from both the `naks` and `malformed` counts, so a silent row
    # that aliased a neighbour's counter cannot pass the row assertions below.
    lan_silent = 3
    # A lifecycle call whose outcome the gateway cannot state. `None` answers
    # normally; `"timeout"` answers `503 lan_outcome_unknown` (the work outlived
    # the deadline and was never cancelled); `"busy"` answers `409 lifecycle_busy`
    # (an earlier call still holds the gate). Both are unresolved, and neither may
    # be retried.
    lan_unknown_mode: str | None = None
    # How long a lifecycle call is held before it answers. `0` answers at once; a
    # positive value opens the in-flight window the page must guard and then answer
    # with `lan_unknown_mode`. Without it the window has no width and a refresh
    # there would be untestable rather than harmless.
    lan_call_delay: float = 0.0
    # What the *next* status read reports, so the exit read can be shown to move (or
    # not move) the observation the page was displaying.
    lan_status_after_unknown: dict | None = None
    # verbs_only models production: status is 200 with nat.reason; POST can be 409.
    # A GET refusal is only a forward-compatibility simulation for the notice.
    lan_record_refusal: dict | None = None
    lan_record_refusal_verbs_only: bool = False

    @classmethod
    def reset_lan(cls):
        cls.lan_state = "运行中"
        cls.lan_reason = "lan_running"
        cls.lan_enabled = True
        cls.lan_nat_state = "运行中"
        cls.lan_nat_owned = True
        cls.lan_masquerade = True
        cls.lan_nat_reason = "ownct_active: nat_forwarding_owned"
        cls.lan_forwarding = "1"
        cls.lan_forwarding_owner = FORWARDING_OWNER
        cls.lan_source_validation = SOURCE_VALIDATION_RP_FILTER
        cls.lan_source_validation_strict = True
        cls.lan_source_validation_resolved = SOURCE_VALIDATION_RP_FILTER
        cls.lan_source_validation_interfaces = None
        cls.lan_source_validation_reason = "auto"
        cls.lan_wan_interfaces = list(WAN_INTERFACES)
        cls.lan_lease_rows = None
        cls.lan_leases_opened = True
        cls.lan_leases_omitted = False
        cls.lan_restored = 1
        cls.lan_config_mode = None
        cls.lan_write_calls = []
        cls.lan_quarantined = 2
        cls.lan_silent = 3
        cls.lan_unknown_mode = None
        cls.lan_call_delay = 0.0
        cls.lan_status_after_unknown = None
        cls.lan_record_refusal = None
        cls.lan_record_refusal_verbs_only = False


    @classmethod
    def set_masquerade(cls, enabled: bool):
        cls.lan_masquerade = enabled
        if not enabled:
            cls.lan_nat_reason = "nat_forwarding_owned"
            cls.lan_forwarding = "1"
            # The forwarding profile keeps the record too: `ip_forward` is a
            # forwarding property, not a rewriting one, so the owner is served on
            # this profile as well — and `owned` stays false, so a page that
            # merged the two fields cannot pass.
            cls.lan_forwarding_owner = FORWARDING_OWNER
            # The shipped default is `auto`, which resolves to `off` because this
            # profile names no `wan_interface`: the P0-A gap, stated. The configured
            # word and its resolution are both served, because the card reports the
            # configured word while the outcome is `off` — a fixture that served
            # `off` here could not tell the two apart.
            cls.lan_source_validation = SOURCE_VALIDATION_AUTO
            cls.lan_source_validation_resolved = SOURCE_VALIDATION_OFF
            cls.lan_source_validation_strict = False
            cls.lan_source_validation_interfaces = None
            cls.lan_source_validation_reason = "auto"
            cls.lan_wan_interfaces = []
            cls.lan_nat_owned = False
        else:
            cls.lan_nat_reason = "ownct_active: nat_forwarding_owned"
            cls.lan_forwarding = "1"
            cls.lan_forwarding_owner = FORWARDING_OWNER
            cls.lan_source_validation = SOURCE_VALIDATION_RP_FILTER
            cls.lan_source_validation_strict = True
            cls.lan_source_validation_interfaces = None
            cls.lan_source_validation_reason = "auto"
            cls.lan_wan_interfaces = list(WAN_INTERFACES)
            cls.lan_nat_owned = True

    @classmethod
    def reset(cls):
        cls.mode = "ok"
        cls.interfaces_calls = 0
        cls.plan_calls = 0
        cls.apply_keys = []
        cls.apply_bodies = []
        cls.plan_points = {}
        cls.writable = None
        cls.operation_calls = 0
        cls.applying_reads = 1
        cls.reset_lan()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def subscriptions(self, operation=None, raw=None):
        if not self.headers.get("Authorization", "").startswith("Bearer "):
            self.reply(401, {"schema_version": 1, "error": "authentication required"})
            return
        if not Api.sub_enabled:
            self.reply(403, {"schema_version": 1, "error": "disabled"})
            return
        if operation:
            body = json.loads(raw)
            Api.sub_posts.append(operation)
            if body.get("expected_revision") != f"{Api.sub_revision:064x}":
                self.reply(409, {"schema_version": 1, "error": "revision changed"})
                return
            expected = {"name": "test", "expected_revision": f"{Api.sub_revision:064x}"}
            if operation == "put":
                expected["fragment"] = Api.sub_fragment
            if body != expected:
                self.reply(400, {"schema_version": 1, "error": "invalid request"})
                return
            if operation == "put" and "test" not in Api.sub_names:
                Api.sub_names.append("test")
            elif operation == "delete":
                Api.sub_names.remove("test")
            Api.sub_revision += 1
        self.reply(200, {"schema_version": 1, "revision": f"{Api.sub_revision:064x}",
                         "subscriptions": Api.sub_names})

    def do_GET(self):
        path = urlparse(self.path).path
        if path.startswith("/responsive-frame"):
            width = int(parse_qs(urlparse(self.path).query).get("width", ["500"])[0])
            if width < 320 or width > 500:
                self.send_error(400)
                return
            body = ("<!doctype html><meta charset='utf-8'><style>html,body{margin:0;background:#fff}"
                    f"iframe{{width:{width}px;height:900px;border:0}}</style>"
                    f"<iframe src='/overview' title='responsive {width}px'></iframe>").encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if path.startswith("/api/"):
            if Api.mode == "slow":
                time.sleep(4)
            if Api.mode == "unreachable":
                self.connection.shutdown(2)
                self.connection.close()
                return
            if Api.mode == "unauthorized":
                self.reply(401, {"schema_version": 1, "status": "failed", "stage": "authentication",
                                 "captured_at": CAPTURED, "source_revision": REVISION,
                                 "error": "valid Bearer token required"})
                return
            if path == "/api/v1/proxy/subscriptions":
                self.subscriptions()
                return
            if path == "/api/v1/proxy/groups":
                Api.proxy_reads += 1
                self.reply(200, Api.groups())
                return
            if path == "/api/v1/proxy/status":
                self.reply(200, Api.proxy_status())
                return
            if path == "/api/v1/lan/status":
                if Api.lan_record_refusal is not None and not Api.lan_record_refusal_verbs_only:
                    # Synthetic future GET 409; not a current gateway response.
                    self.reply(409, dict(Api.lan_record_refusal))
                    return
                # The exit read from an unknown outcome is served by the same path,
                # and `lan_status_after_unknown` is what that read answers — the
                # gateway's *next* observation, which may or may not have moved.
                if Api.lan_status_after_unknown is not None:
                    override = dict(Api.lan_status_after_unknown)
                else:
                    override = {}
                self.reply(200, lan_status(override.get("state", Api.lan_state),
                                           override.get("reason", Api.lan_reason),
                                           nat_state=override.get("nat_state", Api.lan_nat_state),
                                           nat_owned=override.get("nat_owned", Api.lan_nat_owned),
                                           plan=Api.lan_enabled, free=19, bound=2,
                                           restored=Api.lan_restored,
                                           quarantined=Api.lan_quarantined,
                                           silent=Api.lan_silent,
                                           masquerade=override.get("masquerade", Api.lan_masquerade),
                                           nat_reason=override.get("nat_reason",
                                                                   Api.lan_nat_reason),
                                           forwarding=override.get("forwarding",
                                                                   Api.lan_forwarding),
                                           forwarding_owner=override.get(
                                               "forwarding_owner", Api.lan_forwarding_owner),
                                           source_validation=override.get(
                                               "source_validation", Api.lan_source_validation),
                                           source_validation_resolved=override.get(
                                               "source_validation_resolved",
                                               Api.lan_source_validation_resolved),
                                           source_validation_strict=override.get(
                                               "source_validation_strict",
                                               Api.lan_source_validation_strict),
                                           source_validation_interfaces=override.get(
                                               "source_validation_interfaces",
                                               Api.lan_source_validation_interfaces),
                                           source_validation_reason=override.get(
                                               "source_validation_reason",
                                               Api.lan_source_validation_reason),
                                           wan_interfaces=override.get(
                                               "wan_interfaces", Api.lan_wan_interfaces)))
                return
            if path == "/api/v1/lan/config":
                if Api.lan_config_mode == "failed":
                    self.reply(500, failure("lan_config", "internal",
                                            "fixture config projection failure"))
                    return
                value = lan_config(Api.lan_enabled, plan=Api.lan_enabled,
                                   masquerade=Api.lan_masquerade,
                                   source_validation=Api.lan_source_validation,
                                   source_validation_resolved=Api.lan_source_validation_resolved,
                                   wan_interfaces=Api.lan_wan_interfaces)
                if Api.lan_config_mode == "omitted":
                    # A 200 that does not carry the observation boundary: `enabled`
                    # would look like an answer while nothing dates it.
                    value["captured_at"] = ""
                self.reply(200, value)
                return
            if path == "/api/v1/lan/leases":
                if Api.lan_leases_omitted:
                    # A 200 without the observation boundary: the client must
                    # refuse it rather than render zeros as lease facts.
                    value = lan_leases(opened=Api.lan_leases_opened,
                                       rows=Api.lan_lease_rows)
                    value["captured_at"] = ""
                    self.reply(200, value)
                    return
                self.reply(200, lan_leases(opened=Api.lan_leases_opened,
                                           capacity=21 if Api.lan_enabled else 0,
                                           bound=2 if Api.lan_leases_opened else 0,
                                           free=19 if Api.lan_leases_opened else 0,
                                           rows=Api.lan_lease_rows))
                return
            if path == "/api/v1/status":
                self.reply(200, status())
                return
            if path == "/api/v1/network/interfaces":
                Api.interfaces_calls += 1
                self.reply(200, interfaces())
                return
            if path.endswith("/config"):
                self.reply(200, config())
                return
            if path == "/api/v1/operations":
                if Api.mode == "key_not_found":
                    self.reply(404, failure("operation_lookup", "operation_not_found",
                                            "no operation is bound to this idempotency key; "
                                            "this does not prove it was never executed"))
                    return
                self.reply(200, operation())
                return
            if path.startswith("/api/v1/operations/"):
                op_id = path.rsplit("/", 1)[-1]
                if op_id == "op-missing":
                    self.reply(404, failure("operation_lookup", "operation_not_found",
                                            "operation not found; this does not prove it was never executed"))
                    return
                if op_id == "op-recovery":
                    self.reply(200, operation("needs_recovery", "op-recovery"))
                    return
                if op_id == "op-unknown-step":
                    # The ACK for the step that was running never arrived.
                    self.reply(200, operation("unknown", "op-unknown-step"))
                    return
                # The first reads are mid-flight; a later read reaches the terminal phase.
                Api.operation_calls += 1
                self.reply(200, operation(
                    "applying" if Api.operation_calls <= Api.applying_reads else "applied", op_id))
                return
            self.reply(200, interfaces())
            return
        target = DIST / (path.lstrip("/") or "index.html")
        if not target.is_file():
            target = DIST / "index.html"
        data = target.read_bytes()
        broken_storage = parse_qs(urlparse(self.path).query).get("nostorage", [""])[0]
        broken_key_write = parse_qs(urlparse(self.path).query).get("broken-key", [""])[0]
        if target.suffix == ".html" and (broken_storage or broken_key_write):
            # A store the page cannot use must be installed before the bundle runs,
            # or the check would be looking at a document that already had one. The
            # script runs synchronously in the head, ahead of the wasm module.
            # `broken-key=<slot>` is the narrower case: the store stays healthy and
            # only that one write is refused, which no probe can foresee.
            script = storage_breaker(broken_storage) if broken_storage else b""
            if broken_key_write:
                script += storage_write_breaker(broken_key_write)
            data = data.replace(
                b"<meta charset=\"utf-8\">",
                b"<meta charset=\"utf-8\"><script>" + script + b"</script>",
                1)
        mime = "js" if target.suffix == ".js" else "css" if target.suffix == ".css" else "wasm" if target.suffix == ".wasm" else "html"
        self.send_response(200)
        self.send_header("Content-Type", {"js": "text/javascript", "css": "text/css", "wasm": "application/wasm", "html": "text/html"}[mime])
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(length)
        path = urlparse(self.path).path
        if path in ("/api/v1/proxy/pause", "/api/v1/proxy/resume", "/api/v1/proxy/reload"):
            assert json.loads(raw) == {} and self.headers.get("Authorization", "").startswith("Bearer ")
            if path.endswith("reload"):
                if Api.reject_reload:
                    Api.reject_reload = False
                    self.reply(409, {"schema_version": 1, "error": "rejected"})
                    return
                Api.generation += 1
            else:
                Api.paused = path.endswith("pause")
            self.reply(200, Api.proxy_status())
            return
        if path == "/api/v1/proxy/groups/select":
            body = json.loads(raw)
            assert body["subscription"] == "来源" and body["group"] == "线路"
            assert body["expected_revision"] == 401
            if kind := getattr(Api, "selection_error", None):
                Api.selection_error = None
                self.reply(409, {"schema_version": 1, "stage": "proxy", "kind": kind,
                                 "error": "DO_NOT_DISPLAY"})
                return
            Api.selected = body["member"]
            self.reply(200, Api.groups())
            return
        if path in ("/api/v1/proxy/subscriptions/put", "/api/v1/proxy/subscriptions/delete"):
            self.subscriptions(path.rsplit("/", 1)[1], raw)
            return
        if path == "/api/v1/proxy/subscriptions/refresh":
            assert json.loads(raw) == {"name": "来源"}
            Api.updates += 1
            self.reply(200, {"schema_version": 1, "status": "queued"})
            return
        if path in ("/api/v1/lan/start", "/api/v1/lan/stop"):
            Api.lan_write_calls.append(path)
            verb = path.rsplit("/", 1)[-1]
            if Api.mode == "unauthorized":
                self.reply(401, {"schema_version": 1, "status": "failed",
                                 "stage": "authentication", "captured_at": CAPTURED,
                                 "source_revision": REVISION,
                                 "error": "valid Bearer token required"})
                return
            if Api.mode == "lan_start_refused":
                # The gateway's own refusal: a second start is `already_started`
                # (409) and the slice stays running — the UI must re-read rather
                # than assume what the failed attempt left behind.
                self.reply(409, failure("lan_start", "already_started",
                                        "LAN slice is already running"))
                return
            if Api.lan_record_refusal is not None:
                # A start/stop that meets a stale record is refused **before** the
                # first sysctl write: known outcome, zero writes, named file.
                refused = dict(Api.lan_record_refusal)
                refused["stage"] = "lan_start" if verb == "start" else "lan_stop"
                self.reply(409, refused)
                return
            if Api.lan_call_delay:
                time.sleep(Api.lan_call_delay)
            if Api.lan_unknown_mode == "timeout":
                # `api::ApiError::unknown_outcome`: the blocking work outlived the
                # request and was **not** cancelled, so the slice may still start or
                # stop. The envelope names the mutating stage, the unresolved kind and
                # the status path; a page that reads this as "it failed" retries a
                # call that may already have applied NAT and bound a socket.
                self.reply(503, unknown_outcome_failure(verb))
                return
            if Api.lan_unknown_mode == "busy":
                # `api::ApiError::in_flight`: an earlier call of the same gate still
                # runs. *This* request never started, but the slice's state is owned
                # by the call still running, so the answer is the same read.
                self.reply(409, unknown_outcome_failure(verb, busy=True))
                return
            if verb == "start":
                Api.lan_state, Api.lan_reason = "运行中", "lan_running"
                Api.lan_nat_state, Api.lan_nat_owned = "运行中", True
            else:
                Api.lan_state, Api.lan_reason = "已停用", "lan_stopped"
                Api.lan_nat_state, Api.lan_nat_owned = "已停用", False
                Api.lan_leases_opened = True
            self.reply(200, lan_status(Api.lan_state, Api.lan_reason,
                                       nat_state=Api.lan_nat_state,
                                       nat_owned=Api.lan_nat_owned,
                                       plan=Api.lan_enabled, free=19, bound=2,
                                       restored=Api.lan_restored,
                                       masquerade=Api.lan_masquerade,
                                       nat_reason=Api.lan_nat_reason,
                                       forwarding=Api.lan_forwarding,
                                       forwarding_owner=Api.lan_forwarding_owner,
                                       source_validation=Api.lan_source_validation,
                                       source_validation_resolved=Api.lan_source_validation_resolved,
                                       source_validation_strict=Api.lan_source_validation_strict,
                                       source_validation_interfaces=Api.lan_source_validation_interfaces,
                                       source_validation_reason=Api.lan_source_validation_reason,
                                       wan_interfaces=Api.lan_wan_interfaces))
            return
        if path.endswith("/plan"):
            Api.plan_calls += 1
            request = json.loads(raw)
            issued = plan(request["change"])
            Api.plan_points[issued["plan_id"]] = bool(issued["irreversible_points"])
            self.reply(200, issued)
            return
        if path.endswith("/apply"):
            request = json.loads(raw)
            Api.apply_keys.append(request["idempotency_key"])
            Api.apply_bodies.append(request)
            # The frozen contract: a plan with irreversible points is refused,
            # named and without side effect, unless the apply carries the
            # acknowledgement. This fixture is the gateway for this run, so a UI
            # that submits without it is refused here rather than passing.
            if Api.plan_points.get(request.get("plan_id")) and request.get("confirm_irreversible") is not True:
                self.reply(400, failure("network_apply", "confirmation_required",
                                        "plan declares irreversible points and was not confirmed"))
                return
            if Api.mode == "conflict":
                current = config()
                current["config_revision"] = "net-8"
                current["desired"] = {"admin_state": "up", "addresses": []}
                self.reply(409, failure("network_cas", "revision_conflict", "expected net-7, current net-8") | {
                    "details": {"expected_revision": request.get("expected_revision"),
                                "current_revision": "net-8", "current": current}})
                return
            if Api.mode == "conflict_nameless":
                # A 409 that names no other revision and no current configuration:
                # the refusal still proves the basis on screen was refused.
                self.reply(409, failure("network_cas", "revision_conflict", "revision conflict"))
                return
            if Api.mode == "unknown":
                self.reply(500, failure("network_state_write", "io", "fixture write failure"))
                return
            if Api.mode == "rejected":
                self.reply(403, failure("network_link", "permission_denied", "operation not permitted"))
                return
            self.reply(200, operation("applied", "op-fixture", request.get("change")))
            return
        request = json.loads(raw)
        payload = {"schema_version": 1, "name": request["name"], "record_type": request["record_type"],
                   "answers": [{"address": "192.0.2.53", "ttl": 30}], "upstream": "192.0.2.53:53",
                   "elapsed_ms": 4, "captured_at": CAPTURED, "source_revision": REVISION,
                   "outcome": "noerror", "error": None}
        if Api.mode == "no_observation":
            payload["captured_at"] = ""
            payload["source_revision"] = ""
        self.reply(200, payload)

    def reply(self, code, value):
        data = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    if not (DIST / "index.html").exists():
        raise SystemExit("webui/dist missing; run make webui-build first")
    OUT.mkdir(parents=True, exist_ok=True)
    # No stale accepted report may survive this run, whatever happens next.
    (OUT / "browser-report.json").unlink(missing_ok=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    driver, browser_kind, binary, driver_path = start_driver()
    browser_version = str(driver.capabilities.get("browserVersion", ""))
    wait = WebDriverWait(driver, 15)
    checks: list[str] = []
    screenshots: list[Path] = []
    run_id = os.environ.get("LOIMI_WEBUI_RUN_ID") or report.new_run_id(datetime.now(timezone.utc))
    started_at = datetime.now(timezone.utc).isoformat()
    base = f"http://127.0.0.1:{server.server_port}"

    def check(name, condition):
        if not condition:
            raise AssertionError(name)
        checks.append(name)

    def shot(name):
        path = OUT / name
        driver.save_screenshot(str(path))
        screenshots.append(path)

    def active():
        return driver.execute_script("return document.activeElement.id")

    def broken_storage_url(mode):
        """A config-drawer URL whose document breaks sessionStorage before the bundle runs.

        The store is broken by the served document itself (see `storage_breaker`), so
        the page's own health check meets it exactly as it would after a real
        refresh — there is no in-place monkey patch the app could have missed.
        """
        return (base + "/network/interfaces?view=table&if=if-eth0&panel=config"
                f"&nostorage={mode}")

    def broken_lock_url():
        """A healthy store whose only refused write is the unresolved-key slot.

        The probe passes, the submit is sent, and then the lock cannot be written —
        the sequence that decides whether the page names that condition or claims
        Ready and loses the lock on the next refresh. The refused slot is named by
        the constant the page itself is held to, so a renamed lock slot would fail
        here instead of silently passing a healthy store.
        """
        return (base + "/network/interfaces?view=table&if=if-eth0&panel=config"
                "&broken-key=" + UNRESOLVED_KEY_SLOT)

    def has_storage_state(driver, state):
        """The named read-only state on screen, by data attribute rather than prose."""
        elements = driver.find_elements(By.ID, "storage-readonly")
        return bool(elements) and elements[0].get_attribute("data-storage-state") == state

    def install_storage_write_refusal(driver):
        """Make every sessionStorage write fail, in a page that is already open.

        The page measured Ready when it rendered. This is the ordering no probe at
        render time can cover: the store stops accepting writes after the form and
        its plan exist. The native method is kept so the same page can be repaired.
        """
        driver.execute_script(
            "window.__loimiSetItem = Storage.prototype.setItem;"
            "Storage.prototype.setItem=function(){"
            "throw new DOMException('quota','QuotaExceededError');};")

    def restore_storage_writes(driver):
        """Undo `install_storage_write_refusal` without reloading the document."""
        driver.execute_script(
            "Storage.prototype.setItem = window.__loimiSetItem;"
            "delete window.__loimiSetItem;")

    def clear_lan_lock():
        """Remove the persisted LAN lock, then prove the next render is unlocked.

        The lock now outlives the document, so a scenario that needs to *start*
        unlocked must say so: relying on "the last page was a different route" is
        exactly the in-memory assumption the fix removed. Clearing the slot and
        reloading is the honest reset — and asserting the verbs are live proves the
        clear worked instead of leaving a lock the next check would silently inherit.
        """
        driver.execute_script(
            "sessionStorage.removeItem(arguments[0]);", LAN_UNKNOWN_SLOT)
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        if driver.find_elements(By.ID, "lan-unknown-outcome"):
            raise AssertionError("the LAN lock survived an explicit clear")
        return True

    def submit_once_and_wait_for_lock(target: str, api_mode: str):
        """Plan and submit one ipv4 change with no irreversible point, then wait.

        `api_mode` decides what the fixture answers: only an unknown outcome makes
        the page need the lock at all, which is the case this exercises.
        """
        Api.mode = api_mode
        keys_before = len(Api.apply_keys)
        driver.find_element(By.ID, "write-action-ipv4_add").click()
        driver.find_element(By.ID, "write-address").send_keys("10.14.0.9")
        driver.find_element(By.ID, "write-prefix").send_keys("24")
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        driver.find_element(By.ID, "execute").click()
        wait.until(lambda d: len(Api.apply_keys) > keys_before)
        wait.until(lambda d: d.find_elements(By.ID, target)
                   or d.find_elements(By.ID, "storage-readonly"))

    def lan_state_word():
        """The rendered LAN lifecycle word, read by JS.

        The lifecycle section is re-rendered by the very response this waits for,
        so an element handle can go stale between `find_element` and `.text`.
        Polling the live DOM keeps the assertion about the word, not about a
        detached node.
        """
        return driver.execute_script(
            "const node = document.getElementById('lan-state');"
            "return node ? node.getAttribute('data-state') : null;")

    def lan_nat_word():
        """The NAT ownership word, which must be a *second* sighting with its own id."""
        return driver.execute_script(
            "const node = document.getElementById('lan-nat-state');"
            "return node ? node.getAttribute('data-state') : null;")

    def lan_forwarding_owner():
        """The forwarding record's owner, read from the NAT card itself.

        Looked up by id, not by label, because the row must be a *sighting* on the
        card: the plan also carries the record's path, and a value scraped from
        anywhere on the page would not prove the NAT card shows the owner.
        """
        return driver.execute_script(
            "const node = document.getElementById('lan-nat-forwarding-owner');"
            "return node ? node.textContent.trim() : null;")

    def lan_nat_reason_note():
        """The NAT card's own gloss for its reason, or None when it has none."""
        return driver.execute_script(
            "const node = document.getElementById('lan-nat-reason-note');"
            "return node ? node.textContent.trim() : null;")

    def lan_forwarding_note():
        """The card's own gloss for the forwarding record, or None when it has none."""
        return driver.execute_script(
            "const node = document.getElementById('lan-nat-forwarding-note');"
            "return node ? node.textContent.trim() : null;")

    def lan_source(field):
        """One source-validation reading from the card, by its own id.

        The strict bit is read **from its own element**, not inferred from the
        policy word, because the whole point of the field is that the two disagree.
        """
        return driver.execute_script(
            "const node = document.getElementById('lan-nat-source-' + arguments[0]);"
            "return node ? node.textContent.trim() : null;", field)

    def lan_source_verdict():
        """The verdict word the card shows, and whether it says protected."""
        return driver.execute_script(
            "const node = document.getElementById('lan-nat-source-label');"
            "return node ? node.textContent.trim() : null;")

    def lan_state_attr(name):
        return driver.execute_script(
            "const node = document.getElementById('lan-state');"
            "return node ? node.getAttribute(arguments[0]) : null;", name)

    def lan_state_text():
        return driver.execute_script(
            "const node = document.getElementById('lan-state');"
            "return node ? node.textContent : '';")

    def lan_action_text():
        return driver.execute_script(
            "const node = document.getElementById('lan-action-status');"
            "return node ? node.textContent : '';")

    def lan_control_text(control: str, part: str = "textContent"):
        """A lifecycle control's live label or its described reason.

        The card is re-rendered on every lifecycle response, so both are read
        through the document rather than through a held element.
        """
        return driver.execute_script(
            "const node = document.getElementById(arguments[0]);"
            "if (!node) return null;"
            "if (arguments[1] === 'reason') {"
            "  const id = node.getAttribute('aria-describedby');"
            "  const target = id && document.getElementById(id);"
            "  return target ? target.textContent : null; }"
            "return node.textContent;", control, part)

    def lan_band_cli():
        return driver.execute_script(
            "const node = document.getElementById('lan-readonly-cli');"
            "return node ? node.textContent.trim() : null;")

    def lan_band_text():
        return driver.execute_script(
            "const node = document.getElementById('lan-readonly-below-1024');"
            "return node ? node.textContent : null;")

    def enabled_control_ids(where_id=None):
        """Every pressable control in the document (or inside `where_id`).

        "Pressable" is measured from the live DOM, not from the markup: the
        `disabled` attribute, an inherited disabled fieldset, and an `aria-disabled`
        flag all take a control out of the set, and `<a>` elements only count when
        they have an href. The band's copy is a claim about *this* set, so the gate
        derives the set from the page instead of restating the copy's premise.
        """
        return driver.execute_script(
            "const scope = arguments[0] ? document.getElementById(arguments[0]) : document;"
            "if (!scope) return null;"
            "const nodes = [...scope.querySelectorAll("
            "'button, a[href], input, select, textarea, [role=radio], [role=tab]')];"
            "const pressable = (e) => {"
            "  if (e.disabled === true) return false;"
            "  if (e.getAttribute('aria-disabled') === 'true') return false;"
            "  const fieldset = e.closest('fieldset[disabled]');"
            "  if (fieldset) return false;"
            "  return !!(e.offsetParent || e.getClientRects().length); };"
            "return nodes.filter(pressable)"
            "  .map(e => e.id || (e.getAttribute('aria-label') || e.textContent.trim()));",
            where_id)

    def lan_counter_row(wire: str, table: str = "#lan-dhcp"):
        """One counter table row, by its wire name in the first cell.

        Addressed by the wire name the gateway emits, not by row order: a row added
        in front of another must not silently re-point an assertion.
        """
        return driver.execute_script(
            "const rows = [...document.querySelectorAll(arguments[0] + ' tbody tr')];"
            "const found = rows.find(row => row.querySelector('td') &&"
            "  row.querySelector('td').textContent.trim() === arguments[1]);"
            "return found ? [...found.querySelectorAll('td')].map(c => c.textContent.trim()) : null;",
            table, wire)

    def lan_row(label: str):
        """The value cell of one `<dt>/<dd>` evidence row, by its label text.

        Rows are addressed by the label the operator reads, not by the order they
        happen to render in, so a row added in front of another cannot silently
        re-point an assertion.
        """
        return driver.execute_script(
            "const rows = [...document.querySelectorAll('.evidence-list .evidence-field')];"
            "const found = rows.find(row => (row.querySelector('dt') || {}).textContent === arguments[0]);"
            "return found ? found.querySelector('dd').textContent.trim() : null;", label)

    def canvas():
        return driver.execute_script("return getComputedStyle(document.documentElement).backgroundColor")

    def text_color():
        return driver.execute_script("return getComputedStyle(document.body).color")

    def overflow():
        return driver.execute_script("return document.documentElement.scrollWidth > innerWidth")

    def check_aria_flags(where):
        # A bool bound to an aria-* attribute renders as a boolean attribute whose
        # value is the attribute name; every flag must read "true" or "false".
        check(f"no aria attribute renders its own name as a value ({where})",
              driver.execute_script(
                  "return [...document.querySelectorAll('*')].every(e => [...e.attributes]"
                  ".every(a => !a.name.startsWith('aria-') || a.value !== a.name));"))

    def check_accessible_names(where):
        """Accessible names and IDREF targets, for every control on screen."""
        check_aria_flags(where)
        check(f"every control on screen has an accessible name ({where})",
              driver.execute_script(
                  "return [...document.querySelectorAll("
                  "'button, input, select, textarea, a[href], [role=radio], [role=tab], [role=dialog],"
                  " [role=radiogroup], [role=tablist], [role=tabpanel], [role=table], [role=group]')]"
                  ".every(e => (e.getAttribute('aria-label') || '').trim()"
                  " || (e.getAttribute('aria-labelledby') || '').trim().split(/\\s+/).some(id => id && document.getElementById(id))"
                  " || e.textContent.trim()"
                  " || (e.labels && e.labels.length > 0)"
                  " || (e.getAttribute('title') || '').trim());"))
        check(f"every aria-labelledby, aria-describedby and aria-controls target exists ({where})",
              driver.execute_script(
                  "return [...document.querySelectorAll('[aria-labelledby], [aria-describedby], [aria-controls]')]"
                  ".every(e => ['aria-labelledby', 'aria-describedby', 'aria-controls'].every(attr => {"
                  " const value = e.getAttribute(attr);"
                  " return !value || value.trim().split(/\\s+/).every(id => document.getElementById(id)); }));"))

    def sign_in(target: str = "attention-title"):
        """Sign in and wait for the view the open route renders once authenticated."""
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        driver.find_element(By.ID, "credential").send_keys("contract-fixture-token")
        driver.find_element(By.CSS_SELECTOR, "button[type=submit]").click()
        wait.until(EC.presence_of_element_located((By.ID, target)))

    def sign_in_if_needed(target: str):
        """Sign in only if the gate is what this page actually shows.

        A store that still takes a short credential but not a long key keeps the
        session across a refresh, so the gate is not always the first answer. The
        write refusal is the same either way; only the route to it differs.
        """
        wait.until(lambda d: d.find_elements(By.ID, "credential")
                   or d.find_elements(By.ID, target))
        if driver.find_elements(By.ID, "credential"):
            sign_in(target)

    failure = None
    try:
        driver.set_window_size(1440, 900)
        driver.get(base + "/auth")
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        check("unauthenticated route shows credential gate", "提供管理凭据" in driver.page_source)
        check_aria_flags("credential gate")

        # Pin the dark preference, then load a fresh document: the shell script must
        # resolve it before first paint, without waiting for the wasm application.
        driver.execute_script("localStorage.setItem('loimi.theme','dark')")
        driver.get(base + "/overview")
        check("dark theme is resolved before first paint",
              driver.execute_script("return document.documentElement.dataset.theme") == "dark"
              and driver.execute_script("return document.documentElement.style.colorScheme") == "dark")
        check("dark first frame paints the dark canvas and text",
              canvas() == DARK_CANVAS and text_color() == DARK_TEXT)
        sign_in()
        check("successful authentication opens original route", "/overview" in driver.current_url)
        check("app mounts exactly one main landmark",
              driver.execute_script("return document.querySelectorAll('main').length === 1 && document.querySelector('main').id === 'main'"))
        check("overview uses component rows, not health KPI", "组件状态摘要" in driver.page_source and not driver.find_elements(By.CSS_SELECTOR, ".kpi"))
        check_aria_flags("overview")
        check("attention budget limited to three", len(driver.find_elements(By.CSS_SELECTOR, ".attention-list li")) <= 3)
        check("dark theme survives authentication", canvas() == DARK_CANVAS and text_color() == DARK_TEXT)
        shot("overview-dark.png")

        driver.find_element(By.XPATH, "//button[@role='radio' and text()='浅色']").click()
        check("light theme applies synchronously", driver.execute_script("return document.documentElement.style.colorScheme") == "light")
        check("light theme repaints the canvas and text", canvas() == LIGHT_CANVAS and text_color() == LIGHT_TEXT)
        check("theme preference persists separately", driver.execute_script("return localStorage.getItem('loimi.theme')") == "light")
        shot("overview-light.png")
        check("dark and light screenshots are different images",
              (OUT / "overview-dark.png").read_bytes() != (OUT / "overview-light.png").read_bytes())
        driver.find_element(By.XPATH, "//button[@role='radio' and text()='深色']").click()
        check("switching back to dark repaints the canvas", canvas() == DARK_CANVAS and text_color() == DARK_TEXT)
        driver.find_element(By.XPATH, "//button[@role='radio' and text()='浅色']").click()
        check("theme toggle returns to light", canvas() == LIGHT_CANVAS)
        radios = driver.find_elements(By.CSS_SELECTOR, ".theme-control [role=radio]")
        check("theme radiogroup keeps a single tab stop",
              [r.get_attribute("tabindex") for r in radios].count("0") == 1
              and [r.get_attribute("aria-checked") for r in radios].count("true") == 1)
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "theme-light"))
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        check("theme arrow keys move selection and focus",
              driver.execute_script("return document.activeElement.id") == "theme-dark"
              and driver.find_element(By.ID, "theme-dark").get_attribute("aria-checked") == "true"
              and canvas() == DARK_CANVAS)
        driver.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        driver.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        check("theme arrow keys wrap to the first option",
              driver.execute_script("return document.activeElement.id") == "theme-system"
              and driver.find_element(By.ID, "theme-system").get_attribute("aria-checked") == "true")
        driver.find_element(By.XPATH, "//button[@role='radio' and text()='浅色']").click()

        driver.find_element(By.LINK_TEXT, "接口与链路").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "table[aria-label='网络接口']")))
        check("interface table renders link and zero-preserving MTU", "if-lo" in driver.page_source and "65536" in driver.page_source)
        check("interface tabbar marks the selected tab",
              driver.find_element(By.ID, "table-tab").get_attribute("aria-selected") == "true"
              and driver.find_element(By.ID, "topology-tab").get_attribute("aria-selected") == "false")

        # A tablist is one tab stop plus four arrow keys, symmetric in both
        # directions: neither tab may be a dead end and only the selected tab is
        # reachable with Tab.
        def tab_state():
            return driver.execute_script(
                "return {active: document.activeElement.id,"
                " table: document.getElementById('table-tab').getAttribute('aria-selected'),"
                " topology: document.getElementById('topology-tab').getAttribute('aria-selected'),"
                " stops: ['table-tab','topology-tab']"
                "   .map(id => document.getElementById(id).getAttribute('tabindex'))};")

        check("the selected interface tab is the tablist's only tab stop",
              tab_state()["stops"] == ["0", "-1"])
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "table-tab"))
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        check("ArrowRight on the first tab selects and focuses the second",
              tab_state() == {"active": "topology-tab", "table": "false",
                              "topology": "true", "stops": ["-1", "0"]}
              and "view=topology" in driver.current_url)
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        check("ArrowRight on the last tab wraps to the first",
              tab_state()["active"] == "table-tab" and tab_state()["table"] == "true")
        driver.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        check("ArrowLeft on the first tab wraps to the last",
              tab_state()["active"] == "topology-tab" and tab_state()["topology"] == "true")
        driver.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        check("ArrowLeft on the last tab returns to the first",
              tab_state()["active"] == "table-tab" and tab_state()["table"] == "true")
        driver.switch_to.active_element.send_keys(Keys.END)
        check("End selects the last tab of the tablist",
              tab_state()["active"] == "topology-tab" and tab_state()["topology"] == "true")
        driver.switch_to.active_element.send_keys(Keys.HOME)
        check("Home selects the first tab of the tablist",
              tab_state()["active"] == "table-tab" and tab_state()["table"] == "true")
        # Tab, not an arrow key, is what leaves the tablist: the ring must not
        # swallow it.
        driver.switch_to.active_element.send_keys(Keys.TAB)
        check("Tab leaves the tablist instead of being trapped by it",
              tab_state()["active"] not in ("table-tab", "topology-tab"))
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "table-tab"))
        check_aria_flags("interface table")
        driver.find_element(By.ID, "interface-filter").send_keys("eth0")
        wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "tbody tr")) == 1)
        check("interface filter is interactive", "if-eth0" in driver.find_element(By.CSS_SELECTOR, "tbody").text)
        driver.find_element(By.ID, "interface-filter").send_keys(Keys.CONTROL, "a", Keys.BACK_SPACE)
        wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "tbody tr")) == 2)
        mtu_sort = driver.find_element(By.XPATH, "//th[button[text()='MTU']]/button")
        mtu_sort.click()
        wait.until(lambda d: "if-eth0" in d.find_element(By.CSS_SELECTOR, "tbody tr").text)
        driver.find_element(By.XPATH, "//th[button[text()='MTU']]/button").click()
        wait.until(lambda d: "if-lo" in d.find_element(By.CSS_SELECTOR, "tbody tr").text)
        check("numeric MTU sorting is client-side", driver.find_element(By.CSS_SELECTOR, "th[aria-sort='descending']").text.strip() == "MTU")
        driver.find_element(By.CSS_SELECTOR, "tbody tr .link").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".drawer")))
        check("interface evidence drawer shows missing L1", "后端未提供判断词" in driver.page_source and "state (L1)" in driver.page_source)
        check("interface drawer labels link state as L2", "link_state (L2)" in driver.page_source and "unknown" in driver.page_source)
        check_aria_flags("evidence drawer")
        # The drawer's own tablist is the mirror image of the config drawer's: the
        # selected tab is the only tab stop and all four arrows work in both.
        drawer = driver.execute_script(
            "return ['drawer-detail-tab','drawer-config-tab']"
            ".map(id => { const tab = document.getElementById(id);"
            " return {id, selected: tab.getAttribute('aria-selected'),"
            "         stop: tab.getAttribute('tabindex')}; });")
        check("the drawer's selected tab is its only tab stop in the detail mode",
              [tab["stop"] for tab in drawer] == ["0", "-1"]
              and [tab["selected"] for tab in drawer] == ["true", "false"])
        waits = WebDriverWait(driver, 15)
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "drawer-detail-tab"))
        driver.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        # Each mode change remounts the drawer, and the tab is focused from a
        # timer, so wait for the focused id rather than reading it in the same tick.
        waits.until(lambda d: d.execute_script("return document.activeElement.id") == "drawer-config-tab")
        check("ArrowLeft in the detail tablist opens the config panel and focuses its tab",
              "panel=config" in driver.current_url and active() == "drawer-config-tab")
        config_tabs = driver.execute_script(
            "return ['drawer-detail-tab','drawer-config-tab']"
            ".map(id => document.getElementById(id).getAttribute('tabindex'));")
        check("the config panel's selected tab is the only tab stop in that mode",
              config_tabs == ["-1", "0"])
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        waits.until(lambda d: d.execute_script("return document.activeElement.id") == "drawer-detail-tab")
        check("ArrowRight in the config tablist returns to the detail panel",
              "panel=config" not in driver.current_url and active() == "drawer-detail-tab")
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        waits.until(lambda d: d.execute_script("return document.activeElement.id") == "drawer-config-tab")
        check("ArrowRight wraps in the detail tablist rather than dead-ending",
              "panel=config" in driver.current_url and active() == "drawer-config-tab")
        driver.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        waits.until(EC.presence_of_element_located((By.ID, "drawer-detail-panel")))
        check("ArrowLeft returns the drawer to the detail panel",
              "panel=config" not in driver.current_url)
        check("drawer fields are a definition list",
              driver.execute_script(
                  "const d = document.querySelector('.drawer');"
                  "const pairs = [...document.querySelectorAll('dt, dd')];"
                  "return d.querySelectorAll('dl').length === 1"
                  " && pairs.length > 0 && pairs.every(e => e.closest('dl'))"
                  " && document.querySelectorAll('dt').length === document.querySelectorAll('dd').length;"))
        driver.find_element(By.CSS_SELECTOR, ".drawer .close").click()
        driver.find_element(By.ID, "topology-tab").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "svg.topology")))
        nodes = driver.find_elements(By.CSS_SELECTOR, "g.svg-node")
        check("topology exposes named keyboard nodes", len(nodes) == 2 and "接口 eth0" in nodes[1].get_attribute("aria-label"))
        driver.execute_script("arguments[0].focus()", nodes[0])
        check("SVG focus ring is an explicit graphic", len(driver.find_elements(By.CSS_SELECTOR, ".svg-focus")) == 1)
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        check("topology arrow keys update shared URL selection", "if=if-eth0" in driver.current_url)
        check("topology does not fabricate remote peers", driver.page_source.count("对端未观察") >= 2)
        check("every aria-labelledby reference resolves",
              driver.execute_script(
                  "return [...document.querySelectorAll('[aria-labelledby]')]"
                  ".every(e => e.getAttribute('aria-labelledby').trim().split(/\\s+/)"
                  ".every(id => document.getElementById(id)))"))
        check("topology node text stays inside its node box",
              driver.execute_script(
                  "return [...document.querySelectorAll('g.svg-node')].every(g => {"
                  " const box = g.querySelector('.svg-node-box').getBoundingClientRect();"
                  " return [...g.querySelectorAll('text')].every(t => {"
                  "  const r = t.getBoundingClientRect();"
                  "  return r.left >= box.left - 0.5 && r.right <= box.right + 0.5"
                  "      && r.top >= box.top - 0.5 && r.bottom <= box.bottom + 0.5; }); });"))
        shot("topology-light.png")

        driver.find_element(By.LINK_TEXT, "查询").click()
        check_aria_flags("DNS form")
        check("DNS types follow backend declaration", [e.get_attribute("value") for e in driver.find_elements(By.CSS_SELECTOR, "#dns-type option")] == ["A", "AAAA"])
        driver.find_element(By.ID, "dns-name").send_keys("fixture.invalid")
        driver.find_element(By.CSS_SELECTOR, "form .button.secondary").click()
        wait.until(EC.presence_of_element_located((By.ID, "dns-result-title")))
        check("DNS success renders actual query and answers", "noerror" in driver.page_source and "192.0.2.53" in driver.page_source)
        check("missing answer source is named, not inferred", "答案来源 —（后端未提供）" in driver.page_source)
        driver.find_element(By.ID, "dns-name").send_keys(Keys.CONTROL, "a")
        driver.find_element(By.ID, "dns-name").send_keys(Keys.BACK_SPACE)
        driver.find_element(By.CSS_SELECTOR, "form .button.secondary").click()
        wait.until(EC.presence_of_element_located((By.ID, "dns-name-error")))
        check("empty DNS name validates inline", "名称为空" in driver.page_source)
        Api.mode = "no_observation"
        driver.find_element(By.ID, "dns-name").send_keys("fixture.invalid")
        driver.find_element(By.CSS_SELECTOR, "form .button.secondary").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".notice[role='alert']")))
        check("DNS answer without observation is refused, not rendered",
              not driver.find_elements(By.ID, "dns-result-title")
              and "192.0.2.53" not in driver.page_source
              and "无法完成观察" in driver.page_source)
        Api.mode = "ok"

        driver.back()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "#interface-panel")))
        check("browser back restores the previous route", urlparse(driver.current_url).path == "/network/interfaces")
        check("browser back restores the URL view and selection",
              "view=topology" in driver.current_url and "if=if-eth0" in driver.current_url)
        check("browser back re-renders the restored topology view",
              len(driver.find_elements(By.CSS_SELECTOR, "g.svg-node")) == 2)
        driver.forward()
        wait.until(EC.presence_of_element_located((By.ID, "dns-name")))
        check("browser forward restores the next route", urlparse(driver.current_url).path == "/dns/resolve")

        # ---- v0.2.0 write path: plan, apply, operation, conflict, unknown ----
        Api.reset()
        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        check("a deep link opens the config drawer on its basis revision",
              "依据 revision" in driver.page_source and "net-7" in driver.page_source)
        applied_face = driver.execute_script(
            "return [...document.querySelectorAll('#config-panel .evidence-field')]"
            ".find(field => field.querySelector('dt').textContent === 'applied').textContent")
        check("the four faces are listed side by side and applied stays unconfirmed",
              all(face in driver.page_source for face in ("desired", "effective", "applied", "actual"))
              and "owner 未确认" in applied_face
              and "no owner-confirmed apply for this interface" in applied_face
              and "up" not in applied_face)
        check_aria_flags("config drawer")
        check("the action selector starts from desired admin state",
              driver.find_element(By.ID, "write-action-admin_down").get_attribute("aria-checked") == "true")
        check("no IPv4 form is rendered before an IPv4 action is chosen",
              not driver.find_elements(By.ID, "write-address"))
        shot("config-drawer.png")

        # The complete write form: replace target picker, address, prefix and the
        # two buttons, scanned for accessible names and resolvable IDREFs.
        driver.find_element(By.ID, "write-action-ipv4_replace").click()
        wait.until(EC.presence_of_element_located((By.ID, "write-replace-target")))
        options = driver.find_elements(By.CSS_SELECTOR, "#write-replace-target option")
        check("the replace target picker names every candidate and disables what is not selectable",
              [option.get_attribute("value") for option in options] == ["", "192.0.2.2/24", "2001:db8::2/64"]
              and options[1].is_enabled() and not options[2].is_enabled())
        check_accessible_names("complete write form")

        driver.find_element(By.ID, "write-action-ipv4_add").click()
        wait.until(EC.presence_of_element_located((By.ID, "write-address")))
        check("the IPv4 form states that v0.2.0 has no delete entry",
              "v0.2.0 不提供删除地址入口" in driver.page_source)
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "write-error-summary")))
        check("submitting an empty form moves focus to the error summary",
              driver.execute_script("return document.activeElement.id") == "write-error-summary")
        check("the error summary links to fields and inline errors stay",
              driver.find_element(By.CSS_SELECTOR, "#write-error-summary a[href='#write-address']").is_displayed()
              and driver.find_element(By.ID, "write-address").get_attribute("aria-invalid") == "true"
              and driver.find_element(By.ID, "write-address-error").is_displayed())
        driver.find_element(By.ID, "write-address").send_keys("10.14.0.1/24")
        driver.find_element(By.ID, "write-prefix").send_keys("24")
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "write-address-error")))
        check("a typed CIDR is refused as typed instead of being split",
              "不含 /前缀" in driver.page_source)
        address = driver.find_element(By.ID, "write-address")
        address.send_keys(Keys.CONTROL, "a")
        address.send_keys("10.14.0.9")
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        panel_text = driver.find_element(By.CSS_SELECTOR, ".plan-panel").text
        check("the plan review lists steps and impact without progress or completion",
              "步骤" in panel_text and "影响范围" in panel_text and "%" not in panel_text and "已完成" not in panel_text)
        check("the execute label names the consequence",
              driver.find_element(By.ID, "execute").text.strip() == "为 eth0 添加地址 10.14.0.9/24")
        check("execute is the only accent-solid control on the screen",
              len(driver.find_elements(By.CSS_SELECTOR, ".button.primary")) == 1)
        check_accessible_names("plan review")
        shot("plan-review.png")

        interfaces_before = Api.interfaces_calls
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.ID, "view-operation")))
        check("an accepted submit names its operation and offers one exit",
              "已受理" in driver.page_source and "op-fixture" in driver.page_source)
        check("one intent used exactly one idempotency key",
              len(Api.apply_keys) == 1 and len(set(Api.apply_keys)) == 1)
        check("a plan without irreversible points is applied without an acknowledgement",
              Api.apply_bodies[-1]["confirm_irreversible"] is False)
        wait.until(lambda d: Api.interfaces_calls > interfaces_before)
        check("the interface table is re-read instead of optimistically updated",
              Api.interfaces_calls > interfaces_before)

        driver.find_element(By.ID, "view-operation").click()
        wait.until(EC.presence_of_element_located((By.ID, "operation-effects")))
        check("an operation has its own address",
              urlparse(driver.current_url).path == "/operations/op-fixture")
        check("the identity four-tuple is listed separately",
              all(field in driver.page_source
                  for field in ("installation_id", "operation_owner", "request_id", "idempotency_key")))
        check("the effect vector keeps three independent columns",
              len(driver.find_elements(By.CSS_SELECTOR, "table[aria-labelledby='operation-effects'] tbody tr")) == 3)
        check("the revision five values are listed side by side",
              len(driver.find_elements(By.CSS_SELECTOR, "table[aria-labelledby='operation-revisions'] thead th")) == 5)
        check("a non-terminal operation is polled with a named ceiling",
              "受限轮询中" in driver.page_source)
        # A hidden page is paused, not failed: it must not spend the ceiling.
        Api.applying_reads = 30
        driver.execute_script(
            "Object.defineProperty(document, 'hidden', {get: () => true, configurable: true});")
        calls_when_hidden = Api.operation_calls
        budget_when_hidden = driver.find_element(By.ID, "poll-budget").text
        time.sleep(5.2)  # more than two poll intervals
        check("a hidden page spends no poll attempt",
              Api.operation_calls == calls_when_hidden
              and driver.find_element(By.ID, "poll-budget").text == budget_when_hidden)
        driver.execute_script("delete document.hidden;")
        Api.applying_reads = Api.operation_calls
        wait.until(lambda d: "owner 已确认生效" in d.page_source and "受限轮询中" not in d.page_source)
        check("polling stops at the terminal phase", "applied" in driver.page_source)
        check("no retry exit is offered on an operation",
              not any("重试" in button.text for button in driver.find_elements(By.CSS_SELECTOR, "button")))
        check("v0.2.0 states that it cannot cancel an operation", "不提供取消" in driver.page_source)
        check_aria_flags("operation detail")
        shot("operation-detail.png")

        driver.get(base + "/operations/op-recovery")
        wait.until(EC.presence_of_element_located((By.ID, "operation-recovery")))
        check("needs_recovery is its own terminal state and keeps the known effects",
              "部分效果已发生，需要人决定" in driver.page_source
              and "persisted desired remains newer than actual" in driver.page_source)
        check("recovery offers exactly one main action and it is the one this client can perform",
              driver.find_element(By.ID, "recovery-primary").text.strip() == "重新计划"
              and not driver.find_elements(By.ID, "view-interface-state"))
        check("a recovery action without an interface entry is disabled by name",
              len(driver.find_elements(By.CSS_SELECTOR, ".recovery-actions button[disabled]")) == 1
              and "manual_takeover_record" in driver.page_source
              and "未实现该恢复行动" in driver.page_source)
        check_accessible_names("operation recovery")

        # An ACK that never arrived: the backend reports the step that was running
        # as `unknown`. That value belongs to the step vocabulary, so it must be
        # presented by its own name and shape, never as a foreign value.
        driver.get(base + "/operations/op-unknown-step")
        wait.until(EC.presence_of_element_located((By.ID, "operation-steps")))
        unknown_step = driver.execute_script(
            "const item = [...document.querySelectorAll(\"[aria-labelledby='operation-steps'] .step-list li\")]"
            ".find(li => li.querySelector('.mono')?.textContent === 'set-admin');"
            "if (!item) return null;"
            "const presented = item.querySelector('.presented');"
            "return {label: presented.querySelector('.mono').textContent,"
            "        mark: presented.querySelector('.status-mark').className,"
            "        text: item.textContent};")
        check("an unknown step status is presented by its own name, not as a foreign value",
              unknown_step is not None
              and unknown_step["label"] == "未知（需查证）"
              and "mark-unknown" in unknown_step["mark"]
              and "mark-foreign" not in unknown_step["mark"]
              and "后端词表外的值" not in unknown_step["text"])
        check("an unknown step keeps the gateway's named reason",
              "stage=network_link" in unknown_step["text"] and "ack_unknown" in unknown_step["text"])
        check("an unknown operation is terminal and is not polled",
              "受限轮询中" not in driver.page_source)
        check_accessible_names("unknown step operation")

        driver.get(base + "/operations/op-missing")
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".notice[role='alert']")))
        check("a missing record is named and never read as never executed",
              "未找到该 operation 记录" in driver.page_source and "这不证明变更从未执行" in driver.page_source)

        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        driver.find_element(By.ID, "write-action-admin_down").click()
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        keys_before_dialog = len(Api.apply_keys)
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.ID, "confirm-dialog")))
        check("a high-risk action opens a modal confirmation",
              driver.find_element(By.ID, "confirm-dialog").get_attribute("aria-modal") == "true")
        check("the background is inert while the dialog is open",
              driver.execute_script("return document.querySelector('.drawer').hasAttribute('inert')"))
        check("confirmation is not primary and needs an explicit acknowledgement",
              not driver.find_element(By.ID, "confirm-accept").is_enabled()
              and "primary" not in driver.find_element(By.ID, "confirm-accept").get_attribute("class"))
        check_accessible_names("confirmation dialog")
        shot("confirm-dialog.png")

        # The trap walks the controls the dialog can actually focus. The accept
        # button is disabled until the acknowledgement is ticked, so it must not be
        # a Tab stop: Tab at the end wraps to the acknowledgement, never to a
        # control whose focus() is a no-op and never out to the page behind.
        # The dialog itself takes focus on open, so a screen reader announces it
        # before any control inside it; from there Tab enters the ring.
        check("the modal opens with focus inside the dialog",
              active() in ("confirm-dialog", "confirm-ack")
              and driver.execute_script(
                  "const dialog = document.getElementById('confirm-dialog');"
                  "return dialog.contains(document.activeElement);"))
        driver.switch_to.active_element.send_keys(Keys.TAB)
        check("Tab enters the ring at its first focusable control, skipping the disabled accept button",
              active() == "confirm-ack"
              and driver.find_element(By.ID, "confirm-dialog").get_attribute("aria-modal") == "true")
        driver.switch_to.active_element.send_keys(Keys.TAB)
        check("Tab moves to the next enabled control and never leaves the modal",
              active() == "confirm-cancel"
              and driver.execute_script(
                  "return document.getElementById('confirm-dialog').contains(document.activeElement);"))
        driver.switch_to.active_element.send_keys(Keys.TAB)
        check("Tab from the last focusable control wraps to the first",
              active() == "confirm-ack")
        driver.switch_to.active_element.send_keys(Keys.SHIFT, Keys.TAB)
        check("Shift+Tab from the first focusable control wraps to the last",
              active() == "confirm-cancel")
        driver.switch_to.active_element.send_keys(Keys.SHIFT, Keys.TAB)
        check("Shift+Tab steps back through the ring rather than out of it",
              active() == "confirm-ack")
        # An acknowledgement makes the accept button focusable: the ring grows, and
        # the disabled-control special case stops applying.
        driver.find_element(By.ID, "confirm-ack").click()
        check("acknowledging enables the accept button", driver.find_element(By.ID, "confirm-accept").is_enabled())
        driver.switch_to.active_element.send_keys(Keys.SHIFT, Keys.TAB)
        check("Shift+Tab now reaches the accept button it could not before",
              active() == "confirm-accept")
        driver.switch_to.active_element.send_keys(Keys.TAB)
        check("Tab wraps forward from the newly focusable accept button",
              active() == "confirm-ack")
        # Focus parked on the dialog container itself must be pulled back in.
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "confirm-dialog"))
        driver.switch_to.active_element.send_keys(Keys.TAB)
        check("Tab from the dialog container enters the ring instead of leaving it",
              active() == "confirm-ack")
        # Esc is the exit that must never submit, whatever the ring is doing.
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "confirm-accept"))
        driver.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(EC.invisibility_of_element_located((By.ID, "confirm-dialog")))
        check("Esc closes the modal, returns focus to the execute button and submits nothing",
              driver.execute_script("return document.activeElement.id") == "execute"
              and not driver.find_elements(By.ID, "confirm-dialog")
              and len(Api.apply_keys) == keys_before_dialog)
        check("the background is no longer inert after cancelling",
              not driver.execute_script("return document.querySelector('.drawer').hasAttribute('inert')"))
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.ID, "confirm-dialog")))
        driver.find_element(By.ID, "confirm-ack").click()
        driver.find_element(By.ID, "confirm-accept").click()
        wait.until(EC.presence_of_element_located((By.ID, "view-operation")))
        check("an acknowledged confirmation submits once", len(Api.apply_keys) == keys_before_dialog + 1)
        check("only an acknowledged confirmation carries confirm_irreversible",
              Api.apply_bodies[-1]["confirm_irreversible"] is True)
        check("accepting the confirmation moves focus to the status region, not the disabled execute",
              driver.execute_script("return document.activeElement.id") == "write-status")

        Api.mode = "conflict"
        driver.find_element(By.ID, "write-action-admin_up").click()
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        plans_before = Api.plan_calls
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.ID, "reread-and-replan")))
        check("a conflict shows both revisions and where the current one came from",
              "net-7" in driver.page_source and "net-8" in driver.page_source and "冲突响应" in driver.page_source)
        check("a conflict offers no takeover, overwrite or retry",
              not any(word in driver.page_source for word in ("强制接管", "再试一次")))
        check("a revision conflict interrupts as an alert",
              any("revision_conflict" in notice.text
                  for notice in driver.find_elements(By.CSS_SELECTOR, "#write-status .notice[role='alert']")))
        check("a conflict marks the basis revision as expired",
              "已过期" in driver.find_element(By.ID, "basis-stale").text
              and "net-8" in driver.find_element(By.ID, "basis-stale").text
              and "已过期" in driver.find_element(By.ID, "drawer-basis-stale").text)
        shot("conflict.png")
        driver.find_element(By.ID, "reread-and-replan").click()
        wait.until(lambda d: Api.plan_calls > plans_before)
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        check("re-reading and re-planning is the only exit from a conflict",
              not driver.find_elements(By.ID, "reread-and-replan"))

        Api.mode = "unknown"
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.ID, "requery-by-key")))
        check("an unknown outcome names the idempotency key it submitted",
              Api.apply_keys[-1] in driver.page_source and "提交结果未知" in driver.page_source)
        check("an unknown outcome offers a re-query and no resend",
              len([button for button in driver.find_elements(By.CSS_SELECTOR, "button")
                   if "重发" in button.text or "再提交" in button.text]) == 0)
        plans_when_unknown = Api.plan_calls
        keys_when_unknown = len(Api.apply_keys)
        check("an unknown outcome locks the form against a second key",
              not driver.find_element(By.ID, "generate-plan").is_enabled()
              and not driver.find_element(By.ID, "execute").is_enabled()
              and all(not control.is_enabled()
                      for control in driver.find_elements(By.CSS_SELECTOR, "#write-action button")))
        driver.execute_script("arguments[0].click()", driver.find_element(By.ID, "generate-plan"))
        driver.execute_script("arguments[0].click()", driver.find_element(By.ID, "execute"))
        time.sleep(0.5)
        check("a locked form mints no second plan and submits no second key",
              Api.plan_calls == plans_when_unknown and len(Api.apply_keys) == keys_when_unknown)
        # Closing and re-opening the write surface must not become a way to mint a
        # second key for the same unaccounted submit.
        driver.find_element(By.CSS_SELECTOR, ".drawer .close").click()
        wait.until(EC.invisibility_of_element_located((By.CSS_SELECTOR, ".drawer")))
        driver.find_element(By.CSS_SELECTOR, "tbody tr .link").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".drawer")))
        driver.find_element(By.ID, "open-config").click()
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        check("leaving and re-entering the write surface keeps the unknown outcome locked",
              driver.find_elements(By.ID, "requery-by-key")
              and not driver.find_element(By.ID, "generate-plan").is_enabled()
              and not driver.find_element(By.ID, "execute").is_enabled()
              and Api.apply_keys[-1] in driver.page_source
              and len(Api.apply_keys) == keys_when_unknown)
        # The lock must also survive the page itself: a refresh of this tab, and a
        # tab opened from it, restore the lock and the re-query entry for the
        # original key instead of letting a fresh page mint a second one.
        check("the unresolved key is kept in sessionStorage, not in the URL or localStorage",
              driver.execute_script("return sessionStorage.getItem('loimi.unresolved_key')") == Api.apply_keys[-1]
              and driver.execute_script("return localStorage.getItem('loimi.unresolved_key')") is None
              and Api.apply_keys[-1] not in driver.current_url)
        driver.refresh()
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        check("a refresh restores the write lock and the re-query entry for the original key",
              driver.find_elements(By.ID, "requery-by-key")
              and not driver.find_element(By.ID, "generate-plan").is_enabled()
              and not driver.find_element(By.ID, "execute").is_enabled()
              and all(not control.is_enabled()
                      for control in driver.find_elements(By.CSS_SELECTOR, "#write-action button"))
              and Api.apply_keys[-1] in driver.page_source
              and len(Api.apply_keys) == keys_when_unknown)
        check("a refresh keeps a shell-level re-query entry for the original key",
              driver.find_element(By.ID, "shell-requery-by-key").is_displayed()
              and Api.apply_keys[-1] in driver.find_element(By.ID, "unresolved-key-notice").text)
        check_accessible_names("unknown outcome notice")
        driver.execute_script("arguments[0].click()", driver.find_element(By.ID, "generate-plan"))
        driver.execute_script("arguments[0].click()", driver.find_element(By.ID, "execute"))
        time.sleep(0.5)
        check("a restored lock mints no second plan and submits no second key",
              Api.plan_calls == plans_when_unknown and len(Api.apply_keys) == keys_when_unknown)

        original = driver.current_window_handle
        # window.open needs a user activation, and it is the only way to get a tab
        # that inherits this tab's sessionStorage the way the browser does.
        driver.find_element(By.CSS_SELECTOR, ".sidenav .nav-group").click()
        driver.execute_script("window.open(arguments[0], '_blank');",
                              base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        driver.switch_to.window(driver.window_handles[-1])
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        # Read the live DOM rather than held handles: the freshly opened tab restores
        # the lock while this tab is still settling, and a handle taken before that
        # render is stale by the time it is asked. The assertion is about the lock,
        # not about when the node was created.
        def form_is_locked():
            return driver.execute_script(
                "const plan = document.getElementById('generate-plan');"
                "const execute = document.getElementById('execute');"
                "return !!document.getElementById('requery-by-key')"
                "  && !!plan && !!execute && plan.disabled && execute.disabled;")

        wait.until(lambda d: form_is_locked())
        check("a tab opened from this one restores the same lock and the same key",
              form_is_locked()
              and driver.execute_script("return sessionStorage.getItem('loimi.unresolved_key')") == Api.apply_keys[-1]
              and len(Api.apply_keys) == keys_when_unknown)
        driver.close()
        driver.switch_to.window(original)
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))

        Api.mode = "key_not_found"
        driver.find_element(By.ID, "requery-by-key").click()
        wait.until(EC.presence_of_element_located((By.ID, "requery-by-key-again")))
        check("a key re-query that finds nothing keeps the form locked and re-queries the same key",
              not driver.find_element(By.ID, "generate-plan").is_enabled()
              and not driver.find_element(By.ID, "execute").is_enabled()
              and Api.apply_keys[-1] in driver.page_source
              and len(Api.apply_keys) == keys_when_unknown)
        Api.mode = "ok"
        driver.find_element(By.ID, "requery-by-key-again").click()
        wait.until(lambda d: urlparse(d.current_url).path == "/operations/op-fixture")
        wait.until(EC.presence_of_element_located((By.ID, "operation-effects")))
        check("the re-query by key opens the operation that was accepted",
              urlparse(driver.current_url).path == "/operations/op-fixture"
              and "op-fixture" in driver.page_source
              and bool(driver.find_elements(By.ID, "operation-effects")))
        check("resolving the key clears the persisted lock",
              driver.execute_script("return sessionStorage.getItem('loimi.unresolved_key')") is None
              and not driver.find_elements(By.ID, "unresolved-key-notice"))
        Api.mode = "ok"

        # A conflict that names no other revision still expires the basis: the
        # gateway refused a submit made at it, so what the re-read shows cannot
        # make a refused basis look current.
        Api.mode = "conflict_nameless"
        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        driver.find_element(By.ID, "write-action-ipv4_add").click()
        driver.find_element(By.ID, "write-address").send_keys("10.14.0.9")
        driver.find_element(By.ID, "write-prefix").send_keys("24")
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.ID, "reread-and-replan")))
        check("a conflict that names no other revision still expires the basis",
              "已过期" in driver.find_element(By.ID, "basis-stale").text
              and "已过期" in driver.find_element(By.ID, "drawer-basis-stale").text)
        check("a nameless conflict says where its current side came from",
              "冲突后重新读取" in driver.page_source)
        Api.mode = "ok"

        # An action the backend does not declare writable is not a control at all:
        # the ring skips it and the form starts on the first writable action.
        Api.writable = {"admin_state": False, "ipv4_add": True, "ipv4_replace": True,
                        "unsupported_reason": "admin state is read-only for this interface"}
        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        check("an action the backend does not declare writable renders no radio",
              not driver.find_elements(By.ID, "write-action-admin_up")
              and not driver.find_elements(By.ID, "write-action-admin_down")
              and len(driver.find_elements(By.CSS_SELECTOR, "#write-action [role=radio]")) == 2
              and "不可写" in driver.page_source)
        check("the form seeds the first writable action",
              driver.find_element(By.ID, "write-action-ipv4_add").get_attribute("aria-checked") == "true")
        driver.execute_script("arguments[0].focus()", driver.find_element(By.ID, "write-action-ipv4_add"))
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        check("arrow keys move to the next writable action",
              driver.execute_script("return document.activeElement.id") == "write-action-ipv4_replace"
              and driver.find_element(By.ID, "write-action-ipv4_replace").get_attribute("aria-checked") == "true")
        driver.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        check("the ring wraps over the non-writable actions instead of landing on them",
              driver.execute_script("return document.activeElement.id") == "write-action-ipv4_add"
              and driver.find_element(By.ID, "write-action-ipv4_add").get_attribute("aria-checked") == "true")
        check_accessible_names("partially writable form")
        Api.writable = None

        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        driver.find_element(By.ID, "write-action-ipv4_add").click()
        driver.find_element(By.ID, "write-address").send_keys("10.14.0.9")
        driver.find_element(By.ID, "write-prefix").send_keys("24")
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        Api.mode = "rejected"
        driver.find_element(By.ID, "execute").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".notice[role='alert']")))
        check("a named kernel refusal keeps the session and the input",
              "stage=network_link" in driver.page_source
              and driver.execute_script("return sessionStorage.getItem('loimi.credential')") == "contract-fixture-token"
              and driver.find_element(By.ID, "write-address").get_attribute("value") == "10.14.0.9")
        Api.mode = "ok"

        driver.set_window_size(768, 900)
        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "config-faces-title")))
        check("below 1024 the config drawer renders no form at all",
              not driver.find_elements(By.ID, "generate-plan") and not driver.find_elements(By.ID, "write-address"))
        check("below 1024 the reason and the local alternative are named",
              "降级只读区" in driver.page_source and "curl" in driver.page_source)
        driver.set_window_size(1440, 900)

        # ---- sessionStorage unavailable: fail closed, and stay closed on refresh ----
        # The write path keeps the unresolved idempotency key in sessionStorage. A
        # page that cannot persist it cannot keep its lock across a refresh, so no
        # write entry may be offered at all — not a form that fails later, and not
        # an unlocked one after reload.
        #
        # `partial` is the case a short probe misses: the store still takes small
        # entries but has one character less room than a real key entry costs, so a
        # probe that wrote `1` would report Ready and the lock would fail exactly
        # when an unaccounted submit needs it. Its limit charges the slot name as
        # well as the value, so a probe written into a shorter slot than the lock
        # is refused one character later than the lock and reports Ready over a
        # store that will refuse the only write the page needs.
        for mode in ("missing", "unwritable", "partial"):
            driver.get(broken_storage_url(mode))
            # A document with no usable sessionStorage also cannot restore the
            # credential, so this page starts at the gate: the token then lives
            # only in memory, which is the truthful degraded path.
            # A `partial` store still takes the short credential, so its page may
            # arrive authenticated while `missing`/`unwritable` arrive at the gate.
            sign_in_if_needed("config-faces-title")
            check(f"the read-only views still render when sessionStorage is {mode}",
                  "当前状态（四面分列）" in driver.page_source and "desired" in driver.page_source)
            check(f"no write entry exists when sessionStorage is {mode}",
                  not driver.find_elements(By.ID, "generate-plan")
                  and not driver.find_elements(By.ID, "write-address")
                  and not driver.find_elements(By.CSS_SELECTOR, "#write-action [role=radio]"))
            check(f"the storage failure is a named read-only state, not a missing panel ({mode})",
                  bool(driver.find_elements(By.ID, "storage-readonly"))
                  and "写入口已关闭" in driver.page_source
                  and "sessionStorage" in driver.page_source)
            check(f"the storage refusal names its own cause, not one merged error ({mode})",
                  has_storage_state(driver, STORAGE_STATE[mode]))
            if mode == "partial":
                # The refusal must say *why*: a store that is nearly full is not a
                # store that is missing, and the operator's fix differs.
                check("a nearly full store is refused as a quota problem, not as a missing store",
                      "配额" in driver.find_element(By.ID, "storage-readonly").text
                      and "未提供" not in driver.find_element(By.ID, "storage-readonly").text)
            check(f"the CLI alternative is offered next to the storage refusal ({mode})",
                  "curl" in driver.find_element(By.ID, "storage-readonly").text)
            # A refresh is exactly the case the lock protects against: the named
            # refusal must come back, not a fresh form with a fresh key.
            keys_before_refresh = len(Api.apply_keys)
            plans_before_refresh = Api.plan_calls
            driver.refresh()
            # The refresh cannot restore the credential from a store that does not
            # work, so the gate is the first honest answer; sign in again and the
            # write entry must still be refused.
            sign_in_if_needed("config-faces-title")
            check(f"a refresh with sessionStorage still {mode} keeps every write entry disabled",
                  not driver.find_elements(By.ID, "generate-plan")
                  and not driver.find_elements(By.ID, "write-address")
                  and bool(driver.find_elements(By.ID, "storage-readonly"))
                  and has_storage_state(driver, STORAGE_STATE[mode])
                  and len(Api.apply_keys) == keys_before_refresh
                  and Api.plan_calls == plans_before_refresh)
            # A `partial` store keeps the session through a refresh, so the stored
            # credential is proof this case is a key-length refusal and not a
            # missing store wearing a quota message.
            if mode == "partial":
                check("a nearly full store still holds the short credential, so only "
                      "the key-length write fails",
                      driver.execute_script(
                          "return sessionStorage.getItem('loimi.credential')") == "contract-fixture-token")
            check_accessible_names(f"storage read-only state ({mode})")
            shot(f"storage-{mode}-readonly.png")

        # ---- the store is lost while the page is already open ----
        # A page that measured Ready must not submit into a store it can no longer
        # write: an unknown outcome would then have no lock to restore after a
        # refresh. Nothing is sent, and the state is named rather than implied.
        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "generate-plan")))
        check("a page that measured a healthy store renders the form",
              not driver.find_elements(By.ID, "storage-readonly"))
        driver.find_element(By.ID, "write-action-ipv4_add").click()
        driver.find_element(By.ID, "write-address").send_keys("10.14.0.9")
        driver.find_element(By.ID, "write-prefix").send_keys("24")
        driver.find_element(By.ID, "generate-plan").click()
        wait.until(EC.presence_of_element_located((By.ID, "plan-title")))
        keys_before_loss = len(Api.apply_keys)
        # The store turns unwritable under the open page, after the form and its
        # plan already exist. Nothing in the page is touched by the test: the
        # submission itself must discover this.
        install_storage_write_refusal(driver)
        driver.find_element(By.ID, "execute").click()
        time.sleep(0.5)
        check("a submit into a store that just became unwritable sends no request",
              len(Api.apply_keys) == keys_before_loss)
        check("the lost store is re-evaluated on the page that already had a form",
              has_storage_state(driver, "storage_unwritable"))
        check("the page that lost its store names the condition instead of staying Ready",
              "写入口已关闭" in driver.find_element(By.ID, "storage-readonly").text
              and not driver.find_elements(By.ID, "generate-plan")
              and not driver.find_elements(By.ID, "execute"))
        check("the refused submit produced no operation and no unknown outcome",
              not driver.find_elements(By.ID, "view-operation")
              and not driver.find_elements(By.ID, "requery-by-key")
              and driver.execute_script(
                  "return sessionStorage.getItem('loimi.unresolved_key')") is None)
        # The store comes back: re-measuring is the documented exit, and it must
        # restore the form without a reload — the loader is a re-read, not the fix.
        restore_storage_writes(driver)
        driver.find_element(By.ID, "storage-recheck").click()
        wait.until(EC.presence_of_element_located((By.ID, "generate-plan")))
        check("re-checking storage restores the form once the store takes writes again",
              not driver.find_elements(By.ID, "storage-readonly")
              and driver.execute_script("return sessionStorage.getItem('loimi.unresolved_key')") is None)
        shot("storage-lost-midpage.png")

        # ---- an unaccounted submit whose lock cannot be persisted ----
        # The probe passes, the submit is sent, and the lock write then fails. The
        # lock must still stop the form, the failure must be named, and — the point
        # of the whole exercise — a refresh must not come back unlocked.
        driver.get(broken_lock_url())
        sign_in_if_needed("config-faces-title")
        check("a store that refuses only the lock write still passes the health probe",
              bool(driver.find_elements(By.ID, "generate-plan"))
              and not driver.find_elements(By.ID, "storage-readonly"))
        keys_before_lock = len(Api.apply_keys)
        submit_once_and_wait_for_lock("requery-by-key", api_mode="unknown")
        check("the unaccounted submit was sent once", len(Api.apply_keys) == keys_before_lock + 1)
        check("the lock is held in memory even though it could not be persisted",
              Api.apply_keys[-1] in driver.page_source
              and not driver.find_elements(By.ID, "generate-plan"))
        check("a lock that could not be persisted is a named read-only state",
              has_storage_state(driver, "storage_lock_unpersisted"))
        check("the unpersisted lock says a refresh would release it",
              "刷新" in driver.find_element(By.ID, "storage-readonly").text
              and "内存" in driver.find_element(By.ID, "storage-readonly").text)
        check("the unpersisted lock offers the re-query, not a reload",
              bool(driver.find_elements(By.ID, "storage-requery-by-key"))
              and not driver.find_elements(By.ID, "storage-recheck"))
        check("the shell notice repeats the refresh hazard for the unpersisted lock",
              bool(driver.find_elements(By.ID, "unresolved-key-unpersisted")))
        # The page cannot make the store take the key, so it does the one thing
        # left: it asks before the document is replaced. A silent refresh here is
        # the release path this whole finding is about. A browser turns the
        # handler's non-empty return value into that prompt, so the return value
        # is what is asserted — not a synthetic event's defaultPrevented.
        check("an unpersisted lock asks before the document is replaced",
              driver.execute_script(
                  "if (typeof window.onbeforeunload !== 'function') return false;"
                  "const answer = window.onbeforeunload(new Event('beforeunload'));"
                  "return typeof answer === 'string' && answer.includes('刷新');"))
        check("the store never took the lock this page is holding",
              driver.execute_script("return sessionStorage.getItem('loimi.unresolved_key')") is None)
        check_accessible_names("unpersisted lock state")
        shot("storage-lock-unpersisted.png")
        # The plan and the form are gone, but the outcome is not: nothing on this
        # page may become a resend.
        check("the read-only state during an unaccounted submit offers no execute control",
              not driver.find_elements(By.ID, "execute"))
        Api.mode = "ok"
        driver.execute_script("arguments[0].click()", driver.find_element(By.ID, "storage-requery-by-key"))
        wait.until(lambda d: urlparse(d.current_url).path == "/operations/op-fixture")
        check("the re-query by key resolves the unpersisted lock",
              driver.execute_script("return sessionStorage.getItem('loimi.unresolved_key')") is None
              and not driver.find_elements(By.ID, "unresolved-key-notice"))
        # Re-open the write surface on the same store: the resolved lock must leave
        # no slot behind for a refreshed page to restore.
        driver.get(broken_lock_url())
        sign_in_if_needed("config-faces-title")
        check("the resolved lock leaves no stale slot behind for a refreshed page",
              not driver.find_elements(By.ID, "unresolved-key-notice")
              and bool(driver.find_elements(By.ID, "generate-plan"))
              and not driver.find_elements(By.ID, "storage-readonly"))
        check("the unload guard is gone once the key is accounted for",
              driver.execute_script("return window.onbeforeunload === null"))

        # The permission gate, not the app, is what the user sees without a store:
        # a credential cannot be persisted either, and that is said, not hidden.
        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config&nostorage=missing")
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        check("a refreshed page with no usable sessionStorage returns to the credential gate",
              "提供管理凭据" in driver.page_source)

        driver.get(base + "/network/interfaces?view=table&if=if-eth0&panel=config")
        wait.until(EC.presence_of_element_located((By.ID, "generate-plan")))
        check("a healthy sessionStorage keeps the normal write entry",
              not driver.find_elements(By.ID, "storage-readonly")
              and driver.find_element(By.ID, "generate-plan").is_enabled())

        # ---- v0.3.0 LAN view: read-only evidence and the two lifecycle verbs ----
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("the LAN route is reachable from the navigation",
              driver.find_element(By.CSS_SELECTOR, "nav.sidenav a[href='/lan']")
              .get_attribute("aria-current") == "page")
        check("the LAN view names the slice, not a broader capability claim",
              "网关上网切片" in driver.page_source
              and "DHCPv4" in driver.page_source
              and "未实现：DHCPv6/RA" in driver.page_source)
        check("the gateway's own lifecycle word is rendered verbatim",
              lan_state_attr("data-state") == "运行中")
        check("a word inside the lifecycle vocabulary is not flagged as foreign",
              lan_state_attr("data-foreign") == "false")
        check("the gateway's named reason is shown verbatim next to the word",
              "lan_running" in driver.page_source)
        check("the reason row points at an explanation that is labelled as the UI's",
              "界面对该原因类别的解释" in driver.find_element(By.ID, "lan-reason-note").text)
        # Each lifecycle word sighting carries its own id: the lifecycle card and the
        # NAT card both render a word, and a shared id would make `getElementById`
        # (and every IDREF) resolve to whichever one came first.
        check("the LAN view renders its lifecycle word and its NAT word under distinct ids",
              lan_state_attr("data-state") == "运行中" and lan_nat_word() == "运行中"
              and driver.execute_script(
                  "return [...document.querySelectorAll('[id]')].map(e => e.id)"
                  ".filter((id, i, all) => all.indexOf(id) !== i);") == [])
        check("a running slice offers stop and refuses a second start by kind",
              not driver.find_element(By.ID, "lan-start").is_enabled()
              and driver.find_element(By.ID, "lan-stop").is_enabled()
              and "already_started" in driver.find_element(By.ID, "lan-start-reason").text)
        check("the refused control's label carries the same verdict as its reason",
              "不可用" in lan_control_text("lan-start")
              and "不可用" not in lan_control_text("lan-stop")
              and "不可用" not in lan_control_text("lan-stop", "reason"))
        check("a refused lifecycle control does not keep the pressable border",
              driver.execute_script(
                  "const disabled = getComputedStyle(document.getElementById('lan-start'));"
                  "const enabled = getComputedStyle(document.getElementById('lan-stop'));"
                  "return disabled.borderColor !== enabled.borderColor"
                  " && disabled.color !== enabled.color;"))
        check("a refused lifecycle control states its reason as text, not by colour alone",
              lan_control_text("lan-start", "reason").strip() != "")
        check("the single primary control on a running slice is stop, not start",
              driver.execute_script(
                  "const primary = [...document.querySelectorAll('.button.primary')];"
                  "return primary.length === 1 && primary[0].id === 'lan-stop'"
                  " && !document.getElementById('lan-start').classList.contains('primary');"))
        check("a running slice presents the leases restored at the last start",
              lan_row("restored（最近一次启动从租约账本恢复的租约数）") == "1")
        check("the plan projection is labelled as configuration, not observation",
              "配置事实，不是观测" in driver.page_source
              and "lease-path（配置文件所有，只读）" in driver.page_source
              and "/var/lib/loimi/leases.toml" in driver.page_source)
        check("the plan lists the pool, the LAN DNS listener and its own upstreams",
              "10.14.0.0/24" in driver.page_source and "10.14.0.1:53" in driver.page_source
              and "192.0.2.53:53" in driver.page_source)
        check("the eBPF card shows rewrite ownership and forwarding",
              lan_row("owned（本网关持有）") == "true"
              and lan_row("net.ipv4.ip_forward") == "1"
              and "ownct_active" in driver.page_source)
        check("the NAT card is titled for forwarding as well as rewriting",
              driver.find_element(By.ID, "lan-nat-title").text.strip() == "NAT 与转发")
        # ---- the forwarding record: the third fact beside the sysctl and `owned` ----
        # `net.ipv4.ip_forward` is one value for the whole namespace, so a `1`
        # cannot say whose it is. The record does, and the card shows its owner —
        # as a value, not as a boolean, because the whole point is *which* slice.
        check("the NAT card shows the owner the forwarding record names",
              lan_forwarding_owner() == Api.lan_forwarding_owner
              and Api.lan_forwarding_owner != "")
        check("the owner row is not the instance's own ownership claim",
              lan_row("owned（本网关持有）") == "true"
              and lan_forwarding_owner() != lan_row("owned（本网关持有）")
              and lan_forwarding_owner() == FORWARDING_OWNER)
        # The record's path is configuration, and it is the *namespace's* path —
        # not the lease book's. The plan row must show it, and it must not be the
        # per-slice `<lease_path>.forwarding` spelling this build refuses.
        check("the plan projection names the namespace's forwarding record",
              lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）")
              == FORWARDING_STATE_PATH
              and FORWARDING_STATE_PATH != "/var/lib/loimi/leases.toml")
        check("the plan does not present the lease book as the forwarding record",
              ".forwarding" not in
              (lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）") or "")
              and "leases.toml" not in
              (lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）") or ""))
        # B8: the record name carries the *incarnation* as well as the inode, so two
        # incarnations of one inode are two paths. A page that printed the server's
        # path verbatim passes either way; what this check adds is that the served
        # path really is the two-number shape — a fixture (and a gateway) serving the
        # inode-only B7 name would leave the operator comparing the wrong field.
        check("the plan's record path carries both the inode and the incarnation",
              NETNS_INODE in (lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）") or "")
              and NETNS_COOKIE in (lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）") or "")
              and (lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）") or "")
              == f"/run/loimi/forwarding-{NETNS_INODE}-{NETNS_COOKIE}.toml")
        # And the card's own copy of what that path is: the identity behind the
        # default is a triple, and the card says so instead of leaving the B7 pair.
        check("the plan card's copy names the identity triple, not the pair",
              "netns_id、boot_id、netns_cookie" in driver.find_element(By.ID, "lan-plan-title")
              .find_element(By.XPATH, "following-sibling::p[1]").text
              and "三元组" in driver.find_element(By.ID, "lan-plan-title")
              .find_element(By.XPATH, "following-sibling::p[1]").text)
        check("the plan card still calls the path configuration, not a sighting",
              "不是本切片的账本" in driver.find_element(By.ID, "lan-plan-title")
              .find_element(By.XPATH, "following-sibling::p[1]").text
              and "不代表记录存在" in driver.find_element(By.ID, "lan-plan-title")
              .find_element(By.XPATH, "following-sibling::p[1]").text)
        # ---- source validation: the third capability, branching on the strict bit ----
        check("the NAT card shows the configured source-validation policy word",
              lan_source("policy") == Api.lan_source_validation)
        check("the NAT card shows the strict bit as its own value, not the policy word",
              lan_source("strict") == str(Api.lan_source_validation_strict).lower()
              and Api.lan_source_validation_strict is True)
        check("the NAT card names the interfaces this epoch made strict",
              lan_source("interfaces") == "，".join(Api.lan_source_validation_interfaces
                                                  or Api.lan_wan_interfaces)
              and lan_source("interfaces") != "off")
        check("the NAT card names the word that produced the source-validation verdict",
              "source_validation_strict" in (lan_row("source_validation_reason") or ""))
        check("a strict rp_filter slice reads as protected, with the sysctl named",
              "已生效" in (lan_source_verdict() or "")
              and "未生效" not in (lan_source_verdict() or "")
              and "rp_filter" in driver.find_element(By.ID, "lan-nat-source-note").text)
        check("the source-validation note says the evidence is the readback, not counters",
              "计数器" in driver.find_element(By.ID, "lan-nat-source-note").text
              and "InReceives" in driver.find_element(By.ID, "lan-nat-source-note").text)
        check("the plan's source-validation row is configuration, naming policy and ingress",
              "rp_filter" in (lan_row("source-validation（配置的源地址校验策略）") or "")
              and "ingress：wan0" in (lan_row("source-validation（配置的源地址校验策略）") or ""))
        check("the plan row does not claim a source-validation gap it does not have",
              "具名缺口" not in (lan_row("source-validation（配置的源地址校验策略）") or ""))
        check("the plan requests rewriting", "流量验证" in lan_row("masquerade（是否要求地址改写）"))
        check("DHCP counters keep every wire name, including zeros",
              all(lan_counter_row(name) is not None
                  for name in ("discover", "request", "decline", "release", "offers",
                               "acks", "naks", "other_server", "malformed", "lease_errors")))
        # m7: `quarantined` is a `DhcpCounters` field core emits and the core design
        # keeps separate from `naks`/`lease_errors` (a dropped DISCOVER under an
        # operator policy is not a lease fault). It has its own row, it prints the
        # gateway's number, and it is not a copy of another counter's value.
        row = lan_counter_row("quarantined")
        check("the quarantine counter has its own DHCP row with its own label",
              row is not None and row[1] != "" and "隔离" in row[1])
        check(f"the quarantine counter prints the gateway's value {Api.lan_quarantined}, "
              "not a zero placeholder",
              row is not None and row[2] == str(Api.lan_quarantined)
              and Api.lan_quarantined != 0)
        check("the quarantine counter is not folded into naks or lease_errors",
              row is not None
              and row[2] != lan_counter_row("naks")[2]
              and row[2] != lan_counter_row("lease_errors")[2])
        # `silent` records a protocol duty, not a fault: RFC 2131 §4.3.2 makes
        # silence a **MUST** for an unknown INIT-REBOOT client. A page that dropped
        # this row would make that duty read as a frame that never arrived, and one
        # that folded it into `naks` would report a rejection the client was never
        # sent. The fixture serves silence, rejection and server fault as three
        # distinct numbers so the row assertions below can tell them apart.
        silent_row = lan_counter_row("silent")
        check("the silent counter has its own DHCP row with its own label",
              silent_row is not None and silent_row[1] != "" and "静默" in silent_row[1])
        check(f"the silent counter prints the gateway's value {Api.lan_silent}, "
              "not a zero placeholder",
              silent_row is not None and silent_row[2] == str(Api.lan_silent)
              and Api.lan_silent != 0)
        check("the silent counter is not folded into naks or malformed",
              silent_row is not None
              and silent_row[2] != lan_counter_row("naks")[2]
              and silent_row[2] != lan_counter_row("malformed")[2])
        check("silence, rejection and server fault are three different labelled rows",
              len({silent_row[1], lan_counter_row("naks")[1],
                   lan_counter_row("malformed")[1]}) == 3)
        check("every DHCP counter row names a distinct wire counter",
              len({lan_counter_row(name)[0] for name in
                   ("discover", "request", "decline", "release", "offers", "acks",
                    "naks", "other_server", "malformed", "lease_errors", "quarantined",
                    "silent")}) == 12)
        check("DNS counters keep their own names",
              all(name in driver.page_source
                  for name in ("forwarded", "servfail", "rejected", "tcp_fallback", "timeout")))
        leases = driver.execute_script(
            "return [...document.querySelectorAll('#lan-leases-table tbody tr')]"
            ".map(row => [...row.querySelectorAll('td')].map(cell => cell.textContent.trim()));")
        check("leases render as lease facts ordered by address",
              len(leases) == 2
              and leases[0][1] == "10.14.0.100" and leases[1][1] == "10.14.0.101")
        check("a lease state is labelled as a lease fact and never as an L1 word",
              leases[0][2].startswith("已绑定") and leases[1][2].startswith("已 Offer")
              and not any(word in leases[0][2] + leases[1][2] for word in L1_WORDS))
        check("the lease surface states that client is a lease key, not a credential",
              "不是授权凭证" in driver.page_source)
        check("a lease with no hostname says so instead of showing an empty cell",
              "—（未提供）" in leases[1][3])
        check("the LAN view has no configuration write entry at all",
              not driver.find_elements(By.CSS_SELECTOR, "#lan input, #lan select, #lan textarea")
              and "本视图不提供配置写入" in driver.page_source)
        driver.find_element(By.XPATH, "//button[@role='radio' and text()='深色']").click()
        check("the LAN view repaints on the dark theme",
              driver.execute_script(
                  "return getComputedStyle(document.documentElement).backgroundColor")
                  == DARK_CANVAS
              and driver.execute_script("return getComputedStyle(document.body).color") == DARK_TEXT)
        check("LAN evidence stays readable in dark mode",
              lan_state_attr("data-state") == "运行中"
              and driver.find_element(By.ID, "lan-plan").is_displayed())
        shot("lan-running-dark.png")
        driver.find_element(By.XPATH, "//button[@role='radio' and text()='浅色']").click()
        check_accessible_names("LAN view (running)")
        shot("lan-running.png")

        # Forwarding without rewriting is a supported configuration.
        Api.set_masquerade(False)
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        Api.lan_nat_state = "运行中"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("a forward-only slice still shows the forwarding switch it does own",
              lan_row("net.ipv4.ip_forward") == "1"
              and lan_row("owned（本网关持有）") == "false")
        # The record belongs to the *forwarding* half, not the rewriting half, so a
        # forward-only slice has an owner even though `owned` is false. A card that
        # printed the record only on the ebpf branch would hide the owner on
        # the profile where ownership is the only question left.
        check("a forward-only slice still shows the record's owner beside owned=false",
              lan_forwarding_owner() == FORWARDING_OWNER
              and lan_row("owned（本网关持有）") == "false")
        check("the forward-only profile's plan names the namespace record too",
              lan_row("forwarding_state_path（命名空间转发记录，配置文件所有）")
              == FORWARDING_STATE_PATH)
        # The shipped default is `auto`, which resolves to `off` on a profile that
        # names no `wan_interface`: this is the one profile where the P0-A gap is
        # live. It must be *stated* — strict=false with a named reason and a note —
        # and never rendered as unknown, missing, or protected. The configured word
        # is `auto` while the verdict is `off`, which is exactly the pair a card
        # branching on the policy word would get wrong.
        check("the shipped default is auto resolving to off, not off as a policy word",
              lan_source("policy") == "auto"
              and Api.lan_source_validation_resolved == "off")
        check("an off outcome states the P0-A gap instead of hiding the row",
              lan_source("strict") == "false"
              and "未启用" in (lan_source_verdict() or "")
              and driver.find_element(By.ID, "lan-nat-source-note").text)
        check("an off outcome is not read as 'no data' or as protected",
              "P0-A" in driver.find_element(By.ID, "lan-nat-source-note").text
              and "不把它读成受保护" in driver.find_element(By.ID, "lan-nat-source-note").text
              and "已生效" not in (lan_source_verdict() or "")
              and "未知" not in (lan_source_verdict() or ""))
        check("an off outcome names the module's own reason kind, not the policy word",
              (lan_row("source_validation_reason") or "").startswith(
                  "source_validation_off: "))
        check("an off outcome states it made no interface strict",
              "尚未" in (lan_source("interfaces") or "")
              and lan_source("interfaces") != Api.lan_forwarding_owner)
        check("the forward-only profile's plan row shows auto and its resolution, not a gap",
              (lan_row("source-validation（配置的源地址校验策略）") or "").startswith("auto")
              and "解析为 off" in
              (lan_row("source-validation（配置的源地址校验策略）") or "")
              and "具名缺口" not in
              (lan_row("source-validation（配置的源地址校验策略）") or ""))
        # An explicit `off` is the second configuration that produces the same
        # verdict: the observation keeps reporting what was asked for, so the card
        # must stay in the `off` arm without claiming auto.
        Api.lan_source_validation = SOURCE_VALIDATION_OFF
        Api.lan_source_validation_resolved = SOURCE_VALIDATION_OFF
        Api.lan_source_validation_strict = False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-source-note")))
        check("an explicitly configured off reads the same verdict as auto's off",
              lan_source("policy") == "off"
              and "未启用" in (lan_source_verdict() or "")
              and "未知" not in (lan_source_verdict() or ""))
        check("auto is recognised rather than reported as an unknown policy word",
              not driver.find_elements(By.ID, "lan-nat-source-unknown")
              and driver.find_elements(By.ID, "lan-nat-source-note"))
        check("the explicit-off plan row does not show a resolution arrow it does not need",
              "解析为" not in
              (lan_row("source-validation（配置的源地址校验策略）") or ""))
        check_accessible_names("LAN view (source validation off)")
        # Back to the configured escape-hatch policy for the rest of this profile.
        Api.lan_source_validation = SOURCE_VALIDATION_RP_FILTER
        Api.lan_source_validation_resolved = SOURCE_VALIDATION_RP_FILTER
        Api.lan_source_validation_reason = "auto"
        Api.lan_source_validation_strict = True
        check("the plan requests forwarding only", "只转发" in lan_row("masquerade（是否要求地址改写）"))
        check("the forward-only profile keeps the card's title about both capabilities",
              driver.find_element(By.ID, "lan-nat-title").text.strip() == "NAT 与转发")
        check_accessible_names("LAN view (forward-only profile)")
        # The card under test is the NAT card, so the shot scrolls it into view:
        # a screenshot of the lifecycle card would prove nothing about the profile.
        driver.execute_script(
            "document.getElementById('lan-nat').scrollIntoView({block: 'center'});")
        shot("lan-none-forward-only.png")

        # The default build's four words, seen on the page. They are one
        # `ip_forward` read plus this instance's own `apply` claim, and two of them
        # share the sysctl value `1` while two share the word `已停用`. A gloss that
        # covered the group with one sentence would have to hedge exactly where the
        # operator needs a decision, so the card is walked through all four here:
        # the wrong note for a word is a wrong instruction, not a wording problem.
        for kind, state, forwarding, expected in (
            # (reason, the word that reason is emitted beside, the sysctl that word
            # implies, a phrase only the right note carries). `owned` and
            # `enabled_elsewhere` are the pair that shares `ip_forward = 1`;
            # `enabled_elsewhere` and `disabled` are the pair that shares `已停用`.
            # The state words come from core's own tuple, so a note paired with the
            # wrong word would show up here. The sysctl is served with the word:
            # `需恢复` beside `ip_forward = 1` is not a shape core can emit for
            # drift, and a fixture that served it would let the card's own rows
            # contradict the gloss under test.
            ("nat_forwarding_owned", "运行中", "1", "owned 仍为 false"),
            ("nat_forwarding_drift", "需恢复", "0", "不代表已恢复"),
            ("nat_forwarding_enabled_elsewhere", "已停用", "1", "不归本实例"),
            ("nat_forwarding_disabled", "已停用", "0", "干净状态"),
        ):
            Api.lan_nat_reason = kind
            Api.lan_nat_state = state
            Api.lan_forwarding = forwarding
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-nat-reason-note")))
            check(f"the none card explains the forwarding reason it was handed ({kind})",
                  expected in driver.find_element(By.ID, "lan-nat-reason-note").text
                  and lan_nat_word() == state)
            check(f"the forwarding note is attributed to the view, not to the gateway ({kind})",
                  "不是网关的结论" in driver.find_element(By.ID, "lan-nat-reason-note").text
                  and kind in driver.page_source)
            # The sysctl row is what the note explains, so the two must not
            # disagree: a `1` beside `需恢复`, or a `0` beside `运行中`, is a card
            # whose own evidence contradicts its paragraph.
            check(f"the forwarding note sits beside the switch value it explains ({kind})",
                  lan_row("net.ipv4.ip_forward") == forwarding)
        check_accessible_names("LAN view (forwarding reasons)")
        # One picture of the card where the gloss matters most: `需恢复` beside a
        # reason that is not a retry path, with the `0` that explains the word. The
        # shot is the NAT card, scrolled into view, so a regression in the
        # paragraph is visible rather than described.
        Api.lan_nat_reason, Api.lan_nat_state = "nat_forwarding_drift", "需恢复"
        Api.lan_forwarding = "0"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-reason-note")))
        driver.execute_script(
            "document.getElementById('lan-nat').scrollIntoView({block: 'center'});")
        shot("lan-forwarding-drift.png")
        # A kind this view has never seen is printed verbatim and *said* to be
        # unglossed: on this card too, because the NAT reason is a separate wire
        # field from the lifecycle reason the other card explains.
        Api.lan_nat_reason = "nat_forwarding_frobnicate"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-reason-unknown")))
        check("an unglossed NAT reason kind is named as unglossed, not silently bare",
              "本视图没有该原因类别的说明" in
              driver.find_element(By.ID, "lan-nat-reason-unknown").text
              and "nat_forwarding_frobnicate" in driver.page_source
              and not driver.find_elements(By.ID, "lan-nat-reason-note"))
        check_accessible_names("LAN view (unknown NAT reason)")
        # ---- the decisive pair: rp_filter configured, protection NOT in place ----
        # The kernel's effective value is `max(conf.<if>, conf.all)`, so a
        # per-interface `1` under a namespace-wide `2` is not strict. This is the
        # render a card that branched on the *policy word* would report as
        # protected, so it is served with the two fields deliberately disagreeing.
        # The `phrase` is the cause word the *card's own* note names for this
        # state. The note deliberately lists all four and declines to pick one, so
        # a per-state phrase has to be a word it actually carries; the *specific*
        # cause is read from the wire `source_validation_reason` row beside it.
        for kind, phrase in (
            ("source_validation_override", "override"),
            ("source_validation_drift", "drift"),
            ("source_validation_unreadable", "unreadable"),
            ("source_validation_unconfigured", "unconfigured"),
        ):
            Api.lan_source_validation = SOURCE_VALIDATION_RP_FILTER
            Api.lan_source_validation_strict = False
            Api.lan_source_validation_reason = f"{kind}: fixture evidence for {kind}"
            Api.lan_source_validation_interfaces = None
            Api.lan_nat_reason, Api.lan_nat_state = "nat_forwarding_owned", "需恢复"
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-nat-source-note")))
            check(f"a configured rp_filter that is not strict never reads as protected ({kind})",
                  lan_source("policy") == "rp_filter"
                  and lan_source("strict") == "false"
                  and "未生效" in (lan_source_verdict() or "")
                  and "已生效" not in (lan_source_verdict() or ""))
            check(f"the unenforced verdict names the cause rather than guessing ({kind})",
                  phrase in driver.find_element(By.ID, "lan-nat-source-note").text
                  and kind in (lan_row("source_validation_reason") or ""))
            check_accessible_names(f"LAN view (source validation {kind})")
        check("an unenforced slice still shows the policy it was asked for",
              lan_source("policy") == "rp_filter" and lan_source("strict") == "false")
        driver.execute_script(
            "document.getElementById('lan-nat-source').scrollIntoView({block: 'center'});")
        shot("lan-source-validation-unenforced.png")
        # A policy word this view does not know: named, and no capability invented.
        Api.lan_source_validation = "ebpf"
        Api.lan_source_validation_strict = True
        Api.lan_source_validation_reason = "ebpf: a policy word this build does not know"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-source-unknown")))
        check("an unknown source-validation policy word is named, not interpreted",
              lan_source("policy") == "ebpf"
              and "ebpf" in driver.page_source
              and not driver.find_elements(By.ID, "lan-nat-source-note")
              and "不推断" in driver.find_element(By.ID, "lan-nat-source-unknown").text)
        check_accessible_names("LAN view (unknown source-validation policy)")
        # Back to a coherent slice before the record faults below: the loop above
        # moved the observation to 需恢复 to keep the state word consistent with a
        # failed protection, so both halves are restored together.
        Api.lan_nat_state, Api.lan_nat_reason = "运行中", "nat_forwarding_owned"
        Api.lan_source_validation = SOURCE_VALIDATION_RP_FILTER
        Api.lan_source_validation_strict = True
        Api.lan_source_validation_reason = "auto"
        Api.lan_source_validation_interfaces = None

        # ---- the record's own faults: owner absent, reason named, note explained ----
        # Each of these three kinds is a record read that produced no owner, and the
        # card must say *which* one instead of leaving an empty cell or printing a
        # generic "unknown". The served status carries `forwarding_owner = null`,
        # because the read that failed is the read that would have produced it.
        for kind, phrase, note_phrase in (
            ("forwarding_foreign", "没有得出 owner", "属于别的切片"),
            ("forwarding_legacy_baseline", "没有得出 owner", "旧式裸转发基线"),
            ("forwarding_state_unreadable", "没有得出 owner", "读不出来"),
        ):
            Api.lan_nat_reason, Api.lan_nat_state = kind, "需恢复"
            Api.lan_forwarding_owner = None
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-nat-forwarding-note")))
            check(f"a record fault leaves no owner and says which absence it is ({kind})",
                  lan_forwarding_owner() is not None
                  and phrase in lan_forwarding_owner()
                  and Api.lan_forwarding_owner is None)
            check(f"the record fault is glossed on the card, not left bare ({kind})",
                  note_phrase in (lan_forwarding_note() or "")
                  and "不是网关的结论" in lan_forwarding_note())
            if kind == "forwarding_legacy_baseline":
                check("the legacy filename explains the lease suffix without a placeholder",
                      "租约路径追加 .forwarding" in lan_forwarding_note()
                      and "{lease_path}" not in lan_forwarding_note())
            check_accessible_names(f"LAN view ({kind})")
        # The owner row is a *sighting*, so it must never be empty: an absent record
        # is a stated fact, and a blank cell would read as a missing row.
        check("an absent owner is stated, never rendered as an empty cell",
              lan_forwarding_owner() is None or lan_forwarding_owner().strip() != "")
        # A reason with no record fault keeps the note off this row: the record's
        # gloss may not be borrowed by an unrelated reason kind.
        Api.lan_nat_reason, Api.lan_nat_state = "nat_forwarding_owned", "运行中"
        Api.lan_forwarding_owner = FORWARDING_OWNER
        Api.lan_forwarding = "1"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-title")))
        check("a non-record reason does not borrow the record note",
              not driver.find_elements(By.ID, "lan-nat-forwarding-note")
              and lan_forwarding_owner() == FORWARDING_OWNER)
        driver.execute_script(
            "document.getElementById('lan-nat').scrollIntoView({block: 'center'});")
        shot("lan-forwarding-record-faults.png")

        # ---- B7: the record names a *namespace*, so two more refusals exist ----
        # The card must keep three facts apart, because the operator's next step
        # differs in each: a sibling slice here (find its holder and stop it), a
        # record naming another namespace (only the path can be fixed), and a record
        # naming no namespace at all (delete it, let the next start record a fresh
        # pre-state). A page whose gloss said "the record belongs to someone else"
        # for all three would send two of the three operators to a remedy that
        # cannot work — so each is served, rendered, and read separately here.
        for kind, state, phrase, must_not in (
            # The namespace word is *not* the cross-slice word: its remedy is the
            # path, and its note may not offer to find a holder to stop.
            (FORWARDING_FOREIGN_NAMESPACE, "需恢复", "另一个网络命名空间", "属于别的切片："),
        ):
            Api.lan_nat_reason, Api.lan_nat_state = kind, state
            Api.lan_forwarding_owner = None
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-nat-forwarding-note")))
            check(f"a record from another namespace is glossed as that, not as a sibling ({kind})",
                  phrase in (lan_forwarding_note() or "")
                  and must_not not in (lan_forwarding_note() or "")
                  and "不是网关的结论" in lan_forwarding_note())
            check(f"the namespace refusal names the key that moves the record ({kind})",
                  "lan.forwarding-state-path" in (lan_nat_reason_note() or "")
                  and "netns_id" in (lan_nat_reason_note() or ""))
            # B8: the identity is a triple. A note that named only the B7 pair would
            # describe the identity the reused-inode measurement refuted, and the
            # operator comparing the record with the plan row would have no field to
            # compare the incarnation against.
            check(f"the namespace refusal names all three identity dimensions ({kind})",
                  all(dimension in (lan_nat_reason_note() or "")
                      for dimension in ("netns_id", "boot_id", "netns_cookie")))
            check(f"the namespace refusal names the reused-inode case, not only another boot ({kind})",
                  "同一次启动" in (lan_nat_reason_note() or ""))
            # The default *name* carries both numbers, so the two incarnations are
            # two paths rather than one path and a refusal.
            check(f"the namespace refusal prints the incarnation-carrying default name ({kind})",
                  "forwarding-<inode>-<cookie>.toml" in (lan_nat_reason_note() or ""))
            check(f"the namespace refusal keeps the raw reason verbatim beside it ({kind})",
                  kind in driver.page_source)
            check(f"the namespace refusal leaves no owner and says which absence it is ({kind})",
                  lan_forwarding_owner() is not None
                  and "没有得出 owner" in lan_forwarding_owner())
            check_accessible_names(f"LAN view ({kind})")
        shot("lan-foreign-namespace.png")

        # The no-namespace word arrives *nested*: core reports it through
        # `forwarding_state_unreadable` with the specific kind inside the message.
        # The card must explain the inner word — the one that says "delete it and let
        # the next start record a fresh pre-state" — instead of leaving the operator
        # with "the record could not be read".
        Api.lan_nat_reason = (
            f"forwarding_state_unreadable: forwarding_state: {FORWARDING_STATE_PATH}: "
            f"{FORWARDING_STATE_NO_NAMESPACE}: the record carries no network-incarnation "
            f"identity (netns_cookie None)")
        Api.lan_nat_state = "需恢复"
        Api.lan_forwarding_owner = None
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-reason-nested-note")))
        nested_note = driver.find_element(By.ID, "lan-nat-reason-nested-note").text
        check("a namespace-less record is explained by the word nested in the reason",
              "删除" in nested_note
              and FORWARDING_STATE_NO_NAMESPACE in nested_note)
        check("the nested gloss names which word it is explaining",
              FORWARDING_STATE_NO_NAMESPACE in nested_note
              and "原因文本里嵌套的具名类别" in nested_note)
        # B8's upgrade path, on the screen: a v2 record is the *readable* file that
        # cannot be placed, and its only exit is the ordered upgrade — read, delete,
        # correct the sysctl, start. A gloss that said only "delete it" would lose
        # the fact that the file is the last evidence of a pre-state.
        check("a namespace-less record's gloss names the third dimension it lacks",
              "netns_cookie" in nested_note and "三元组" in nested_note)
        check("a namespace-less record's gloss names both old shapes it refuses",
              "v1" in nested_note and "v2" in nested_note)
        check("a namespace-less record's gloss gives the ordered upgrade, not just a delete",
              all(step in nested_note for step in ("先读", "删除", "start")))
        check("the nested gloss does not replace the envelope's own explanation",
              bool(driver.find_elements(By.ID, "lan-nat-reason-note")))
        check("the nested word stays verbatim in the reason row",
              FORWARDING_STATE_NO_NAMESPACE in (lan_row("reason") or ""))
        # The reverse-path half has the same shape and its own word: one page, two
        # resources, and neither may be explained by the other's note.
        # The forwarding half stays on its nested word, so both paragraphs are on
        # screen at once and can be compared: two resources, two words, two ids.
        Api.lan_nat_reason = (
            f"forwarding_state_unreadable: forwarding_state: {FORWARDING_STATE_PATH}: "
            f"{FORWARDING_STATE_NO_NAMESPACE}: the record carries no network-incarnation "
            f"identity (netns_cookie None)")
        Api.lan_source_validation_reason = (
            f"source_validation_unreadable: source_validation_state: "
            f"{SOURCE_VALIDATION_STATE_PATH}: "
            f"{SOURCE_VALIDATION_STATE_NO_NAMESPACE}: the record carries no "
            "network-incarnation identity (netns_cookie None)")
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-nat-source-nested-note")))
        source_nested = driver.find_element(By.ID, "lan-nat-source-nested-note").text
        check("the reverse-path nested word is explained too, and by its own note",
              SOURCE_VALIDATION_STATE_NO_NAMESPACE in source_nested
              and "删除" in source_nested
              and SOURCE_VALIDATION_STATE_NO_NAMESPACE in (lan_row("source_validation_reason") or ""))
        check("the reverse-path gloss names the incarnation dimension and its upgrade too",
              "netns_cookie" in source_nested and "三元组" in source_nested
              and "v2" in source_nested and "先读" in source_nested)
        check("the two resources' nested paragraphs are two sightings, not one",
              source_nested != nested_note
              and bool(driver.find_elements(By.ID, "lan-nat-reason-nested-note"))
              and bool(driver.find_elements(By.ID, "lan-nat-source-nested-note")))
        check_accessible_names("LAN view (namespace-less record)")
        Api.lan_source_validation_reason = "auto"
        shot("lan-no-namespace.png")
        # A lifecycle reason can carry the same nested word: `nat_residual` pastes
        # the observation's reason into its own text, so the lifecycle card needs the
        # same paragraph. Without it the operator would read the envelope only.
        Api.lan_nat_reason, Api.lan_nat_state = "nat_forwarding_owned", "运行中"
        Api.lan_forwarding = "1"
        Api.lan_state = "需恢复"
        Api.lan_reason = (f"nat_residual: {FORWARDING_FOREIGN_NAMESPACE}: "
                          f"{FORWARDING_STATE_PATH} was written in network namespace "
                          f"incarnation net:[{NETNS_INODE}] boot 3f2a cookie 9; "
                          f"last=lan_stopping")
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-reason-nested-note")))
        lifecycle_nested = driver.find_element(By.ID, "lan-reason-nested-note").text
        check("a nested word on the lifecycle reason is explained by its own note",
              FORWARDING_FOREIGN_NAMESPACE in lifecycle_nested
              # The word's own next step (name the record path), not the residue's:
              # the paragraph may not fall back to the envelope's gloss.
              and "lan.forwarding-state-path" in lifecycle_nested
              and bool(driver.find_elements(By.ID, "lan-reason-note")))
        check("the lifecycle nested gloss names the kind it explains",
              "原因文本里嵌套的具名类别" in lifecycle_nested)
        # `last=` is the *stored* reason: a kind named only there belongs to the
        # previous observation, and glossing it would describe a fact this read
        # cannot see. The paragraph must not appear for it.
        Api.lan_reason = "nat_residual: ownct_present; last=nat_drift: ownct_missing"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("a kind named only after last= is not glossed as this observation",
              not driver.find_elements(By.ID, "lan-reason-nested-note"))
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        Api.lan_forwarding_owner = FORWARDING_OWNER
        Api.set_masquerade(False)

        # Forward-compatibility simulation only. Production GET returns 200 with
        # nat.reason (tested above), not the hypothetical GET 409 below.
        for kind in RECORD_REFUSAL_FAMILIES:
            action, note = RECORD_REFUSALS[kind]
            Api.reset_lan()
            Api.reset()
            Api.lan_record_refusal = record_refusal_failure(kind)
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-record-refusal")))
            facts = driver.find_element(By.ID, "lan-record-refusal").text
            check(f"simulated future GET 409: a record refusal names the action core classified ({kind})",
                  action in facts and action in driver.page_source)
            check(f"simulated future GET 409: a record refusal names the kind the gateway sent ({kind})",
                  kind in facts)
            check(f"simulated future GET 409: a record refusal shows the action word beside its label ({kind})",
                  LAN_RECORD_ACTION_LABELS[action] in facts and action in facts)
            check(f"simulated future GET 409: a record refusal renders the gateway's note verbatim ({kind})",
                  note[:60] in driver.find_element(By.ID, "lan-record-refusal-note").text)
            check(f"simulated future GET 409: a record refusal says this action is not the process restart ({kind})",
                  "不是「重启进程」" in
                  driver.find_element(By.ID, "lan-record-refusal-boundary").text
                  and "零写" in driver.find_element(By.ID, "lan-record-refusal-boundary").text)
            check(f"simulated future GET 409: a record refusal places the kind in its core family ({kind})",
                  LAN_RECORD_FAMILY_LABELS[kind] in facts)
            check(f"simulated future GET 409: a known record action raises no unknown-word fallback ({kind})",
                  not driver.find_elements(By.ID, "lan-record-refusal-unknown-action"))
            # The action is evidence. None of the three can be carried out by a
            # browser with no privileged channel to those files, so no control may
            # exist for it — the same rule the lifecycle exit obeys.
            check(f"simulated future GET 409: a record refusal offers no control it cannot carry out ({kind})",
                  driver.execute_script(
                      "const list = document.getElementById('lan-record-refusal');"
                      "if (!list) return false;"
                      "return list.querySelectorAll('button, a, input').length === 0;")
                  and not driver.find_elements(By.ID, "lan-record-delete")
                  and not driver.find_elements(By.ID, "lan-record-repair"))
            # A refused read is not "the observation could not be completed": the
            # read answered, and the answer is a named file. The title must not
            # contradict the evidence rows beneath it — read from *this* notice's
            # heading, not from the page, so a second notice cannot answer for it.
            heading = driver.find_element(By.ID, "lan-record-refusal-title").text
            check(f"simulated future GET 409: a record refusal is titled as a refusal, not a failed observation ({kind})",
                  "记录拒绝" in heading and "零写" in heading
                  and "无法完成观察" not in heading)
            check_accessible_names(f"simulated future GET 409: LAN view (record refusal {kind})")
        Api.lan_record_refusal = None
        Api.reset_lan()
        # `forwarding_legacy_baseline` is the fifth row and its own family: the
        # remedy is the old file, not the record path, so the two may not share a
        # label.
        Api.lan_record_refusal = record_refusal_failure("forwarding_legacy_baseline")
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-record-refusal")))
        check("simulated future GET 409: the pre-global baseline is its own family, not a namespace refusal",
              LAN_RECORD_FAMILY_LABELS["forwarding_legacy_baseline"] in
              driver.find_element(By.ID, "lan-record-refusal").text
              and LAN_RECORD_FAMILY_LABELS["forwarding_foreign_namespace"] not in
              driver.find_element(By.ID, "lan-record-refusal").text)
        driver.execute_script(
            "document.getElementById('lan-record-refusal').scrollIntoView({block: 'center'});")
        shot("lan-record-refusal.png")

        # The gateway's own note is carried verbatim, not paraphrased: the fixture
        # serves a note the page has never seen, and the exact text must be on
        # screen. That is what separates "the page explained it" from "the page
        # reproduced it".
        custom = "a note this page has never seen: read the file, then delete it"
        Api.lan_record_refusal = record_refusal_failure(
            "forwarding_foreign_namespace", note=custom)
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-record-refusal")))
        check("simulated future GET 409: the gateway's note is reproduced verbatim, not paraphrased",
              custom in driver.find_element(By.ID, "lan-record-refusal-note").text)
        check("simulated future GET 409: a note the page did not write is still not a control",
              driver.execute_script(
                  "const list = document.getElementById('lan-record-refusal');"
                  "return list.querySelectorAll('button').length === 0;"))
        Api.lan_record_refusal = record_refusal_failure(
            "forwarding_foreign_namespace", action="future_record_action", note=custom)
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-record-refusal-unknown-action")))
        check("simulated future GET 409: unfamiliar action and note are quoted without guessing",
              "future_record_action" in driver.find_element(By.ID, "lan-record-refusal").text
              and custom in driver.find_element(By.ID, "lan-record-refusal-note").text
              and "不代为解释" in driver.find_element(By.ID, "lan-record-refusal-unknown-action").text)
        Api.lan_record_refusal = None
        Api.reset_lan()

        # Current gateway path: GET 200, then one POST 409. No DOM overrides.
        for verb, state, reason, kind in (
            ("start", "已停用", "lan_stopped", "forwarding_legacy_baseline"),
            ("stop", "运行中", "lan_running", "forwarding_foreign_namespace"),
        ):
            Api.reset_lan()
            Api.reset()
            Api.lan_state, Api.lan_reason = state, reason
            Api.lan_record_refusal = record_refusal_failure(kind)
            Api.lan_record_refusal_verbs_only = True
            Api.lan_write_calls = []
            driver.get(base + "/lan")
            wait.until(EC.element_to_be_clickable((By.ID, f"lan-{verb}"))).click()
            action, note = RECORD_REFUSALS[kind]
            wait.until(lambda d: action in lan_action_text())
            text = lan_action_text()
            check(f"POST {verb} 409: shows action, kind, stage and complete gateway note",
                  LAN_RECORD_ACTION_LABELS[action] in text and kind in text
                  and f"stage=lan_{verb}" in text and note in text)
            check(f"POST {verb} 409: not a restart or actionable repair",
                  "不是「重启进程」" in text and not driver.find_elements(
                      By.CSS_SELECTOR, "#lan-action-status :is(button,a,input,[role=button]), "
                      "#lan-record-delete, #lan-record-repair"))
            check(f"POST {verb} 409: one request without retry",
                  Api.lan_write_calls == [f"/api/v1/lan/{verb}"])
        Api.reset_lan()

        Api.lan_nat_state = "运行中"
        Api.lan_nat_reason = "nat_forwarding_owned"

        Api.set_masquerade(True)
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        Api.lan_nat_state, Api.lan_nat_owned = "运行中", True
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("the eBPF profile carries ownct readback",
              lan_row("owned（本网关持有）") == "true"
              and "ownct_active" in driver.find_element(By.ID, "lan-nat").text)
        check("the eBPF card distinguishes activation from verified traffic",
              "实际改写仍需流量验证" in lan_nat_reason_note()
              and not driver.find_elements(By.ID, "lan-nat-reason-unknown"))
        driver.execute_script(
            "document.getElementById('lan-nat').scrollIntoView({block: 'center'});")
        shot("lan-ebpf-readback.png")
        driver.execute_script("window.scrollTo(0, 0);")

        # The one write the view has: stop. Its response *is* the next observation.
        Api.lan_write_calls = []
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(lambda d: lan_state_word() == "已停用")
        check("stop sends exactly one lifecycle request",
              Api.lan_write_calls == ["/api/v1/lan/stop"])
        check("the new word comes from the gateway's response, not from the click",
              lan_state_attr("data-state") == "已停用"
              and "lan_stopped" in driver.page_source)
        check("a stopped slice flips the controls: start available, stop refused by name",
              driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled()
              and "幂等" in lan_control_text("lan-stop", "reason"))
        check("the stopped slice's label and reason agree about the refused stop",
              "不可用" in lan_control_text("lan-stop")
              and "不可用" not in lan_control_text("lan-start")
              and driver.execute_script(
                  "const primary = [...document.querySelectorAll('.button.primary')];"
                  "return primary.length === 1 && primary[0].id === 'lan-start';"))
        check("the stopped view does not claim the lease book was emptied",
              "账本未打开" not in driver.page_source)
        check("the action status region announces the gateway's answer",
              "网关返回" in lan_action_text())

        Api.lan_write_calls = []
        driver.find_element(By.ID, "lan-start").click()
        wait.until(lambda d: lan_state_word() == "运行中")
        check("start sends exactly one lifecycle request and shows the returned word",
              Api.lan_write_calls == ["/api/v1/lan/start"]
              and lan_state_attr("data-state") == "运行中")

        # A refused verb must not leave the screen asserting anything: the view
        # re-reads, because only the gateway knows what the failed attempt left.
        Api.mode = "lan_start_refused"
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        # Force the control available in the fixture's *response* while the verb
        # still fails, which is what a raced start looks like to this client.
        Api.lan_write_calls = []
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                             driver.find_element(By.ID, "lan-start"))
        driver.find_element(By.ID, "lan-start").click()
        wait.until(lambda d: "already_started" in lan_action_text())
        check("a refused lifecycle verb is reported with the gateway's own kind",
              "already_started" in lan_action_text()
              and "stage=lan_start" in lan_action_text())
        check("a refused verb re-reads instead of claiming a new state",
              lan_state_attr("data-state") == "运行中"
              and Api.lan_write_calls == ["/api/v1/lan/start"])
        Api.mode = "ok"

        # M5: `503 lan_outcome_unknown` is not a failure. The gateway's blocking work
        # was never cancelled, so the slice may have started or stopped anyway; the
        # only honest state is "unknown", the only entry point is a status read, and
        # a second verb — the retry this design forbids — must be impossible.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        # Force the control pressable: the fixture's *response* cannot be the reason a
        # verb was never sent, or the lock would never be exercised.
        Api.lan_write_calls = []
        Api.lan_unknown_mode = "timeout"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                             driver.find_element(By.ID, "lan-stop"))
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        check("an unknown lifecycle outcome is its own named state, not a failure notice",
              "lan_outcome_unknown" in driver.find_element(By.ID, "lan-unknown-outcome").text
              and "outcome_unknown" in driver.find_element(By.ID, "lan-unknown-outcome").text)
        check("the unknown state names the status read as the only exit",
              "/api/v1/lan/status" in driver.find_element(By.ID, "lan-unknown-sentence").text
              and "唯一出口" in driver.find_element(By.ID, "lan-unknown-sentence").text)
        check("the unknown state states outright that nothing was retried",
              "不重试" in driver.find_element(By.ID, "lan-unknown-sentence").text)
        check("the unknown state disables both lifecycle verbs instead of offering a retry",
              not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled()
              and "不可用" in lan_control_text("lan-start")
              and "不可用" in lan_control_text("lan-stop")
              and "重试不是出口" in lan_control_text("lan-stop", "reason"))
        check("the unknown state offers exactly one control and it is the status read",
              driver.execute_script(
                  "const card = document.getElementById('lan-unknown-outcome');"
                  "const buttons = [...card.querySelectorAll('button')];"
                  "return buttons.length === 1"
                  " && buttons[0].id === 'lan-unknown-exit'"
                  " && buttons[0].textContent.indexOf('status') >= 0"
                  " && buttons[0].textContent.indexOf('唯一出口') >= 0;"))
        check("the unknown state is the only primary action and no lifecycle verb is",
              driver.execute_script(
                  "const primary = [...document.querySelectorAll('.button.primary')];"
                  "return primary.length === 1 && primary[0].id === 'lan-unknown-exit';"))
        check("the unknown state keeps the last observation's word as evidence",
              lan_state_attr("data-state") == "运行中"
              and Api.lan_write_calls == ["/api/v1/lan/stop"])
        # M8: the envelope names one operator action, and the page repeats the
        # gateway's word — with the boundary that makes it the only exit — instead of
        # leaving the operator to wait for a self-heal this slice does not have.
        check("the unknown state shows the operator action the gateway named",
              "restart_process" in driver.find_element(
                  By.ID, "lan-unknown-facts").text
              and "重启进程" in driver.find_element(
                  By.ID, "lan-unknown-facts").text)
        check("the unknown state states that this page cannot carry the restart out",
              "不能代为重启进程" in driver.find_element(
                  By.ID, "lan-unknown-restart-limit").text)
        check("the unknown state states that nothing here cancels or self-heals the worker",
              "自愈" in driver.find_element(By.ID, "lan-unknown-self-heal-limit").text
              and "不能取消" in driver.find_element(
                  By.ID, "lan-unknown-self-heal-limit").text)
        check("the operator action is evidence, not a second pressable exit",
              driver.execute_script(
                  "const card = document.getElementById('lan-unknown-outcome');"
                  "const buttons = [...card.querySelectorAll('button')];"
                  "return buttons.length === 1"
                  " && !document.getElementById('lan-unknown-restart');"))
        check_accessible_names("LAN view (unknown outcome)")
        shot("lan-unknown-outcome.png")

        # The exit read that comes back unchanged is not an answer: the worker was
        # never cancelled and may still settle the slice, so the lock must hold.
        Api.lan_status_after_unknown = {"state": "运行中", "reason": "lan_running"}
        driver.find_element(By.ID, "lan-unknown-exit").click()
        wait.until(lambda d: "锁保持" in lan_action_text())
        check("an exit read that did not move the observation keeps the lock",
              bool(driver.find_elements(By.ID, "lan-unknown-outcome"))
              and not driver.find_element(By.ID, "lan-stop").is_enabled()
              and "可能仍在执行" in lan_action_text())
        check("a read that resolved nothing never sends a second lifecycle verb",
              Api.lan_write_calls == ["/api/v1/lan/stop"])

        # A moved observation resolves it: the exit read is the answer, and the lock
        # is released by the read — not by pressing the verb again.
        Api.lan_status_after_unknown = {
            "state": "已停用", "reason": "lan_stopped", "nat_state": "已停用"}
        driver.find_element(By.ID, "lan-unknown-exit").click()
        wait.until(lambda d: not driver.find_elements(By.ID, "lan-unknown-outcome"))
        check("a moved observation is the answer and releases the lock",
              not driver.find_elements(By.ID, "lan-unknown-outcome")
              and lan_state_attr("data-state") == "已停用"
              and "锁解除" in lan_action_text())
        check("the exit read is a read: it sent no lifecycle verb at all",
              Api.lan_write_calls == ["/api/v1/lan/stop"]
              and driver.find_element(By.ID, "lan-start").is_enabled())
        Api.lan_status_after_unknown = None

        # `409 lifecycle_busy` is the same state reached a different way: this
        # request never started, but an earlier call owns the slice's state, so the
        # answer is the same read rather than a queued second call.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "已停用", "lan_stopped"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        Api.lan_write_calls = []
        Api.lan_unknown_mode = "busy"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                             driver.find_element(By.ID, "lan-start"))
        driver.find_element(By.ID, "lan-start").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        check("a busy lifecycle gate is treated as an unknown outcome too",
              "lifecycle_busy" in driver.find_element(By.ID, "lan-unknown-outcome").text
              and not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled())
        check("a busy gate names the same single exit",
              "唯一出口" in driver.find_element(By.ID, "lan-unknown-sentence").text
              and driver.execute_script(
                  "const card = document.getElementById('lan-unknown-outcome');"
                  "return card.querySelectorAll('button').length === 1;"))
        check("a busy gate never queues a second call",
              Api.lan_write_calls == ["/api/v1/lan/start"])
        Api.lan_unknown_mode = None

        # The lock survives a re-render that is not an answer: pressing the toolbar's
        # own refresh is a status read, so it may resolve the lock — but only when it
        # moved, and it must never re-enable the verbs behind the operator's back.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        Api.lan_unknown_mode = "timeout"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                             driver.find_element(By.ID, "lan-stop"))
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        Api.lan_unknown_mode = None
        Api.lan_status_after_unknown = {"state": "运行中", "reason": "lan_running"}
        driver.find_element(By.ID, "lan-refresh").click()
        wait.until(lambda d: "锁保持" in lan_action_text())
        check("the toolbar refresh obeys the same exit rule as the card's exit",
              bool(driver.find_elements(By.ID, "lan-unknown-outcome"))
              and not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled())
        Api.lan_status_after_unknown = None

        # Navigating away and back *within one document* is not an answer either: the
        # route re-reads status, and an unchanged observation keeps the lock. This is
        # the in-memory half of the same rule the refresh tests below cover at the
        # document boundary.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        clear_lan_lock()
        Api.lan_write_calls = []
        Api.lan_unknown_mode = "timeout"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                              driver.find_element(By.ID, "lan-stop"))
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        Api.lan_unknown_mode = None
        Api.lan_status_after_unknown = {"state": "运行中", "reason": "lan_running"}
        driver.find_element(By.LINK_TEXT, "总览").click()
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))
        check("the lock follows the operator off the LAN route",
              bool(driver.find_elements(By.ID, "lan-unknown-shell-notice")))
        driver.find_element(By.CSS_SELECTOR, "nav.sidenav a[href='/lan']").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("leaving and re-entering the route does not answer an unanswered call",
              bool(driver.find_elements(By.ID, "lan-unknown-outcome"))
              and not driver.find_element(By.ID, "lan-stop").is_enabled()
              and not driver.find_element(By.ID, "lan-start").is_enabled()
              and Api.lan_write_calls == ["/api/v1/lan/stop"])
        Api.lan_status_after_unknown = None
        # ---- the LAN lock outlives the document that set it ----
        # The unknown-outcome lock lived only in memory, so a document refresh came
        # back with both lifecycle verbs live again while the call it guards was
        # still unanswered — a refresh was the way to get a second decision. The lock
        # (and the observation the verb was sent against) is now persisted, and every
        # refresh path below must come back locked.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        for width in (1440, 768):
            # Both the read-only band (768) and the full width (1440) matter, and the
            # narrow one reaches the lock the only way it can: the verb is pressed at
            # 1440, the window is narrowed, and the *document* is refreshed. A band
            # that came back unlocked would make resizing the window an escape hatch
            # from a lock the operator can no longer see how to clear.
            driver.set_window_size(1440, 900)
            Api.reset_lan()
            Api.lan_state, Api.lan_reason = "运行中", "lan_running"
            clear_lan_lock()
            Api.lan_write_calls = []
            Api.lan_unknown_mode = "timeout"
            driver.execute_script("arguments[0].removeAttribute('disabled')",
                                  driver.find_element(By.ID, "lan-stop"))
            driver.find_element(By.ID, "lan-stop").click()
            wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
            Api.lan_unknown_mode = None
            stored = driver.execute_script(
                "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT)
            record = json.loads(stored) if isinstance(stored, str) else None
            check(f"the unknown lock is persisted as a versioned record at {width}px",
                  record is not None
                  and record.get("schema_version") == 1
                  and record.get("stage") == "lan_outcome_unknown"
                  and record.get("kind") == "outcome_unknown")
            check(f"the persisted record names the verb this page sent ({width}px)",
                  record is not None and record.get("verb") == "stop")
            check(f"the persisted record carries the baseline the read is compared to ({width}px)",
                  record is not None
                  and record.get("baseline_state") == "运行中"
                  and record.get("baseline_reason") == "lan_running")
            check(f"the record holds no credential and no business data ({width}px)",
                  isinstance(stored, str)
                  and "contract-fixture-token" not in stored
                  and "10.14.0" not in stored
                  and driver.execute_script(
                      "return localStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT) is None
                  and stored not in driver.current_url)
            check(f"a lock the store took raises no refresh hazard ({width}px)",
                  not driver.find_elements(By.ID, "lan-unknown-unpersisted")
                  and not driver.find_elements(By.ID, "lan-unknown-shell-unpersisted")
                  and driver.execute_script("return window.onbeforeunload === null"))
            keys_before_refresh = len(Api.apply_keys)
            driver.set_window_size(width, 900)
            driver.refresh()
            wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
            check(f"a refreshed document restores the LAN lock instead of the verbs ({width}px)",
                  bool(driver.find_elements(By.ID, "lan-unknown-outcome"))
                  and not driver.find_element(By.ID, "lan-start").is_enabled()
                  and not driver.find_element(By.ID, "lan-stop").is_enabled())
            if width < 1024:
                # m-A: the band sits beside the card's one usable control, so it
                # may only claim what it can prove — that no *lifecycle* button is
                # rendered. "This view offers no lifecycle operation" would tell the
                # operator nothing is pressable while the status read is right there.
                band = driver.find_element(By.ID, "lan-readonly-below-1024").text
                check(f"a locked narrow document's band names only the lifecycle buttons ({width}px)",
                      "不渲染生命周期按钮" in band
                      and "不提供生命周期操作" not in band
                      and "刷新 status" in band
                      and band.count("降级只读区") == 1)
                check(f"a locked narrow document still renders the one exit the band excludes ({width}px)",
                      driver.find_element(By.ID, "lan-unknown-exit").is_enabled())
            check(f"the restored lock keeps the recorded verb and stage as evidence ({width}px)",
                  "lan_outcome_unknown" in driver.find_element(By.ID, "lan-unknown-outcome").text
                  and "停止 LAN（stop）" in driver.find_element(By.ID, "lan-unknown-outcome").text)
            check(f"the restored lock still offers exactly one control, the status read ({width}px)",
                  driver.execute_script(
                      "const card = document.getElementById('lan-unknown-outcome');"
                      "if (!card) return false;"
                      "const buttons = [...card.querySelectorAll('button')];"
                      "return buttons.length === 1 && buttons[0].id === 'lan-unknown-exit';")
                  and not driver.find_elements(By.ID, "lan-unknown-shell-exit"))
            check(f"a refresh sends no lifecycle verb and mints nothing ({width}px)",
                  Api.lan_write_calls == ["/api/v1/lan/stop"]
                  and len(Api.apply_keys) == keys_before_refresh)
            # The restored lock is still resolved by the same one rule: an unchanged
            # observation keeps it, so a refresh cannot become an answer either.
            Api.lan_status_after_unknown = {"state": "运行中", "reason": "lan_running"}
            driver.find_element(By.ID, "lan-unknown-exit").click()
            wait.until(lambda d: "锁保持" in lan_action_text())
            check(f"a restored lock is not released by an unchanged read ({width}px)",
                  bool(driver.find_elements(By.ID, "lan-unknown-outcome"))
                  and isinstance(driver.execute_script(
                      "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT), str))
            # And a moved observation releases both the lock and its record.
            Api.lan_status_after_unknown = {"state": "已停用", "reason": "lan_stopped",
                                            "nat_state": "已停用"}
            driver.find_element(By.ID, "lan-unknown-exit").click()
            wait.until(lambda d: not driver.find_elements(By.ID, "lan-unknown-outcome"))
            check(f"a moved observation clears the lock and the stored record ({width}px)",
                  not driver.find_elements(By.ID, "lan-unknown-outcome")
                  and driver.execute_script(
                      "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT) is None
                  and "锁解除" in lan_action_text())
            check(f"the exit read sent no lifecycle verb on the refreshed page ({width}px)",
                  Api.lan_write_calls == ["/api/v1/lan/stop"])
            Api.lan_status_after_unknown = None
            shot(f"lan-unknown-restored-{width}.png")
        driver.set_window_size(1440, 900)

        # The lock is shell-level, so it must be visible — with its one exit — from
        # any route, not only from /lan: after a refresh on another route the verbs
        # are elsewhere, but the only thing that may be pressed is still the read.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        Api.lan_unknown_mode = "busy"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                              driver.find_element(By.ID, "lan-stop"))
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        Api.lan_unknown_mode = None
        driver.get(base + "/overview")
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))
        check("the unknown lock is reported on a route with no LAN card",
              bool(driver.find_elements(By.ID, "lan-unknown-shell-notice"))
              and "lan_outcome_unknown" in driver.find_element(By.ID, "lan-unknown-shell-notice").text
              and "停止 LAN（stop）" in driver.find_element(By.ID, "lan-unknown-shell-notice").text)
        check("the shell notice offers the same single exit and nothing else",
              driver.execute_script(
                  "const notice = document.getElementById('lan-unknown-shell-notice');"
                  "const buttons = [...notice.querySelectorAll('button')];"
                  "return buttons.length === 1"
                  " && buttons[0].id === 'lan-unknown-shell-exit'"
                  " && buttons[0].textContent.indexOf('唯一出口') >= 0;")
              and not driver.find_elements(By.ID, "lan-unknown-exit"))
        check("the shell exit is not a lifecycle verb",
              Api.lan_write_calls == ["/api/v1/lan/stop"])
        check("the shell notice names the same operator action and its limit",
              "restart_process" in driver.find_element(
                  By.ID, "lan-unknown-shell-operator-action").text
              and "不能代为重启进程" in driver.find_element(
                  By.ID, "lan-unknown-shell-restart-limit").text
              and "自愈" in driver.find_element(
                  By.ID, "lan-unknown-shell-self-heal-limit").text)
        check("the shell notice has no restart control it could not carry out",
              not driver.find_elements(By.ID, "lan-unknown-shell-restart"))
        check_accessible_names("shell LAN unknown lock (notice)")
        shot("lan-unknown-shell-notice.png")
        Api.lan_status_after_unknown = {"state": "已停用", "reason": "lan_stopped",
                                        "nat_state": "已停用"}
        driver.find_element(By.ID, "lan-unknown-shell-exit").click()
        wait.until(lambda d: not driver.find_elements(By.ID, "lan-unknown-shell-notice"))
        # The answer is published before the lock is released, so it is already
        # there when the notice goes; waiting on it keeps the assertion about the
        # sentence rather than about how fast the two renders follow each other.
        wait.until(lambda d: bool(d.find_elements(By.ID, "lan-unknown-shell-note")))
        check("the shell exit resolves the lock by a read and says what it read",
              not driver.find_elements(By.ID, "lan-unknown-shell-notice")
              and "锁解除" in driver.find_element(By.ID, "lan-unknown-shell-note").text
              and "网关返回：已停用 （lan_stopped）" in driver.find_element(
                  By.ID, "lan-unknown-shell-note").text
              and Api.lan_write_calls == ["/api/v1/lan/stop"]
              and driver.execute_script(
                  "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT) is None)
        Api.lan_status_after_unknown = None
        check_accessible_names("shell LAN unknown lock")
        shot("lan-unknown-shell-route.png")

        # A record this client could not have written is dropped *and named*: a
        # lock restored from a tampered or truncated slot would be a claim nobody
        # made, and one restored from a known refusal would shut the verbs for a
        # call that was answered.
        for label, value in (
                ("a known refusal", '{"schema_version":1,"stage":"lan_start",'
                                    '"kind":"already_started","verb":"start",'
                                    '"baseline_state":"已停用","baseline_reason":"lan_disabled"}'),
                # m-B: every unresolved envelope carries
                # `stage=lan_outcome_unknown`, so a restorer that let the stage
                # decide would restore *any* kind written beside it — including a
                # known refusal, which is an answer, not an open call.
                ("a known refusal beside the unknown-outcome stage",
                 '{"schema_version":1,"stage":"lan_outcome_unknown",'
                 '"kind":"already_started","verb":"start",'
                 '"baseline_state":"已停用","baseline_reason":"lan_disabled"}'),
                ("an unreadable kind beside the unknown-outcome stage",
                 '{"schema_version":1,"stage":"lan_outcome_unknown",'
                 '"kind":"frobnicated","verb":"stop",'
                 '"baseline_state":"运行中","baseline_reason":"lan_running"}'),
                ("an unknown schema", '{"schema_version":9,"stage":"lan_outcome_unknown",'
                                      '"kind":"outcome_unknown","verb":"stop",'
                                      '"baseline_state":"运行中","baseline_reason":"lan_running"}'),
                ("a truncated record", '{"schema_version":1,"stage":"lan_outcome_unknown"'),
                ("no baseline", '{"schema_version":1,"stage":"lan_outcome_unknown",'
                                '"kind":"outcome_unknown","verb":"stop",'
                                '"baseline_state":null,"baseline_reason":null}'),
                ("a foreign payload", 'not-even-json')):
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
            driver.execute_script(
                "sessionStorage.setItem(arguments[0], arguments[1]);",
                LAN_UNKNOWN_SLOT, value)
            driver.refresh()
            wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
            check(f"{label} is not restored as a LAN lock",
                  not driver.find_elements(By.ID, "lan-unknown-outcome")
                  and not driver.find_elements(By.ID, "lan-unknown-shell-notice"))
            check(f"{label} is dropped from the store instead of lingering",
                  driver.execute_script(
                      "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT) is None)
            check(f"{label} is named as a dropped record, with a read-only alternative",
                  bool(driver.find_elements(By.ID, "lan-lock-record-refused"))
                  and "loimi lan status" in driver.find_element(By.ID, "lan-lock-record-refused").text)
            # The verbs come back, because there is no lock — and that is the honest
            # answer: a record this page cannot read is not evidence of a call in
            # flight. What must not happen is a lock the operator cannot clear.
            check(f"{label} leaves the lifecycle controls usable again",
                  driver.find_element(By.ID, "lan-start").is_enabled()
                  or driver.find_element(By.ID, "lan-stop").is_enabled())
        Api.reset_lan()
        Api.reset()
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))

        # A store that refuses exactly the lock write still leaves the page locked —
        # and it must say so and ask before the document is replaced, because from
        # that moment a refresh is the release path this whole finding is about.
        driver.get(base + "/lan?broken-key=" + LAN_UNKNOWN_SLOT)
        sign_in_if_needed("lan-lifecycle-title")
        Api.lan_write_calls = []
        Api.lan_unknown_mode = "timeout"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                              driver.find_element(By.ID, "lan-stop"))
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        Api.lan_unknown_mode = None
        check("a lock the store refused is still applied in memory",
              bool(driver.find_elements(By.ID, "lan-unknown-outcome"))
              and not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled())
        check("an unpersisted LAN lock names the refresh hazard where the lock is shown",
              "刷新" in driver.find_element(By.ID, "lan-unknown-unpersisted").text
              and "内存" in driver.find_element(By.ID, "lan-unknown-unpersisted").text)
        check("an unpersisted LAN lock asks before the document is replaced",
              driver.execute_script(
                  "if (typeof window.onbeforeunload !== 'function') return false;"
                  "const answer = window.onbeforeunload(new Event('beforeunload'));"
                  "return typeof answer === 'string' && answer.includes('刷新');"))
        check("the store never took the LAN lock this page is holding",
              driver.execute_script(
                  "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT) is None)
        shot("lan-unknown-unpersisted.png")

        # The in-flight window is short but not empty: the answer is only coming
        # back to this document, so a refresh there destroys the only place it could
        # land. The guard must exist before the outcome does.
        Api.reset_lan()
        Api.reset()
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        Api.lan_write_calls = []
        Api.lan_call_delay = 1.5
        Api.lan_unknown_mode = "timeout"
        driver.execute_script("arguments[0].removeAttribute('disabled')",
                              driver.find_element(By.ID, "lan-stop"))
        driver.find_element(By.ID, "lan-stop").click()
        wait.until(lambda d: d.execute_script("return window.onbeforeunload !== null"))
        check("a lifecycle call in flight asks before its answer is thrown away",
              driver.execute_script(
                  "if (typeof window.onbeforeunload !== 'function') return false;"
                  "const answer = window.onbeforeunload(new Event('beforeunload'));"
                  "return typeof answer === 'string' && answer.includes('刷新');"))
        wait.until(EC.presence_of_element_located((By.ID, "lan-unknown-outcome")))
        Api.lan_call_delay = 0.0
        Api.lan_unknown_mode = None
        check("once the call answers into a lock the store took, the guard is gone",
              driver.execute_script("return window.onbeforeunload === null")
              and driver.execute_script(
                  "return sessionStorage.getItem(arguments[0]);", LAN_UNKNOWN_SLOT) is not None)
        Api.reset_lan()
        driver.execute_script(
            "sessionStorage.removeItem(arguments[0]);", LAN_UNKNOWN_SLOT)
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))

        # 需恢复: the design forbids a "retry and it will work" entry, and the
        # only available control is the one that releases what may be held.
        Api.lan_state, Api.lan_reason = "需恢复", "bind_failed_after_nat_rollback: address in use"
        Api.lan_nat_state, Api.lan_nat_owned = "需恢复", False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-recovery-note")))
        check("a recovery slice keeps its own word and is not merged with stopped",
              lan_state_attr("data-state") == "需恢复")
        check("recovery disables start and says the retry is not the fix",
              not driver.find_element(By.ID, "lan-start").is_enabled()
              and "重试不是修复路径" in lan_control_text("lan-start", "reason"))
        check("recovery keeps stop available as the release action",
              driver.find_element(By.ID, "lan-stop").is_enabled()
              and "结果仍可能是需恢复" in lan_control_text("lan-stop", "reason"))
        check("the recovery note names what may still be held and claims no recovery",
              "NAT 资源" in driver.find_element(By.ID, "lan-recovery-note").text
              and "ip_forward" in driver.find_element(By.ID, "lan-recovery-note").text
              and "不宣称这些资源已恢复" in driver.find_element(By.ID, "lan-recovery-note").text)
        check("the recovery screen's only accent-solid control is stop, so no retry looks primary",
              driver.execute_script(
                  "const primary = [...document.querySelectorAll('.button.primary')];"
                  "return primary.length === 1 && primary[0].id === 'lan-stop'"
                  " && !document.getElementById('lan-start').classList.contains('primary');"))
        check("the recovery reason's own kind is explained and the raw reason stays",
              "NAT 已回滚" in driver.find_element(By.ID, "lan-reason-note").text
              and "bind_failed_after_nat_rollback" in driver.page_source)
        check_accessible_names("LAN view (recovery)")
        shot("lan-recovery.png")

        # A configured-but-stopped slice reports 已停用 + lan_disabled: the config
        # projection is what distinguishes it from "no LAN in the configuration".
        Api.lan_state, Api.lan_reason = "已停用", "lan_disabled"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("a configured-but-stopped slice still offers the start entry",
              driver.find_element(By.ID, "lan-start").is_enabled()
              and driver.find_element(By.ID, "lan-plan").is_displayed())
        check("the core's initial reason is shown but not rewritten",
              "lan_disabled" in driver.page_source
              and "LAN 未启用" not in driver.find_element(By.ID, "lan-reason-note").text)
        check("the initial reason does not let the view decide whether lan exists",
              "配置过但从未启动" in driver.find_element(By.ID, "lan-reason-note").text
              and "/api/v1/lan/config" in driver.find_element(By.ID, "lan-reason-note").text)

        # `restored` is the one number that proves a restart kept leases alive: the
        # page has to print it, and it has to be the gateway's number rather than a
        # zero the view made up. The fixture moves it, so a hardcoded 1 cannot pass.
        Api.lan_restored = 4
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("the lifecycle card presents the restored lease count from the gateway",
              lan_row("restored（最近一次启动从租约账本恢复的租约数）") == "4")
        Api.lan_restored = 0
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("a slice that restored nothing still states the restored row as zero",
              lan_row("restored（最近一次启动从租约账本恢复的租约数）") == "0")
        Api.lan_restored = 1

        # The config projection is the authority on "is this slice configured", so
        # when it cannot be read the view must not guess: it renders the observation
        # as read-only evidence and offers no lifecycle button at all. A page that
        # fell back to the state word would offer `start` on an unconfigured slice.
        Api.lan_state, Api.lan_reason = "已停用", "lan_disabled"
        for mode, label in (("omitted", "observation boundary"), ("failed", "named refusal")):
            Api.lan_config_mode = mode
            driver.get(base + "/lan")
            wait.until(EC.presence_of_element_located((By.ID, "lan-config-unavailable")))
            check(f"an unreadable config projection ({label}) fails closed on the lifecycle controls",
                  not driver.find_elements(By.ID, "lan-start")
                  and not driver.find_elements(By.ID, "lan-stop")
                  and not driver.find_elements(By.CSS_SELECTOR, ".button.primary")
                  and "配置投影不可用，生命周期操作不提供"
                  in driver.find_element(By.ID, "lan-config-unavailable").text)
            check(f"an unreadable config projection ({label}) still names its own cause",
                  "GET /api/v1/lan/config" in driver.find_element(By.ID, "lan-config-unavailable").text
                  and bool(driver.find_elements(By.CSS_SELECTOR, "#lan-config-unavailable .button")))
            check_accessible_names(f"LAN view (config {label})")
        Api.lan_config_mode = None
        shot("lan-config-unavailable-omitted.png")

        # Not configured at all: no lifecycle control, and no plan to read.
        Api.lan_enabled = False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("an unconfigured slice offers no lifecycle control at all",
              not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled()
              and "LAN 未启用" in driver.find_element(By.ID, "lan-start-reason").text)
        check("an unconfigured slice renders no plan, no NAT and no invented pool",
              not driver.find_elements(By.ID, "lan-plan")
              and not driver.find_elements(By.ID, "lan-nat")
              and "网关未提供 NAT 观测" in driver.page_source)
        check("an unconfigured slice keeps the counters but states the memory-only rule",
              "0 表示自启动以来没有处理到该类帧" in driver.page_source)
        check_accessible_names("LAN view (unconfigured)")

        # A word the view cannot read is named, never translated, and no control
        # is offered on the strength of a guess.
        Api.lan_enabled = True
        Api.lan_state, Api.lan_reason = "封装中", "lan_frobnicate"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
        check("a foreign state word is shown as 未知 with the raw value named beside it",
              lan_state_attr("data-state") == "未知"
              and lan_state_attr("data-foreign") == "true"
              and "封装中" in lan_state_text())
        check("a foreign word disables both lifecycle controls",
              not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled())
        check("a reason kind the client does not know is not glossed over",
              "本视图没有该原因类别的说明" in driver.page_source)
        check_accessible_names("LAN view (foreign word)")

        # An unopened book: zeros are placeholders, and the view says so.
        Api.lan_state, Api.lan_reason = "已停用", "lan_stopped"
        Api.lan_leases_opened = False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-leases-unopened")))
        check("an unopened lease book is named as placeholders, not as zero leases",
              "占位值，不是观测" in driver.find_element(By.ID, "lan-leases-unopened").text
              and "capacity 来自配置" in driver.find_element(By.ID, "lan-leases-unopened").text)
        check("an unopened book shows no lease rows",
              not driver.find_elements(By.CSS_SELECTOR, "#lan-leases-table tbody tr"))

        # A lease response with no observation boundary is refused, not rendered.
        Api.lan_leases_opened = True
        Api.lan_leases_omitted = True
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-leases-refused")))
        check("a lease response without an observation boundary presents no leases",
              "不呈现租约数据" in driver.find_element(By.ID, "lan-leases-refused").text
              and "captured_at" in driver.find_element(By.ID, "lan-leases-refused").text
              and not driver.find_elements(By.CSS_SELECTOR, "#lan-leases-table tbody tr"))
        Api.lan_leases_omitted = False

        # A lease state the view has not seen is named, not classified.
        Api.lan_lease_rows = [{"client": "hw:02:00:00:00:00:09", "address": "10.14.0.105",
                               "state": "reserved", "hostname": None,
                               "expires_at": 1800000000, "seconds_remaining": 600}]
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "#lan-leases-table tbody tr")))
        check("a foreign lease state is presented as 未知 with the raw value named",
              "未知" in driver.find_element(By.CSS_SELECTOR, "#lan-leases-table tbody tr").text
              and "reserved" in driver.find_element(By.CSS_SELECTOR, "#lan-leases-table tbody tr").text)
        Api.lan_lease_rows = None

        # The lifecycle verbs obey the same <1024 read-only band as the write path.
        # The band's local alternative is *derived from the policy*, not hardcoded:
        # a running or recovery slice may only be stopped, and printing `start`
        # there would hand the operator the retry the design forbids in 需恢复.
        driver.set_window_size(768, 900)
        Api.lan_state, Api.lan_reason = "运行中", "lan_running"
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-readonly-below-1024")))
        check("below 1024 the LAN view renders no usable lifecycle control",
              not driver.find_element(By.ID, "lan-start").is_enabled()
              and not driver.find_element(By.ID, "lan-stop").is_enabled()
              and "降级只读区" in driver.find_element(By.ID, "lan-readonly-below-1024").text)
        # m-C: the unlocked band withholds every *lifecycle* verb, but the toolbar's
        # `重新查询` is rendered and enabled at that width. The old detail said "no
        # usable button is rendered", which contradicted the one control beside it —
        # and the control its own CLI alternative stands in for. The narrower claim
        # is the true one, and the enabled-control set is measured, not assumed.
        check("below 1024 the unlocked band states it offers no lifecycle operation",
              "不提供生命周期操作" in lan_band_text()
              and "不渲染可用按钮" not in lan_band_text()
              and "不渲染生命周期按钮" in lan_band_text())
        check("below 1024 the unlocked band names the control the width keeps",
              "刷新 status" in lan_band_text())
        check("below 1024 the only enabled controls are the read-only refresh (and the shell chrome)",
              driver.find_element(By.ID, "lan-refresh").is_enabled()
              and set(enabled_control_ids("main")) <= {"lan-refresh"})
        check("below 1024 the band's local alternative is the verb a running slice allows",
              lan_band_cli() == "loimi lan stop --config loimi.kdl"
              and "loimi lan start" not in driver.find_element(By.ID, "lan-readonly-below-1024").text)
        check("below 1024 the withheld control's own reason says both causes",
              "<1024" in lan_control_text("lan-start", "reason")
              and "already_started" in lan_control_text("lan-start", "reason")
              and "<1024" in lan_control_text("lan-stop", "reason"))
        check("below 1024 no lifecycle label reads as an offered action",
              "不可用" in lan_control_text("lan-start")
              and "不可用" in lan_control_text("lan-stop"))
        check("below 1024 no lifecycle control is styled as the page's primary action",
              not driver.execute_script(
                  "return [...document.querySelectorAll('.button.primary')]"
                  ".some(b => b.id === 'lan-start' || b.id === 'lan-stop');"))
        check("below 1024 the read-only evidence still renders",
              driver.find_element(By.ID, "lan-plan").is_displayed())
        check("the LAN read-only band has no page-level horizontal overflow at 768px",
              not driver.execute_script(
                  "return document.documentElement.scrollWidth > innerWidth"))
        check_accessible_names("LAN view (read-only band)")
        shot("lan-readonly-768.png")

        # A recovery slice must not be handed `start` by the band either: it is the
        # one state where "retry and it will work" is explicitly refused.
        Api.lan_state, Api.lan_reason = "需恢复", "bind_failed_after_nat_rollback: address in use"
        Api.lan_nat_state, Api.lan_nat_owned = "需恢复", False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-readonly-below-1024")))
        check("below 1024 a recovery slice's local alternative is stop, never start",
              lan_band_cli() == "loimi lan stop --config loimi.kdl"
              and "loimi lan start" not in driver.find_element(By.ID, "lan-readonly-below-1024").text)

        # A stopped slice is the case where start *is* the legal verb.
        Api.lan_state, Api.lan_reason = "已停用", "lan_stopped"
        Api.lan_nat_state, Api.lan_nat_owned = "已停用", False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-readonly-below-1024")))
        check("below 1024 a stopped slice's local alternative is start",
              lan_band_cli() == "loimi lan start --config loimi.kdl")

        # No lifecycle at all: neither verb would be accepted by the gateway, so the
        # band names only the read-only observation.
        Api.lan_enabled = False
        driver.get(base + "/lan")
        wait.until(EC.presence_of_element_located((By.ID, "lan-readonly-below-1024")))
        check("below 1024 an unconfigured slice is offered only status",
              lan_band_cli() == "loimi lan status --config loimi.kdl"
              and "loimi lan start" not in driver.find_element(By.ID, "lan-readonly-below-1024").text
              and "loimi lan stop" not in driver.find_element(By.ID, "lan-readonly-below-1024").text)
        Api.lan_enabled = True
        driver.set_window_size(1440, 900)

        Api.reset_lan()
        Api.reset()
        driver.find_element(By.LINK_TEXT, "总览").click()
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))
        Api.mode = "slow"
        driver.find_element(By.CSS_SELECTOR, "main .button.secondary").click()
        placeholder_text = wait.until(lambda d: d.find_element(By.CSS_SELECTOR, ".placeholder").text
                                      if ELAPSED.search(d.find_element(By.CSS_SELECTOR, ".placeholder").text) else False)
        check("loading placeholder reports elapsed time against the ceiling", "上限 10 秒" in placeholder_text)
        Api.mode = "ok"
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))

        Api.mode = "unreachable"
        driver.find_element(By.CSS_SELECTOR, "main .button.secondary").click()
        wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".notice[role='alert']")))
        check("unreachable removes all prior business data", "无法连接网关" in driver.page_source and "组件状态摘要" not in driver.page_source and "本视图无离线快照" in driver.page_source)
        Api.mode = "ok"
        driver.find_element(By.CSS_SELECTOR, ".notice .button").click()
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))
        Api.mode = "unauthorized"
        driver.find_element(By.CSS_SELECTOR, "main .button.secondary").click()
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        check("401 clears credential and returns to gate", "令牌被拒绝（401）" in driver.page_source and not driver.execute_script("return sessionStorage.getItem('loimi.credential')"))
        Api.mode = "ok"

        sign_in()
        driver.find_element(By.CSS_SELECTOR, ".appbar .button.ghost").click()
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        check("logout verifiably clears session credential", not driver.execute_script("return sessionStorage.getItem('loimi.credential')"))
        driver.refresh()
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        check("reload after logout remains at credential gate", driver.find_element(By.ID, "credential").is_displayed())

        # Narrow-screen acceptance must cover the authenticated views, not only the gate.
        sign_in()
        check("proxy members loaded on demand only", Api.proxy_reads == 0)
        for width in (320, 375, 414, 768, 1024, 1440):
            # The authenticated sweep and the gate sweep below both measure overflow;
            # the sweep name keeps the two reports distinguishable.
            sweep = "authenticated"
            frame = None
            if width < 500:
                # Firefox on Linux enforces a 500px minimum outer window. Render
                # the real app in an exact-width iframe so CSS media queries and
                # DOM overflow are still exercised at 320/375/414px.
                driver.set_window_size(500, 900)
                driver.get(base + f"/responsive-frame?width={width}")
                frame = WebDriverWait(driver, 15).until(
                    EC.presence_of_element_located((By.TAG_NAME, "iframe")))
                driver.switch_to.frame(frame)
                WebDriverWait(driver, 30).until(
                    EC.presence_of_element_located((By.ID, "attention-title")))
            else:
                os.environ.pop("MOZ_HEADLESS_WIDTH", None)
                os.environ.pop("MOZ_HEADLESS_HEIGHT", None)
                driver.set_window_size(width, 900)
                driver.get(base + "/overview")
                wait.until(EC.presence_of_element_located((By.ID, "attention-title")))
            check(f"{sweep} viewport is exactly {width}px", driver.execute_script("return innerWidth") == width)
            check(f"{sweep} overview renders at {width}px", "组件状态摘要" in driver.page_source)
            proxy = (By.CSS_SELECTOR, "section[aria-labelledby='proxy-title']")
            wait.until(EC.text_to_be_present_in_element(proxy, "来源 · 2 个节点 · 数据已过期"))
            details = driver.find_element(*proxy).text
            check(f"proxy traffic and admission render at {width}px",
                  all(text in details for text in ("代理流量 · 上传 0 B · 下载 2.00 KiB",
                      "UDP 上行 7 包 · 下行 5 包", "账户受限，已停用此订阅节点", "刷新间隔 60 秒",
                      "上次刷新未发布，解析通过 1 个节点，拒绝 1 个",
                      "本次配置已尝试刷新 4 次", "运行版本 2，已保存版本 1", "已生效，缓存写入失败")))
            check(f"proxy diagnostics at {width}px", not overflow() and all(text in details for text in (
                "主动探测 · 成功 23 次 · 失败 2 次", "无可用节点 4 次", "DNS 健康超时 6 次",
                "借用 DNS 样本选路 3 次", "正常关闭 · 上传 9 B · 已刷新上行 1 B · 下载 17 B", "第 2 跳握手失败",
                "最近拨号失败 · TCP · 超时", "已刷新上行 1 B")))
            check(f"proxy feed metadata renders at {width}px",
                  all(text in details for text in ("正在使用缓存", "上次获取 2024-01-01 00:00:00 UTC",
                      "已用 1.00 KiB · 剩余 1.00 KiB · 总量 2.00 KiB", "账户到期 2024-01-02 00:00:00 UTC",
                      "账户已过期", "5 条规则 · 3 个代理组 · 1 个规则源 · DNS 已声明",
                      "DNS 声明 · 6 条主机映射 · 4 条策略 · 3 个上游",
                      "引导解析 2 个 · 节点解析 1 个 · 不支持 5 项",
                      "系统 hosts 未启用（订阅请求启用）",
                      "本地授权 · 局域网 DNS 已授权 · 节点 DNS 未授权"))
                  and "DO_NOT_DISPLAY" not in details)
            accounts = {}
            for item in driver.find_element(*proxy).find_elements(By.CSS_SELECTOR, "li:has(> strong)"):
                name = item.find_element(By.TAG_NAME, "strong").text.split(" · ", 1)[0]
                accounts[name] = [row.text for row in item.find_elements(By.CSS_SELECTOR, ":scope > div")
                                  if row.text.startswith(("已用 ", "剩余 ", "总量 ", "账户"))]
            blocked = "账户受限，已停用此订阅节点"
            check(f"proxy account values stay scoped to each subscription at {width}px",
                  accounts.get("备用来源") == [] and accounts.get("未使用") == ["已用 0 B"]
                  and accounts.get("已耗尽") == [blocked, "剩余 0 B"]
                  and accounts.get("来源") == [blocked, "已用 1.00 KiB · 剩余 1.00 KiB · 总量 2.00 KiB",
                                           "账户到期 2024-01-02 00:00:00 UTC", "账户已过期"])
            panel = driver.find_element(By.ID, "proxy-decisions")
            summary = panel.find_element(By.TAG_NAME, "summary")
            check(f"proxy decisions start collapsed at {width}px",
                  "最近转发决策" in summary.text and not panel.get_property("open"))
            summary.click()
            rows = panel.find_elements(By.TAG_NAME, "li")
            sources = ("未知", "协议探测", "Fake IP", "唯一 DNS 记录", "共享地址歧义", "无记录")
            check(f"proxy decision sources newest first at {width}px",
                  len(rows) == len(sources) and all(label in row.text for label, row in zip(sources, rows)))
            check(f"proxy decision DNS health borrowing at {width}px",
                  [row.text.split()[0] for row in rows if "借用 DNS 健康样本" in row.text] == ["#8"])
            check(f"proxy decisions redact unknown values at {width}px",
                  "PRIVATE_" not in panel.get_property("outerHTML"))
            counters = panel.text
            check(f"proxy decision counters at {width}px", not overflow() and all(
                label in counters for label in ("已淘汰 3 条", "命中 1", "未命中 2", "过期 3", "失效 4")))
            summary.click()
            if width == 320:
                from selenium.webdriver.support.ui import Select
                for message in ["已暂停 · 3 个节点", "运行中 · 3 个节点"]:
                    driver.find_element(By.ID, "proxy-toggle").click()
                    wait.until(EC.text_to_be_present_in_element(proxy, message))
                    check("proxy toggle " + message, not overflow())
                driver.find_element(By.ID, "proxy-reload").click()
                wait.until(EC.text_to_be_present_in_element(proxy, "重载失败"))
                check("failed reload retains generation", "配置代次 1" in driver.find_element(*proxy).text)
                driver.find_element(By.ID, "proxy-reload").click()
                wait.until(EC.text_to_be_present_in_element(proxy, "配置代次 2"))
                check("reload advances generation", Api.generation == 2)
                driver.find_element(By.ID, "proxy-choices").click()
                pick = (By.CSS_SELECTOR, "section[aria-labelledby=proxy-title] select")
                Select(wait.until(EC.visibility_of_element_located(pick))).select_by_value("备用")
                expansion = driver.find_element(*proxy).find_element(By.CSS_SELECTOR, "p.proxy-expansion")
                check("proxy group expansion at 320px", not overflow() and
                      "组展开 · 显式 2 · 追加 3 · 重复 1 · 成员 4 · 默认节点" in expansion.text)
                reads = Api.proxy_reads
                Api.selection_error = "proxy_busy"
                driver.find_element(By.CLASS_NAME, "proxy-apply").click()
                wait.until(EC.text_to_be_present_in_element(proxy, "代理正忙，请稍后重试。"))
                check("busy selection preserves choice without reread", Api.proxy_reads == reads
                      and Select(driver.find_element(*pick)).first_selected_option.text == "备用"
                      and "DO_NOT_DISPLAY" not in driver.find_element(*proxy).text)
                Api.selection_error = "revision_conflict"
                driver.find_element(By.CLASS_NAME, "proxy-apply").click()
                wait.until(lambda d: Api.proxy_reads > reads and Select(d.find_element(*pick)).first_selected_option.text == "默认")
                wait.until(EC.text_to_be_present_in_element(proxy, "节点组版本已变化，已刷新，请重新选择。"))
                check("revision conflict rereads without retry", Api.selected is None)
                Select(driver.find_element(*pick)).select_by_value("备用")
                driver.find_element(By.CLASS_NAME, "proxy-apply").click()
                wait.until(EC.text_to_be_present_in_element(proxy, "手动选择"))
                check("select proxy member", Api.selected == "备用" and not overflow())
                driver.find_element(By.CLASS_NAME, "proxy-reset").click()
                wait.until(EC.text_to_be_present_in_element(proxy, "自动选择"))
                check("reset proxy member", Api.selected is None)
                driver.find_element(By.CLASS_NAME, "proxy-update").click()
                wait.until(EC.text_to_be_present_in_element(proxy, "订阅更新已排队"))
                check("refresh hides proxy members", Api.updates == 1 and not driver.find_elements(*pick))

                def sub_control(suffix):
                    return wait.until(EC.element_to_be_clickable((By.ID, "proxy-sub-" + suffix)))

                def sub_message(text):
                    wait.until(EC.text_to_be_present_in_element((By.ID, "proxy-sub-notice"), text))

                sub_control("open").click()
                sub_message("本机未开放订阅管理")
                check("disabled subscription editor sends no writes", not Api.sub_posts)
                Api.sub_enabled = True
                for stale in (True, False):
                    sub_control("open").click()
                    name = sub_control("name")
                    name.clear()
                    name.send_keys("test")
                    sub_control("fragment").send_keys(Api.sub_fragment)
                    if stale:
                        Api.sub_revision += 1
                    sub_control("put").click()
                    if stale:
                        sub_message("配置版本已变化")
                        check("subscription conflict does not retry",
                              Api.sub_posts == ["put"] and "test" not in Api.sub_names)
                sub_message("配置已保存，请手动重载代理配置")
                check("subscription saved without reload or secret retention",
                      Api.sub_names == ["来源", "test"] and Api.generation == 2
                      and not any(field.get_property("value") for field in
                                  driver.find_elements(By.ID, "proxy-sub-fragment")) and not overflow())
                name = sub_control("name")
                name.clear()
                name.send_keys("test")
                sub_control("delete").click()
                confirm = sub_control("confirm")
                check("subscription deletion requires confirmation", Api.sub_posts == ["put", "put"])
                confirm.click()
                wait.until(lambda _: Api.sub_names == ["来源"])
                sub_message("配置已保存，请手动重载代理配置")
                check("subscription deletion uses new revision without reloading",
                      Api.sub_posts == ["put", "put", "delete"] and Api.generation == 2)
                sub_control("close").click()
                Api.sub_enabled = False
            check(f"proxy snapshot renders at {width}px",
                  "运行中 · 3 个节点 · TCP 会话 4 · UDP 会话 5" in driver.find_element(*proxy).text)
            check(f"no {sweep} page-level horizontal overflow at {width}px", not overflow())

            driver.find_element(By.LINK_TEXT, "接口与链路").click()
            wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "table[aria-label='网络接口']")))
            check(f"interface table is reachable at {width}px", len(driver.find_elements(By.CSS_SELECTOR, "tbody tr")) == 2)
            check(f"interface table keeps the page inside {width}px", not overflow())

            driver.execute_script("arguments[0].click()", driver.find_element(By.CSS_SELECTOR, "tbody tr .link"))
            wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".drawer")))
            check(f"evidence drawer opens at {width}px", "link_state (L2)" in driver.page_source)
            driver.find_element(By.ID, "open-config").click()
            WebDriverWait(driver, 15).until(EC.presence_of_element_located((By.ID, "config-faces-title")))
            if width < 1024:
                check(f"no write form is rendered at {width}px",
                      not driver.find_elements(By.ID, "generate-plan")
                      and "降级只读区" in driver.page_source)
            else:
                check(f"the write form is rendered at {width}px",
                      driver.find_element(By.ID, "generate-plan").is_displayed())
            driver.find_element(By.CSS_SELECTOR, ".drawer .close").click()
            # The LAN view is part of the authenticated shell, so it is swept too:
            # its lifecycle verbs follow the same <1024 read-only band.
            driver.find_element(By.CSS_SELECTOR, "nav.sidenav a[href='/lan']").click()
            wait.until(EC.presence_of_element_located((By.ID, "lan-lifecycle-title")))
            check(f"LAN view is reachable at {width}px", "网关上网切片" in driver.page_source)
            check(f"no LAN page-level horizontal overflow at {width}px", not overflow())
            if width < 1024:
                check(f"LAN lifecycle is read-only at {width}px",
                      bool(driver.find_elements(By.ID, "lan-readonly-below-1024"))
                      and not driver.find_element(By.ID, "lan-stop").is_enabled())
                # The fixture's slice is running at every width, so the band's verb is
                # stop here: a width sweep must not resurrect the hardcoded `start`.
                check(f"LAN band names the running slice's own verb at {width}px",
                      lan_band_cli() == "loimi lan stop --config loimi.kdl"
                      and "loimi lan start" not in driver.find_element(By.ID, "lan-readonly-below-1024").text)
            else:
                check(f"LAN lifecycle offers the allowed verb at {width}px",
                      not driver.find_elements(By.ID, "lan-readonly-below-1024")
                      and driver.find_element(By.ID, "lan-stop").is_enabled())
                check(f"no LAN config-unavailable fallback at a full width ({width}px)",
                      not driver.find_elements(By.ID, "lan-config-unavailable"))
            check(f"LAN evidence still renders at {width}px",
                  driver.find_element(By.ID, "lan-plan").is_displayed())
            lan_shot = OUT / f"responsive-lan-{width}.png"
            if frame is not None:
                driver.switch_to.default_content()
                frame.screenshot(str(lan_shot))
                driver.switch_to.frame(frame)
            else:
                driver.save_screenshot(str(lan_shot))
            screenshots.append(lan_shot)
            driver.find_element(By.LINK_TEXT, "接口与链路").click()
            wait.until(EC.presence_of_element_located((By.ID, "topology-tab")))
            driver.find_element(By.ID, "topology-tab").click()
            if width <= 639:
                wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".narrow-only")))
                check(f"topology degrades to the equivalent table notice at {width}px",
                      not driver.find_element(By.CSS_SELECTOR, "svg.topology").is_displayed())
            else:
                wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "svg.topology")))
                check(f"topology renders at {width}px", driver.find_element(By.CSS_SELECTOR, "svg.topology").is_displayed())

            screenshot = OUT / f"responsive-authenticated-{width}.png"
            if frame is not None:
                driver.switch_to.default_content()
                frame.screenshot(str(screenshot))
            else:
                driver.save_screenshot(str(screenshot))
            screenshots.append(screenshot)

        driver.get(base + "/overview")
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))
        driver.find_element(By.CSS_SELECTOR, ".appbar .button.ghost").click()
        wait.until(EC.presence_of_element_located((By.ID, "credential")))

        for width in (320, 375, 414, 768, 1024, 1440):
            sweep = "unauthenticated"
            if width < 500:
                driver.set_window_size(500, 900)
                driver.get(base + f"/responsive-frame?width={width}")
                frame = WebDriverWait(driver, 15).until(
                    EC.presence_of_element_located((By.TAG_NAME, "iframe")))
                driver.switch_to.frame(frame)
                WebDriverWait(driver, 30).until(
                    EC.presence_of_element_located((By.ID, "credential")))
                actual = driver.execute_script("return innerWidth")
                check(f"{sweep} iframe viewport is exactly {width}px", actual == width)
                check(f"no {sweep} page-level horizontal overflow at {width}px", not overflow())
                driver.switch_to.default_content()
                screenshot = OUT / f"responsive-gate-{width}.png"
                frame.screenshot(str(screenshot))
                screenshots.append(screenshot)
                continue
            os.environ.pop("MOZ_HEADLESS_WIDTH", None)
            os.environ.pop("MOZ_HEADLESS_HEIGHT", None)
            driver.set_window_size(width, 900)
            driver.get(base + "/auth")
            wait.until(EC.presence_of_element_located((By.ID, "credential")))
            actual = driver.execute_script("return innerWidth")
            check(f"{sweep} DOM viewport is exactly {width}px", actual == width)
            check(f"no {sweep} page-level horizontal overflow at {width}px", not overflow())
        check("every button has an accessible name", driver.execute_script("return [...document.querySelectorAll('button')].every(b => b.textContent.trim() || b.getAttribute('aria-label'))"))
        driver.set_window_size(1440, 900)
        shot("responsive-gate-desktop.png")
    except BaseException as exc:  # reported with the bound evidence below
        failure = exc
    finally:
        driver.quit()
        server.shutdown()
        server.server_close()

    finished_at = datetime.now(timezone.utc).isoformat()
    browser = {"name": browser_kind, "version": browser_version, "binary": binary,
               "driver": driver_path}
    OUT.mkdir(parents=True, exist_ok=True)
    accepted = OUT / "browser-report.json"
    if failure is not None:
        # A failed run must never leave a structurally valid report behind: the
        # previous run's report is removed and this run is recorded as failed.
        accepted.unlink(missing_ok=True)
        (OUT / "browser-report.failed.json").write_text(json.dumps(
            report.build_failure_report(
                root=ROOT, run_id=run_id, started_at=started_at, finished_at=finished_at,
                browser=browser, selenium_version=selenium.__version__, dist=DIST,
                checks=checks, screenshots=screenshots,
                error=f"{type(failure).__name__}: {failure}"),
            ensure_ascii=False, indent=2) + "\n")
        raise failure

    document = report.build_report(
        root=ROOT, run_id=run_id, started_at=started_at, finished_at=finished_at,
        browser=browser, selenium_version=selenium.__version__, dist=DIST,
        checks=checks, screenshots=screenshots)
    problems = report.validate_report(document, DIST, ROOT)
    if problems:
        accepted.unlink(missing_ok=True)
        raise SystemExit("browser report is not bound to this run: " + "; ".join(problems))
    (OUT / "browser-report.failed.json").unlink(missing_ok=True)
    accepted.write_text(json.dumps(document, ensure_ascii=False, indent=2) + "\n")
    print(f"PASS: {len(checks)} browser checks; report webui/artifacts/browser-report.json")


if __name__ == "__main__":
    main()
