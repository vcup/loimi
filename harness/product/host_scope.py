#!/usr/bin/env python3
"""Compare local and captured traffic to the same WAN destination."""
import dual_connect
import wan_smoke as wan

CONFIG = wan.CONFIG + 'proxy { default "reject"; }\n'
INIT = dual_connect.INIT.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:2::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:2::1/64 dev edge nodad
ip netns exec router python3 /peer.py""").replace("ip netns exec client python3 /probe.py",
    "python3 /probe.py gateway\nip netns exec client python3 /probe.py lan\npython3 /probe.py status") + "python3 /tcx.py lan0 ingress 0\necho SCOPE_CLEAN\n"
COMMON = r"""
import socket, select, sys, time
from pathlib import Path
family = socket.AF_INET6 if ipv6 else socket.AF_INET
target = ("2001:db8:2::1" if ipv6 else "10.13.0.200", 9090)
source = "2001:db8:2::2" if ipv6 else "192.0.2.2"
marks = (0, 0x4c50)
done = Path("/tmp/client-finished")
"""
PEER = COMMON + r"""
with socket.create_server(target, family=family) as tcp, socket.socket(family, socket.SOCK_DGRAM) as udp:
    udp.bind(target)
    tcp.settimeout(10)
    udp.settimeout(5)
    for mark in marks:
        expected = f"gateway-{mark}".encode()
        conn, peer = tcp.accept()
        with conn:
            assert peer[0] == source, peer
            assert conn.recv(len(expected), socket.MSG_WAITALL) == expected
            conn.sendall(b"ok")
        data, peer = udp.recvfrom(128)
        assert data == expected and peer[0] == source, (data, peer)
        udp.sendto(b"ok", peer)
    deadline = time.monotonic() + 8
    while not done.exists():
        assert time.monotonic() < deadline
        assert not select.select([tcp, udp], [], [], .2)[0]
    assert not select.select([tcp, udp], [], [], .2)[0]
    print("ONLY_GATEWAY", flush=True)
"""
PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
role = sys.argv[1]
if role == "status":
    view = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    decisions = view["recent_decisions"]
    assert len(decisions) == 2 and all(d["action"] == "reject" for d in decisions), decisions
    assert view["traffic"]["upload_bytes"] == view["traffic"]["download_bytes"] == 0
    print("LAN_ONLY_DECISIONS", flush=True)
    sys.exit()
for mark in (marks if role == "gateway" else (0,)):
    for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
        with socket.socket(family, kind) as conn:
            if mark:
                conn.setsockopt(socket.SOL_SOCKET, socket.SO_MARK, mark)
            assert conn.getsockopt(socket.SOL_SOCKET, socket.SO_MARK) == mark
            conn.settimeout(2)
            try:
                conn.connect(target)
                conn.sendall(f"{role}-{mark}".encode())
                reply = conn.recv(2, socket.MSG_WAITALL)
                assert reply == (b"ok" if role == "gateway" else b"")
            except (ConnectionError, TimeoutError):
                assert role == "lan"
if role == "lan":
    done.touch()
print("SCOPE", role, flush=True)
"""

if __name__ == "__main__":
    for ipv6 in (False, True):
        setup = f"ipv6 = {ipv6}\n"
        lines = wan.run_vm(CONFIG, INIT, setup + PEER, setup + PROBE)
        if {"LAN_ONLY_DECISIONS", "SCOPE_CLEAN", "ONLY_GATEWAY", "SCOPE gateway", "SCOPE lan", "LOIMI_VM_RESULT=0"}.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("HOST_SCOPE_OK", ipv6, flush=True)
