#!/usr/bin/env python3
"""KVM: SOCKS5 datagrams over different WAN MTUs, preserving LAN reply tuples."""
import reload_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "big" { protocol "socks5"; host "192.0.2.1"; port 1080; interface "wan0"; }
    node "small" { protocol "socks5"; host "198.51.100.1"; port 1080; interface "wan1"; }
    rule { port "9090"; action "node:big"; }
    rule { port "9091"; action "node:small"; }
    default "reject"
}
'''
INIT = reload_proxy.INIT.replace("ip netns exec router python3 /peer.py", """
ip link add wan1 type veth peer name second netns router
ip addr add 198.51.100.2/24 dev wan1
ip link set wan1 mtu 1500 up
ip -n router addr add 198.51.100.1/24 dev second
ip -n router link set second mtu 1500 up
ip netns exec router python3 /peer.py""").replace("/peer.py &", "/peer.py &\nobserver=$!").replace('kill "$pid"', 'wait "$observer"\nkill "$pid"')

COMMON = r"""
import socket, struct
target = "10.13.0.200"
def payload(i, path):
    if i == 35:
        return b""
    length = 1462 if i in (0, 34) else 1242 if i == 33 else 1232
    return bytes([i, path]) + bytes([i ^ path]) * (length - 2)
"""
PEER = COMMON + r"""
import select
from pathlib import Path
paths = [("192.0.2.1", "192.0.2.2", "edge", 1500), ("198.51.100.1", "198.51.100.2", "second", 1500)]
listeners, relays, controls, taps = [], [], [], []
for addr, _, interface, mtu in paths:
    assert int(Path(f"/sys/class/net/{interface}/mtu").read_text()) == mtu
    tap = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
    tap.bind((interface, 3))
    tap.setblocking(False)
    taps.append(tap)
    server = socket.create_server((addr, 1080))
    server.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
    server.settimeout(10)
    listeners.append(server)
    relay = socket.socket(type=socket.SOCK_DGRAM)
    relay.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
    relay.bind((addr, 1080))
    relay.settimeout(5)
    relays.append(relay)
sources = {}
for i in range(37):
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
        assert remote == sources.setdefault(path, remote)
        expected_mtu = 1280 if path and 1 <= i <= 33 else 1500
        assert int(Path(f"/sys/class/net/{interface}/mtu").read_text()) == expected_mtu
        header = bytes([0, 0, 0, 1]) + socket.inet_aton(target) + struct.pack("!H", 9090 + path)
        assert remote[0] == source and packet == header + payload(i, path)
        relays[path].sendto(header + payload(i, path)[::-1], remote)
assert not select.select(listeners + relays, [], [], .1)[0]
for path, tap in enumerate(taps):
    lengths = {False: [], True: []}
    while select.select([tap], [], [], 0)[0]:
        ip, meta = tap.recvfrom(4096)
        if meta[1] != 0x0800 or ip[9] != 17:
            continue
        assert not int.from_bytes(ip[6:8], "big") & 0x3fff
        lengths[meta[2] == socket.PACKET_OUTGOING].append(int.from_bytes(ip[2:4], "big"))
    for observed in lengths.values():
        assert observed == [1500] + [1270] * 32 + [1280, 1500, 38, 1270], observed
print("WAN_MTU_PEER_OK", flush=True)
"""
PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, subprocess
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    clients = [socket.socket(type=socket.SOCK_DGRAM) for _ in range(2)]
    os.setns(gateway.fileno())
for i in range(37):
    if i in (1, 34):
        mtu = "1280" if i == 1 else "1500"
        subprocess.run(["ip", "link", "set", "wan1", "mtu", mtu], check=True)
        subprocess.run(["ip", "-n", "router", "link", "set", "second", "mtu", mtu], check=True)
    for path, client in enumerate(clients):
        client.settimeout(5)
        dest = (target, 9090 + path)
        request = payload(i, path)
        assert client.sendto(request, dest) == len(request)
        result, source = client.recvfrom(2048)
        assert source == dest and result == payload(i, path)[::-1]
    if i >= 34:
        traffic = json.loads(get("/api/v1/proxy/status", 200, True)[1])["traffic"]
        total = 2 * sum(len(payload(k, 0)) for k in range(i + 1))
        assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 2 * (i + 1), traffic
        assert traffic["upload_bytes"] == traffic["download_bytes"] == total, traffic
print("WAN_MTU_CLIENT_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"WAN_MTU_CLIENT_OK", "WAN_MTU_PEER_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("WAN_MTU_OK 1500/1280/1500")
