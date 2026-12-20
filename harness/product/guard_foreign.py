#!/usr/bin/env python3
"""KVM: keep identical foreign routes when the gateway starts without its proxy."""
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

def ip(family, command):
    return subprocess.check_output(["ip", family, *command.split()], text=True)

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
    ip(family, "route add local default dev lo table 19536 proto 196 metric 19536")
    ip(family, "rule add priority 100 iif lan0 fwmark 0x4c50 lookup 19536 protocol 196")

def snapshot():
    return {family: (ip(family, "-details route show table 19536"),
                     ip(family, "-details rule show")) for family in families}

before = snapshot()
for family, (route, rules) in before.items():
    assert "local default" in route and "metric 19536" in route, route
    rule, = [line for line in rules.splitlines() if line.startswith("100:")]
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
        if view is not None:
            break
        time.sleep(.05)
    assert view is not None, "management API did not start"
    assert view["running"] is False, view
    unavailable = view["unavailable"]
    assert unavailable["reason"] == "start_failed", unavailable
    assert "table 19536 or priority 100 unavailable" in unavailable["error"], unavailable
    assert snapshot() == before, (before, snapshot())
    assert status() is not None, "management API stopped"
    print("FOREIGN_UNAVAILABLE_PRESERVED", flush=True)
finally:
    if proc.poll() is None:
        proc.terminate()
    log, _ = proc.communicate(timeout=8)
    assert proc.returncode == 0, (proc.returncode, log)
assert snapshot() == before, (before, snapshot())
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, "", PROBE)
    required = {"FOREIGN_UNAVAILABLE_PRESERVED", "GUARD_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required or "19536" in line))
