#!/usr/bin/env python3
"""KVM: foreign table entries survive shutdown while the guard allocates another table."""
from itertools import product
import mark_dynamic
import wan_smoke as wan

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, subprocess, time

def ip(version, *args):
    return subprocess.check_output(["ip", version, "-N", "-o", *args], text=True)

def routes(version, table):
    return [line for line in ip(version, "route", "show", "table", "all").splitlines()
            if f"table {table} " in line]

def rules(version):
    return ip(version, "rule", "show")

def guard(version):
    rows = [row for row in rules(version).splitlines()
            if all(token in row for token in ("fwmark 0x4c50", "iif lan0", "lookup", "proto 196"))]
    return rows[0] if rows else None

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

def wait_running(proc):
    deadline = time.monotonic() + 10
    while True:
        assert proc.poll() is None, "gateway exited"
        view = status()
        if view is not None and view["unavailable"] is None and all(
                guard(v) for v in versions):
            return view
        assert time.monotonic() < deadline, "proxy did not start"
        time.sleep(.05)

def stop(proc):
    try:
        if proc.poll() is None:
            proc.terminate()
        log, _ = proc.communicate(timeout=8)
        assert proc.returncode == 0, (proc.returncode, log)
    finally:
        if proc.poll() is None:
            proc.kill()

versions = ("-4", "-6")
# Occupy table 19536 in one family before the guard starts, with the shape
# that previously made the whole proxy unavailable.
if replace == "mtu":
    ip(family, "route", "replace", "local", "default", "dev", "lo", "table", "19536",
       "proto", "196", "metric", "19536", "mtu", "1400")
elif replace:
    ip(family, "route", "replace", "local", "default", "dev", "lo", "table", "19536",
       "proto", "197", "metric", "19536")
else:
    prefix = "198.51.100.0/24" if family == "-4" else "2001:db8:5::/64"
    ip(family, "route", "add", prefix, "dev", "lo", "table", "19536", "proto", "197")
foreign_before = {v: routes(v, 19536) for v in versions}
assert foreign_before[family], foreign_before
before_rules = [rules(v) for v in versions]

cmd = ["loimi", "serve", "--config", "/wan.kdl", "--start-lan"]
proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
try:
    view = wait_running(proc)
    assert view["route_guard"] == {
        "table": 19635, "priority": 100, "mark": "0x4c50",
        "protocol": 196, "assigned": True, "recovered": False,
    }, view
    assert {v: routes(v, 19536) for v in versions} == foreign_before
    assert {v: routes(v, 19635) for v in versions}[family], routes(family, 19635)
    # A runtime change to the foreign table is not ours to police: the guard
    # keeps serving and the foreign replacement is preserved as written.
    subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
    time.sleep(.5)
    if replace == "mtu":
        ip(family, "route", "replace", "local", "default", "dev", "lo", "table", "19536",
           "proto", "196", "metric", "19536", "mtu", "1300")
    elif replace:
        ip(family, "route", "replace", "local", "default", "dev", "lo", "table", "19536",
           "proto", "198", "metric", "19536")
    else:
        extra = "198.51.100.128/25" if family == "-4" else "2001:db8:6::/64"
        ip(family, "route", "add", extra, "dev", "lo", "table", "19536", "proto", "197")
    foreign = {v: routes(v, 19536) for v in versions}
    assert foreign[family] != foreign_before[family], foreign
    deadline = time.monotonic() + 2
    while time.monotonic() < deadline:
        assert proc.poll() is None, "gateway exited"
        view = status()
        assert view is not None and view["running"] and view["unavailable"] is None, view
        assert all(guard(v) for v in versions), [rules(v) for v in versions]
        assert {v: routes(v, 19536) for v in versions} == foreign
        time.sleep(.1)
    # The guard keeps the capture attached: a foreign table change is not a
    # reason to stop the proxy, so TCX ingress must still be present here.
    subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
finally:
    stop(proc)

for attempt in range(2):
    assert [rules(v) for v in versions] == before_rules, rules(family)
    assert {v: routes(v, 19536) for v in versions} == foreign, (foreign, routes(family, 19536))
    assert all(not routes(v, 19635) for v in versions), routes(family, 19635)
    assert all(guard(v) is None for v in versions), rules(family)
    if not attempt:
        second = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        try:
            view = wait_running(second)
            # The foreign table still occupies 19536: the restarted guard
            # allocates 19635 again instead of taking over or failing.
            assert view["route_guard"] == {
                "table": 19635, "priority": 100, "mark": "0x4c50",
                "protocol": 196, "assigned": True, "recovered": False,
            }, view
            assert {v: routes(v, 19536) for v in versions} == foreign
            assert status() is not None, "gateway stopped on proxy restart"
        finally:
            stop(second)
assert not any("fwmark 0x4c50" in rules(v) for v in versions), rules(family)
assert all(not routes(v, 19635) for v in versions), routes(family, 19635)
print("TABLE_PRESERVED", flush=True)
"""

if __name__ == "__main__":
    for family, replace in product(("-4", "-6"), ("mtu", False, True)):
        setup = f"family = {family!r}\nreplace = {replace!r}\n"
        lines = wan.run_vm(mark_dynamic.base.CONFIG, mark_dynamic.INIT, "", setup + PROBE)
        if not {"TABLE_PRESERVED", "MARK_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("MARK_TABLE_OK", family, replace, flush=True)
