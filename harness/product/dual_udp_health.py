#!/usr/bin/env python3
"""Offline KVM: explicit SOCKS refusal affects only the failed UDP family and class."""
import borrow_health
import dual_connect
import wan_smoke as wan

CONFIG = borrow_health.CONFIG.replace('    probe-dns "10.13.0.200:53"\n', "").replace(
    "#ENABLED", "#false"
).replace('port "9000"; ', "")

FLOWS = r"""
import socket
v4 = "10.13.0.200"
v6 = "2001:db8:2::1"
bad, good = (v6, v4) if fail_v6 else (v4, v6)
port, other = (53, 9000) if fail_dns else (9000, 53)
flows = [("A", bad, 8999), ("B", bad, port), ("A", good, port),
         ("A", bad, other), ("B", bad, port), ("A", good, other)]
"""

PEER = borrow_health.SOCKS.replace("ENABLED", "False") + FLOWS + r"""
from contextlib import ExitStack
import ipaddress
with ExitStack() as controls:
    for index, (node, host_ip, port) in enumerate(flows):
        if index == 1:
            with associate(a, False):
                print("A_REFUSED", flush=True)
        listener = {a: "A", b: "B"}
        ready, _, _ = select.select(list(listener), [], [], 6)
        assert len(ready) == 1 and listener[ready[0]] == node, (node, ready)
        controls.enter_context(associate(ready[0], True))
        packet, source = relay.recvfrom(512)
        header = bytes([0, 0, 0, 1 if host_ip == v4 else 4])
        header += ipaddress.ip_address(host_ip).packed + port.to_bytes(2, "big")
        assert packet == header + b"request", packet
        relay.sendto(header + node.encode(), source)
        print("EXIT", node, host_ip, port, flush=True)
    assert not select.select([a, b, relay], [], [], .3)[0]
print("PEER_OK", flush=True)
"""

PROBE = FLOWS + r"""
for index, (node, host, port) in enumerate(flows):
    with socket.socket(socket.AF_INET if host == v4 else socket.AF_INET6, socket.SOCK_DGRAM) as client:
        client.settimeout(4)
        client.bind(("", 41000 + index))
        client.connect((host, port))
        client.send(b"request")
        assert client.recv(512) == node.encode()
print("CLIENT_OK", flush=True)
"""

if __name__ == "__main__":
    for fail_v6 in (False, True):
        for fail_dns in (False, True):
            setup = f"fail_v6, fail_dns = {fail_v6}, {fail_dns}\n"
            lines = wan.run_vm(CONFIG, dual_connect.INIT, setup + PEER, setup + PROBE)
            if {"A_REFUSED", "PEER_OK", "CLIENT_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
                raise SystemExit("\n".join(lines[-45:]))
            print("UDP_HEALTH_OK", fail_v6, fail_dns)
            print("\n".join(line for line in lines if line.startswith(("EXIT", "A_REFUSED", "LOIMI_VM_RESULT"))))
