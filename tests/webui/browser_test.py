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


class Api:
    mode = "ok"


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
            self.reply(200, status() if path == "/api/v1/status" else interfaces())
            return
        target = DIST / (path.lstrip("/") or "index.html")
        if not target.is_file():
            target = DIST / "index.html"
        data = target.read_bytes()
        mime = "js" if target.suffix == ".js" else "css" if target.suffix == ".css" else "wasm" if target.suffix == ".wasm" else "html"
        self.send_response(200)
        self.send_header("Content-Type", {"js": "text/javascript", "css": "text/css", "wasm": "application/wasm", "html": "text/html"}[mime])
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        request = json.loads(self.rfile.read(length))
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

    def sign_in():
        wait.until(EC.presence_of_element_located((By.ID, "credential")))
        driver.find_element(By.ID, "credential").send_keys("contract-fixture-token")
        driver.find_element(By.CSS_SELECTOR, "button[type=submit]").click()
        wait.until(EC.presence_of_element_located((By.ID, "attention-title")))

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
            check(f"authenticated viewport is exactly {width}px", driver.execute_script("return innerWidth") == width)
            check(f"authenticated overview renders at {width}px", "组件状态摘要" in driver.page_source)
            check(f"no page-level horizontal overflow at {width}px", not overflow())

            driver.find_element(By.LINK_TEXT, "接口与链路").click()
            wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "table[aria-label='网络接口']")))
            check(f"interface table is reachable at {width}px", len(driver.find_elements(By.CSS_SELECTOR, "tbody tr")) == 2)
            check(f"interface table keeps the page inside {width}px", not overflow())

            driver.execute_script("arguments[0].click()", driver.find_element(By.CSS_SELECTOR, "tbody tr .link"))
            wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, ".drawer")))
            check(f"evidence drawer opens at {width}px", "link_state (L2)" in driver.page_source)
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
            if width < 500:
                driver.set_window_size(500, 900)
                driver.get(base + f"/responsive-frame?width={width}")
                frame = WebDriverWait(driver, 15).until(
                    EC.presence_of_element_located((By.TAG_NAME, "iframe")))
                driver.switch_to.frame(frame)
                WebDriverWait(driver, 30).until(
                    EC.presence_of_element_located((By.ID, "credential")))
                actual = driver.execute_script("return innerWidth")
                check(f"iframe viewport is exactly {width}px", actual == width)
                check(f"no page-level horizontal overflow at {width}px", not overflow())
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
            check(f"DOM viewport is exactly {width}px", actual == width)
            check(f"no page-level horizontal overflow at {width}px", not overflow())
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
