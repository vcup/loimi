#!/usr/bin/env python3
"""KVM: lose the route guard and gateway together, restart with proxy recovery."""
import proxy_smoke as proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "up" { protocol "http"; host "192.0.2.1"; port 3128; }
    rule { network "tcp"; action "node:up"; }
    default "reject"
}
"""

INIT = proxy.INIT.split("# Another hop")[0] + r"""
client
python3 /probe.py kill "$pid"
wait "$pid" || test "$?" = 137
python3 /probe.py residual
python3 /probe.py changed
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 -c "import time; time.sleep(2)"
kill -0 "$pid"
python3 /probe.py recovered
python3 /tcx.py lan0 ingress 1
client
""" + proxy.INIT[proxy.INIT.index('wait "$observer"'):]

COMMON = r"""
import socket
socket.setdefaulttimeout(10)
hosts = ("10.13.0.200", "2001:db8:2::1")
"""

PEER = COMMON + r"""
server = socket.create_server(("192.0.2.1", 3128))
for host in hosts * 2:
    with server.accept()[0] as conn, conn.makefile("rb") as stream:
        authority = f"[{host}]" if ":" in host else host
        assert stream.readline() == f"CONNECT {authority}:9090 HTTP/1.1\r\n".encode()
        while (header := stream.readline()) != b"\r\n":
            assert header
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.readline() == host.encode() + b"\n"
        conn.sendall(b"proxy:" + host.encode() + b"\n")
"""

PROBE = COMMON + f"TOKEN = {wan.TOKEN!r}\n" + r"""
import glob, http.client, json, os, subprocess, sys, time

def status():
    try:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        try:
            conn.request("GET", "/api/v1/proxy/status",
                         headers={"Authorization": "Bearer " + TOKEN})
            response = conn.getresponse()
            body = response.read()
            assert response.status == 200, (response.status, body)
            return json.loads(body)
        finally:
            conn.close()
    except OSError:
        return None

def settle(proc, reason, message):
    deadline = time.monotonic() + 10
    while True:
        assert proc.poll() is None, "gateway exited"
        view = status()
        if view is not None and view["unavailable"] is not None:
            assert view["running"] is False and view["unavailable"]["reason"] == reason, view
            assert message in view["unavailable"]["error"], view
            return view
        assert time.monotonic() < deadline, "proxy unavailable status missing"
        time.sleep(.05)

def guard_rule(family):
    rows = subprocess.check_output(["ip", family, "rule", "show"], text=True).splitlines()
    row, = [line for line in rows
            if "fwmark 0x4c50" in line and "iif lan0" in line and "lookup" in line]
    priority = int(row.split(":")[0])
    table = int(row.split("lookup")[1].split()[0])
    return priority, table, row

if sys.argv[1:] and sys.argv[1] == "kill":
    pid = int(sys.argv[2])
    guards = []
    for path in glob.glob("/proc/[0-9]*/cmdline"):
        try:
            if b"proxy-routes" in open(path,"rb").read().split(b"\0"):
                guards.append(int(path.split("/")[2]))
        except FileNotFoundError:
            pass
    guard, = guards
    print("KILL_PAIR", pid, guard, flush=True)
    os.kill(guard, 9)
    os.kill(pid, 9)
elif sys.argv[1:] == ["changed"]:
    priority, table, _ = guard_rule("-6")
    def replace(old, new):
        for op, proto in (("del", old), ("add", new)):
            subprocess.run(["ip", "-6", "rule", op, "priority", str(priority), "iif", "lan0",
                            "fwmark", "0x4c50", "lookup", str(table), "protocol", str(proto)],
                           check=True)
    def snapshot():
        return [subprocess.check_output(["ip", family, "-N", "-o", *cmd.split()])
                for family in ("-4", "-6") for cmd in ("rule show", f"route show table {table}")]
    replace(196, 197)
    changed = snapshot()
    proc = subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"],
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        settle(proc, "start_failed",
               f"incomplete or unowned routes (table {table}, priority {priority})")
        assert status() is not None, "gateway stopped on proxy start failure"
        assert snapshot() == changed, (snapshot(), changed)
    finally:
        if proc.poll() is None:
            proc.terminate()
        log, _ = proc.communicate(timeout=8)
        assert proc.returncode == 0, (proc.returncode, log)
    assert snapshot() == changed
    replace(197, 196)
    print("CHANGED_REFUSED", flush=True)
elif sys.argv[1:] == ["recovered"]:
    priority, table, _ = guard_rule("-4")
    deadline = time.monotonic() + 10
    while True:
        view = status()
        if view is not None and view["running"]:
            break
        assert time.monotonic() < deadline, "proxy did not recover"
        time.sleep(.05)
    assert view["unavailable"] is None, view
    assert view["route_guard"] == {
        "table": table, "priority": priority, "mark": "0x4c50",
        "protocol": 196, "assigned": True, "recovered": True,
    }, view
    print("GUARD_RECOVERED", flush=True)
elif sys.argv[1:]:
    time.sleep(1)
    for family in ("-4", "-6"):
        priority, table, row = guard_rule(family)
        route = subprocess.check_output(["ip", family, "route", "show", "table", str(table)], text=True)
        print(family, row, route, flush=True)
        assert "local" in route, route
    print("RESIDUAL_DUAL_STACK", flush=True)
else:
    for host in hosts:
        with socket.create_connection((host, 9090)) as conn:
            conn.sendall(host.encode() + b"\n")
            assert conn.makefile("rb").readline() == b"proxy:" + host.encode() + b"\n"
            print("CONNECT_OK", host, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"CHANGED_REFUSED", "GUARD_RECOVERED", "RESIDUAL_DUAL_STACK", "CLEAN_PROXY", "LOIMI_VM_RESULT=0"}
    if required.difference(lines) or sum(line.startswith("CONNECT_OK ") for line in lines) != 4:
        raise SystemExit("\n".join(lines[-50:]))
    print("\n".join(lines))
