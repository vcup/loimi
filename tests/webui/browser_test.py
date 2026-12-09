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
        "cli_equivalent": f"loimi operation-status {op_id}"}


def failure(stage, kind, message, status="failed"):
    return {"schema_version": 1, "status": status, "stage": stage, "kind": kind,
            "captured_at": CAPTURED, "source_revision": REVISION, "error": message}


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


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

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
        check("a tab opened from this one restores the same lock and the same key",
              driver.find_elements(By.ID, "requery-by-key")
              and not driver.find_element(By.ID, "generate-plan").is_enabled()
              and not driver.find_element(By.ID, "execute").is_enabled()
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
