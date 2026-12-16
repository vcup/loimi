#!/usr/bin/env python3
"""Established UDP retains its relay across credential rotation; new tuples redial."""
import credential_proxy as base
import rotation_health
import wan_smoke as wan

INIT = base.INIT.replace('wait "$observer"', 'wait "$observer"\npython3 /probe.py status')
COMMON = rotation_health.COMMON + r"""
import socket, sys
destination = ("2001:db8:2::1" if ipv6 else target, 9090)
other = (target if ipv6 else "2001:db8:2::1", 9090) if separate else destination
switch = rotate_backup and separate
"""

HELPERS = COMMON + base.PEER_HELPERS + r"""
import ipaddress, select, struct
from contextlib import ExitStack

def entries(version):
    return [dict(name="same", protocol="socks5", host=node, port=3128,
                 username="fixture", password="old" if rotate_backup else version),
            dict(name="backup", protocol="socks5", host=node, port=3129,
                 username="fixture", password=version if rotate_backup else "old")]

def handshake(selected, password):
    control, peer = selected.accept()
    stack.enter_context(control)
    assert peer[0] == source
    control.settimeout(8)
    def expect(data):
        assert control.recv(len(data), socket.MSG_WAITALL) == data
    expect(bytes([5,1,2]))
    control.sendall(bytes([5,2]))
    expect(bytes([1,7]) + b"fixture" + bytes([3]) + password)
    control.sendall(bytes([1,0]))
    expect(bytes([5,3,0,atyp]) + bytes(18 if ipv6 else 6))
    return control

def grant(control, port):
    relay = stack.enter_context(socket.socket(family, socket.SOCK_DGRAM))
    relay.bind((node, port))
    relay.settimeout(8)
    control.sendall(bytes([5,0,0,atyp]) + ipaddress.ip_address(node).packed + struct.pack("!H", port))
    return relay

def associate(password, port):
    selected = backup if switch and port == 1082 else listener
    control = handshake(selected, password)
    return grant(control, port), control

def receive(relay, expected, header):
    packet, addr = relay.recvfrom(1024)
    assert packet == header + expected and addr[0] == source, (packet, addr)
    return addr

atyp = 4 if ipv6 else 1
def encode(addr):
    ip = ipaddress.ip_address(addr[0])
    return bytes([0,0,0,4 if ip.version == 6 else 1]) + ip.packed + struct.pack("!H", 9090)
header, second_header = encode(destination), encode(other)
with ExitStack() as stack:
    listener = stack.enter_context(socket.create_server((node, 3128), family=family))
    backup = stack.enter_context(socket.create_server((node, 3129), family=family))
    listener.settimeout(15)
"""

PEER = HELPERS + r"""
    threading.Thread(target=publish, daemon=True).start()
    old, first = associate(b"old", 1080)
    a = receive(old, b"old", header)
    Path("/tmp/rotate").touch()
    wait("served-new")
    new, second = associate(b"old" if rotate_backup else b"new", 1081)
    b = receive(new, b"new", second_header)
    new.sendto(second_header + b"NEW", b)
    wait("new-ok")
    old.sendto(header + b"OLD", a)
    for relay, remote, data in [(old, a, b"again"), (new, b, b"last")]:
        prefix = header if relay is old else second_header
        assert receive(relay, data, prefix) == remote
        relay.sendto(prefix + data.upper(), remote)
    wait("exchanged")
    old.close()
    Path("/tmp/closed").touch()
    first.settimeout(5)
    assert first.recv(1) == b""
    Path("/tmp/released").touch()
    expected = backup if switch else listener
    assert select.select([listener, backup, new], [], [], 5)[0] == [expected]
    fresh, third = associate(b"old" if rotate_backup and not switch else b"new", 1082)
    c = receive(fresh, b"next", header)
    fresh.sendto(header + b"NEXT", c)
    assert receive(new, b"live", second_header) == b
    new.sendto(second_header + b"LIVE", b)
    wait("delivered")
    assert not select.select([listener, backup, second, third, fresh, new], [], [], .2)[0]
    print("RELAYS_OK", flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
def expect(client, data):
    packet, remote = client.recvfrom(1024)
    assert packet == data and remote[:2] == (other if client is new else destination), (packet, remote)

if len(sys.argv) == 1:
    wait("served-old")
    family = socket.AF_INET6 if ipv6 else socket.AF_INET
    with socket.socket(family, socket.SOCK_DGRAM) as old, socket.socket(socket.AF_INET6 if ":" in other[0] else socket.AF_INET, socket.SOCK_DGRAM) as new:
        for port, client in enumerate((old, new), 41000):
            client.bind(("", port))
            client.settimeout(8)
        old.sendto(b"old", destination)
        wait("served-new")
        new.sendto(b"new", other)
        expect(new, b"NEW")
        Path("/tmp/new-ok").touch()
        expect(old, b"OLD")
        for client, data in [(old, b"again"), (new, b"last")]:
            client.sendto(data, other if client is new else destination)
            expect(client, data.upper())
        Path("/tmp/exchanged").touch()
        wait("closed")
        old.sendto(b"lost", destination)
        wait("released")
        with socket.socket(family, socket.SOCK_DGRAM) as fresh:
            fresh.bind(("", 41002))
            fresh.settimeout(5)
            fresh.sendto(b"next", destination)
            expect(fresh, b"NEXT")
        new.sendto(b"live", other)
        expect(new, b"LIVE")
        Path("/tmp/delivered").touch()
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    feed, = status["subscriptions"]
    assert feed["content_revision"] == 2 and status["generation"] == 1
    traffic = status["traffic"]
    assert status["udp_relay_refused"] == 1 and status["udp_direct_refused"] == 0
    assert (traffic["udp_upload_packets"], traffic["udp_download_packets"]) == (7, 6), traffic
    assert (traffic["upload_bytes"], traffic["download_bytes"]) == (27, 23), traffic
    # Decisions restart at publication; the old tuple must not redial.
    rows = status["recent_decisions"]
    assert [(d["network"], d["sequence"]) for d in rows] == [("udp",2), ("udp",1)], rows
    print("TUPLES_OK", flush=True)
"""

if __name__ == "__main__":
    from itertools import product
    for ipv6, rotate_backup, separate in product((False, True), repeat=3):
        setup = f"ipv6 = {ipv6}\nrotate_backup = {rotate_backup}\nseparate = {separate}\n"
        lines = wan.run_vm(base.CONFIG, INIT, setup + PEER, setup + PROBE)
        if not {"RELAYS_OK", "TUPLES_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("UDP_ROTATION_OK", "IPv6" if ipv6 else "IPv4", "backup" if rotate_backup else "primary", "split" if separate else "same", flush=True)
