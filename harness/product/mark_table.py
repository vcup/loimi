#!/usr/bin/env python3
"""KVM: foreign table entries survive shutdown and prevent unsafe adoption."""
from itertools import product
import mark_dynamic
import wan_smoke as wan

PROBE = r"""
import subprocess, time
def ip(version, *args):
    return subprocess.check_output(["ip", version, "-N", "-o", *args], text=True)

def routes(version):
    return [line for line in ip(version, "route", "show", "table", "all").splitlines()
            if "table 19536" in line]

def rules(version):
    return ip(version, "rule", "show")

versions = ("-4", "-6")
before = [rules(v) for v in versions]
cmd = ["loimi", "serve", "--config", "/wan.kdl", "--start-lan"]
with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as proc:
    try:
        deadline = time.monotonic() + 8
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
        log, _ = proc.communicate(timeout=6)
        assert proc.returncode > 0 and "unavailable" in log, log
    finally:
        if proc.poll() is None:
            proc.kill()

for attempt in range(2):
    assert [rules(v) for v in versions] == before
    for v in versions:
        assert routes(v) == ([foreign] if v == family else []), (v, routes(v), foreign)
    if not attempt:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=8)
        assert result.returncode > 0 and "unavailable" in result.stdout + result.stderr
print("TABLE_PRESERVED", flush=True)
"""

if __name__ == "__main__":
    for family, replace in product(("-4", "-6"), ("mtu", False, True)):
        setup = f"family = {family!r}\nreplace = {replace!r}\n"
        lines = wan.run_vm(mark_dynamic.base.CONFIG, mark_dynamic.INIT, "", setup + PROBE)
        if not {"TABLE_PRESERVED", "MARK_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("MARK_TABLE_OK", family, replace, flush=True)
