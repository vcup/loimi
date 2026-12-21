"""Verify saved and live WAN settings against loimi in an isolated namespace."""
import os
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

from wan_browser import connect_gateway, By, Keys, ROOT, TOKEN, WebDriverWait, start_driver
from gateway_login import bootstrap_admin, sign_in_if_needed, wait_for_bootstrap_token
from selenium.common.exceptions import StaleElementReferenceException
from selenium.webdriver.support.ui import Select


def exercise(driver, wait):
    def one(css):
        return wait.until(lambda d: d.find_element(By.CSS_SELECTOR, css))

    def click(label):
        wait.until(lambda d: d.find_element(By.XPATH, f"//button[normalize-space()='{label}']")).click()

    def offline():
        # The SPA re-renders after a reload; wait until both cards carry their
        # full fields (a card may briefly show only its id while data loads).
        def cards_ready(d):
            articles = d.find_elements(By.CSS_SELECTOR, ".wan-uplinks article")
            if len(articles) != 2:
                return False
            wanted = (("primary", "wan0", "DHCPv4"), ("backup", "wan1", "PPPoE"))
            for article, fields in zip(articles, wanted):
                lines = {line.strip() for line in article.text.splitlines()}
                if not all(field in lines for field in fields) or "未接管" not in article.text:
                    return False
            return "离线" in d.find_element(By.CSS_SELECTOR, ".wan-uplinks").text
        wait.until(cards_ready)
        panel = one(".wan-uplinks")
        primary, backup = panel.find_elements(By.TAG_NAME, "article")
        assert "private-peer" not in driver.page_source
        # The password is write-only: neither the raw config nor the editor may
        # echo the saved secret, and the credential inputs start blank.
        assert "private-pass" not in driver.page_source
        assert one("#uplink-1-password").get_property("value") == ""
        assert one("#uplink-1-device").get_property("value") == "upstream1"
        assert one("#uplink-1-username").get_property("value") == "private-user"
        return panel

    for width in (1280, 390):
        driver.set_window_size(width, 850)
        panel = offline()
        assert one(".uplink-editor input[name=priority]").is_displayed()
        if width == 1280:
            click("刷新线路状态")
            wait.until(lambda d: panel != d.find_element(By.CSS_SELECTOR, ".wan-uplinks"))

    def field(name):
        return one(f".uplink-editor input[name={name}]")

    def change(name, value):
        # Focus first: Ctrl+A without focus selects the document in Firefox and
        # the typed value never reaches the input.
        element = field(name)
        element.click()
        element.send_keys(Keys.CONTROL, "a")
        element.send_keys(Keys.NULL)
        element.send_keys(value)
        element.send_keys(Keys.TAB)

    def reload_and_check(priority, dns, pending):
        driver.refresh()
        offline()
        for name, expected in (("id", "primary"), ("priority", priority), ("dns", dns)):
            actual = field(name).get_property("value")
            assert actual == expected, (name, actual, expected)
        assert ("有待生效" in one(".wan-view").text) == pending

    def feedback(text):
        wait.until(lambda d: text in d.find_element(By.ID, "uplink-message").text, text)

    for name, invalid, message in (("priority", "-1", "优先级"), ("dns", "invalid", "DNS")):
        change(name, invalid)
        click("保存多线路")
        feedback(message)
        assert driver.switch_to.active_element == field(name)
        assert field(name).get_attribute("aria-describedby") == "uplink-message"
        reload_and_check("10", "192.0.2.5:53", False)

    change("priority", "15")
    change("dns", "192.0.2.9:53")
    click("保存多线路")
    feedback("已保存并读回一致")
    reload_and_check("15", "192.0.2.9:53", True)
    assert field("probe").get_property("value") == "192.0.2.1:8080"
    assert field("failures").get_property("value") == "2"

    click("回滚至运行配置")
    feedback("已保存并读回一致")
    reload_and_check("10", "192.0.2.5:53", False)

    def edit_link(index, name, value):
        element = driver.find_elements(By.CSS_SELECTOR, f".uplink-editor input[name={name}]")[index]
        element.click()
        element.send_keys(Keys.CONTROL, "a")
        element.send_keys(Keys.NULL)
        element.send_keys(value)
        element.send_keys(Keys.TAB)

    change("clients", "10.14.0.100")
    click("保存多线路")
    feedback("权重")
    change("weight", "1")
    edit_link(1, "weight", "2")
    edit_link(1, "clients", "10.14.0.100")
    click("保存多线路")
    feedback("重复")
    edit_link(1, "clients", "10.14.0.101")
    click("保存多线路")
    feedback("已保存并读回一致")
    reload_and_check("10", "192.0.2.5:53", True)
    for index in (0, 1):
        entry = one(f"#uplink-{index}-clients")
        assert entry.get_property("value") == f"10.14.0.{100 + index}"
        assert one(f"#uplink-{index}-weight").get_property("value") == str(index + 1)
    click("回滚至运行配置")
    feedback("已保存并读回一致")
    reload_and_check("10", "192.0.2.5:53", False)
    for index in (0, 1):
        for name in ("clients", "weight"):
            assert not one(f"#uplink-{index}-{name}").get_property("value")

    for name, value in (("probe", "127.0.0.1:80"), ("failures", "11"), ("probe", Keys.BACKSPACE)):
        change(name, value)
        click("保存多线路")
        feedback("探测")
        reload_and_check("10", "192.0.2.5:53", False)

    change("probe", "192.0.2.9:443")
    change("failures", "3")
    click("保存多线路")
    feedback("已保存并读回一致")
    reload_and_check("10", "192.0.2.5:53", True)
    assert field("probe").get_property("value") == "192.0.2.9:443"
    assert field("failures").get_property("value") == "3"
    for name in ("probe", "failures"):
        change(name, Keys.BACKSPACE)
    click("保存多线路")
    feedback("已保存并读回一致")
    reload_and_check("10", "192.0.2.5:53", True)
    assert all(not field(name).get_property("value") for name in ("probe", "failures"))
    click("回滚至运行配置")
    feedback("已保存并读回一致")
    reload_and_check("10", "192.0.2.5:53", False)
    assert field("probe").get_property("value") == "192.0.2.1:8080"
    assert field("failures").get_property("value") == "2"


def exercise_live(driver):
    wait = WebDriverWait(driver, 55, ignored_exceptions=(StaleElementReferenceException,))

    def one(css):
        return wait.until(lambda d: d.find_element(By.CSS_SELECTOR, css))

    def click(label):
        wait.until(lambda d: d.find_element(By.XPATH, f"//button[normalize-space()='{label}']")).click()

    def feedback(text):
        wait.until(lambda d: text in d.find_element(By.ID, "uplink-message").text, text)

    def route(via, device):
        routes = subprocess.check_output(["ip", "-4", "route", "show", "default"], text=True)
        assert [f"{via} dev {device}" in r for r in routes.splitlines()] == [True], routes

    def edit(css, value):
        element = one(css)
        element.click()
        element.send_keys(Keys.CONTROL, "a")
        element.send_keys(Keys.NULL)
        element.send_keys(value)
        element.send_keys(Keys.TAB)

    feedback("已读取网关配置")
    route("192.0.2.1", "wan0")
    one("[name=wan-layout][value=multi]").click()
    click("添加线路")
    edit("#uplink-1-id", "backup")
    edit("#uplink-1-interface", "wan1")
    edit("#uplink-1-priority", "5")
    Select(one(".uplink-editor article:nth-of-type(2) select[name=mode]")).select_by_value("static")
    edit("#uplink-1-address", "198.51.100.2/24")
    edit("#uplink-1-gateway", "198.51.100.1")
    # The online apply is an explicit button with a confirmation dialog; Enter
    # in a field is not a submit, so dismiss the dialog and prove nothing was
    # sent (the running route stays the previous one).
    route("192.0.2.1", "wan0")
    click("在线应用")
    assert "备用管理通道" in driver.switch_to.alert.text
    driver.switch_to.alert.accept()
    feedback("已在线应用并读回一致")
    assert "当前出口：backup" in one(".wan-uplinks").text
    route("198.51.100.1", "wan1")
    driver.refresh()
    feedback("已读取网关配置")
    assert one("#uplink-1-priority").get_property("value") == "5"
    edit("#uplink-1-priority", "50")
    click("在线应用")
    assert "备用管理通道" in driver.switch_to.alert.text
    driver.switch_to.alert.accept()
    feedback("已在线应用并读回一致")
    assert "当前出口：primary" in one(".wan-uplinks").text
    route("192.0.2.1", "wan0")
    one("[name=wan-layout][value=single]").click()
    click("在线应用")
    assert "备用管理通道" in driver.switch_to.alert.text
    driver.switch_to.alert.accept()
    feedback("已在线应用并读回一致")
    assert not driver.find_elements(By.CSS_SELECTOR, ".wan-uplinks")
    assert one(".wan-fields input").get_property("value") == "wan0"
    route("192.0.2.1", "wan0")


def main():
    parent = os.readlink("/proc/self/ns/net")
    if len(sys.argv) == 1:
        # Carrier checks must observe the guest devices, not the inherited sysfs.
        os.execvp("unshare", ["unshare", "-rnm", "sh", "-ec",
                             'mount -t tmpfs -o mode=755 tmpfs /run; mount -t sysfs sysfs /sys; exec "$@"',
                             "wan-test", sys.executable, "-B", __file__, parent])
    if parent == sys.argv[1] or socket.if_nameindex() != [(1, "lo")]:
        raise SystemExit("fresh network namespace required")
    for args in ("set lo up", "add lan0 type veth peer name client0", "set lan0 up", "set client0 up",
                 "add wan0 type veth peer name upstream0", "set wan0 up", "set upstream0 up",
                 "add wan1 type veth peer name upstream1", "set wan1 up", "set upstream1 up"):
        subprocess.run(["ip", "link", *args.split()], check=True)
    subprocess.run(["ip", "address", "add", "10.14.0.1/24", "dev", "lan0"], check=True)
    connect_gateway()
    with tempfile.TemporaryDirectory() as tmp:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        config = Path(tmp) / "gateway.kdl"
        config.touch(mode=0o600)
        common = f'''schema 1
management {{
    listen "127.0.0.1:{port}"
    token "{TOKEN}"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{tmp}/ledger"; }}
lan {{
    enabled #true
    interface "lan0"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "{tmp}/leases.toml"
    forwarding-state-path "{tmp}/forwarding.toml"
    dns-listen "10.14.0.1:5353"
}}
'''
        config.write_text(common + '''
uplink "primary" {
    priority 10
    probe { tcp "192.0.2.1:8080"; failures 2; }
    dns-upstream "192.0.2.5:53"
    wan { interface "wan0"; mode "dhcp"; }
}
uplink "backup" {
    priority 20
    wan { interface "wan1"; mode "pppoe"; device "upstream1"; username "private-user"; password "private-pass"; }
}
''')
        binary = Path(os.environ.get("LOIMI_TEST_BINARY", ROOT / "target/release/loimi"))
        command = [binary, "serve", "--config", config]
        log_path = Path(tmp) / "serve.log"
        log = log_path.open("ab")
        service = subprocess.Popen(command, stdout=log, stderr=log)
        log.close()
        try:
            def ready(_):
                if service.poll() is not None:
                    raise RuntimeError("management service exited")
                try:
                    with socket.create_connection(("127.0.0.1", port)):
                        return True
                except ConnectionRefusedError:
                    return False

            WebDriverWait(None, 5).until(ready)
            bootstrap_token = wait_for_bootstrap_token(log_path, service)
            with start_driver()[0] as driver:
                wait = WebDriverWait(driver, 8)
                url = f"http://127.0.0.1:{port}"
                bootstrap_admin(driver, wait, url, bootstrap_token)
                driver.get(url + "/network/wan")
                sign_in_if_needed(driver, wait, '.wan-view[data-status="read"]')
                exercise(driver, wait)
                service.terminate()
                assert service.wait(timeout=10) == 0
                # The live slice runs `serve --start-lan` in a user namespace
                # without CAP_BPF, so it must not ask ownct for NAT; weighted
                # uplinks in the offline section require the default (enabled)
                # masquerade, which is why only this config sets it false.
                live_common = common.replace(
                    '    dns-listen "10.14.0.1:5353"\n',
                    '    dns-listen "10.14.0.1:5353"\n    masquerade #false\n')
                config.write_text(live_common + '''
wan {
    interface "wan0"
    mode "static"
    address "192.0.2.2/24"
    gateway "192.0.2.1"
}
''')
                service = subprocess.Popen([*command, "--start-lan"])
                WebDriverWait(None, 5).until(ready)
                driver.refresh()
                sign_in_if_needed(driver, wait, ".wan-view")
                try:
                    exercise_live(driver)
                except Exception:
                    print(driver.find_element(By.TAG_NAME, "body").text[-1200:])
                    raise
                print(driver.capabilities["browserName"], "multi WAN acceptance passed")
        finally:
            service.terminate()
            service.wait(timeout=10)



if __name__ == "__main__":
    main()
