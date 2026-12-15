#!/usr/bin/env python3
"""Offline KVM: removing a managed LAN must stop the gateway, even on name reuse."""
import wan_smoke as wan

CONFIG = wan.CONFIG + 'proxy { default "reject"; }\n'
INIT = wan.INIT.split("ip netns exec router python3")[0] + "python3 /probe.py\n"

PROBE = r"""
import socket, subprocess, time, tcx

def ip(*args):
    return subprocess.check_output(["ip", *args], text=True)

def policy():
    return tuple(any("19536" in row.split() for row in ip(family, *cmd).splitlines())
                 for family in ("-4", "-6")
                 for cmd in (("rule", "show"), ("route", "show", "table", "all")))

def replacement():
    assert socket.if_nametoindex("lan0") == new != old
    for hook in ("ingress", "egress"):
        assert not tcx.attachments("lan0", hook)
    assert ip("-o", "-4", "addr", "show", "dev", "lan0") == sentinel

assert not any(policy())
old = socket.if_nametoindex("lan0")
with subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"]) as proc:
    try:
        deadline = time.monotonic() + 10
        while not (all(policy()) and tcx.attachments("lan0", "ingress")):
            assert proc.poll() is None and time.monotonic() < deadline, policy()
            time.sleep(.05)
        print("DEVICE_ACTIVE", old, policy(), flush=True)
        original = tcx.attachments("lan0", "ingress")
        for operation in ("add", "del"):
            ip("addr", operation, "198.51.100.9/32", "dev", "lan0")
            time.sleep(1.5)
            assert proc.poll() is None and all(policy())
            assert socket.if_nametoindex("lan0") == old
            assert tcx.attachments("lan0", "ingress") == original
        print("DEVICE_ADDRESS_OK", flush=True)
        ip("link", "del", "lan0")
        if recreate:
            ip("link", "add", "lan0", "type", "veth", "peer", "name", "fresh")
            ip("addr", "add", "198.51.100.1/24", "dev", "lan0")
            ip("link", "set", "fresh", "up")
            ip("link", "set", "lan0", "up")
            new = socket.if_nametoindex("lan0")
            sentinel = ip("-o", "-4", "addr", "show", "dev", "lan0")
            assert "198.51.100.1/24" in sentinel and "10.14.0.1" not in sentinel
            replacement()
        deadline = time.monotonic() + 10
        while proc.poll() is None and time.monotonic() < deadline:
            if recreate:
                replacement()
            time.sleep(.05)
        print("DEVICE_EXIT", proc.poll(), policy(), flush=True)
        assert proc.returncode is not None and proc.returncode > 0
        assert not any(policy())
        if recreate:
            replacement()
        print("DEVICE_CLEAN", recreate, flush=True)
    finally:
        if proc.poll() is None:
            proc.kill()
"""

if __name__ == "__main__":
    failed = False
    for recreate in (False, True):
        lines = wan.run_vm(CONFIG, INIT, "", f"recreate = {recreate}\n" + PROBE)
        ok = f"DEVICE_CLEAN {recreate}" in lines and "LOIMI_VM_RESULT=0" in lines
        print("recreate", recreate, "PASS" if ok else "FAIL")
        print("\n".join(line for line in lines if line.startswith("DEVICE_")) if ok else "\n".join(lines[-18:]))
        failed |= not ok
    raise SystemExit(int(failed))
