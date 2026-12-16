#!/usr/bin/env python3
"""KVM: DHCP and transparent TCP/UDP on an 802.1Q LAN subinterface."""
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    default "node:edge"
}
'''

# Both parent devices remain unnumbered. Only VLAN 14 carries client traffic.
INIT = fake_proxy.INIT.replace("ip link add lan0 type veth peer name eth1 netns client", """
ip link add trunk type veth peer name wire netns client
ip link set trunk up
ip -n client link set wire up
ip link add link trunk name lan0 type vlan id 14
ip -n client link add link wire name eth1 type vlan id 14
""").replace("ip netns exec client python3 /probe.py", """
ip -6 addr add 2001:db8:14::1/64 dev lan0 nodad
ip -n client -6 addr add 2001:db8:14::2/64 dev eth1 nodad
ip -n client -6 route add default via 2001:db8:14::1
ip netns exec client python3 /probe.py""")

COMMON = r"""
import socket, struct, time
from pathlib import Path
received = Path("/tmp/vlan-received")
target = ("2001:db8:99::9" if ipv6 else "10.13.0.200", 9090)
family = socket.AF_INET6 if ipv6 else socket.AF_INET
"""

PEER = COMMON + r"""
edge = ("192.0.2.1", 1080)
destination = bytes([4 if ipv6 else 1]) + socket.inet_pton(family, target[0]) + struct.pack("!H", target[1])
reply = bytes([5, 0, 0, 1]) + socket.inet_aton(edge[0]) + struct.pack("!H", edge[1])

def accept(command):
    conn, addr = listener.accept()
    assert addr[0] == "192.0.2.2", addr
    conn.settimeout(5)
    assert conn.recv(3, socket.MSG_WAITALL) == bytes([5, 1, 0])
    conn.sendall(bytes([5, 0]))
    request = bytes([5, command, 0]) + (destination if command == 1 else bytes([1]) + bytes(6))
    assert conn.recv(len(request), socket.MSG_WAITALL) == request
    conn.sendall(reply)
    return conn

with socket.create_server(edge) as listener, socket.socket(type=socket.SOCK_DGRAM) as udp:
    listener.settimeout(15)
    udp.bind(edge)
    udp.settimeout(5)
    with accept(1) as tcp:
        assert tcp.recv(3, socket.MSG_WAITALL) == b"tcp"
        tcp.sendall(b"via-tcp")
    with accept(3):
        packet, addr = udp.recvfrom(512)
        header = bytes(3) + destination
        assert packet == header + b"udp" and addr[0] == "192.0.2.2", (packet, addr)
        udp.sendto(header + b"via-udp", addr)
        # Keep the SOCKS association alive until the client observes the reply.
        deadline = time.monotonic() + 6
        while not received.exists():
            assert time.monotonic() < deadline
            time.sleep(.02)
    print("VLAN_ORIGINAL_TARGET", flush=True)
"""

PROBE = COMMON + r"""
with socket.create_connection(target, timeout=5) as tcp:
    assert tcp.getpeername()[:2] == target
    tcp.sendall(b"tcp")
    assert tcp.recv(7, socket.MSG_WAITALL) == b"via-tcp"
with socket.socket(family, socket.SOCK_DGRAM) as udp:
    udp.settimeout(5)
    udp.sendto(b"udp", target)
    data, addr = udp.recvfrom(512)
    assert data == b"via-udp" and addr[:2] == target, (data, addr)
received.touch()
print("VLAN_REPLY_SOURCE", flush=True)
"""

if __name__ == "__main__":
    for ipv6 in (False, True):
        setup = f"ipv6 = {ipv6}\n"
        lines = wan.run_vm(CONFIG, INIT, setup + PEER, setup + PROBE, extra_modules=("8021q",))
        expected = {"VLAN_ORIGINAL_TARGET", "VLAN_REPLY_SOURCE", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
        if expected.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("VLAN_ENTRY_OK", ipv6, flush=True)
