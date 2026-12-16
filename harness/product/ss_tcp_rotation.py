#!/usr/bin/env python3
"""KVM: independently verify SIP004 stream frames through password rotation."""
import ipaddress
from itertools import product
import os
import credential_proxy as feed
import wan_smoke as wan
from wan_udp_address import aead, salt_size

PEER = feed.PEER_HELPERS + r"""
import ipaddress
def entries(version):
    return [dict(name="same", protocol="shadowsocks", host=node, port=3128,
                 cipher=method, password="fixture-" + version)]

def receive(conn, length):
    data = conn.recv(length, socket.MSG_WAITALL)
    assert len(data) == length
    print("SS_FRAME", data.hex(), flush=True)

def accept(index):
    conn, peer = listener.accept()
    assert peer[0] == source
    conn.settimeout(8)
    receive(conn, size + 34 + (19 if ":" in targets[index] else 7))
    return conn

def exchange(conn, index):
    receive(conn, 35)
    conn.sendall(replies[index])

with socket.create_server((node, 3128), family=family) as listener:
    listener.settimeout(12)
    threading.Thread(target=publish, daemon=True).start()
    with accept(0) as old:
        exchange(old, 0)
        with accept(1) as new:
            exchange(new, 1)
            exchange(old, 2)
            exchange(new, 3)
    print("STREAMS_OK", flush=True)
"""


def response(method, password, data):
    salt = os.urandom(salt_size(method))
    key = aead(method, salt, password)
    def frame(n):
        return key.encrypt((2*n).to_bytes(12, "little"), b"\x00\x01", None) + key.encrypt(
            (2*n+1).to_bytes(12, "little"), data[n:n+1], None)
    return salt + frame(0), frame(1)


def verify(method, password, target, frames, data):
    addr = ipaddress.ip_address(target)
    header = bytes([4 if addr.version == 6 else 1]) + addr.packed + (9090).to_bytes(2, "big")
    size = salt_size(method)
    key = aead(method, frames[0][:size], password)
    frames[0] = frames[0][size:]
    for n, (frame, expected) in enumerate(zip(frames, [header, data[:1], data[1:]], strict=True)):
        length = key.decrypt((2*n).to_bytes(12, "little"), frame[:18], None)
        assert int.from_bytes(length, "big") == len(expected)
        assert key.decrypt((2*n+1).to_bytes(12, "little"), frame[18:], None) == expected


def run(method, ipv6):
    targets = ("10.13.0.200", "2001:db8:2::1")
    if ipv6:
        targets = targets[::-1]
    first, third = response(method, b"fixture-old", b"AC")
    second, fourth = response(method, b"fixture-new", b"BD")
    replies = [first, second, third, fourth]
    size = salt_size(method)
    setup = f"ipv6 = {ipv6}\nmethod = {method!r}\nsize = {size}\ntargets = {targets!r}\nreplies = {replies!r}\n"
    lines = wan.run_vm(feed.CONFIG, feed.INIT, setup + PEER, feed.probe(targets))
    if not {"CREDENTIAL_ROTATION_OK", "STREAMS_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    a, b, c, d, e, f = [bytes.fromhex(line[9:]) for line in lines if line.startswith("SS_FRAME ")]
    assert a[:size] != c[:size]
    verify(method, b"fixture-old", targets[0], [a, b, e], b"ac")
    verify(method, b"fixture-new", targets[1], [c, d, f], b"bd")
    print("SS_TCP_ROTATION_OK", method, ipv6, flush=True)


if __name__ == "__main__":
    for algorithm, v6 in product(("aes-128-gcm", "aes-256-gcm", "chacha20-ietf-poly1305"), (False, True)):
        run(algorithm, v6)
