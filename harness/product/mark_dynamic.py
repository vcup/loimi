#!/usr/bin/env python3
"""KVM: stop when a foreign rule begins intercepting the active proxy mark."""
import mark_overlap as base
import wan_smoke as wan

INIT = base.INIT.replace("echo MARK_CLEAN", """
test -z "$(ip route show default)"
for direction in ingress egress; do
    python3 /tcx.py wan0 "$direction" 0
done
echo MARK_CLEAN""")

PROBE = r"""
import subprocess, time

def rules(version):
    return subprocess.check_output(["ip", version, "rule", "show"], text=True).splitlines()

def active(version):
    return any(row.startswith("100:") and "fwmark 0x4c50" in row for row in rules(version))

def insert(priority, mark):
    subprocess.run(["ip", family, "rule", "add", "priority", priority,
                    "fwmark", mark, "blackhole"], check=True)
    row, = [line for line in rules(family) if line.startswith(priority + ":")]
    assert mark in row and "blackhole" in row, row
    return row

before = {version: rules(version) for version in ("-4", "-6")}
with subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"],
                      stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as proc:
    try:
        deadline = time.monotonic() + 8
        while not all(active(version) for version in before):
            assert proc.poll() is None and time.monotonic() < deadline, "startup failed"
            time.sleep(.05)
        subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
        safe = insert("80", "0x4d00/0xff00")
        if mode == "route":
            subprocess.run(["ip", family, "rule", "add", "priority", "70", "iif", "lan0", "lookup", "123"], check=True)
            conflict, = [row for row in rules(family) if row.startswith("70:")]
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            assert proc.poll() is None and all(active(version) for version in before)
            assert safe in rules(family)
            time.sleep(.1)
        subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
        print("DISJOINT_OK", flush=True)
        if mode == "route":
            subprocess.run(["ip", family, "route", "add", "default", "dev", "lo", "table", "123"], check=True)
        elif mode == "replace":
            subprocess.run(["ip", family, "rule", "del", "priority", "100"], check=True)
            conflict = insert("100", "0x4d00/0xff00")
        else:
            conflict = insert("70", "0x4c00/0xff00")
        log, _ = proc.communicate(timeout=5)
        assert proc.returncode > 0 and ("unavailable" if mode == "replace" else "overlaps an earlier routing rule") in log, log
    finally:
        if proc.poll() is None:
            proc.kill()
for version, original in before.items():
    expected = original + ([safe, conflict] if version == family else [])
    assert sorted(rules(version)) == sorted(expected), (version, rules(version), expected)
if mode == "route":
    assert "default dev lo" in subprocess.check_output(["ip", family, "route", "show", "table", "123"], text=True)
print("DYNAMIC_PRESERVED", family, flush=True)
"""

if __name__ == "__main__":
    from itertools import product
    for mode, family in product(("route", "replace", "mask"), ("-4", "-6")):
        lines = wan.run_vm(base.CONFIG, INIT, "", f"family, mode = {family!r}, {mode!r}\n" + PROBE)
        required = {"DISJOINT_OK", f"DYNAMIC_PRESERVED {family}", "MARK_CLEAN", "LOIMI_VM_RESULT=0"}
        if required.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("MARK_DYNAMIC_OK", mode, family, flush=True)
