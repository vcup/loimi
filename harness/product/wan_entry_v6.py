#!/usr/bin/env python3
"""KVM: routed IPv6 WAN traffic is not part of LAN proxy capture."""
import dual_connect
import host_scope
import wan_smoke as wan

INIT = dual_connect.INIT.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:2::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:2::1/64 dev edge nodad
ip netns add origin
ip link add backend type veth peer name eth0 netns origin
ip link set backend up
ip -6 addr add 2001:db8:4::1/64 dev backend nodad
ip -n origin link set eth0 up
ip -n origin -6 addr add 2001:db8:4::9/64 dev eth0 nodad
ip -n origin -6 route add default via 2001:db8:4::1
ip -n router -6 route add 2001:db8:4::9/128 via 2001:db8:2::2
echo 1 > /proc/sys/net/ipv6/conf/all/forwarding
ip netns exec origin python3 /peer.py""").replace("ip netns exec client python3 /probe.py", """
ip netns exec router python3 /probe.py wan
ip netns exec client python3 /probe.py lan
python3 /probe.py status""") + "python3 /tcx.py lan0 ingress 0\necho V6_CLEAN\n"

COMMON = r"""
import select, socket, sys, time
from pathlib import Path
target = ("2001:db8:4::9", 9090)
done = Path("/tmp/client-finished")
"""
PEER = COMMON + r"""
with socket.create_server(target, family=socket.AF_INET6) as tcp, socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as udp:
    udp.bind(target)
    tcp.settimeout(15)
    udp.settimeout(5)
    conn, peer = tcp.accept()
    with conn:
        assert peer[:2] == ("2001:db8:2::1", 41000), peer
        assert conn.recv(3, socket.MSG_WAITALL) == b"wan"
        conn.sendall(b"ok")
    data, peer = udp.recvfrom(128)
    assert data == b"wan" and peer[:2] == ("2001:db8:2::1", 41000), (data, peer)
    udp.sendto(b"ok", peer)
    deadline = time.monotonic() + 8
    while not done.exists():
        assert time.monotonic() < deadline
        assert not select.select([tcp, udp], [], [], .2)[0]
    assert not select.select([tcp, udp], [], [], .2)[0]
    print("ONLY_WAN", flush=True)
"""
PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
role = sys.argv[1]
if role == "status":
    view = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    rows = view["recent_decisions"]
    assert sorted((r["network"], r["action"]) for r in rows) == [("tcp", "reject"), ("udp", "reject")], rows
    assert view["traffic"]["upload_bytes"] == view["traffic"]["download_bytes"] == 0
    print("LAN_REJECTED", flush=True)
    sys.exit()
for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
    with socket.socket(socket.AF_INET6, kind) as conn:
        conn.bind(("::", 41000))
        # Allow first-use neighbor discovery on both routed links.
        conn.settimeout(8 if role == "wan" else 2)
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
    expected = {"ONLY_WAN", "ENTRY wan", "ENTRY lan", "LAN_REJECTED", "V6_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("WAN_ENTRY_V6_OK")
