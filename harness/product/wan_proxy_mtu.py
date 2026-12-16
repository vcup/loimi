#!/usr/bin/env python3
"""KVM: SOCKS5 datagrams over different WAN MTUs, preserving LAN reply tuples."""
import late_stream
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "big" { protocol "socks5"; host "192.0.2.1"; port 1080; interface "wan0"; }
    node "small" { protocol "socks5"; host "198.51.100.1"; port 1080; interface "wan1"; }
    rule { port "9090"; action "node:big"; }
    rule { port "9091"; action "node:small"; }
    default "reject"
}
'''
INIT = late_stream.INIT.replace("ip netns exec router python3 /peer.py", """
ip link add wan1 type veth peer name second netns router
ip addr add 198.51.100.2/24 dev wan1
ip link set wan1 mtu 1280 up
ip -n router addr add 198.51.100.1/24 dev second
ip -n router link set second mtu 1280 up
ip netns exec router python3 /peer.py""")

COMMON = r"""
import socket, struct
target = "10.13.0.200"
def payload(i, path):
    return bytes([i, path]) + bytes([i ^ path]) * (1230 if i < 32 else 1240)
"""
PEER = COMMON + r"""
import select
from pathlib import Path
paths = [("192.0.2.1", "192.0.2.2", "edge", 1500), ("198.51.100.1", "198.51.100.2", "second", 1280)]
listeners, relays, controls = [], [], []
for addr, _, interface, mtu in paths:
    assert int(Path(f"/sys/class/net/{interface}/mtu").read_text()) == mtu
    server = socket.create_server((addr, 1080))
    server.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
    server.settimeout(10)
    listeners.append(server)
    relay = socket.socket(type=socket.SOCK_DGRAM)
    relay.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
    relay.bind((addr, 1080))
    relay.settimeout(5)
    relays.append(relay)
for i in range(33):
    for path, (addr, source, interface, mtu) in enumerate(paths):
        if not i:
            control, remote = listeners[path].accept()
            controls.append(control)
            assert remote[0] == source
            control.settimeout(4)
            with control.makefile("rb") as stream:
                assert stream.read(3) == bytes([5, 1, 0])
                control.sendall(bytes([5, 0]))
                assert stream.read(3) == bytes([5, 3, 0])
                size = {1: 6, 4: 18}[stream.read(1)[0]]
                assert len(stream.read(size)) == size
                control.sendall(bytes([5, 0, 0, 1]) + socket.inet_aton(addr) + struct.pack("!H", 1080))
        packet, remote = relays[path].recvfrom(2048)
        header = bytes([0, 0, 0, 1]) + socket.inet_aton(target) + struct.pack("!H", 9090 + path)
        assert remote[0] == source and packet == header + payload(i, path)
        relays[path].sendto(header + payload(i, path)[::-1], remote)
assert not select.select(listeners + relays, [], [], .1)[0]
print("WAN_MTU_PEER_OK", flush=True)
"""
PROBE = COMMON + r"""
clients = [socket.socket(type=socket.SOCK_DGRAM) for _ in range(2)]
for i in range(33):
    for path, client in enumerate(clients):
        client.settimeout(5)
        dest = (target, 9090 + path)
        client.sendto(payload(i, path), dest)
        result, source = client.recvfrom(2048)
        assert source == dest and result == payload(i, path)[::-1]
print("WAN_MTU_CLIENT_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"WAN_MTU_CLIENT_OK", "WAN_MTU_PEER_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("WAN_MTU_OK 1500/1280")
