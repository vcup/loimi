#!/usr/bin/env python3
"""SS2022 TCP and UDP stay on their original keys across one feed publication."""
from itertools import product
from pathlib import Path
import subprocess
import tempfile

import credential_proxy as base
import rotation_health
import udp_rotation
import wan_smoke as wan

PEER = rotation_health.COMMON + base.PEER_HELPERS + r"""
import select, subprocess

def entries(version):
    size = 16 if "128" in method else 32
    key = base64.b64encode(bytes([42 if version == "old" else 43]) * size).decode()
    return [dict(name="same", protocol="shadowsocks", host=node, port=3128,
                 cipher=method, password=key)]

def pump(src, dst):
    while data := src.recv(65536):
        dst.sendall(data)
    dst.shutdown(socket.SHUT_WR)

def bridge(listener):
    client, addr = listener.accept()
    assert addr[0] == source, addr
    server = socket.create_connection(("127.0.0.1", 3100), timeout=12)
    for pair in [(client, server), (server, client)]:
        threading.Thread(target=pump, args=pair, daemon=True).start()
    return addr

with subprocess.Popen(["/usr/bin/ss2022_rotation_peer", method, "v6" if ipv6 else "v4"],
                      stdout=subprocess.PIPE, text=True) as peer:
    assert peer.stdout.readline().strip() == "READY"
    tcp = socket.create_server((node, 3128), family=family)
    tcp.settimeout(15)
    udp = socket.socket(family, socket.SOCK_DGRAM)
    udp.bind((node, 3128))
    udp.settimeout(12)
    relays = []
    for port in (3101, 3102):
        relay = socket.socket(type=socket.SOCK_DGRAM)
        relay.connect(("127.0.0.1", port))
        relay.settimeout(8)
        relays.append(relay)

    # No key or plaintext inspection: route subsequent ciphertext by source tuple.
    owners = []
    def forward(index):
        packet, addr = udp.recvfrom(65536)
        assert addr[0] == source and packet, addr
        if addr not in owners:
            owners.append(addr)
        assert owners.index(addr) == index
        relays[index].send(packet)
        return addr

    def reply(index, addr):
        udp.sendto(relays[index].recv(65536), addr)

    threading.Thread(target=publish, daemon=True).start()
    first = bridge(tcp)
    old = forward(0)
    Path("/tmp/rotate").touch()
    second = bridge(tcp)
    assert first[1] != second[1]
    new = forward(1)
    assert old[1] != new[1]
    reply(1, new)
    reply(0, old)
    for index, owner in enumerate((old, new)):
        assert forward(index) == owner
        reply(index, owner)
    assert peer.wait(timeout=8) == 0
    assert peer.stdout.readline().strip() == "ROTATION_PEER_OK"
    wait("received")
    assert not select.select([tcp, udp], [], [], .2)[0]
    print("ROTATION_PEER_OK", flush=True)
"""

PROBE = rotation_health.COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys
destination = ("2001:db8:2::1" if ipv6 else target, 9090)

def exchange(stream, data):
    stream.sendall(data)
    assert stream.recv(1) == data.upper()

def expect(client, data):
    body, remote = client.recvfrom(1024)
    assert remote[:2] == destination and body == data

if len(sys.argv) == 1:
    wait("served-old")
    family = socket.AF_INET6 if ipv6 else socket.AF_INET
    with socket.socket(family, socket.SOCK_DGRAM) as old, socket.socket(family, socket.SOCK_DGRAM) as new:
        for port, client in enumerate((old, new), 41000):
            client.bind(("", port))
            client.settimeout(8)
        with socket.create_connection(destination, timeout=8) as first:
            exchange(first, b"a")
            old.sendto(b"old", destination)
            wait("served-new")
            with socket.create_connection(destination, timeout=8) as second:
                exchange(second, b"b")
                new.sendto(b"new", destination)
                expect(new, b"NEW")
                expect(old, b"OLD")
                for stream, client, letter, body in [(first, old, b"c", b"again"), (second, new, b"d", b"last")]:
                    exchange(stream, letter)
                    client.sendto(body, destination)
                    expect(client, body.upper())
    Path("/tmp/received").touch()
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    feed, = status["subscriptions"]
    assert feed["content_revision"] == 2 and status["generation"] == 1
    traffic = status["traffic"]
    assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 4, traffic
    assert traffic["upload_bytes"] == traffic["download_bytes"] == 19, traffic
    assert sorted(row["network"] for row in status["recent_decisions"]) == ["tcp", "udp"]
    print("ROTATION_CLIENT_OK", flush=True)
"""


def run(helper, method, ipv6):
    setup = f"method = {method!r}\nipv6 = {ipv6}\n"
    lines = wan.run_vm(base.CONFIG, udp_rotation.INIT, setup + PEER, setup + PROBE, extra_binaries=[helper])
    if not {"ROTATION_PEER_OK", "ROTATION_CLIENT_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-32:]))
    print("SS2022_ROTATION_OK", method, ipv6, flush=True)


if __name__ == "__main__":
    name = "ss2022_rotation_peer"
    subprocess.run(["cargo", "build", "--offline", "--locked", "-p", "loimi-core", "--example", name],
                   cwd=wan.ROOT, check=True)
    with tempfile.TemporaryDirectory(dir=wan.ROOT / "target") as tmp:
        helper = Path(tmp) / name
        subprocess.run(["strip", "-o", helper, wan.ROOT / "target/debug/examples" / name], check=True)
        for cipher, ipv6 in product(("aes-128-gcm", "aes-256-gcm", "chacha20-poly1305"), (True, False)):
            run(helper, "2022-blake3-" + cipher, ipv6)
