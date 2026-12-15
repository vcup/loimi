#!/usr/bin/env python3
"""Compare local and captured traffic to the same WAN destination."""
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + 'proxy { default "reject"; }\n'
INIT = fake_proxy.INIT.replace("ip netns exec client python3 /probe.py",
    "python3 /probe.py gateway\nip netns exec client python3 /probe.py lan")
COMMON = r"""
import socket, select, sys, time
from pathlib import Path
target = ("10.13.0.200", 9090)
done = Path("/tmp/client-finished")
"""
PEER = COMMON + r"""
with socket.create_server(target) as tcp, socket.socket(type=socket.SOCK_DGRAM) as udp:
    udp.bind(target)
    tcp.settimeout(10)
    udp.settimeout(5)
    conn, peer = tcp.accept()
    with conn:
        assert peer[0] == "192.0.2.2"
        assert conn.recv(7, socket.MSG_WAITALL) == b"gateway"
        conn.sendall(b"ok")
    data, peer = udp.recvfrom(128)
    assert data == b"gateway" and peer[0] == "192.0.2.2"
    udp.sendto(b"ok", peer)
    deadline = time.monotonic() + 8
    while not done.exists():
        assert time.monotonic() < deadline
        assert not select.select([tcp, udp], [], [], .2)[0]
    assert not select.select([tcp, udp], [], [], .2)[0]
    print("ONLY_GATEWAY", flush=True)
"""
PROBE = COMMON + r"""
role = sys.argv[1]
for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
    with socket.socket(type=kind) as conn:
        conn.settimeout(2)
        try:
            conn.connect(target)
            conn.sendall(role.encode())
            reply = conn.recv(16)
            assert reply == (b"ok" if role == "gateway" else b"")
        except (ConnectionError, TimeoutError):
            assert role == "lan"
if role == "lan":
    done.touch()
print("SCOPE", role, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if {"ONLY_GATEWAY", "SCOPE gateway", "SCOPE lan", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("HOST_SCOPE_OK")
