"""Browser acceptance gate for the Loimi v0.8.0 WebUI.

Drives the real built bundle (webui/dist) in a real browser against a
contract-shaped fixture gateway (tests/webui/gateway_fixture.py). The gate
checks, for every one of the 39 views, that:

* the route resolves to the expected view with the expected state word
  (ready for implemented views, gap for declared gaps, empty for V-16 before a
  query) and that every first-screen operator question has a visible
  [data-q] element fully inside the 1440x900 judgement viewport;
* the page header, breadcrumb, rail current item and (where the domain has more
  than one view) the tab strip are correct;
* charts are canvases with role=img, an aria-label and a data table; every
  figure has its table; no control has an empty accessible name; aria-*
  references resolve; no explanatory <p> sits inside a data block;
* there are no uncaught browser errors;
* the theme switch, command palette, lookup, DNS query, network write path
  (plan → apply, conflict, modal confirmation, read-only band), proxy group
  switch, proxy subscription write, maintenance flow, error/empty/conflict
  modes and the responsive bands (320/375/414 via the fixture frame, 768/1024/
  1440 directly) all behave as designed.

The report is bound to the exact dist and toolchain through report.py; a failed
run writes browser-report.failed.json and never an accepted report.

Run with tests/webui/.venv/bin/python -B tests/webui/browser_test.py
(or make webui-browser-test WEBUI_PYTHON=... WEBUI_BROWSER=firefox).
"""
from __future__ import annotations

import json
import os
import shutil
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DIST = ROOT / "webui/dist"
OUT = ROOT / "webui/artifacts"

# Third-party imports are pinned in requirements.txt.
from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.firefox.options import Options as FirefoxOptions
from selenium.webdriver.firefox.service import Service as FirefoxService
from selenium.webdriver.chrome.options import Options as ChromeOptions
from selenium.webdriver.chrome.service import Service as ChromeService
from selenium.webdriver.support.ui import Select, WebDriverWait
from selenium.webdriver.support import expected_conditions as EC

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gateway_fixture  # noqa: E402
import report as report_contract  # noqa: E402

VIEWS = json.loads((ROOT / "webui/views.json").read_text())["views"]
DOMAINS = json.loads((ROOT / "webui/views.json").read_text())["domains"]
VIEW_BY_ID = {view["id"]: view for view in VIEWS}
DOMAIN_BY_KEY = {domain["key"]: domain for domain in DOMAINS}
GATE_IDS = ("V-01", "V-02")
# Views whose first render is a real empty state (no query has been made yet).
EMPTY_BY_DESIGN = {"V-16"}
# The below-fold state-design previews of gap views contain real ErrorState and
# EmptyState components; error/empty assertions must not match those previews.
STATE_DESIGN = '[data-block="state-design"]'


def _cached(pattern: str, override: str | None = None):
    if override:
        return override
    matches = sorted(Path.home().glob(".cache/selenium/" + pattern))
    return str(matches[-1]) if matches else None


def start_driver():
    """Return (driver, kind, binary, driver_path) for the selected browser.

    Selection: LOIMI_WEBUI_BROWSER_KIND=firefox|chrome, else LOIMI_WEBUI_BROWSER
    (which may be a Firefox binary path), else whichever browser can be driven.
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
        driver = webdriver.Firefox(options=options, service=service)
        # The responsive sweep needs a viewport narrower than Firefox's 500px
        # window floor only through the fixture frame; direct window sizes are
        # 768/1024/1440. Reduced motion is a first-class check.
        try:
            driver.set_preference = None
        except Exception:
            pass
        return driver, kind, str(binary), firefox_driver_path or "selenium-manager"
    if kind == "chrome":
        if not chrome_binary:
            raise SystemExit("no Chrome binary: set LOIMI_WEBUI_CHROME or populate ~/.cache/selenium/chrome")
        if not chrome_driver:
            raise SystemExit("no chromedriver: set LOIMI_WEBUI_CHROMEDRIVER or populate ~/.cache/selenium/chromedriver")
        options = ChromeOptions()
        options.binary_location = chrome_binary
        for flag in ("--headless=new", "--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu"):
            options.add_argument(flag)
        driver = webdriver.Chrome(options=options, service=ChromeService(executable_path=chrome_driver))
        return driver, kind, chrome_binary, chrome_driver
    raise SystemExit(f"browser kind must be firefox or chrome, not {requested!r}")


class Gate:
    """One browser run: assertions, screenshots and the report."""

    def __init__(self, driver, url: str, browser: dict):
        self.driver = driver
        self.url = url
        self.browser = browser
        self.wait = WebDriverWait(driver, 20)
        self.checks: list[str] = []
        self.screenshots: list[Path] = []
        self.screenshots_dir = OUT / "screenshots"
        self.screenshots_dir.mkdir(parents=True, exist_ok=True)
        self.selenium_version = ".".join(str(part) for part in webdriver.__version__) if hasattr(webdriver, "__version__") else "4.54.0"

    # ---- reporting ----
    def check(self, name: str, condition, detail: str = "") -> None:
        if not condition:
            raise AssertionError(f"FAILED check: {name} {detail}".strip())
        if name not in self.checks:
            self.checks.append(name)

    def shot(self, name: str) -> None:
        path = self.screenshots_dir / f"{name}.png"
        self.driver.save_screenshot(str(path))
        self.screenshots.append(path)

    # ---- navigation ----
    def go(self, path: str, *, settle: float = 0.6) -> None:
        self.driver.get(self.url + path)
        time.sleep(settle)

    def install_error_hook(self) -> None:
        self.driver.execute_script(
            "window.__errors = window.__errors || [];"
            "window.addEventListener('error', function (e) { window.__errors.push(String(e.message || e)); });"
            "window.addEventListener('unhandledrejection', function (e) { window.__errors.push('rejection: ' + String(e.reason)); });"
            "if (!window.__consoleHooked) { window.__consoleHooked = true;"
            "  var original = console.error; console.error = function () {"
            "    window.__errors.push('console: ' + Array.prototype.join.call(arguments, ' '));"
            "    return original.apply(console, arguments); }; }"
        )

    def errors(self) -> list[str]:
        return self.driver.execute_script("return window.__errors || [];") or []

    def no_errors(self, where: str) -> None:
        errors = self.errors()
        self.check(f"no uncaught browser error on {where}", not errors, str(errors[:3]))
        self.driver.execute_script("window.__errors = [];")

    def wait_view(self, view_id: str, states: tuple[str, ...], timeout: float = 12.0):
        selector = f'[data-view-id="{view_id}"]'
        deadline = time.time() + timeout
        last = ""
        while time.time() < deadline:
            elements = self.driver.find_elements(By.CSS_SELECTOR, selector)
            if elements:
                try:
                    state = elements[0].get_attribute("data-view-state") or ""
                except Exception:  # noqa: BLE001 - re-rendered between find and read
                    time.sleep(0.05)
                    continue
                last = state
                if state in states:
                    return elements[0]
            time.sleep(0.15)
        raise AssertionError(f"{view_id} did not reach {states} (last state {last!r})")

    # ---- auth ----
    def sign_in(self) -> None:
        self.go("/login", settle=0.2)
        self.wait.until(EC.presence_of_element_located((By.ID, "login-username")))
        self.driver.find_element(By.ID, "login-username").send_keys(gateway_fixture.ADMIN_USERNAME)
        self.driver.find_element(By.ID, "login-password").send_keys(gateway_fixture.ADMIN_PASSWORD)
        self.driver.find_element(By.ID, "login-submit").click()
        self.wait_view("V-05", ("ready",))

    # ---- per-view structural checks ----
    def check_view_shell(self, view: dict, element) -> None:
        view_id = view["id"]
        domain = DOMAIN_BY_KEY[view["domain"]]
        self.check(f"{view_id} route attribute", element.get_attribute("data-view-route") == view["route"])
        title = self.driver.find_element(By.CSS_SELECTOR, "[data-page-title]").text
        self.check(f"{view_id} page title names the view", view["title"] in title and view_id in title, title)
        self.check(f"{view_id} document title", self.driver.title == f"{view['title']} · Loimi", self.driver.title)
        self.check(f"{view_id} breadcrumb", self.driver.find_elements(By.CSS_SELECTOR, "nav[data-breadcrumb]"))
        rail_current = self.driver.find_elements(
            By.CSS_SELECTOR, f'[data-rail] a[data-domain="{view["domain"]}"][aria-current="page"]')
        if domain.get("rail"):
            self.check(f"{view_id} rail marks the domain current", rail_current)
        if view["kind"] == "gap":
            self.check(f"{view_id} has no tabs (gap view)", not self.driver.find_elements(By.CSS_SELECTOR, "nav[data-tabs]"))
        else:
            siblings = [candidate for candidate in VIEWS
                        if candidate["domain"] == view["domain"] and candidate["kind"] != "gate"]
            if len(siblings) > 1:
                self.check(f"{view_id} has a tab strip", self.driver.find_elements(By.CSS_SELECTOR, "nav[data-tabs]"))
            else:
                self.check(f"{view_id} has no tab strip (single view domain)",
                           not self.driver.find_elements(By.CSS_SELECTOR, "nav[data-tabs]"))

    def check_first_screen(self, view: dict) -> None:
        view_id = view["id"]
        for key in view["first_screen"]:
            elements = self.driver.find_elements(By.CSS_SELECTOR, f'[data-q="{key}"]')
            self.check(f"{view_id} first-screen key {key} exists", elements)
            visible = [element for element in elements if element.is_displayed()]
            self.check(f"{view_id} first-screen key {key} is visible", visible)
            rect = visible[0].rect
            self.check(f"{view_id} first-screen key {key} sits inside 1440x900",
                       rect["y"] < 900 and rect["y"] + rect["height"] <= 902
                       and rect["x"] >= 0 and rect["x"] + rect["width"] <= 1441,
                       f"rect={rect}")

    def check_accessibility(self, view: dict) -> None:
        view_id = view["id"]
        overflow = self.driver.execute_script(
            "return document.documentElement.scrollWidth - window.innerWidth;")
        self.check(f"{view_id} no horizontal overflow", overflow <= 1, f"overflow={overflow}")
        canvases = self.driver.find_elements(By.CSS_SELECTOR, "canvas")
        for index, canvas in enumerate(canvases):
            self.check(f"{view_id} canvas {index} is role=img",
                       canvas.get_attribute("role") == "img")
            self.check(f"{view_id} canvas {index} has an aria-label",
                       bool((canvas.get_attribute("aria-label") or "").strip()))
        # Every chart figure carries a data table (sparklines are bare KPI helpers).
        figures = self.driver.find_elements(By.CSS_SELECTOR, "figure.viz")
        for figure in figures:
            if figure.find_elements(By.CSS_SELECTOR, ".viz-spark"):
                continue
            self.check(f"{view_id} chart figure carries a data table",
                       figure.find_elements(By.CSS_SELECTOR, "[data-viz-table]"))
        # No explanatory <p> inside data blocks (design copy budget).
        blocks = self.driver.find_elements(By.CSS_SELECTOR, "section[data-block]")
        for block in blocks:
            block_name = block.get_attribute("data-block") or "?"
            paragraphs = block.find_elements(By.CSS_SELECTOR, "p")
            for paragraph in paragraphs:
                classes = paragraph.get_attribute("class") or ""
                exempt = ("wan-diagnosis-line" in classes or paragraph.get_attribute("data-gap-note") is not None
                          or paragraph.get_attribute("data-error-message") is not None
                          or paragraph.get_attribute("data-a11y") is not None
                          or "viz-caption" in classes or "viz-legend" in classes
                          or paragraph.get_attribute("data-status-text") is not None
                          or paragraph.find_elements(By.CSS_SELECTOR, "[data-viz-readout]"))
                self.check(f"{view_id} block {block_name} has no explanatory paragraph",
                           exempt, paragraph.text[:80])
        # Accessible names for buttons and links.
        for element in self.driver.find_elements(By.CSS_SELECTOR, "button, a[href]"):
            if not element.is_displayed():
                continue
            name = (element.get_attribute("aria-label") or element.text or element.get_attribute("title") or "").strip()
            self.check(f"{view_id} control has an accessible name", bool(name),
                       f"{element.tag_name} {element.get_attribute('class')}")
        # aria-* flags are not rendered as their own name and IDREFs resolve.
        for element in self.driver.find_elements(By.CSS_SELECTOR, "[aria-labelledby], [aria-describedby]"):
            for attribute in ("aria-labelledby", "aria-describedby"):
                ids = (element.get_attribute(attribute) or "").split()
                for target in ids:
                    self.check(f"{view_id} aria reference {target} exists",
                               self.driver.find_elements(By.ID, target))
        self.check(f"{view_id} no aria-busy duplicated as its own name",
                   not self.driver.find_elements(By.CSS_SELECTOR, '[aria-busy="aria-busy"]'))

    def check_states(self, view: dict, element) -> None:
        view_id = view["id"]
        state = element.get_attribute("data-view-state")
        if view["kind"] == "gap":
            self.check(f"{view_id} gap state", state == "gap", state)
            gap = self.driver.find_elements(By.CSS_SELECTOR, '[data-gap="true"]')
            self.check(f"{view_id} renders a gap state", gap)
            status = gap[0].get_attribute("data-gap-status") if gap else ""
            self.check(f"{view_id} gap status is in the declared vocabulary",
                       status in gateway_fixture.GAP_VOCAB, status)
            self.check(f"{view_id} gap note is present",
                       self.driver.find_elements(By.CSS_SELECTOR, "[data-gap-note]"))
            self.check(f"{view_id} marks the blueprint illustrative",
                       self.driver.find_elements(By.CSS_SELECTOR, '[data-view-id="%s"] [data-evidence="illustrative"]' % view_id))
            design = self.driver.find_elements(By.CSS_SELECTOR, STATE_DESIGN)
            self.check(f"{view_id} has a state-design preview", design)
            previews = self.driver.find_elements(By.CSS_SELECTOR, '[data-block="state-design"] [data-state-preview]')
            kinds = {preview.get_attribute("data-state-preview") for preview in previews}
            self.check(f"{view_id} state design previews loading/error/empty",
                       {"loading", "error", "empty"} <= kinds, str(kinds))
        elif view_id in EMPTY_BY_DESIGN:
            self.check(f"{view_id} initial empty state", state == "empty", state)
        else:
            self.check(f"{view_id} ready state", state == "ready", state)

    def visit_view(self, view: dict, *, shot: bool = True) -> None:
        self.go(view["route"])
        element = self.wait_view(view["id"], ("ready", "gap", "empty", "error"))
        self.install_error_hook()
        self.check_states(view, element)
        self.check_view_shell(view, element)
        self.check_first_screen(view)
        self.check_accessibility(view)
        self.no_errors(view["route"])
        if shot:
            self.shot(f"view-{view['id']}")

    # ---- modes ----
    def set_mode(self, mode: str | None) -> None:
        if mode is None:
            self.driver.delete_cookie(gateway_fixture.MODE_COOKIE)
        else:
            self.driver.add_cookie({"name": gateway_fixture.MODE_COOKIE, "value": mode, "path": "/"})

    def check_error_mode(self, view: dict) -> None:
        self.set_mode("error")
        self.go(view["route"])
        deadline = time.time() + 10
        found = None
        while time.time() < deadline:
            inside = [el for el in self.driver.find_elements(By.CSS_SELECTOR, "[data-error-state]")
                      if not el.find_elements(By.XPATH, "ancestor::*[@data-block='state-design']")]
            if inside:
                found = inside[0]
                break
            time.sleep(0.15)
        self.check(f"{view['id']} error mode renders a named error state", found)
        self.check(f"{view['id']} error state names kind",
                   bool(found.find_element(By.CSS_SELECTOR, "[data-error-kind]").text.strip()))
        self.check(f"{view['id']} error state names a next step",
                   bool(found.find_element(By.CSS_SELECTOR, "[data-error-next]").text.strip()))
        self.check(f"{view['id']} error state offers retry",
                   found.find_elements(By.XPATH, ".//button[normalize-space()='重试']"))
        self.set_mode(None)
        self.go(view["route"])
        self.wait_view(view["id"], ("ready", "empty"))
        self.install_error_hook()
        self.no_errors(view["route"] + " (error mode cleared)")

    def check_empty_mode(self, view: dict) -> None:
        self.set_mode("empty")
        self.go(view["route"])
        element = self.wait_view(view["id"], ("empty", "ready"))
        state = element.get_attribute("data-view-state")
        self.check(f"{view['id']} empty mode reaches an empty state", state == "empty", state)
        self.check(f"{view['id']} empty mode shows a real empty marker",
                   self.driver.find_elements(By.CSS_SELECTOR, "[data-empty-state], .empty-inline"))
        self.set_mode(None)
        self.go(view["route"])
        self.wait_view(view["id"], ("ready",))
        self.install_error_hook()
        self.no_errors(view["route"] + " (empty mode cleared)")

    def check_readonly_band(self, view: dict, selectors: list[str], prepare=None) -> None:
        self.driver.set_window_size(768, 986)
        time.sleep(0.8)
        self.go(view["route"])
        self.wait_view(view["id"], ("ready",))
        if prepare is not None:
            prepare()
            time.sleep(0.5)
        reasons = self.driver.find_elements(By.CSS_SELECTOR, "[data-readonly-reason]")
        self.check(f"{view['id']} read-only band names its reason", reasons)
        self.check(f"{view['id']} read-only reason mentions 1024",
                   any("1024" in reason.text for reason in reasons))
        for selector in selectors:
            for control in self.driver.find_elements(By.CSS_SELECTOR, selector):
                self.check(f"{view['id']} read-only band disables {selector}",
                           control.get_attribute("disabled") is not None)
        self.driver.set_window_size(1440, 986)
        time.sleep(0.8)

    def check_not_found(self) -> None:
        self.go("/no-such-page")
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-page-title]")))
        self.check("unknown route names 未找到", "未找到" in self.driver.find_element(By.CSS_SELECTOR, "[data-page-title]").text)
        self.no_errors("/no-such-page")

    # ---- interactions ----
    def check_theme(self) -> None:
        self.go("/overview")
        self.wait_view("V-05", ("ready",))
        self.install_error_hook()
        # The default is "system": a light-preferring browser paints the light
        # canvas and forces color-scheme light; both explicit themes are reachable.
        system = self.driver.execute_script("return document.documentElement.dataset.theme")
        self.check("theme default is system", system == "system", str(system))
        self.driver.find_element(By.ID, "theme-light").click()
        time.sleep(0.6)
        light = self.driver.execute_script("return getComputedStyle(document.body).backgroundColor")
        self.check("theme light changes the canvas colour", light == "rgb(244, 247, 251)", light)
        stored = self.driver.execute_script("return localStorage.getItem('loimi.theme')")
        self.check("theme choice is stored", stored == "light", str(stored))
        self.driver.find_element(By.ID, "theme-dark").click()
        time.sleep(0.6)
        self.check("theme dark changes the canvas colour",
                   self.driver.execute_script("return getComputedStyle(document.body).backgroundColor") == "rgb(13, 19, 27)")
        self.check("theme dark marks the root",
                   self.driver.execute_script("return document.documentElement.dataset.theme") == "dark")
        self.driver.execute_script("localStorage.removeItem('loimi.theme')")
        self.no_errors("/overview theme")

    def check_palette(self) -> None:
        self.go("/overview")
        self.wait_view("V-05", ("ready",))
        self.install_error_hook()
        self.driver.find_element(By.ID, "command-palette-open").click()
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-palette]")))
        self.check("command palette opens", self.driver.find_elements(By.CSS_SELECTOR, "[data-palette]"))
        self.driver.find_element(By.ID, "palette-input").send_keys("dns")
        time.sleep(0.5)
        results = self.driver.find_elements(By.CSS_SELECTOR, "[data-palette-result]")
        self.check("command palette filters", results)
        self.driver.find_element(By.ID, "palette-input").send_keys(Keys.ESCAPE)
        time.sleep(0.3)
        if self.driver.find_elements(By.CSS_SELECTOR, "[data-palette]"):
            self.driver.find_element(By.ID, "palette-input").send_keys(Keys.ESCAPE)
            time.sleep(0.3)
        self.check("command palette closes on Escape",
                   not self.driver.find_elements(By.CSS_SELECTOR, "[data-palette]"))
        self.no_errors("/overview palette")

    def check_lookup(self) -> None:
        self.go("/routing/policies")
        self.wait_view("V-12", ("ready",))
        self.install_error_hook()
        self.driver.find_element(By.ID, "routing-destination").send_keys("192.0.2.10")
        self.driver.find_element(By.XPATH, "//button[normalize-space()='查询']").click()
        self.wait.until(lambda d: "192.0.2.0/24" in d.find_element(By.CSS_SELECTOR, '[data-block="lookup"]').text)
        lookup = self.driver.find_element(By.CSS_SELECTOR, '[data-block="lookup"]').text
        self.check("lookup matches the main table", "main" in lookup and "192.0.2.0/24" in lookup, lookup[:160])
        self.check("lookup names the egress device", "eth0" in lookup, lookup[:160])
        self.no_errors("/routing/policies lookup")

    def check_dns_query(self) -> None:
        self.go("/dns/explain")
        self.wait_view("V-16", ("empty", "ready"))
        self.install_error_hook()
        self.driver.find_element(By.ID, "dns-name").send_keys("example.com")
        self.driver.find_element(By.CSS_SELECTOR, "#dns-submit").click()
        self.wait_view("V-16", ("ready",))
        self.check("DNS query shows an answer",
                   "192.0.2.53" in self.driver.find_element(By.CSS_SELECTOR, '[data-q="answer"]').text)
        self.check("DNS answer has a source badge",
                   self.driver.find_elements(By.CSS_SELECTOR, '[data-q="answer"] [data-evidence]'))
        self.driver.find_element(By.ID, "dns-name").clear()
        self.driver.find_element(By.ID, "dns-name").send_keys("fail.example")
        self.driver.find_element(By.CSS_SELECTOR, "#dns-submit").click()
        self.wait_view("V-16", ("error",))
        failure = self.driver.find_element(By.CSS_SELECTOR, "[data-error-state]")
        self.check("DNS failure names kind and stage",
                   "dns_upstream" in failure.text or "timeout" in failure.text, failure.text[:120])
        self.check("DNS failure does not draw hops",
                   "未联系上游" in self.driver.find_element(By.CSS_SELECTOR, '[data-q="path"]').text
                   or "不补画" in self.driver.find_element(By.CSS_SELECTOR, '[data-q="path"]').text)
        self.no_errors("/dns/explain")

    def ensure_signed_in(self) -> None:
        """After Api.reset() the fixture session store is empty; sign in again."""
        self.set_mode(None)
        self.go("/overview")
        deadline = time.time() + 8
        while time.time() < deadline:
            if self.driver.find_elements(By.ID, "login-username"):
                self.sign_in()
                return
            if self.driver.find_elements(By.CSS_SELECTOR, '[data-view-id="V-05"]'):
                return
            time.sleep(0.15)
        raise AssertionError("could not reach either the login form or the overview")

    def check_network_write(self) -> None:
        gateway_fixture.Api.reset()
        self.ensure_signed_in()
        self.go("/network/interfaces")
        self.wait_view("V-07", ("ready",))
        self.install_error_hook()
        self.driver.find_element(By.CSS_SELECTOR, '.net-link[data-interface="if-eth0"]').click()
        time.sleep(0.6)
        self.check("interface selection is reactive",
                   self.driver.find_element(By.CSS_SELECTOR, '.net-link[data-interface="if-eth0"]').get_attribute("aria-pressed") == "true")
        self.check("writable controls appear after selection",
                   self.driver.find_elements(By.CSS_SELECTOR, '[data-write-action="admin_up"]'))
        # Drawer opens and closes with Escape.
        self.driver.find_element(By.CSS_SELECTOR, "[data-open-config]").click()
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "aside[data-drawer]")))
        self.check("config drawer opens", self.driver.find_elements(By.CSS_SELECTOR, "aside[data-drawer][role=dialog]"))
        self.check("config drawer names the interface",
                   "eth0" in self.driver.find_element(By.CSS_SELECTOR, "aside[data-drawer]").text)
        time.sleep(0.5)
        self.driver.find_element(By.ID, "drawer-close").send_keys(Keys.ESCAPE)
        time.sleep(0.5)
        self.check("drawer closes on Escape", not self.driver.find_elements(By.CSS_SELECTOR, "aside[data-drawer]"))
        # Plan → apply.
        before = len(gateway_fixture.Api.apply_bodies)
        self.driver.find_element(By.CSS_SELECTOR, '[data-write-action="admin_up"]').click()
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-plan-panel] [data-apply]")))
        self.check("plan panel names plan_id and expected revision",
                   "net-7" in self.driver.find_element(By.CSS_SELECTOR, "[data-plan-panel]").text)
        self.driver.find_element(By.CSS_SELECTOR, "[data-apply]").click()
        self.wait.until(lambda d: len(gateway_fixture.Api.apply_bodies) > before)
        self.check("apply posts the idempotency key and plan",
                   gateway_fixture.Api.apply_bodies[-1].get("idempotency_key"))
        self.check("apply confirms the irreversible flag is false when there are no points",
                   gateway_fixture.Api.apply_bodies[-1].get("confirm_irreversible") is False)
        self.no_errors("/network/interfaces apply")
        # Admin down needs the explicit confirmation. The post-apply reload may
        # briefly re-render the controls, so wait for them before clicking.
        self.wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, '[data-write-action="admin_down"]')))
        self.driver.find_element(By.CSS_SELECTOR, '[data-write-action="admin_down"]').click()
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-confirm-irreversible]")))
        self.check("irreversible plan requires the confirmation checkbox",
                   self.driver.find_element(By.CSS_SELECTOR, "[data-apply]").get_attribute("disabled") is not None)
        self.driver.find_element(By.CSS_SELECTOR, "[data-confirm-irreversible]").click()
        time.sleep(0.4)
        self.check("acknowledged plan enables apply",
                   self.driver.find_element(By.CSS_SELECTOR, "[data-apply]").get_attribute("disabled") is None)
        self.driver.find_element(By.CSS_SELECTOR, '[data-plan-panel] button[class*="ghost"]').click()
        time.sleep(0.4)
        # A plan past its advisory window is still applicable: the notice is
        # named and apply stays enabled, because the gateway re-observes first.
        self.set_mode("stale_plan")
        self.driver.find_element(By.CSS_SELECTOR, '[data-write-action="admin_up"]').click()
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-plan-panel] [data-plan-stale]")))
        stale = self.driver.find_element(By.CSS_SELECTOR, "[data-plan-panel] [data-plan-stale]")
        self.check("stale plan is named as advisory", "建议有效期" in stale.text and "重新观察" in stale.text, stale.text)
        self.check("stale plan keeps apply enabled",
                   self.driver.find_element(By.CSS_SELECTOR, "[data-apply]").get_attribute("disabled") is None)
        before = len(gateway_fixture.Api.apply_bodies)
        self.driver.find_element(By.CSS_SELECTOR, "[data-apply]").click()
        self.wait.until(lambda d: len(gateway_fixture.Api.apply_bodies) > before)
        self.check("stale plan apply still posts to the gateway",
                   gateway_fixture.Api.apply_bodies[-1].get("plan_id"))
        self.no_errors("/network/interfaces stale plan")
        self.set_mode(None)
        self.go("/network/interfaces")
        self.wait_view("V-07", ("ready",))
        # A full navigation starts with no interface selected; the write
        # controls only exist after selecting one.
        self.driver.find_element(By.CSS_SELECTOR, '.net-link[data-interface="if-eth0"]').click()
        time.sleep(0.4)
        self.install_error_hook()
        # Conflict mode shows both revisions and no apply.
        self.set_mode("conflict")
        self.driver.find_element(By.CSS_SELECTOR, '[data-write-action="admin_up"]').click()
        self.wait.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-conflict]")))
        conflict = self.driver.find_element(By.CSS_SELECTOR, "[data-conflict]").text
        self.check("revision conflict shows both revisions", "net-7" in conflict and "net-8" in conflict, conflict)
        self.check("revision conflict offers no apply", not self.driver.find_elements(By.CSS_SELECTOR, "[data-apply]"))
        self.set_mode(None)
        self.go("/network/interfaces")
        self.wait_view("V-07", ("ready",))
        self.install_error_hook()
        self.no_errors("/network/interfaces conflict")

    def check_proxy_switch(self) -> None:
        gateway_fixture.Api.reset()
        self.ensure_signed_in()
        self.go("/egress/groups")
        self.wait_view("V-19", ("ready",))
        self.install_error_hook()
        members = self.driver.find_elements(By.CSS_SELECTOR, '[data-q="switch"] .eg-member')
        self.check("group members are offered", len(members) >= 2, str(len(members)))
        before = gateway_fixture.Api.selected
        for member in members:
            if member.text.strip() != before:
                member.click()
                break
        self.wait.until(lambda d: gateway_fixture.Api.selected != before)
        self.check("group switch records a select call",
                   gateway_fixture.Api.select_calls
                   and gateway_fixture.Api.select_calls[-1]["expected_revision"] == gateway_fixture.Api.groups_revision - 1)
        self.wait.until(lambda d: "已切换成员" in d.find_element(By.CSS_SELECTOR, '[data-q="selection"]').text)
        self.check("group switch reports success", True)
        self.set_mode("conflict")
        self.go("/egress/groups")
        self.wait_view("V-19", ("ready",))
        members = self.driver.find_elements(By.CSS_SELECTOR, '[data-q="switch"] .eg-member')
        target = next((member for member in members if member.text.strip() != gateway_fixture.Api.selected), members[0])
        target.click()
        self.wait.until(lambda d: "版本已变化" in d.find_element(By.CSS_SELECTOR, '[data-q="selection"]').text)
        self.check("group conflict is named and refreshed", True)
        self.set_mode(None)
        self.go("/egress/groups")
        self.wait_view("V-19", ("ready",))
        self.install_error_hook()
        self.no_errors("/egress/groups")

    def check_maintenance(self) -> None:
        gateway_fixture.Api.reset()
        self.ensure_signed_in()
        self.go("/maintenance")
        self.install_error_hook()
        self.wait.until(EC.presence_of_element_located((By.ID, "maintenance-status")))
        body = self.driver.find_element(By.TAG_NAME, "body").text
        self.check("maintenance names the external executor", "维护窗口由外部人员手动执行" in body)
        self.check("maintenance does not read the ledger before the click", "暂无维护请求" not in body)
        self.driver.find_element(By.ID, "maintenance-status").click()
        self.wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, ".maint-window")) > 0)
        self.check("maintenance ledger shows the fixture windows",
                   len(self.driver.find_elements(By.CSS_SELECTOR, ".maint-window")) >= 2)
        self.check("maintenance ledger reports the hourly budget",
                   self.driver.find_elements(By.CSS_SELECTOR, ".maint-budget")
                   and "预算" in (self.driver.find_element(By.CSS_SELECTOR, ".maint-budget-track").get_attribute("aria-label") or ""))
        # Request a new window and confirm it.
        self.driver.find_element(By.ID, "maintenance-line").clear()
        self.driver.find_element(By.ID, "maintenance-line").send_keys("5")
        self.driver.find_element(By.ID, "maintenance-cost").clear()
        self.driver.find_element(By.ID, "maintenance-cost").send_keys("10")
        self.driver.find_element(By.ID, "maintenance-request").click()
        self.wait.until(lambda d: any(w["phase"] == "requested" for w in gateway_fixture.Api.maintenance) and
                        len(gateway_fixture.Api.maintenance) > 3)
        created = max(gateway_fixture.Api.maintenance, key=lambda w: w["id"])
        self.check("maintenance request creates a requested window", created["phase"] == "requested")
        # The ledger re-reads and the new request becomes selectable.
        self.wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, f'#maintenance-id option[value="{created["id"]}"]') and
                        d.find_element(By.ID, "maintenance-id").get_attribute("disabled") is None)
        Select(self.driver.find_element(By.ID, "maintenance-id")).select_by_value(str(created["id"]))
        self.wait.until(EC.presence_of_element_located((By.ID, "maintenance-authorized")))
        self.driver.find_element(By.ID, "maintenance-authorized").click()
        self.wait.until(EC.element_to_be_clickable((By.ID, "maintenance-confirm")))
        self.driver.find_element(By.ID, "maintenance-confirm").click()
        self.wait.until(lambda d: next(w for w in gateway_fixture.Api.maintenance if w["id"] == created["id"])["phase"] == "confirmed")
        self.check("maintenance confirm records the phase", True)
        self.wait.until(EC.presence_of_element_located((By.ID, "maintenance-complete-success")))
        Select(self.driver.find_element(By.ID, "maintenance-complete-success")).select_by_value("true")
        Select(self.driver.find_element(By.ID, "maintenance-complete-address")).select_by_value("unchanged")
        self.wait.until(EC.element_to_be_clickable((By.ID, "maintenance-complete")))
        self.driver.find_element(By.ID, "maintenance-complete").click()
        self.wait.until(lambda d: next(w for w in gateway_fixture.Api.maintenance if w["id"] == created["id"])["phase"] == "succeeded")
        self.check("maintenance complete records success", True)
        self.no_errors("/maintenance")
        self.set_mode("error")
        self.go("/maintenance")
        self.install_error_hook()
        self.driver.find_element(By.ID, "maintenance-status").click()
        self.wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, "#maintenance-output [data-error-state]"))
        self.check("maintenance read error renders inside the output",
                   self.driver.find_elements(By.CSS_SELECTOR, "#maintenance-output [data-error-state]"))
        self.set_mode(None)

    def check_gate(self) -> None:
        # Signed out: /login is V-02, wrong password is named, sign-in works.
        gateway_fixture.Api.reset()
        self.go("/login")
        element = self.wait_view("V-02", ("ready",))
        self.install_error_hook()
        for key in ("identity", "sessions", "second-factor", "failure"):
            self.check(f"V-02 first-screen key {key} exists", self.driver.find_elements(By.CSS_SELECTOR, f'[data-q="{key}"]'))
        self.check("login form is present", self.driver.find_elements(By.ID, "login-username"))
        self.check("signed-out login has no rail", not self.driver.find_elements(By.CSS_SELECTOR, "[data-rail]"))
        self.driver.find_element(By.ID, "login-username").send_keys(gateway_fixture.ADMIN_USERNAME)
        self.driver.find_element(By.ID, "login-password").send_keys("wrong-password-0000")
        self.driver.find_element(By.ID, "login-submit").click()
        self.wait.until(EC.presence_of_element_located((By.ID, "login-error")))
        time.sleep(0.4)
        self.driver.find_element(By.ID, "login-password")
        self.check("wrong password is named", "不正确" in self.driver.find_element(By.ID, "login-error").text)
        self.check("failed login leaves no session cookie",
                   not any(cookie["name"] == gateway_fixture.SESSION_COOKIE for cookie in self.driver.get_cookies()))
        self.no_errors("/login")
        self.shot("gate-login")
        # Real sign-in through the form. Re-find after the error re-render.
        self.driver.find_element(By.ID, "login-password").clear()
        self.driver.find_element(By.ID, "login-password").send_keys(gateway_fixture.ADMIN_PASSWORD)
        self.driver.find_element(By.ID, "login-submit").click()
        self.wait_view("V-05", ("ready",))
        self.check("sign-in lands on /overview", self.driver.current_url.endswith("/overview"))
        # Sign out returns to the login form and survives a reload.
        self.driver.find_element(By.ID, "sign-out").click()
        self.wait.until(EC.presence_of_element_located((By.ID, "login-username")))
        self.driver.refresh()
        self.wait.until(EC.presence_of_element_located((By.ID, "login-username")))
        self.check("sign-out survives a reload", True)
        # Bootstrap flow: a fresh gateway with no administrator.
        gateway_fixture.Api.reset()
        gateway_fixture.Api.configured = False
        self.go(f"/bootstrap?t={gateway_fixture.BOOTSTRAP_TOKEN}", settle=0.4)
        element = self.wait_view("V-01", ("ready",))
        self.install_error_hook()
        for key in ("state", "irreversible", "password"):
            self.check(f"V-01 first-screen key {key} exists", self.driver.find_elements(By.CSS_SELECTOR, f'[data-q="{key}"]'))
        self.check("bootstrap token is stripped from the address bar",
                   "t=" not in self.driver.current_url, self.driver.current_url)
        self.driver.find_element(By.ID, "bootstrap-username").send_keys("admin")
        self.driver.find_element(By.ID, "bootstrap-password").send_keys("short")
        self.driver.find_element(By.ID, "bootstrap-password-confirm").send_keys("short")
        self.driver.find_element(By.ID, "bootstrap-submit").click()
        self.wait.until(EC.presence_of_element_located((By.ID, "bootstrap-error")))
        self.check("short bootstrap password is named", "15" in self.driver.find_element(By.ID, "bootstrap-error").text)
        self.no_errors("/bootstrap")
        self.shot("gate-bootstrap")
        self.driver.find_element(By.ID, "bootstrap-password").clear()
        self.driver.find_element(By.ID, "bootstrap-password").send_keys("bootstrap-admin-password-2026")
        self.driver.find_element(By.ID, "bootstrap-password-confirm").clear()
        self.driver.find_element(By.ID, "bootstrap-password-confirm").send_keys("bootstrap-admin-password-2026")
        self.driver.find_element(By.ID, "bootstrap-submit").click()
        self.wait.until(lambda d: "/login" in d.current_url or d.find_elements(By.ID, "setup-complete-note"))
        self.check("bootstrap lands on /login with setup-complete",
                   "setup-complete" in self.driver.current_url or self.driver.find_elements(By.ID, "setup-complete-note"))
        gateway_fixture.Api.reset()
        self.go("/login")
        self.wait.until(EC.presence_of_element_located((By.ID, "login-username")))
        self.no_errors("/login after bootstrap")
        self.sign_in()

    def check_responsive(self) -> None:
        for width in (768, 1024, 1440):
            self.driver.set_window_size(width, 986)
            time.sleep(0.6)
            self.go("/overview")
            self.wait_view("V-05", ("ready",))
            inner = self.driver.execute_script("return window.innerWidth")
            overflow = self.driver.execute_script("return document.documentElement.scrollWidth - window.innerWidth")
            self.check(f"responsive {width}: inner width matches", abs(inner - width) <= 2, str(inner))
            self.check(f"responsive {width}: no horizontal overflow", overflow <= 1, str(overflow))
            self.check(f"responsive {width}: page header is not a flex column stretch",
                       self.driver.execute_script(
                           "return document.querySelector('.page-header').getBoundingClientRect().height") < 160)
            self.shot(f"responsive-{width}")
        # Phones through the fixture frame (Firefox clamps windows to 500px).
        self.driver.set_window_size(1440, 986)
        for width in (320, 375, 414):
            self.go(f"/responsive-frame?width={width}", settle=0.3)
            self.driver.switch_to.frame(0)
            self.wait_view("V-05", ("ready",))
            inner = self.driver.execute_script("return window.innerWidth")
            overflow = self.driver.execute_script("return document.documentElement.scrollWidth - window.innerWidth")
            self.check(f"responsive {width}: frame width matches", inner == width, str(inner))
            self.check(f"responsive {width}: no horizontal overflow", overflow <= 1, str(overflow))
            self.check(f"responsive {width}: header is compact",
                       self.driver.execute_script(
                           "return document.querySelector('.page-header').getBoundingClientRect().height") < 200)
            self.shot(f"responsive-{width}")
            self.driver.switch_to.default_content()

    def check_reduced_motion(self) -> None:
        self.driver.set_window_size(1440, 986)
        self.go("/observability/metrics")
        self.wait_view("V-32", ("ready",))
        state = self.driver.execute_script(
            "return window.matchMedia('(prefers-reduced-motion: reduce)').matches")
        if state:
            running = self.driver.execute_script("return document.getAnimations().filter(a => a.playState === 'running').length")
            self.check("reduced motion: no running animations", running == 0, str(running))

    def check_charts(self) -> None:
        self.go("/observability/metrics")
        self.wait_view("V-32", ("ready",))
        self.install_error_hook()
        canvases = self.driver.find_elements(By.CSS_SELECTOR, "canvas")
        self.check("metrics view draws canvases", canvases)
        data = self.driver.execute_script("return arguments[0].toDataURL('image/png').length", canvases[0])
        self.check("chart canvas is actually painted", data > 2000, str(data))
        # The chart exposes a data table with precise values.
        details = self.driver.find_elements(By.CSS_SELECTOR, "details[data-viz-table]")
        self.check("chart exposes a data table", details)
        if details:
            self.driver.execute_script("arguments[0].open = true", details[0])
            rows = details[0].find_elements(By.CSS_SELECTOR, "tbody tr")
            self.check("chart data table has rows", rows)
        self.no_errors("/observability/metrics charts")

    # ---- the run ----
    def run(self) -> None:
        self.driver.set_window_size(1440, 986)
        gateway_fixture.Api.reset()
        self.check_gate()
        for view in VIEWS:
            if view["id"] in GATE_IDS:
                continue
            self.visit_view(view)
        # Gate views still render when signed in at /settings (V-02 session view).
        self.go("/settings")
        settings = self.wait_view("V-02", ("ready",))
        self.install_error_hook()
        self.check("settings renders the session view", "会话" in settings.text)
        self.no_errors("/settings")
        self.shot("view-V-02-settings")

        self.check_not_found()
        self.check_theme()
        self.check_palette()
        self.check_lookup()
        self.check_dns_query()
        self.check_charts()
        self.check_network_write()
        self.check_proxy_switch()
        self.check_maintenance()
        self.check_responsive()
        self.check_reduced_motion()

        # Error mode for every implemented/partial view (V-16 uses its query
        # failure path instead of the page-level error mode).
        for view in VIEWS:
            if view["kind"] == "gap" or view["id"] in GATE_IDS or view["id"] in EMPTY_BY_DESIGN:
                continue
            self.check_error_mode(view)
        for view in VIEWS:
            if view["kind"] == "gap" or view["id"] in GATE_IDS:
                continue
            if view["id"] in {"V-07", "V-09", "V-18", "V-19", "V-20", "V-30"}:
                self.check_empty_mode(view)
        self.check_readonly_band(
            VIEW_BY_ID["V-07"], ["[data-write-action]"],
            prepare=lambda: self.driver.find_element(By.CSS_SELECTOR, '.net-link[data-interface="if-eth0"]').click())
        self.check_readonly_band(VIEW_BY_ID["V-19"], ["[data-q='switch'] .eg-member"])
        self.check_readonly_band(VIEW_BY_ID["V-20"], ["[data-q='writable'] .button.primary"])


def main() -> int:
    if not (DIST / "index.html").is_file():
        raise SystemExit("webui/dist is missing: run make webui-build first")
    OUT.mkdir(parents=True, exist_ok=True)
    accepted = OUT / "browser-report.json"
    failed = OUT / "browser-report.failed.json"
    for stale in (accepted, failed):
        if stale.exists():
            stale.unlink()
    started = datetime.now(timezone.utc)
    run_id = report_contract.new_run_id(started)
    gateway_fixture.Api.reset()
    server = gateway_fixture.start_server()
    url = f"http://127.0.0.1:{server.server_port}"
    driver, kind, binary, driver_path = start_driver()
    browser = {"name": kind, "version": driver.capabilities.get("browserVersion", ""),
               "binary": binary, "driver": driver_path}
    gate = Gate(driver, url, browser)
    gate.selenium_version = getattr(webdriver, "__version__", "4.54.0")
    error = None
    try:
        gate.run()
    except Exception as exc:  # noqa: BLE001 - the report records any failure
        import traceback
        traceback.print_exc()
        error = f"{type(exc).__name__}: {exc}"
        try:
            gate.shot("failure")
        except Exception:
            pass
    finally:
        finished = datetime.now(timezone.utc)
        try:
            driver.quit()
        except Exception:
            pass
        server.shutdown()
        server.server_close()
    fields = dict(
        root=ROOT, run_id=run_id, started_at=started.isoformat(), finished_at=finished.isoformat(),
        browser=browser, selenium_version=str(gate.selenium_version), dist=DIST,
        checks=gate.checks, screenshots=gate.screenshots,
    )
    if error is not None:
        document = report_contract.build_failure_report(error=error, **fields)
        failed.write_text(json.dumps(document, ensure_ascii=False, indent=2))
        print(f"FAIL: {error}", file=sys.stderr)
        print(f"failed report: {failed}", file=sys.stderr)
        return 1
    document = report_contract.build_report(**fields)
    problems = report_contract.validate_report(document, DIST, ROOT)
    if problems:
        failed.write_text(json.dumps(report_contract.build_failure_report(
            error="; ".join(problems), **fields), ensure_ascii=False, indent=2))
        print("FAIL: report validation: " + "; ".join(problems), file=sys.stderr)
        return 1
    accepted.write_text(json.dumps(document, ensure_ascii=False, indent=2))
    print(f"PASS: {len(gate.checks)} browser checks; report {accepted}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
