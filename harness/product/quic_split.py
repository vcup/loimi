#!/usr/bin/env python3
"""KVM: route a split QUIC v1 ClientHello and preserve both UDP datagrams."""
import hmac
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    rule { domain "origin.test"; action "direct"; }
    default "reject"
}
'''
INIT = fake_proxy.INIT.replace("FAKE_CLEAN", "QUIC_CLEAN")


def packets(name, dcid, split=True):
    # RFC 9001 §5.2. One SHA-256 HKDF block suffices for each label.
    salt = bytes.fromhex("38762cf7f55934b34d179ae6a4c80cadccbb7f0a")
    def expand(secret, label, size):
        label = b"tls13 " + label
        info = bytes([0, size, len(label)]) + label + b"\x00\x01"
        return hmac.digest(secret, info, "sha256")[:size]

    client = expand(hmac.digest(salt, dcid, "sha256"), b"client in", 32)
    key = AESGCM(expand(client, b"quic key", 16))
    iv = int.from_bytes(expand(client, b"quic iv", 12), "big")
    hp = Cipher(algorithms.AES(expand(client, b"quic hp", 16)), modes.ECB())

    # Minimal ClientHello for SNI extraction. Both names have eleven bytes.
    assert len(name) == 11
    hello = (bytes.fromhex("0100003f0303") + bytes(range(32))
             + bytes.fromhex("00000213010100001400000010000e00000b") + name)
    assert len(hello) == 67
    parts = [(0, hello[:61]), (61, hello[61:])] if split else [(0, hello)]
    for number, (offset, part) in enumerate(parts):
        header = bytes.fromhex("c00000000108") + dcid + bytes.fromhex("0000449e") + bytes([number])
        length = bytes([len(part)]) if len(part) < 64 else bytes([64, len(part)])
        plain = bytes([6, offset]) + length + part
        body = key.encrypt((iv ^ number).to_bytes(12, "big"), plain.ljust(1165, b"\0"), header)
        mask = hp.encryptor().update(body[3:19])
        packet = bytearray(header + body)
        packet[0] ^= mask[0] & 15
        packet[18] ^= mask[1]
        assert len(packet) == 1200
        yield bytes(packet)


PEER = r"""
import socket, select
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.bind(("10.13.0.200", 443))
    sock.settimeout(12)
    packet, control_peer = sock.recvfrom(65535)
    assert packet == control
    sock.sendto(b"single", control_peer)
    first, peer = sock.recvfrom(65535)
    assert peer[0] == "192.0.2.2" and first == allowed[0]
    assert sock.recvfrom(65535) == (allowed[1], peer)
    sock.sendto(b"ordered", peer)
    assert not select.select([sock], [], [], .5)[0]
    print("QUIC_ORDERED", flush=True)
"""

PROBE = r"""
import socket
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as deny, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as ok:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as baseline:
        baseline.settimeout(5)
        baseline.connect(("10.13.0.200", 443))
        baseline.send(control)
        assert baseline.recv(4096) == b"single"
        print("QUIC_SINGLE", flush=True)
        deny.bind(("0.0.0.0", 0))
        ok.bind(("0.0.0.0", 0))
    for sock, pair in [(deny, blocked), (ok, allowed)]:
        sock.connect(("10.13.0.200", 443))
        for packet in pair:
            assert sock.send(packet) == 1200
    ok.settimeout(5)
    assert ok.recv(4096) == b"ordered"
    print("QUIC_CLIENT", flush=True)
"""


if __name__ == "__main__":
    allowed = list(packets(b"origin.test", b"abcdefgh"))
    blocked = list(packets(b"origix.test", b"ABCDEFGH"))
    control, = packets(b"origin.test", b"12345678", split=False)
    data = f"control = {control!r}\nallowed = {allowed!r}\n"
    lines = wan.run_vm(CONFIG, INIT, data + PEER, data + f"blocked = {blocked!r}\n" + PROBE)
    expected = {"QUIC_SINGLE", "QUIC_ORDERED", "QUIC_CLIENT", "QUIC_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))