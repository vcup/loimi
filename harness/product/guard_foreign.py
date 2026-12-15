#!/usr/bin/env python3
"""KVM: preserve identical foreign capture routes on first proxy start."""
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

PROBE = r"""

import subprocess

def ip(family, command):
    return subprocess.check_output(["ip", family, *command.split()], text=True)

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

result = subprocess.run(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"],
                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=12)
print(result.stdout, flush=True)
after = snapshot()
assert before == after, (before, after)
assert result.returncode > 0 and "table 19536 or priority 100 unavailable" in result.stdout
print("FOREIGN_REFUSED_PRESERVED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, "", PROBE)
    required = {"FOREIGN_REFUSED_PRESERVED", "GUARD_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required or "19536" in line))
