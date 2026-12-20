"""Run tests/webui/.venv/bin/python -B tests/webui/package_browser.py after packaging.

Serves the standalone WebUI tarball from one origin and forwards API traffic to a
real `loimi` process on another. The browser creates the administrator from the
one-time bootstrap link (served through the proxy origin) and signs in with a
password; the proxy must forward cookies, Origin and X-Loimi-CSRF and relay every
Set-Cookie header, because that is what a reverse proxy in front of Loimi does.

Selectors come from the v0.8.0 DOM contract ([data-view-id="V-05"]/["V-08"] and
the stable auth ids), not from layout.
"""
import os
import socket
import subprocess
import tarfile
import tempfile
import threading
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from browser_test import By, ROOT, WebDriverWait, start_driver
from gateway_login import (bootstrap_admin, sign_in, wait_for_bootstrap_token)
from http_relay import relay

OVERVIEW_READY = '[data-view-id="V-05"][data-view-state="ready"]'
WAN_READY = '[data-view-id="V-08"]:is([data-view-state="ready"], [data-view-state="empty"])'


class Site(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def _forward(self):
        def status(line):
            if self.path == "/api/v1/wan/config" and b" 200 " in line:
                self.server.reads += 1

        relay(self, self.server.backend, on_status=status)

    def do_GET(self):
        if self.path.startswith("/api/"):
            self._forward()
            return
        # SPA routes (/login, /bootstrap, /wan, /overview, ...) are client-side:
        # serve the one index.html for any path that is not a real asset.
        route = self.path.split("?", 1)[0]
        if route != "/" and "." not in route.rsplit("/", 1)[-1]:
            self.path = "/index.html"
        super().do_GET()

    def do_POST(self):
        self._forward()

    def do_PUT(self):
        self._forward()

    def do_DELETE(self):
        self._forward()


def exercise(site, bootstrap_token):
    url = f"http://127.0.0.1:{site.server_port}"
    os.environ["LOIMI_WEBUI_BROWSER_KIND"] = "firefox"
    with start_driver()[0] as driver:
        wait = WebDriverWait(driver, 20)
        bootstrap_admin(driver, wait, url, bootstrap_token)
        assert "/login" in driver.current_url, driver.current_url
        sign_in(driver, wait, ready_css=OVERVIEW_READY)
        driver.get(url + "/network/wan")
        for attempt in range(2):
            if attempt:
                driver.refresh()
            wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, WAN_READY))
            assert driver.current_url == url + "/network/wan" and site.reads > 0
            assert bootstrap_token not in driver.page_source
            assert "loimi-e2e-admin-password-2026" not in driver.page_source
            assert driver.execute_script("return sessionStorage.getItem('loimi.credential')") is None
            assert "loimi_session" not in driver.execute_script("return document.cookie"), (
                "the session cookie must be HttpOnly (invisible to page script)")
            site.reads = 0
        print(driver.capabilities["browserName"], driver.capabilities["browserVersion"],
              "PASS standalone /wan bootstrap, login and reload with API reads")


def main():
    with tempfile.TemporaryDirectory() as tmp:
        public = Path(tmp) / "public"
        with tarfile.open(ROOT / "target/loimi-webui.tar.gz") as archive:
            archive.extractall(public, filter="data")
        handler = partial(Site, directory=str(public))
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as site:
            site.reads = 0
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                site.backend = sock.getsockname()[1]
            token = os.urandom(24).hex()
            Path(tmp, "gateway.kdl").write_text(f'''schema 1
management {{
    listen "127.0.0.1:{site.backend}"
    token "{token}"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{tmp}/network.toml"; }}
''')
            log = Path(tmp, "serve.log")
            command = [ROOT / "target/release/loimi", "serve", "--config", "gateway.kdl"]
            with log.open("wb") as stream, subprocess.Popen(
                    command, cwd=tmp, stdout=stream, stderr=stream) as service:
                threading.Thread(target=site.serve_forever, daemon=True).start()
                try:
                    def ready(_):
                        if service.poll() is not None:
                            raise RuntimeError("gateway exited")
                        try:
                            with socket.create_connection(("127.0.0.1", site.backend), timeout=1):
                                return True
                        except ConnectionRefusedError:
                            return False

                    WebDriverWait(None, 5).until(ready)
                    bootstrap_token = wait_for_bootstrap_token(log, service)
                    exercise(site, bootstrap_token)
                    assert service.poll() is None
                finally:
                    site.shutdown()
                    service.terminate()


if __name__ == "__main__":
    main()
