#!/usr/bin/env python3
"""Compare WAN and LAN ingress to one forwarded service under LAN reject."""
import fake_proxy
import host_scope
import wan_smoke as wan

INIT = fake_proxy.INIT.replace("ip netns exec router python3 /peer.py", """
ip netns add origin
ip link add backend type veth peer name eth0 netns origin
ip addr add 203.0.113.1/24 dev backend
ip link set backend up
ip -n origin addr add 203.0.113.9/24 dev eth0
ip -n origin link set eth0 up
ip -n origin route add default via 203.0.113.1
ip -n router route add 203.0.113.9/32 via 192.0.2.2
ip netns exec origin python3 /peer.py""").replace("ip netns exec client python3 /probe.py", """
ip netns exec router python3 /probe.py wan
ip netns exec client python3 /probe.py lan""")

COMMON = r"""
import select, socket, sys, time
from pathlib import Path
target = ("203.0.113.9", 9090)
done = Path("/tmp/client-finished")
"""
PEER = COMMON + r"""
with socket.create_server(target) as tcp, socket.socket(type=socket.SOCK_DGRAM) as udp:
    udp.bind(target)
    tcp.settimeout(15)
    udp.settimeout(5)
    conn, peer = tcp.accept()
    with conn:
        assert peer[0] == "192.0.2.1", peer
        assert conn.recv(3, socket.MSG_WAITALL) == b"wan"
        conn.sendall(b"ok")
    data, peer = udp.recvfrom(128)
    assert data == b"wan" and peer[0] == "192.0.2.1", (data, peer)
    udp.sendto(b"ok", peer)
    deadline = time.monotonic() + 8
    while not done.exists():
        assert time.monotonic() < deadline
        assert not select.select([tcp, udp], [], [], .2)[0]
    assert not select.select([tcp, udp], [], [], .2)[0]
    print("ONLY_WAN", flush=True)
"""
PROBE = COMMON + r"""
role = sys.argv[1]
for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
    with socket.socket(type=kind) as conn:
        conn.settimeout(2)
        try:
            conn.connect(target)
            conn.sendall(role.encode())
            reply = conn.recv(2, socket.MSG_WAITALL)
            assert reply == (b"ok" if role == "wan" else b"")
        except (ConnectionError, TimeoutError):
            assert role == "lan"
if role == "lan":
    done.touch()
print("ENTRY", role, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(host_scope.CONFIG, INIT, PEER, PROBE)
    expected = {"ONLY_WAN", "ENTRY wan", "ENTRY lan", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("WAN_ENTRY_OK")
