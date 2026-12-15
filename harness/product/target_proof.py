#!/usr/bin/env python3
"""EG-07: verify fake-IP restoration on the wire before HTTP CONNECT."""
import fake_proxy as fake
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    fake-ip-range "198.18.0.0/24"
    fake-ip-filter "bypass.test"
    node "edge" { protocol "http"; host "192.0.2.1"; port 3128; }
    deny-target "DENIED/32"
    rule { domain "origin.test"; action "node:edge"; }
    default "reject"
}
'''

PEER = fake.PEER.split("with socket.socket() as tcp")[0].replace(
    "name, _ = dns.decode_name(q, 12)",
    "name, _ = dns.decode_name(q, 12)\n            if name == 'origin.test': resolved.set()",
) + r"""
import os, select
resolved = threading.Event()
socket.setdefaulttimeout(10)
with socket.create_server(("192.0.2.1", 3128)) as proxy, socket.create_server((origin, 9090)) as direct:
    threading.Thread(target=answer, daemon=True).start()
    if not deny:
        conn, peer = proxy.accept()
        with conn, conn.makefile("rb") as stream:
            assert peer[0] == "192.0.2.2" and resolved.is_set()
            request = stream.readline(4096)
            assert request == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n", request
            assert stream.readline(4096) == b"Host: 10.13.0.200:9090\r\n"
            assert stream.readline(4096) == b"\r\n"
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert stream.read(4) == b"ping"
            conn.sendall(b"pong")
    for _ in range(140):
        assert not select.select([direct, proxy], [], [], .1)[0], "unexpected upstream connection"
        if os.path.exists("/done"):
            break
    assert resolved.is_set() and os.path.exists("/done")
    print("TARGET_OK", flush=True)
"""

PROBE = fake.PROBE.split("with socket.create_connection")[0] + r"""
try:
    with socket.create_connection((fake, 9090), timeout=5) as conn:
        conn.sendall(b"ping")
        assert conn.makefile("rb").read(4) == (b"" if deny else b"pong")
except (ConnectionResetError, ConnectionRefusedError):
    assert deny
open("/done", "w").close()
print("CLIENT_OK", flush=True)
"""


if __name__ == "__main__":
    for deny in (False, True):
        config = CONFIG.replace("DENIED", "10.13.0.200" if deny else "10.13.0.201")
        flag = f"deny = {deny}\n"
        lines = wan.run_vm(config, fake.INIT, flag + PEER, flag + PROBE)
        if {"TARGET_OK", "CLIENT_OK", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}.difference(lines):
            raise SystemExit("\n".join(lines[-45:]))
        print(f"EG-07 CONNECT deny={deny} passed")
