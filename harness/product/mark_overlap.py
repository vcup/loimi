#!/usr/bin/env python3
"""KVM: reject earlier masked routing conflicts without changing foreign rules."""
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

PROBE = r"""
import subprocess, time

def rules(version):
    return subprocess.check_output(["ip", version, "rule", "show"], text=True).splitlines()

def routes():
    return subprocess.check_output(["ip", family, "route", "show", "table", "123"], text=True)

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
        deadline = time.monotonic() + 8
        while proc.poll() is None and time.monotonic() < deadline:
            current = rules(family)
            assert foreign in current, current
            if any(row.startswith("100:") and "fwmark 0x4c50" in row for row in current):
                assert not reject, foreign
                break
            time.sleep(.05)
        else:
            assert proc.poll() is not None, "startup timed out"
        if proc.poll() is None:
            proc.terminate()
        log, _ = proc.communicate(timeout=5)
        if reject:
            assert proc.returncode != 0 and "mark 0x4c50 overlaps an earlier routing rule" in log, log
            print("MARK_REFUSED", flush=True)
        else:
            assert proc.returncode == 0, log
            print("MARK_ALLOWED", flush=True)
    finally:
        if proc.poll() is None:
            proc.kill()
assert routes() == original_routes
for version, original in before.items():
    assert rules(version) == original, (version, original, rules(version))
print("MARK_PRESERVED", family, rule, flush=True)
"""

if __name__ == "__main__":
    cases = [
        ("70 iif lan0 lookup 123", ["iif lan0", "lookup 123"], True),
        ("70 fwmark 0x4c50 oif lo lookup 123", ["oif lo", "lookup 123"], False),
        ("80 fwmark 0x4c00/0xff00 lookup 123", ["0x4c00/0xff00", "lookup 123"], True),
        ("80 fwmark 0x4d00/0xff00 lookup 123", ["0x4d00/0xff00", "lookup 123"], False),
        ("70 iif lan0 blackhole", ["iif lan0", "blackhole"], True),
        ("70 fwmark 0x4c50 ipproto 1 blackhole", ["fwmark 0x4c50", "ipproto", "blackhole"], False),
    ]
    for family, (rule, checks, reject) in ((v, case) for v in ("-4", "-6") for case in cases):
        if family == "-6":
            rule = rule.replace("ipproto 1 ", "ipproto 58 ")
        params = f"family, rule, checks, reject = {(family, rule, checks, reject)!r}\n"
        lines = wan.run_vm(CONFIG, INIT, "", params + PROBE)
        outcome = "MARK_REFUSED" if reject else "MARK_ALLOWED"
        required = {outcome, f"MARK_PRESERVED {family} {rule}", "MARK_CLEAN", "LOIMI_VM_RESULT=0"}
        if required.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("\n".join(line for line in lines if line in required))
