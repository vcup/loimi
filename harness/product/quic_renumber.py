#!/usr/bin/env python3
"""KVM: a pending QUIC handshake must stop sending from a withdrawn address."""
from itertools import product
import wan_proxy_mtu as base
import wan_smoke as wan

COMMON = r"""
import socket, time
from pathlib import Path
prefix = "2001:db8:3::" if ipv6 else "198.51.100."
def wait(name):
    limit = time.monotonic() + 8
    while not Path("/tmp/" + name).exists():
        assert time.monotonic() < limit, name
        time.sleep(.01)
"""

PEER = COMMON + r"""
import select
with socket.socket(socket.AF_INET6 if ipv6 else socket.AF_INET, socket.SOCK_DGRAM) as server:
    server.bind((prefix + "1", 8443))
    server.settimeout(6)
    def initial(suffix):
        packet, addr = server.recvfrom(4096)
        assert len(packet) >= 1200 and addr[0] == prefix + suffix, (len(packet), addr)
        return addr
    Path("/tmp/ready").touch()
    first = initial("2")
    assert initial("2") == first  # confirm retransmission before withdrawal
    # A PTO can send two Initial packets together. Account for both before renumbering.
    while select.select([server], [], [], .1)[0]:
        assert initial("2") == first
    Path("/tmp/change").touch()
    wait("changed")
    assert not select.select([server], [], [], 3.1)[0], server.recvfrom(4096)[1]
    Path("/tmp/quiet").touch()
    initial("3")
    print("NEW_SOURCE_OK", flush=True)
    Path("/tmp/sent").touch()
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, subprocess
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    old, new = [socket.socket(type=socket.SOCK_DGRAM) for _ in range(2)]
    os.setns(gateway.fileno())
wait("ready")
dest = ("10.13.0.200", 9091)
old.sendto(b"before", dest)
wait("change")
mask = "/64" if ipv6 else "/24"
subprocess.run(["ip", "addr", "del", prefix + "2" + mask, "dev", "wan1"], check=True)
subprocess.run(["ip", "addr", "add", prefix + "3" + mask, "dev", "wan1"] + (["nodad"] if ipv6 else []), check=True)
Path("/tmp/changed").touch()
wait("quiet")
view = json.loads(get("/api/v1/proxy/status", 200, True)[1])
assert view["udp_sessions"] == 0 and view["last_dial_failure"] == dict(network="udp", reason="source_withdrawn"), (view["udp_sessions"], view["last_dial_failure"])
new.sendto(b"retry", dest)
wait("sent")
print("QUIET_OK", flush=True)
"""

if __name__ == "__main__":
    for protocol, ipv6 in product(("hysteria2", "tuic"), (True, False)):
        setup = f"ipv6 = {ipv6}\n"
        init = base.INIT
        host = "198.51.100.1"
        if ipv6:
            host = "2001:db8:3::1"
            init = init.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:3::2/64 dev wan1 nodad
ip -n router -6 addr add 2001:db8:3::1/64 dev second nodad
ip netns exec router python3 /peer.py""")
        user = 'username "00112233-4455-6677-8899-aabbccddeeff";' if protocol == "tuic" else ""
        config = wan.CONFIG + f'''proxy {{
    node "edge" {{ protocol "{protocol}"; host "{host}"; port 8443; interface "wan1"; sni "node.test"; {user} password "fixture"; }}
    default "node:edge"
}}
'''
        lines = wan.run_vm(config, init, setup + PEER, setup + PROBE)
        if not {"NEW_SOURCE_OK", "QUIET_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-25:]))
        print("QUIC_RENUMBER_OK", protocol, ipv6, flush=True)
