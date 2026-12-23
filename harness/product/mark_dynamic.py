#!/usr/bin/env python3
"""KVM: stop only the proxy when a foreign rule begins intercepting its mark."""
import mark_overlap as base
import wan_smoke as wan

INIT = base.INIT.replace("echo MARK_CLEAN", """
test -z "$(ip route show default)"
for direction in ingress egress; do
    python3 /tcx.py wan0 "$direction" 0
done
echo MARK_CLEAN""")

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, subprocess, time

def rules(version):
    return subprocess.check_output(["ip", version, "rule", "show"], text=True).splitlines()

def table_routes(version, table):
    probe = subprocess.run(["ip", version, "-N", "-o", "route", "show", "table", str(table)],
                           capture_output=True, text=True)
    return probe.stdout.strip() if probe.returncode == 0 else ""

def guard(version):
    rows = [row for row in rules(version)
            if all(token in row for token in ("fwmark 0x4c50", "iif lan0", "lookup", "proto 196"))]
    return rows[0] if rows else None

def insert(priority, mark):
    subprocess.run(["ip", family, "rule", "add", "priority", priority,
                    "fwmark", mark, "blackhole"], check=True)
    row, = [line for line in rules(family) if line.startswith(priority + ":")]
    assert mark in row and "blackhole" in row, row
    return row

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

before = {version: rules(version) for version in ("-4", "-6")}
with subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"],
                      stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as proc:
    try:
        deadline = time.monotonic() + 10
        while not all(guard(version) for version in before):
            assert proc.poll() is None and time.monotonic() < deadline, "startup failed"
            time.sleep(.05)
        subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
        safe = insert("80", "0x4d00/0xff00")
        conflict = None
        # The guard may have moved earlier than priority 100 to stay ahead of
        # an existing shadow; a new intercepting rule must precede its rule.
        shadow = int(guard(family).split(":")[0]) - 1
        assert shadow >= 1, guard(family)
        if mode == "route":
            subprocess.run(["ip", family, "rule", "add", "priority", str(shadow), "iif", "lan0", "lookup", "123"], check=True)
            conflict, = [row for row in rules(family) if row.startswith(f"{shadow}:")]
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            assert proc.poll() is None, "gateway exited"
            view = status()
            if view is not None:
                assert view["running"] and view["unavailable"] is None, view
            assert all(guard(version) for version in before)
            assert safe in rules(family)
            if conflict is not None:
                assert conflict in rules(family)
            time.sleep(.1)
        subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "1"], check=True)
        print("DISJOINT_OK", flush=True)
        if mode == "route":
            subprocess.run(["ip", family, "route", "add", "default", "dev", "lo", "table", "123"], check=True)
            message = "overlaps an earlier routing rule"
        elif mode == "replace":
            row = guard(family)
            priority = row.split(":")[0]
            subprocess.run(["ip", family, "rule", "del", "priority", priority], check=True)
            conflict = insert(priority, "0x4d00/0xff00")
            message = "incomplete or unowned routes"
        else:
            conflict = insert(str(shadow), "0x4c00/0xff00")
            message = "overlaps an earlier routing rule"
        deadline = time.monotonic() + 6
        while True:
            assert proc.poll() is None, "gateway exited"
            view = status()
            if view is not None and view["unavailable"] is not None:
                break
            assert time.monotonic() < deadline, "proxy stayed running after conflict"
            time.sleep(.05)
        unavailable = view["unavailable"]
        assert view["running"] is False and unavailable["reason"] == "runtime_failed", view
        assert message in unavailable["error"], unavailable
        assert conflict in rules(family) and safe in rules(family)
        subprocess.run(["python3", "/tcx.py", "lan0", "ingress", "0"], check=True)
    finally:
        if proc.poll() is None:
            proc.terminate()
        log, _ = proc.communicate(timeout=8)
        assert proc.returncode == 0, (proc.returncode, log)
for version, original in before.items():
    expected = original + ([safe, conflict] if version == family else [])
    assert sorted(rules(version)) == sorted(expected), (version, rules(version), expected)
    assert table_routes(version, 19536) == "", (version, table_routes(version, 19536))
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
