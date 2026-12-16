#!/usr/bin/env python3
"""KVM: same endpoint, new SIP004 password; verify both generations on wire."""
import ipaddress
from itertools import product
import os
import credential_proxy as feed
import rotation_health
import udp_rotation
import wan_smoke as wan
from wan_udp_address import aead, salt_size

COMMON = rotation_health.COMMON + r"""
import socket, sys
destination = ("2001:db8:2::1" if ipv6 else target, 9090)
"""

PEER = COMMON + feed.PEER_HELPERS + r"""
import select
def entries(version):
    return [dict(name="same", protocol="shadowsocks", host=node, port=3128,
                 cipher=method, password="fixture-" + version)]

with socket.socket(family, socket.SOCK_DGRAM) as relay:
    relay.bind((node, 3128))
    relay.settimeout(12)
    threading.Thread(target=publish, daemon=True).start()
    def receive():
        packet, peer = relay.recvfrom(1024)
        assert peer[0] == source
        print("SS_PACKET", packet.hex(), flush=True)
        return peer
    old = receive()
    Path("/tmp/rotate").touch()
    new = receive()
    assert old != new
    relay.sendto(replies[1], new)
    wait("new-ok")
    relay.sendto(replies[0], old)
    for peer, response in zip((old, new), replies[2:], strict=True):
        assert receive() == peer
        relay.sendto(response, peer)
    wait("delivered")
    assert not select.select([relay], [], [], .25)[0]
    print("RELAYS_OK", flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
def expect(client, body):
    reply, peer = client.recvfrom(1024)
    assert reply == body.upper() and peer[:2] == destination, (reply, peer)

if len(sys.argv) == 1:
    wait("served-old")
    family = socket.AF_INET6 if ipv6 else socket.AF_INET
    with socket.socket(family, socket.SOCK_DGRAM) as old, socket.socket(family, socket.SOCK_DGRAM) as new:
        old.settimeout(6)
        new.settimeout(6)
        old.sendto(b"old", destination)
        wait("served-new")
        new.sendto(b"new", destination)
        expect(new, b"new")
        Path("/tmp/new-ok").touch()
        expect(old, b"old")
        for client, body in [(old, b"again"), (new, b"last")]:
            client.sendto(body, destination)
            expect(client, body)
        Path("/tmp/delivered").touch()
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    subscription, = status["subscriptions"]
    assert subscription["content_revision"] == 2 and status["generation"] == 1
    assert status["udp_sessions"] == 2
    decision, = status["recent_decisions"]
    assert decision["sequence"] == decision["attempts"] == 1
    traffic = status["traffic"]
    assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 4
    assert traffic["upload_bytes"] == traffic["download_bytes"] == 15
    print("ROTATED_OK", flush=True)
"""


def run(method, ipv6):
    address = ipaddress.ip_address("2001:db8:2::1" if ipv6 else "10.13.0.200")
    header = bytes([4 if ipv6 else 1]) + address.packed + (9090).to_bytes(2, "big")
    size = salt_size(method)
    requests = [(b"fixture-old", b"old"), (b"fixture-new", b"new"),
                (b"fixture-old", b"again"), (b"fixture-new", b"last")]
    replies = []
    for password, body in requests:
        salt = os.urandom(size)
        replies.append(salt + aead(method, salt, password).encrypt(bytes(12), header + body.upper(), None))
    setup = f"ipv6 = {ipv6}\nmethod = {method!r}\n"
    peer = setup + f"replies = {replies!r}\n" + PEER
    lines = wan.run_vm(feed.CONFIG, udp_rotation.INIT, peer, setup + PROBE)
    if not {"RELAYS_OK", "ROTATED_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    packets = [bytes.fromhex(line[10:]) for line in lines if line.startswith("SS_PACKET ")]
    assert len({packet[:size] for packet in packets}) == 4
    for packet, (password, body) in zip(packets, requests, strict=True):
        assert aead(method, packet[:size], password).decrypt(bytes(12), packet[size:], None) == header + body
    print("SS_ROTATION_OK", method, ipv6, flush=True)


if __name__ == "__main__":
    for algorithm, v6 in product(("aes-128-gcm", "aes-256-gcm", "chacha20-ietf-poly1305"), (False, True)):
        run(algorithm, v6)
