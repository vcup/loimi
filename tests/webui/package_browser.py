"""Run tests/webui/.venv/bin/python -B tests/webui/package_browser.py after packaging."""
import os
import secrets
import socket
import subprocess
import tarfile
import tempfile
import threading
from contextlib import closing
from functools import partial
from http.client import HTTPConnection
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from browser_test import By, Keys, ROOT, WebDriverWait, start_driver


class Site(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.startswith("/api/"):
            with closing(HTTPConnection("127.0.0.1", self.server.backend, timeout=5)) as conn:
                headers = {"Authorization": self.headers["Authorization"]} if "Authorization" in self.headers else {}
                conn.request("GET", self.path, headers=headers)
                response = conn.getresponse()
                if self.path == "/api/v1/wan/config" and response.status == 200:
                    self.server.reads += 1
                self.send_response(response.status)
                self.send_header("Content-Type", response.getheader("Content-Type"))
                self.end_headers()
                self.wfile.write(response.read())
            return
        if self.path == "/wan":
            self.path = "/index.html"
        super().do_GET()


def exercise(site, token):
    url = f"http://127.0.0.1:{site.server_port}/wan"
    os.environ["LOIMI_WEBUI_BROWSER_KIND"] = "chrome"
    with start_driver()[0] as driver:
        wait = WebDriverWait(driver, 12)
        driver.get(url)
        wait.until(lambda d: d.find_element(By.ID, "credential")).send_keys(token, Keys.ENTER)
        for attempt in range(2):
            if attempt:
                driver.refresh()
            wait.until(lambda d: "已读取网关配置" in d.find_element(By.CLASS_NAME, "wan-view").text)
            assert driver.current_url == url and site.reads > 0
            assert token not in driver.page_source
            assert token not in driver.execute_script("return JSON.stringify(localStorage)")
            site.reads = 0
        print("Chrome", driver.capabilities["browserVersion"], "PASS standalone /wan login and reload with API reads")


def main():
    with tempfile.TemporaryDirectory() as tmp:
        public = Path(tmp) / "public"
        with tarfile.open(ROOT / "target/loimi-webui.tar.gz") as archive:
            archive.extractall(public, filter="data")
        token = secrets.token_hex(24)
        handler = partial(Site, directory=str(public))
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as site:
            site.reads = 0
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                site.backend = sock.getsockname()[1]
            Path(tmp, "gateway.kdl").write_text(f'''schema 1
management {{
    listen "127.0.0.1:{site.backend}"
    token "{token}"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{tmp}/network.toml"; }}
''')
            command = [ROOT / "target/release/loimi", "serve", "--config", "gateway.kdl"]
            with subprocess.Popen(command, cwd=tmp, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL) as service:
                threading.Thread(target=site.serve_forever, daemon=True).start()
                try:
                    exercise(site, token)
                    assert service.poll() is None
                finally:
                    site.shutdown()
                    service.terminate()


if __name__ == "__main__":
    main()
