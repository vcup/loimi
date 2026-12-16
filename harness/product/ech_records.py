#!/usr/bin/env python3
"""KVM: an ECH extension in a later TLS record suppresses outer SNI routing."""
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    rule { domain "origin.test"; action "reject"; }
    default "direct"
}
'''

COMMON = r"""
import select, socket
target = ("10.13.0.200", 443)

def vector(data):
    return len(data).to_bytes(2, "big") + data

def records(ech):
    # Synthetic handshake framing only, not a decryptable ECH offer.
    sni = bytes(2) + vector(vector(bytes(1) + vector(b"origin.test")))
    last = (bytes.fromhex("fe0d") if ech else bytes.fromhex("aaaa")) + vector(bytes(64))
    body = (bytes.fromhex("0303") + bytes(range(32)) + bytes.fromhex("00000213010100")
            + vector(sni + last))
    hello = bytes([1]) + len(body).to_bytes(3, "big") + body
    header = bytes.fromhex("160303")
    return header + vector(hello[:-len(last)]), header + vector(last)
"""

PEER = COMMON + r"""
with socket.create_server(target) as server:
    server.settimeout(10)
    conn, peer = server.accept()
    with conn:
        conn.settimeout(3)
        expected = b"".join(records(True))
        assert conn.recv(len(expected), socket.MSG_WAITALL) == expected
        conn.sendall(b"ok")
    assert not select.select([server], [], [], .2)[0]
    print("ECH_WIRE_OK", flush=True)
"""

PROBE = COMMON + r"""
for ech in (False, True):
    with socket.create_connection(target, timeout=4) as client:
        first, last = records(ech)
        client.sendall(first)
        assert not select.select([client], [], [], .08)[0], "premature decision"
        client.settimeout(.5)
        client.sendall(last)
        if ech:
            assert client.recv(2, socket.MSG_WAITALL) == b"ok"
        else:
            try:
                assert not client.recv(1)
            except ConnectionResetError:
                pass
    print("ECH_DIRECT" if ech else "SNI_REJECT", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, fake_proxy.INIT, PEER, PROBE)
    if not {"SNI_REJECT", "ECH_DIRECT", "ECH_WIRE_OK", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-25:]))
    print("ECH_RECORDS_OK")
