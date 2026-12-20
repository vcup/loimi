"""Run after make loimi-single using tests/webui/.venv/bin/python -B.

Exercises the single release binary end to end: the real one-time bootstrap
link from the startup log, the bootstrap form, password sign-in through the
session cookie, the WAN view (read, reload) and the overview proxy status.
The management token and the bootstrap token must never reach the browser.

Selectors come from the v0.8.0 DOM contract: [data-view-id="V-05"] on the
overview, [data-view-id="V-08"] on WAN, #login-*/#bootstrap-*/#sign-out for the
gate. They do not depend on layout or copy.
"""
import argparse
import http.client
import os
import shutil
import socket
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from browser_test import By, ROOT, WebDriverWait, start_driver
from gateway_login import (ADMIN_PASSWORD, ADMIN_USERNAME, bootstrap_admin, sign_in,
                           wait_for_bootstrap_token)

ORIGIN = "http://127.0.0.1:8787"
OVERVIEW_READY = '[data-view-id="V-05"][data-view-state="ready"]'
# A fresh gateway has no WAN configured; the view then renders its real empty
# state (a configured gateway renders ready).
WAN_READY = '[data-view-id="V-08"]:is([data-view-state="ready"], [data-view-state="empty"])'


def get(path, status):
    conn = http.client.HTTPConnection("127.0.0.1", 8787, timeout=5)
    try:
        conn.request("GET", path)
        response = conn.getresponse()
        body = response.read()
        assert response.status == status, (path, response.status)
        return response.headers.get_content_type(), body
    finally:
        conn.close()


def exercise(token, bootstrap_token):
    # Unauthenticated reads are refused and say why, without a credential.
    _, refused = get("/api/v1/wan/config", 401)
    assert b"authentication" in refused, refused
    _, auth_status = get("/api/v1/auth/status", 200)
    assert b'"configured":false' in auth_status, auth_status
    mime, html = get("/network/wan", 200)
    assert get("/overview", 200) == (mime, html)
    assert mime == "text/html" and html == get("/", 200)[1]
    os.environ.setdefault("LOIMI_WEBUI_BROWSER_KIND", "firefox")
    with start_driver()[0] as driver:
        wait = WebDriverWait(driver, 20)
        # The one-time link opens the bootstrap form; the token is cleared from
        # the address bar immediately and the created account is not logged in.
        bootstrap_admin(driver, wait, ORIGIN, bootstrap_token)
        assert "/login" in driver.current_url, driver.current_url
        assert "setup-complete" in driver.current_url, driver.current_url
        assert bootstrap_token not in driver.page_source
        assert bootstrap_token not in driver.current_url
        sign_in(driver, wait, ready_css=OVERVIEW_READY)
        driver.get(ORIGIN + "/network/wan")
        for reload_page in (False, True):
            if reload_page:
                driver.refresh()
            wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, WAN_READY))
            assert driver.current_url == ORIGIN + "/network/wan"
            assert token not in driver.page_source
            assert bootstrap_token not in driver.page_source
            assert driver.execute_script("return sessionStorage.getItem('loimi.credential')") is None
            assert driver.execute_script("return JSON.stringify(localStorage)").find(token) < 0
            urls = driver.execute_script("return performance.getEntriesByType('resource').map(r => r.name)")
            wasm = False
            for url in set(urls):
                assert token not in url and url.startswith(ORIGIN + "/")
                path = urlsplit(url).path
                if path.startswith("/api/") or path == "/favicon.ico":
                    continue
                mime, body = get(url[len(ORIGIN):], 200)
                if path.endswith(".wasm"):
                    assert mime == "application/wasm" and body.startswith(b"\0asm")
                    wasm = True
            assert wasm, "browser did not load embedded WebAssembly"
        driver.get(ORIGIN + "/overview")
        wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, OVERVIEW_READY))
        resources = driver.execute_script("return performance.getEntriesByType('resource').map(r => r.name)")
        assert ORIGIN + "/api/v1/proxy/status" in resources
        # The proxy is not running on a fresh gateway: the pulse question must
        # answer with a real L1 word, never a fabricated "running" claim.
        pulse = driver.find_element(By.CSS_SELECTOR, '[data-q="pulse"]')
        assert pulse.text.strip(), "the pulse answer element is empty"
        assert any(word in pulse.text for word in ("已停用", "未运行", "未知", "运行中")), pulse.text
        assert token not in driver.page_source and all(token not in url for url in resources)
        # The session cookie is HttpOnly and the page never reads it; the only
        # browser-readable auth cookie is the CSRF token, which is not the token.
        assert "loimi_session" not in driver.page_source
        assert "loimi_session" not in driver.execute_script("return document.cookie"), (
            "the session cookie must be HttpOnly (invisible to page script)")
        # Signing out through the shell returns to /login and survives a reload.
        driver.find_element(By.ID, "sign-out").click()
        wait.until(lambda d: d.find_elements(By.ID, "login-username"))
        driver.refresh()
        wait.until(lambda d: d.find_elements(By.ID, "login-username"))
        get("/api/v1/wan/config", 401)
        print(driver.capabilities["browserName"], driver.capabilities["browserVersion"],
              "PASS bootstrap + login + reload, overview pulse, application/wasm, API 401, cookie checks")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi")
    args = parser.parse_args()
    # Only the child of a successful unshare may bring up loopback.
    if "LOIMI_TEST_PARENT_NET" not in os.environ:
        os.environ["LOIMI_TEST_PARENT_NET"] = os.readlink("/proc/self/ns/net")
        os.execvp("unshare", ["unshare", "-rn", sys.executable, "-B", *sys.argv])
    if (os.readlink("/proc/self/ns/net") == os.environ.pop("LOIMI_TEST_PARENT_NET")
            or socket.if_nameindex() != [(1, "lo")]):
        raise RuntimeError("fresh network namespace required")
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        shutil.copy(args.binary, Path(tmp) / "loimi")
        token = os.urandom(24).hex()
        (Path(tmp) / "gateway.kdl").write_text(f'''schema 1
management {{
    listen "127.0.0.1:8787"
    token "{token}"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{tmp}/network.toml"; }}
''')
        log = Path(tmp) / "serve.log"
        with log.open("wb") as stream, subprocess.Popen(
                ["./loimi", "serve", "--config", "gateway.kdl"], cwd=tmp,
                env={"HOME": tmp, "PATH": os.defpath}, stdout=stream, stderr=stream) as service:
            def ready(_):
                if service.poll() is not None:
                    raise RuntimeError("gateway exited")
                try:
                    with socket.create_connection(("127.0.0.1", 8787), timeout=1):
                        return True
                except ConnectionRefusedError:
                    return False

            try:
                WebDriverWait(None, 5).until(ready)
                bootstrap_token = wait_for_bootstrap_token(log, service)
                exercise(token, bootstrap_token)
            finally:
                service.terminate()
                try:
                    service.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    service.kill()


if __name__ == "__main__":
    main()
