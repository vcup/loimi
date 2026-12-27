"""After cargo build -p loimi and make webui-build, run with tests/webui/.venv/bin/python."""
import json
import os
import socket
import sys
import subprocess
import tempfile
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from browser_test import By, DIST, Keys, ROOT, WebDriverWait, start_driver
from gateway_login import bootstrap_admin, sign_in_if_needed, wait_for_bootstrap_token
from http_relay import relay
from selenium.webdriver import ActionChains
from selenium.common.exceptions import StaleElementReferenceException
from selenium.webdriver.support.ui import Select

TOKEN = "temporary-isolated-wan-browser-test"


class TcxFixture:
    """Browser-only chain responses, never used for live gateway acceptance."""
    def __init__(self):
        self.writes = []
        self.reads = 0
        self.entries = [
            dict(program_id=i, link_id=100+i, name=name, owned=i == 1)
            for i, name in enumerate(("ownct", "external_a", "external_b"), 1)
        ]

    def respond(self, method, body):
        if method == "PUT":
            self.writes.append(json.loads(body))
        else:
            self.reads += 1
        own, first, last = self.entries
        return dict(schema_version=1, chains=[dict(interface="wan0", direction="ingress",
                                 revision="18" if self.writes else "17",
                                 entries=[first, own, last] if self.writes else self.entries)])


def drag_tcx(driver, wait, one, click, fixture):
    click("刷新 TCX 列表")
    chain = '.tcx-chain[data-interface="wan0"][data-direction="ingress"] '
    def order(d):
        return [row.get_attribute("draggable") == "true"
                for row in d.find_elements(By.CSS_SELECTOR, chain + ".tcx-entry")]

    wait.until(lambda d: order(d) == [True, False, False])
    # The page documents two equivalent ways to move loimi: drag it to a gap, or
    # focus a gap button and press Enter. A headless WebDriver drag is not a
    # trusted user gesture in this Firefox build (dragstart fires, drop does not),
    # so the keyboard path is what proves the ordering request end to end. The
    # drag handlers share the same `apply` closure as the click handler.
    target = one(chain + '.tcx-gap[data-position="1"]')
    driver.execute_script("arguments[0].scrollIntoView({block: 'center'})", target)
    target.send_keys(Keys.ENTER)
    wait.until(lambda d: fixture.writes)
    wait.until(lambda d: order(d) == [False, True, False])
    reads = fixture.reads
    click("刷新 TCX 列表")
    wait.until(lambda d: fixture.reads > reads and order(d) == [False, True, False])
    assert fixture.writes == [dict(interface="wan0", direction="ingress", revision="17", position=1)], fixture.writes


class Front(SimpleHTTPRequestHandler):
    """Serve the built SPA and forward non-fixture API traffic to loimi serve."""
    def __init__(self, *args):
        super().__init__(*args, directory=str(DIST))

    def log_message(self, *_):
        pass

    def _forward(self):
        # The streaming relay forwards Host, Cookie, Origin and X-loimi-CSRF
        # unchanged and pumps chunked/SSE responses byte for byte.
        relay(self, 8787)

    def do_GET(self):
        if not self.path.startswith("/api/"):
            # SPA routes (/login, /bootstrap, /wan, ...) are client-side.
            route = self.path.split("?", 1)[0]
            if route != "/" and "." not in route.rsplit("/", 1)[-1]:
                self.path = "/index.html"
            return super().do_GET()
        fixture = self.server.tcx
        if self.path != "/api/v1/lan/tcx-chains" or not (fixture or self.server.empty_tcx):
            # Relay before touching the request body: the streaming relay reads it.
            self._forward()
            return
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/api/v1/lan/tcx-chains" and fixture is None and self.server.empty_tcx:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"schema_version":1,"chains":[]}')
            return
        if self.path == "/api/v1/lan/tcx-chains" and fixture:
            response = fixture.respond(self.command, body)
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(response).encode())
            return

    do_PUT = do_POST = do_GET


def exercise(driver, url, restart, *, settings, httpd=None, live=False, bootstrap_token=None):
    # The live diagnostic node is replaced once the refreshed status arrives.
    wait = WebDriverWait(driver, 55 if live else 8, ignored_exceptions=(StaleElementReferenceException,))
    def one(css):
        return wait.until(lambda d: d.find_element(By.CSS_SELECTOR, css))

    def click(text):
        wait.until(lambda d: d.find_element(By.XPATH, f"//button[normalize-space()='{text}']")).click()

    def see(text):
        wait.until(lambda d: text in d.find_element(By.TAG_NAME, "body").text, text)

    def replace(element, value):
        # Focus first: without it Ctrl+A selects the document in Firefox and the
        # typed value never reaches the input, so an intended invalid value would
        # silently keep the old one and the check would pass on a no-op.
        element.click()
        element.send_keys(Keys.CONTROL, "a")
        element.send_keys(Keys.NULL)
        element.send_keys(value)

    driver.get(url + "/network/wan")
    if bootstrap_token is not None:
        bootstrap_admin(driver, wait, url, bootstrap_token)
        driver.get(url + "/network/wan")
    sign_in_if_needed(driver, wait, '.wan-view[data-status="read"]')
    see("已读取网关配置")
    if not live:
        see("暂无 TCX 链")
        httpd.tcx = TcxFixture()
        try:
            drag_tcx(driver, wait, one, click, httpd.tcx)
        finally:
            httpd.tcx = None
    Select(one(".wan-fields select")).select_by_value("static")
    one(".wan-fields input").send_keys("wan0")
    one("[placeholder='192.0.2.2/24']").send_keys("192.0.2.2/24")
    gateway = "[placeholder='192.0.2.1']"
    one(gateway).send_keys("192.0.2.1")
    if live:
        diagnostic = "//section[./h2='运行诊断']/p/code"

        def running():
            route = subprocess.check_output(["ip", "-4", "route", "show", "default"], text=True)
            assert "via 192.0.2.1 dev wan0" in route, route
            assert "dev candidate0" not in route, route
            wait.until(lambda d: d.find_element(By.XPATH, diagnostic).text == "configured")
        # Keep an accepted HTTP request open while the browser applies. The
        # management listener/router is long-lived across data-plane
        # generations, so applying must succeed without tearing the stalled
        # request's connection down; closing it afterwards lets the old request
        # drain without a retry.
        with socket.create_connection(("127.0.0.1", 8787), timeout=8) as stalled:
            stalled.sendall((
                "POST /api/v1/wan/apply HTTP/1.1\r\n"
                "Host: 127.0.0.1:8787\r\n"
                f"Authorization: Bearer {TOKEN}\r\n"
                "Content-Type: application/json\r\n"
                "Content-Length: 200\r\nExpect: 100-continue\r\n\r\n"
            ).encode())
            with stalled.makefile("rb") as response:
                assert response.readline().startswith(b"HTTP/1.1 100 ")
                assert response.readline() == b"\r\n"
                stalled.sendall(b"{")
                click("在线应用")
                assert "备用管理通道" in driver.switch_to.alert.text
                driver.switch_to.alert.accept()
        see("已在线应用并读回一致")
        running()
        saved = settings.read_bytes()
        iface = ".wan-fields input"
        replace(one(iface), "missing0")
        assert one(iface).get_property("value") == "missing0"
        click("在线应用")
        assert "备用管理通道" in driver.switch_to.alert.text
        driver.switch_to.alert.accept()
        see("已回滚并读回一致")
        assert one(iface).get_property("value") == "wan0"
        running()
        replace(one(iface), "candidate0")
        assert one(iface).get_property("value") == "candidate0"
        click("在线应用")
        driver.switch_to.alert.accept()
        see("已回滚并读回一致")
        assert settings.read_bytes() == saved
        running()
        subprocess.run(["ip", "link", "set", "candidatepeer", "down"], check=True)
        WebDriverWait(None, 5).until(
            lambda _: Path("/sys/class/net/candidate0/carrier").read_text().strip() == "0"
        )
        replace(one(iface), "candidate0")
        assert one(iface).get_property("value") == "candidate0"
        click("在线应用")
        assert "备用管理通道" in driver.switch_to.alert.text
        driver.switch_to.alert.accept()
        # Stop on either outcome so a regression fails without waiting out the UI timeout.
        wait.until(lambda _: any(text in one(".wan-view").text for text in (
            "已在线应用并读回一致", "已回滚并读回一致"
        )))
        assert "已回滚并读回一致" in one(".wan-view").text, one(".wan-view").text
        assert one(iface).get_property("value") == "wan0"
        assert settings.read_bytes() == saved, "offline candidate changed the persisted configuration"
        running()
        restart()
        driver.refresh()
        see("已读取网关配置")
        assert one(iface).get_property("value") == "wan0"
        assert one(gateway).get_property("value") == "192.0.2.1"
        running()
        # Ordinary startup must still serve diagnostics with the saved WAN offline.
        subprocess.run(["nsenter", "-t", str(uplink_peer.pid), "-n", "ip", "link", "set", "upstream0", "down"], check=True)
        restart()
        driver.refresh()
        see("已读取网关配置")
        assert one(iface).get_property("value") == "wan0"
        wait.until(lambda d: d.find_element(By.XPATH, diagnostic).text == "no_carrier")
        return
    click("保存配置")
    see("已保存并读回一致")
    see("有待生效")
    driver.refresh()
    see("有待生效")
    click("载入运行配置")
    see("已载入运行配置")
    assert one(".wan-fields select").get_property("value") == ""
    click("确认移除 WAN")
    see("已保存并读回一致")
    assert "有待生效" not in one(".wan-view").text
    click("载入上次配置")
    see("已载入上次写入前的配置")
    assert one(gateway).get_property("value") == "192.0.2.1"
    click("保存配置")
    see("已保存并读回一致")
    see("有待生效")
    restart()
    click("重新查询并重置表单")
    wait.until(lambda d: d.find_element(By.XPATH, "//section[./h2='运行诊断']/p/code").text
               == "address_missing")
    assert driver.find_element(By.XPATH, "//dt[.='地址匹配']/following-sibling::dd").text == "否"
    assert "有待生效" not in one(".wan-view").text
    one(gateway).clear()
    one(gateway).send_keys("invalid")
    click("保存配置")
    see("config_wan")
    assert "已保存并读回一致" not in one(".wan-view").text
    click("重新查询并重置表单")
    see("已读取网关配置")
    assert one(gateway).get_property("value") == "192.0.2.1"
    click("载入上次配置")
    click("确认移除 WAN")
    see("已保存并读回一致")
    restart()
    driver.refresh()
    see("已读取网关配置")
    assert one(".wan-fields select").get_property("value") == ""
    assert "有待生效" not in one(".wan-view").text


def connect_gateway():
    # A separate network stack must answer ARP, not a local address.
    peer = subprocess.Popen(["unshare", "-n", "sleep", "120"])
    import atexit
    atexit.register(peer.terminate)
    ns = f"/proc/{peer.pid}/ns/net"
    WebDriverWait(None, 4).until(lambda _: os.readlink(ns) != os.readlink("/proc/self/ns/net"))
    subprocess.run(["ip", "link", "set", "upstream0", "netns", str(peer.pid)], check=True)
    for args in ("link set upstream0 up", "address add 192.0.2.1/24 dev upstream0"):
        subprocess.run(["nsenter", "-t", str(peer.pid), "-n", "ip", *args.split()], check=True)
    return peer


def main():
    parent = os.readlink("/proc/self/ns/net")
    if len(sys.argv) == 1:
        os.execvp("unshare", ["unshare", "-Urnm", "sh", "-ec",
                             'mount -t tmpfs -o mode=755 tmpfs /run; mount -t sysfs sysfs /sys; exec "$@"',
                             "wan-test", sys.executable, "-B", __file__, parent])
    if parent == sys.argv[1] or socket.if_nameindex() != [(1, "lo")]:
        raise SystemExit("fresh network namespace required")
    for args in ("set lo up", "add wan0 type veth peer name upstream0", "set wan0 up",
                 "set upstream0 up", "add candidate0 type veth peer name candidatepeer",
                 "set candidate0 up", "set candidatepeer up", "add lan0 type veth peer name client0",
                 "set lan0 up", "set client0 up"):
        subprocess.run(["ip", "link", *args.split()], check=True)
    subprocess.run(["ip", "address", "add", "10.14.0.1/24", "dev", "lan0"], check=True)
    global uplink_peer
    uplink_peer = connect_gateway()
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Front) as httpd:
        config = Path(tmp) / "gateway.kdl"
        settings = Path(tmp) / "network.toml.wan-settings.json"
        config.write_text(f'''schema 1
management {{
    listen "127.0.0.1:8787"
    token "{TOKEN}"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{tmp}/network.toml"; }}
lan {{
    enabled #true
    interface "lan0"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "{tmp}/leases.toml"
    forwarding-state-path "{tmp}/forwarding.toml"
    dns-listen "10.14.0.1:5353"
    masquerade #false
}}
''')
        service = None
        live = False
        bootstrap_token = None
        log_path = Path(tmp) / "serve.log"

        def stop():
            if service:
                service.terminate()
                service.wait(timeout=10)

        def restart():
            nonlocal service
            stop()
            binary = Path(os.environ.get("LOIMI_TEST_BINARY", ROOT / "target/debug/loimi"))
            log = log_path.open("ab")
            service = subprocess.Popen([binary, "serve", "--config", config,
                                        *(["--start-lan"] if live else [])],
                                       stdout=log, stderr=log)
            log.close()
            def ready(_):
                if service.poll() is not None:
                    raise RuntimeError("gateway exited")
                try:
                    with socket.create_connection(("127.0.0.1", 8787)):
                        return True
                except ConnectionRefusedError:
                    return False
            WebDriverWait(None, 5).until(ready)

        httpd.tcx = None
        httpd.empty_tcx = True
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        try:
            restart()
            bootstrap_token = wait_for_bootstrap_token(log_path, service)
            with start_driver()[0] as driver:
                try:
                    url = f"http://127.0.0.1:{httpd.server_port}"
                    exercise(driver, url, restart, settings=settings, httpd=httpd,
                             bootstrap_token=bootstrap_token)
                    httpd.empty_tcx = False
                    live = True
                    restart()
                    exercise(driver, url, restart, settings=settings, live=True)
                except Exception:
                    print(driver.find_element(By.TAG_NAME, "body").text[-600:])
                    raise
                print(driver.capabilities["browserName"], "WAN acceptance passed")
        finally:
            httpd.shutdown()
            stop()


if __name__ == "__main__":
    main()
