"""Run after make loimi-single using tests/webui/.venv/bin/python -B."""
import argparse
import http.client
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from browser_test import By, Keys, ROOT, WebDriverWait, start_driver

ORIGIN = "http://127.0.0.1:8787"


def get(path, status, token):
    conn = http.client.HTTPConnection("127.0.0.1", 8787, timeout=5)
    try:
        conn.request("GET", path)
        response = conn.getresponse()
        body = response.read()
        assert response.status == status, (path, response.status)
        assert token.encode() not in body and token not in str(response.headers)
        return response.headers.get_content_type(), body
    finally:
        conn.close()


def exercise(token):
    get("/api/v1/wan/config", 401, token)
    mime, html = get("/wan", 200, token)
    assert get("/overview", 200, token) == (mime, html)
    assert mime == "text/html" and html == get("/", 200, token)[1]
    os.environ.setdefault("LOIMI_WEBUI_BROWSER_KIND", "chrome")
    with start_driver()[0] as driver:
        wait = WebDriverWait(driver, 10)
        driver.get(ORIGIN + "/wan")
        wait.until(lambda d: d.find_element(By.ID, "credential")).send_keys(token, Keys.ENTER)
        for reload_page in (False, True):
            if reload_page:
                driver.refresh()
            wait.until(lambda d: "已读取网关配置" in d.find_element(By.CLASS_NAME, "wan-view").text)
            assert driver.current_url == ORIGIN + "/wan"
            assert token not in driver.page_source
            assert token not in driver.execute_script("return JSON.stringify(localStorage)")
            urls = driver.execute_script("return performance.getEntriesByType('resource').map(r => r.name)")
            wasm = False
            for url in set(urls):
                assert token not in url and url.startswith(ORIGIN + "/")
                path = urlsplit(url).path
                if path.startswith("/api/") or path == "/favicon.ico":
                    continue
                mime, body = get(url[len(ORIGIN):], 200, token)
                if path.endswith(".wasm"):
                    assert mime == "application/wasm" and body.startswith(b"\0asm")
                    wasm = True
            assert wasm, "browser did not load embedded WebAssembly"
        driver.get(ORIGIN + "/overview")
        selector = 'section[aria-labelledby="proxy-title"]'
        wait.until(lambda d: "未运行 · 0 个节点 · TCP 会话 0 · UDP 会话 0" in
                   d.find_element(By.CSS_SELECTOR, selector).text)
        resources = driver.execute_script("return performance.getEntriesByType('resource').map(r => r.name)")
        assert ORIGIN + "/api/v1/proxy/status" in resources
        assert token not in driver.page_source and all(token not in url for url in resources)
        print(driver.capabilities["browserName"], driver.capabilities["browserVersion"],
              "PASS /wan login + reload, /overview proxy status, application/wasm, API 401, credential checks")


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
        token = secrets.token_hex(24)
        (Path(tmp) / "gateway.kdl").write_text(f'''schema 1
management {{
    listen "127.0.0.1:8787"
    token "{token}"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{tmp}/network.toml"; }}
''')
        with subprocess.Popen(["./loimi", "serve", "--config", "gateway.kdl"], cwd=tmp,
                              env={"HOME": tmp, "PATH": os.defpath}) as service:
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
                exercise(token)
            finally:
                service.terminate()
                try:
                    service.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    service.kill()


if __name__ == "__main__":
    main()
