#!/usr/bin/env python3
"""Offline KVM: change DSCP and ECN without changing the UDP tuple."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    rule { network "udp"; dscp 46; action "direct"; }
    rule { network "udp"; dscp 0; action "direct"; }
    rule { network "udp"; dscp 63; action "direct"; }
    default "reject"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip -6 addr add 2001:db8:1::1/64 dev lan0 nodad
ip -6 addr add 2001:db8:2::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:2::1/64 dev edge nodad
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip -n client -6 addr add 2001:db8:1::2/64 dev eth1 nodad
ip -n client -6 route add default via 2001:db8:1::1
python3 /tcx.py lan0 ingress 1
ip netns exec client python3 /probe.py
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo UDP_DSCP_CLEAN
"""

COMMON = """
import socket
from pathlib import Path

paths = [
    (socket.AF_INET, "10.14.0.100", "10.13.0.200", "192.0.2.2", socket.IPPROTO_IP, socket.IP_TOS),
    (socket.AF_INET6, "2001:db8:1::2", "2001:db8:2::1", "2001:db8:2::2", socket.IPPROTO_IPV6, socket.IPV6_TCLASS),
]
# DSCP, ECN, expected on WAN. End with a positive control.
cases = [(46, 0, True), (45, 0, False), (46, 3, True), (45, 3, False),
         (0, 0, True), (0, 2, True), (1, 2, False), (63, 0, True),
         (63, 3, True), (62, 3, False), (46, 1, True)]

def token(host, index):
    return f"{host}/{index}".encode()
"""

PEER = COMMON + """
import select

servers = {}
for family, _, host, source, level, option in paths:
    server = socket.socket(family, socket.SOCK_DGRAM)
    server.bind((host, 9101))
    servers[host] = server
Path("/tmp/ready").touch()
for family, _, host, source, level, option in paths:
    server = servers[host]
    for i, (_, _, allowed) in enumerate(cases):
        if not allowed:
            continue
        ready = select.select(list(servers.values()), [], [], 15)[0]
        assert ready == [server], (host, i, ready)
        data, peer = server.recvfrom(128)
        assert peer[0] == source and data == token(host, i), (host, i, peer, data)
        server.sendto(b"reply:" + data, peer)
    print("UDP_DSCP_WAN", source)
assert not select.select(list(servers.values()), [], [], .5)[0]
"""

PROBE = COMMON + """
assert Path("/tmp/ready").exists()
for family, local, host, _, level, option in paths:
    with socket.socket(family, socket.SOCK_DGRAM) as client:
        client.bind((local, 23004) if family == socket.AF_INET else (local, 23004, 0, 0))
        target = (host, 9101)
        for i, (dscp, ecn, allowed) in enumerate(cases):
            value = (dscp << 2) | ecn
            client.setsockopt(level, option, value)
            assert client.getsockopt(level, option) == value
            data = token(host, i)
            client.settimeout(3 if allowed else .6)
            client.sendto(data, target)
            try:
                reply, peer = client.recvfrom(128)
            except (TimeoutError, ConnectionRefusedError):
                if allowed:
                    raise
            else:
                assert allowed and peer[:2] == target and reply == b"reply:" + data, (host, i, peer, reply)
    print("UDP_DSCP_CLIENT", local)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"UDP_DSCP_CLIENT 10.14.0.100", "UDP_DSCP_CLIENT 2001:db8:1::2",
                "UDP_DSCP_WAN 192.0.2.2", "UDP_DSCP_WAN 2001:db8:2::2",
                "UDP_DSCP_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
