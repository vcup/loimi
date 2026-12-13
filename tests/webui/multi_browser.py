"""Verify offline multi-WAN configuration in an isolated network namespace."""
import os
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

from wan_browser import By, Keys, ROOT, TOKEN, WebDriverWait, start_driver


def exercise(driver, wait):
    def one(css):
        return wait.until(lambda d: d.find_element(By.CSS_SELECTOR, css))

    def click(label):
        wait.until(lambda d: d.find_element(By.XPATH, f"//button[normalize-space()='{label}']")).click()

    def offline():
        panel = one(".wan-uplinks")
        assert "离线" in panel.text, panel.text
        primary, backup = panel.find_elements(By.TAG_NAME, "article")
        for card, fields in ((primary, ("primary", "wan0", "10", "DHCPv4", "192.0.2.5:53")),
                             (backup, ("backup", "wan1", "20", "PPPoE"))):
            assert set(fields) <= set(card.text.splitlines()), card.text
            assert "未接管" in card.text, card.text
        assert "private-peer" not in driver.page_source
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
        field(name).send_keys(Keys.CONTROL, "a", Keys.NULL, value, Keys.TAB)

    def reload_and_check(priority, dns, pending):
        driver.refresh()
        offline()
        for name, expected in (("id", "primary"), ("priority", priority), ("dns", dns)):
            actual = field(name).get_property("value")
            assert actual == expected, (name, actual, expected)
        assert ("待重启" in one(".wan-view").text) == pending

    def feedback(text):
        wait.until(lambda d: text in d.find_element(By.ID, "uplink-message").text, text)

    for name, invalid, message in (("priority", "-1", "优先级"), ("dns", "invalid", "DNS")):
        change(name, invalid)
        click("保存多线路")
        feedback(message)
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
        element.send_keys(Keys.CONTROL, "a", Keys.NULL, value, Keys.TAB)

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


def main():
    parent = os.readlink("/proc/self/ns/net")
    if len(sys.argv) == 1:
        os.execvp("unshare", ["unshare", "-rn", sys.executable, "-B", __file__, parent])
    if parent == sys.argv[1] or socket.if_nameindex() != [(1, "lo")]:
        raise SystemExit("fresh network namespace required")
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    with tempfile.TemporaryDirectory() as tmp:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        config = Path(tmp) / "gateway.toml"
        config.touch(mode=0o600)
        config.write_text(f'''version=1
[management]
listen="127.0.0.1:{port}"
token="{TOKEN}"
[dns]
upstreams=["192.0.2.1:53"]
[network]
state_path="{tmp}/ledger"
[lan]
enabled=true
interface="lan0"
address="10.14.0.1/24"
pool_start="10.14.0.100"
pool_end="10.14.0.110"
lease_path="{tmp}/leases.toml"
forwarding_state_path="{tmp}/forwarding.toml"
[[uplinks]]
id="primary"
priority=10
probe={{tcp="192.0.2.1:8080", failures=2}}
dns_upstreams=["192.0.2.5:53"]
[uplinks.wan]
interface="wan0"
mode="dhcp"
[[uplinks]]
id="backup"
priority=20
[uplinks.wan]
interface="wan1"
mode="pppoe"
peer="private-peer"
''')
        service = subprocess.Popen([ROOT / "target/release/loimi", "serve", "--config", config])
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
            with start_driver()[0] as driver:
                driver.get(f"http://127.0.0.1:{port}/wan")
                wait = WebDriverWait(driver, 8)
                wait.until(lambda d: d.find_element(By.ID, "credential")).send_keys(TOKEN, Keys.ENTER)
                exercise(driver, wait)
                print(driver.capabilities["browserName"], "multi WAN acceptance passed")
        finally:
            service.terminate()
            service.wait(timeout=10)



if __name__ == "__main__":
    main()
