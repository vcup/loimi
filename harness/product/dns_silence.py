#!/usr/bin/env python3
"""Check independent DNS reachability after shared probe silence."""
import borrow_health as base
import wan_smoke as wan

PEER = base.SOCKS + r"""
with associate(a, True) as first, associate(b, True) as second:
    ports = set()
    for _ in range(2):
        packet, source = relay.recvfrom(512)
        assert packet[:10] == bytes.fromhex("000000010a0d00c80035")
        ports.add(source[1])
    assert len(ports) == 2
    print("BOTH_SENT", flush=True)
    for control in (first, second):
        control.settimeout(8)
        assert control.recv(1) == b""
""" + base.DEPENDENCY[base.DEPENDENCY.index("with associate(a, True) as control:"):]

if __name__ == "__main__":
    wire = """
query = bytes.fromhex("142301000001000000000000 0000020001")
answer = bytes.fromhex("142381800001000100000000 0000020001 00000200010000003c0004026e7300")
"""
    config = base.CONFIG.replace("ENABLED", "false").replace('port "9000"', 'port "53"')
    client = base.DNS_CLIENT.replace("ENABLED", "False").replace("monotonic() + 6", "monotonic() + 10")
    lines = wan.run_vm(config, base.INIT, wire + PEER.replace("ENABLED", "False"), wire + client)
    if {"BOTH_SENT", "DNS_POOL_OK", "DNS_CLIENT_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(line for line in lines if "management request" not in line)[-4500:])
    print("SHARED_TIMEOUT_OK", flush=True)
