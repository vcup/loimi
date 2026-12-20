#!/usr/bin/env python3
"""KVM: foreign table entries survive shutdown and force proxy unavailable."""
from itertools import product
import mark_dynamic
import wan_smoke as wan

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, subprocess, time

def ip(version, *args):
    return subprocess.check_output(["ip", version, "-N", "-o", *args], text=True)

def routes(version):
    return [line for line in ip(version, "route", "show", "table", "all").splitlines()
            if "table 19536" in line]

def rules(version):
    return ip(version, "rule", "show")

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

def wait_unavailable(proc, reason):
    deadline = time.monotonic() + 10
    while True:
        assert proc.poll() is None, "gateway exited"
        view = status()
        if view is not None and view["unavailable"] is not None:
            assert view["running"] is False and view["unavailable"]["reason"] == reason, view
            return view["unavailable"]
        assert time.monotonic() < deadline, "proxy unavailable status missing"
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
before = [rules(v) for v in versions]
cmd = ["loimi", "serve", "--config", "/wan.kdl", "--start-lan"]
proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
try:
    deadline = time.monotonic() + 10
    while not all("fwmark 0x4c50" in rules(v) for v in versions):
        assert proc.poll() is None and time.monotonic() < deadline
        time.sleep(.05)
    subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
    # Ensure the initial record was committed before a foreign change.
    time.sleep(.5)
    assert proc.poll() is None
    if replace == "mtu":
        ip(family, "route", "replace", "local", "default", "dev", "lo", "table", "19536",
           "proto", "196", "metric", "19536", "mtu", "1400")
    elif replace:
        ip(family, "route", "replace", "local", "default", "dev", "lo", "table", "19536",
           "proto", "197", "metric", "19536")
    else:
        prefix = "198.51.100.0/24" if family == "-4" else "2001:db8:5::/64"
        ip(family, "route", "add", prefix, "dev", "lo", "table", "19536", "proto", "197")
    foreign, = [line for line in routes(family) if "proto 197" in line or "mtu 1400" in line]
    unavailable = wait_unavailable(proc, "runtime_failed")
    assert "table 19536 or priority 100 unavailable" in unavailable["error"], unavailable
    assert status() is not None, "gateway stopped after proxy failure"
    assert routes(family) == [foreign], (family, routes(family), foreign)
    assert all(rules(v) == before[i] for i, v in enumerate(versions)), rules(family)
finally:
    stop(proc)

for attempt in range(2):
    assert [rules(v) for v in versions] == before, rules(family)
    for v in versions:
        assert routes(v) == ([foreign] if v == family else []), (v, routes(v), foreign)
    if not attempt:
        second = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        try:
            unavailable = wait_unavailable(second, "start_failed")
            assert "table 19536 or priority 100 unavailable" in unavailable["error"], unavailable
            assert status() is not None, "gateway stopped on proxy start failure"
        finally:
            stop(second)
assert not any("fwmark 0x4c50" in rules(v) for v in versions), rules(family)
print("TABLE_PRESERVED", flush=True)
"""

if __name__ == "__main__":
    for family, replace in product(("-4", "-6"), ("mtu", False, True)):
        setup = f"family = {family!r}\nreplace = {replace!r}\n"
        lines = wan.run_vm(mark_dynamic.base.CONFIG, mark_dynamic.INIT, "", setup + PROBE)
        if not {"TABLE_PRESERVED", "MARK_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("MARK_TABLE_OK", family, replace, flush=True)
