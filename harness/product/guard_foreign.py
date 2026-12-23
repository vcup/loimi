#!/usr/bin/env python3
"""KVM: keep identical foreign routes when the guard allocates another identity."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    default "reject"
}
'''
INIT = wan.INIT.split("ip netns exec router python3")[0] + """
python3 /probe.py
python3 /tcx.py lan0 ingress 0
echo GUARD_CLEAN
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client
import json
import subprocess
import time

def ip(family, *args):
    return subprocess.check_output(["ip", family, *args], text=True)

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

families = ("-4", "-6")
for family in families:
    ip(family, "route", "add", "local", "default", "dev", "lo",
       "table", "19536", "proto", "196", "metric", "19536")
    ip(family, "rule", "add", "priority", "100", "iif", "lan0",
       "fwmark", "0x4c50", "lookup", "19536", "protocol", "196")

# Only the foreign table-19536 objects are compared across the guard lifetime;
# the guard now adds and removes its own allocated identity beside them.
def foreign():
    return {family: (ip(family, "-details", "route", "show", "table", "19536"),
                     [row for row in ip(family, "-details", "rule", "show").splitlines()
                      if row.startswith("100:") or "19536" in row])
            for family in families}

before = foreign()
rules_before = {family: ip(family, "-details", "rule", "show") for family in families}
for family, (route, rules) in before.items():
    assert "local default" in route and "metric 19536" in route, route
    rule, = [line for line in rules if line.startswith("100:")]
    assert all(token in rule for token in ("lan0", "0x4c50", "19536")), rule
    print(family, route.strip(), rule, flush=True)

proc = subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"],
                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
try:
    deadline = time.monotonic() + 10
    view = None
    while time.monotonic() < deadline:
        assert proc.poll() is None, "gateway exited"
        view = status()
        if view is not None and (view["running"] or view["unavailable"] is not None):
            break
        time.sleep(.05)
    else:
        raise AssertionError("management API did not settle")
    assert view["running"] is True and view["unavailable"] is None, view
    # Both families already hold table 19536 and priority 100, so the guard
    # must move to the first free table and the nearest free earlier priority.
    assert view["route_guard"] == {
        "table": 19635, "priority": 99, "mark": "0x4c50",
        "protocol": 196, "assigned": True, "recovered": False,
    }, view
    assert foreign() == before, (before, foreign())
    for family in families:
        rows = ip(family, "-N", "-o", "-d", "rule", "show").splitlines()
        ours, = [row for row in rows if "fwmark 0x4c50" in row and "lookup 19635" in row]
        assert ours.split()[0] == "99:", ours
        route = ip(family, "-N", "-o", "route", "show", "table", "19635")
        assert "default" in route and "proto 196" in route, route
    assert status() is not None, "management API stopped"
    print("GUARD_ALLOCATED", view["route_guard"], flush=True)
finally:
    if proc.poll() is None:
        proc.terminate()
    log, _ = proc.communicate(timeout=8)
    assert proc.returncode == 0, (proc.returncode, log)
assert foreign() == before, (before, foreign())
assert {family: ip(family, "-details", "rule", "show") for family in families} == rules_before
for family in families:
    rows = ip(family, "-N", "-o", "-d", "rule", "show")
    assert "lookup 19635" not in rows, rows
    probe = subprocess.run(["ip", family, "-N", "-o", "route", "show", "table", "19635"],
                           capture_output=True, text=True)
    assert probe.returncode != 0 or not probe.stdout.strip(), probe.stdout
print("FOREIGN_PRESERVED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, "", PROBE)
    required = {"FOREIGN_PRESERVED", "GUARD_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required or "19536" in line or "19635" in line))
