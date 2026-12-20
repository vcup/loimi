"""Run with python3 tests/static_wan.py; never modify a host namespace."""
import json, os, subprocess, tempfile, time
from pathlib import Path

binary = Path(os.environ.get("LOIMI_TEST_BINARY", Path(__file__).resolve().parents[1] / "target/debug/loimi"))
if not binary.is_absolute():
    raise SystemExit("LOIMI_TEST_BINARY must be an absolute path")

def ip(*args):
    return subprocess.check_output(["ip", *args], text=True)

if "LOIMI_PARENT_NET" not in os.environ:
    os.environ["LOIMI_PARENT_NET"] = os.readlink("/proc/self/ns/net")
    os.execvp("unshare", ["unshare", "-rnm", "sh", "-ec",
                         'mount -t tmpfs -o mode=755 tmpfs /run; mount -t sysfs sysfs /sys; exec "$@"',
                         "wan-test", "python3", __file__])
if os.readlink("/proc/self/ns/net") == os.environ["LOIMI_PARENT_NET"] or len(json.loads(ip("-j", "link"))) != 1:
    raise SystemExit("fresh isolated network namespace required")
ip("link", "set", "lo", "up")
for name in ("wan0", "lan0"):
    ip("link", "add", name, "type", "dummy")
    ip("link", "set", name, "up")
ip("address", "add", "10.14.0.1/24", "dev", "lan0")
with tempfile.TemporaryDirectory(dir="target") as tmp:
    root = Path(tmp).resolve()
    config = root / "gateway.kdl"
    config.write_text(f'''schema 1
management {{
    listen "127.0.0.1:8787"
    token "static-wan-isolated-test-token-123456"
}}
dns {{
    upstream "192.0.2.1:53"
}}
network {{
    state-path "{root}/network.toml"
}}
wan {{
    interface "wan0"
    address "192.0.2.2/24"
    gateway "192.0.2.1"
}}
lan {{
    masquerade #false
    enabled #true
    interface "lan0"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "{root}/leases.toml"
    forwarding-state-path "{root}/forwarding.toml"
    dns-upstream "192.0.2.1:53"
    wan-interface "wan0"
}}
''')
    cli = [binary, "--config", config]
    def status():
        return json.loads(subprocess.check_output([*cli, "wan", "inspect"], timeout=3))
    assert status()["reason"] == "address_missing"
    for inject_loss in (True, False):
        server = subprocess.Popen([*cli, "serve", "--start-lan"])
        try:
            for _ in range(80):
                if server.poll() is not None:
                    raise RuntimeError("early gateway exit")
                if subprocess.run([*cli, "lan", "status"], capture_output=True, timeout=3).returncode == 0:
                    break
                time.sleep(0.05)
            else:
                raise TimeoutError("LAN readiness")
            route, = json.loads(ip("-j", "route", "get", "198.51.100.10"))
            assert (route["gateway"], route["dev"], route["prefsrc"]) == ("192.0.2.1", "wan0", "192.0.2.2"), route
            observed = status()
            assert observed["reason"] == "configured", observed
            assert observed["foreign_defaults"] == 0, observed
            assert status()["reachability"] is None
            if inject_loss:
                def recovered():
                    deadline = time.monotonic() + 8
                    while status()["reason"] != "configured" or status()["foreign_defaults"] != 0:
                        assert server.poll() is None and time.monotonic() < deadline, status()
                        time.sleep(0.1)
                    restored, = json.loads(ip("-j", "route", "get", "198.51.100.10"))
                    assert (restored["gateway"], restored["dev"], restored["prefsrc"]) == (
                        "192.0.2.1", "wan0", "192.0.2.2"), restored
                ip("route", "del", "default")
                recovered()
                ip("address", "del", "192.0.2.2/24", "dev", "wan0")
                recovered()
                # Add a foreign default at a different metric, then drop our own
                # route. The foreign one must remain; ours must be re-added beside it.
                ip("route", "add", "default", "via", "192.0.2.3", "metric", "99")
                own = [r for r in json.loads(ip("-j", "-4", "route", "show", "table", "main", "exact", "default"))
                       if r.get("protocol") == "242"]
                assert len(own) == 1, own
                ip("route", "del", "default", "via", own[0]["gateway"], "metric", str(own[0]["metric"]),
                   "proto", "242")
                time.sleep(3)
                observed = status()
                assert observed["reason"] == "default_shared", observed
                assert observed["foreign_defaults"] == 1, observed
                # The external default must survive and our own route must be restored.
                routes = json.loads(ip("-j", "-4", "route", "show", "table", "main", "exact", "default"))
                assert any(r.get("gateway") == "192.0.2.3" and r.get("metric") == 99 for r in routes), routes
                assert any(r.get("protocol") == "242" and r["dev"] == "wan0" for r in routes), routes
                ip("route", "del", "default", "via", "192.0.2.3")
                recovered()
            else:
                # Extra IPv4 address on the WAN interface is preserved, not a conflict.
                ip("address", "add", "192.0.2.9/24", "dev", "wan0")
                time.sleep(1.5)
                assert status()["reason"] == "configured", status()
        finally:
            server.terminate()
            server.wait(timeout=10)
        assert server.returncode == 0
        assert not ip("-4", "route", "show", "default", "dev", "wan0").strip()
        # Extra external addresses must not be removed with the WAN address.
        remaining = ip("-4", "-o", "address", "show", "dev", "wan0")
        assert "192.0.2.2/" not in remaining, remaining
        # Remove the test's own extra address before the next scenario.
        if "192.0.2.9/24" in remaining:
            ip("address", "del", "192.0.2.9/24", "dev", "wan0")
        print("static WAN default route, source selection and shutdown cleanup passed")
    # The gateway must start when external default routes and extra addresses
    # already exist. They are preserved; its own route is installed beside them.
    ip("address", "add", "192.0.2.9/24", "dev", "wan0")
    ip("route", "add", "default", "via", "192.0.2.3", "metric", "100")
    ip("route", "add", "default", "via", "192.0.2.4", "metric", "200")
    before = ip("-j", "-4", "route", "show", "table", "main", "exact", "default")
    server = subprocess.Popen([*cli, "serve", "--start-lan"])
    try:
        for _ in range(80):
            if server.poll() is not None:
                raise RuntimeError("gateway refused to start with external defaults")
            if subprocess.run([*cli, "lan", "status"], capture_output=True, timeout=3).returncode == 0:
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("LAN readiness")
        time.sleep(1.5)
        assert server.poll() is None
        observed = status()
        assert observed["reason"] == "default_shared", observed
        assert observed["foreign_defaults"] == 2, observed
        routes = json.loads(ip("-j", "-4", "route", "show", "table", "main", "exact", "default"))
        assert sum(r.get("protocol") == "242" for r in routes) == 1, routes
        for metric, gateway in ((100, "192.0.2.3"), (200, "192.0.2.4")):
            assert any(r.get("metric") == metric and r.get("gateway") == gateway for r in routes), routes
        assert "192.0.2.9/24" in ip("-4", "-o", "address", "show", "dev", "wan0")
        assert "192.0.2.2/24" in ip("-4", "-o", "address", "show", "dev", "wan0")
    finally:
        server.terminate()
        server.wait(timeout=10)
    assert server.returncode == 0
    # Stop removes only Loimi's own resources; external state stays.
    routes = json.loads(ip("-j", "-4", "route", "show", "table", "main", "exact", "default"))
    assert not any(r.get("protocol") == "242" for r in routes), routes
    assert sorted(r.get("metric") for r in routes) == [100, 200], routes
    addresses = ip("-4", "-o", "address", "show", "dev", "wan0")
    assert "192.0.2.2/24" not in addresses and "192.0.2.9/24" in addresses, addresses
    assert before
