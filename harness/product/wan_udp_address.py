#!/usr/bin/env python3
"""A removed source address must not carry new SOCKS5 payloads."""
import wan_proxy_mtu as base
import wan_smoke as wan

CONFIG = base.CONFIG.replace('    rule { port "9090"', '''    group "pool" { strategy "fallback"; member "small"; member "big"; }
    rule { port "9090"''').replace('action "node:small"', 'action "group:pool"')

COMMON = r"""
import socket, struct, time
from pathlib import Path
target = "10.13.0.200"
prefix = "2001:db8:3::" if ipv6 else "198.51.100."
host1, old, new = (prefix + str(i) for i in (1,2,3))
"""
PEER = COMMON + r"""
import select
listeners, relays, controls, taps = [], [], [], []
for host, interface in [("192.0.2.1", "edge"), (host1, "second")]:
    family = socket.AF_INET6 if ":" in host else socket.AF_INET
    tap = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
    tap.bind((interface, 3))
    taps.append(tap)
    server = socket.create_server((host, 1080), family=family)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
    server.settimeout(8)
    listeners.append(server)
    relay = socket.socket(family, socket.SOCK_DGRAM)
    relay.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
    relay.bind((host, 1080))
    relay.settimeout(5)
    relays.append(relay)

def establish(path, source):
    control, peer = listeners[path].accept()
    controls.append(control)
    assert peer[0] == source, peer
    control.settimeout(5)
    assert control.recv(3, socket.MSG_WAITALL) == bytes([5,1,0])
    control.sendall(bytes([5,0]))
    relay = relays[path]
    atyp = 4 if relay.family == socket.AF_INET6 else 1
    request = bytes([5,3,0,atyp]) + bytes(18 if atyp == 4 else 6)
    assert control.recv(len(request), socket.MSG_WAITALL) == request
    control.sendall(bytes([5,0,0,atyp]) + socket.inet_pton(relay.family, relay.getsockname()[0]) + struct.pack("!H",1080))

def echo(path, data, source):
    relay = relays[path]
    packet, addr = relay.recvfrom(1024)
    head = bytes([0,0,0,1]) + socket.inet_aton(target) + struct.pack("!H",9090 + path)
    assert packet == head + data and addr[0] == source, (packet, addr)
    relay.sendto(head + data.upper(), addr)
    return addr

establish(0, "192.0.2.2")
stable = echo(0, b"stable", "192.0.2.2")
establish(1, old)
echo(1, b"before", old)
assert echo(0, b"during", "192.0.2.2") == stable
if select.select(relays, [], [], .4)[0]:
    raise AssertionError(relays[1].recvfrom(512))
Path("/tmp/quiet").touch()
establish(1, new)
echo(1, b"retry", new)
assert echo(0, b"after", "192.0.2.2") == stable
assert not select.select(listeners + relays, [], [], .2)[0]
for path, tap in enumerate(taps):
    sent = []
    while select.select([tap], [], [], 0)[0]:
        packet, meta = tap.recvfrom(2048)
        if meta[1] == 0x0800 and packet[9] == 17:
            src, offset = socket.inet_ntoa(packet[12:16]), (packet[0] & 15) * 4
        elif meta[1] == 0x86dd and packet[6] == 17:
            src, offset = socket.inet_ntop(socket.AF_INET6, packet[8:24]), 40
        else:
            continue
        if packet[offset+2:offset+4] == struct.pack("!H", 1080):
            sent.append((src, packet[offset+18:]))
    expected = [(old, b"before"), (new, b"retry")] if path else [
        ("192.0.2.2", data) for data in (b"stable", b"during", b"after")]
    assert sent == expected, sent
print("SOURCES_OK", flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, subprocess
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    clients = [socket.socket(type=socket.SOCK_DGRAM) for _ in range(2)]
    for i, client in enumerate(clients):
        client.settimeout(5)
        client.connect((target, 9090 + i))
    os.setns(gateway.fileno())

def exchange(i, data):
    clients[i].send(data)
    assert clients[i].recv(256) == data.upper()

exchange(0, b"stable")
exchange(1, b"before")
mask = "/64" if ipv6 else "/24"
subprocess.run(["ip", "addr", "del", old + mask, "dev", "wan1"], check=True)
subprocess.run(["ip", "addr", "add", new + mask, "dev", "wan1"] + (["nodad"] if ipv6 else []), check=True)
clients[1].send(b"stale")
exchange(0, b"during")
deadline = time.monotonic() + 3
while not Path("/tmp/quiet").exists():
    assert time.monotonic() < deadline
    time.sleep(.02)
def status():
    return json.loads(get("/api/v1/proxy/status", 200, True)[1])
assert status()["udp_sessions"] == 1, status()["udp_sessions"]
exchange(1, b"retry")
exchange(0, b"after")
view = status()
assert view["recent_decisions"][0]["attempts"] == 1 and view["no_alive"] == 0
traffic = view["traffic"]
assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 5, traffic
print("REBIND_OK", flush=True)
"""

if __name__ == "__main__":
    for ipv6 in (False, True):
        setup = f"ipv6 = {ipv6}\n"
        init, config = base.INIT, CONFIG
        if ipv6:
            config = config.replace("198.51.100.1", "2001:db8:3::1")
            init = init.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:3::2/64 dev wan1 nodad
ip -n router -6 addr add 2001:db8:3::1/64 dev second nodad
ip netns exec router python3 /peer.py""")
        lines = wan.run_vm(config, init, setup + PEER, setup + PROBE)
        if not {"SOURCES_OK", "REBIND_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-32:]))
        print("WAN_UDP_ADDRESS_OK", ipv6, flush=True)
