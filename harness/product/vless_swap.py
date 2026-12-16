#!/usr/bin/env python3
"""EG-06: rotate only the UUID of a VLESS subscription node in KVM."""
import credential_proxy as rotation
import wan_smoke as wan

INIT = rotation.INIT.replace("CREDENTIAL_ROTATION_OK", "VLESS_SWAP_OK")

PEER = r"""
import json, os, socket, threading, uuid

def publish():
    previous = None
    with socket.create_server(("192.0.2.1", 8088)) as listener:
        while True:
            conn, source = listener.accept()
            assert source[0] == "192.0.2.2"
            conn.settimeout(5)
            with conn, conn.makefile("rb") as request:
                assert request.readline().startswith(b"GET /nodes ")
                while (line := request.readline()) != b"\r\n":
                    assert line
                # The next poll fences completion of the preceding refresh.
                if previous:
                    open("/tmp/served-" + previous, "w").close()
                previous = "new" if os.path.exists("/tmp/rotate") else "old"
                node = dict(name="same", protocol="vless", host="192.0.2.1", port=8443,
                            password=str(ids[previous]), tls=False)
                body = json.dumps([node]).encode()
                conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                             + str(len(body)).encode() + b"\r\n\r\n" + body)

def tunnel(generation):
    conn, source = listener.accept()
    assert source[0] == "192.0.2.2"
    conn.settimeout(15)
    # Version, UUID, no addons, TCP, port 9090, IPv4 10.13.0.200.
    header = b"\x00" + ids[generation].bytes + bytes.fromhex("00 01 2382 01 0a0d00c8")
    assert conn.recv(len(header), socket.MSG_WAITALL) == header, generation
    conn.sendall(b"\x00\x00")
    return conn

ids = {"old": uuid.uuid4(), "new": uuid.uuid4()}
with socket.create_server(("192.0.2.1", 8443)) as listener:
    threading.Thread(target=publish, daemon=True).start()
    with tunnel("old") as old:
        assert old.recv(1) == b"a"
        old.sendall(b"A")
        with tunnel("new") as new:
            assert new.recv(1) == b"b"
            new.sendall(b"B")
            assert old.recv(1) == b"c"
            old.sendall(b"C")
            assert new.recv(1) == b"d"
            new.sendall(b"D")
"""


if __name__ == "__main__":
    lines = wan.run_vm(rotation.CONFIG, INIT, PEER, rotation.probe(("10.13.0.200", "10.13.0.200")))
    if not {"VLESS_SWAP_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("VLESS_SWAP_OK same node, new UUID, old stream preserved")
