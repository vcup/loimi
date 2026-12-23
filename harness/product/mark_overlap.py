#!/usr/bin/env python3
"""KVM: move the guard before earlier shadows; refuse only when no earlier priority exists."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    default "reject"
}
'''
INIT = wan.INIT.split("ip netns exec router python3")[0] + """
python3 /probe.py
python3 /tcx.py lan0 ingress 0
echo MARK_CLEAN
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, subprocess, time

def rules(version):
    return subprocess.check_output(["ip", version, "rule", "show"], text=True).splitlines()

def routes():
    return subprocess.check_output(["ip", family, "route", "show", "table", "123"], text=True)

def table_routes(table):
    probe = subprocess.run(["ip", family, "-N", "-o", "route", "show", "table", str(table)],
                           capture_output=True, text=True)
    return probe.stdout.strip() if probe.returncode == 0 else ""

def guard(version):
    rows = [row for row in rules(version)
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

reject = isinstance(expect, str)
subprocess.run(["ip", family, "route", "add", "default", "dev", "lo", "table", "123"], check=True)
original_routes = routes()
priority = rule.split()[0]
subprocess.run(["ip", family, "rule", "add", "priority", *rule.split()], check=True)
before = {version: rules(version) for version in ("-4", "-6")}
foreign, = [row for row in before[family] if row.startswith(priority + ":")]
assert all(word in foreign for word in checks), foreign
with subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"],
                      stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as proc:
    try:
        deadline = time.monotonic() + 10
        view = None
        while time.monotonic() < deadline:
            assert proc.poll() is None, "gateway exited"
            current = rules(family)
            assert foreign in current, current
            view = status()
            if view is None:
                time.sleep(.05)
                continue
            active = guard(family) is not None
            if reject:
                if view["unavailable"] is not None:
                    break
                assert not active and view["running"], view
            else:
                if active:
                    assert view["unavailable"] is None and view["running"], view
                    break
            time.sleep(.05)
        else:
            raise AssertionError("proxy did not settle")
        if reject:
            unavailable = view["unavailable"]
            assert view["running"] is False and unavailable["reason"] == "start_failed", view
            assert expect in unavailable["error"], unavailable
            assert guard(family) is None, rules(family)
            assert status() is not None, "gateway stopped after proxy refusal"
            print("MARK_REFUSED", flush=True)
        else:
            assert view["unavailable"] is None and view["running"], view
            row = guard(family)
            seen = int(row.split(":")[0])
            table = int(row.split("lookup")[1].split()[0])
            assert seen == expect, (seen, expect, row)
            assert view["route_guard"] == {
                "table": table, "priority": seen, "mark": "0x4c50",
                "protocol": 196, "assigned": True, "recovered": False,
            }, view
            if shadow:
                assert seen < int(priority), (seen, priority, row)
            print("MARK_ALLOWED", flush=True)
            print("MARK_ALLOCATED", family, seen, table, flush=True)
    finally:
        if proc.poll() is None:
            proc.terminate()
        log, _ = proc.communicate(timeout=8)
        assert proc.returncode == 0, (proc.returncode, log)
assert routes() == original_routes
assert table_routes(19536) == "", table_routes(19536)
for version, original in before.items():
    assert rules(version) == original, (version, original, rules(version))
print("MARK_PRESERVED", family, rule, flush=True)
"""

if __name__ == "__main__":
    cases = [
        ("70 iif lan0 lookup 123", ["iif lan0", "lookup 123"], 69, True),
        ("70 fwmark 0x4c50 oif lo lookup 123", ["oif lo", "lookup 123"], 100, False),
        ("80 fwmark 0x4c00/0xff00 lookup 123", ["0x4c00/0xff00", "lookup 123"], 79, True),
        ("80 fwmark 0x4d00/0xff00 lookup 123", ["0x4d00/0xff00", "lookup 123"], 100, False),
        ("70 iif lan0 blackhole", ["iif lan0", "blackhole"], 69, True),
        ("70 fwmark 0x4c50 ipproto 1 blackhole", ["fwmark 0x4c50", "ipproto", "blackhole"], 100, False),
        ("1 iif lan0 lookup 123", ["iif lan0", "lookup 123"],
         "no free rule priority before shadow rule at priority 1", True),
    ]
    for family, (rule, checks, expect, shadow) in ((v, case) for v in ("-4", "-6") for case in cases):
        if family == "-6":
            rule = rule.replace("ipproto 1 ", "ipproto 58 ")
        params = f"family, rule, checks, expect, shadow = {(family, rule, checks, expect, shadow)!r}\n"
        lines = wan.run_vm(CONFIG, INIT, "", params + PROBE)
        outcome = "MARK_REFUSED" if isinstance(expect, str) else "MARK_ALLOWED"
        required = {outcome, f"MARK_PRESERVED {family} {rule}", "MARK_CLEAN", "LOIMI_VM_RESULT=0"}
        if required.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("\n".join(line for line in lines if line in required))
