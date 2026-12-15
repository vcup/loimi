#!/usr/bin/env python3
"""KVM: inspect negotiated MPTCP on accepted HTTP CONNECT sockets."""
import resource_proxy as fixture
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "plain" { protocol "http"; host "192.0.2.1"; port 3128; mptcp #false; }
    node "multi" { protocol "http"; host "192.0.2.1"; port 3128; mptcp #true; }
    subscription "restricted" { url "http://192.0.2.1:8088/off"; interval-secs 3600; }
    subscription "allowed" { url "http://192.0.2.1:8088/on"; interval-secs 3600; allow-mptcp #true; }
    rule { port "9090"; action "node:plain"; }
    rule { port "9091"; action "node:multi"; }
    rule { port "9092"; action "group:restricted"; }
    rule { port "9093"; action "group:allowed"; }
    default "reject"
}
'''
INIT = fixture.INIT.replace("RESOURCE_CLEAN", "MPTCP_CLEAN")

PEER = r"""
import socket, struct
from pathlib import Path

# Linux UAPI tcp.h and mptcp.h. Check accepted sockets after the handshake.
TCP_IS_MPTCP = 43
SOL_MPTCP = 284
MPTCP_INFO = 1
profile = b"proxies:\n  - {name: relay, type: http, server: 192.0.2.1, port: 3128, mptcp: true}\n"
with socket.create_server(("192.0.2.1", 8088)) as feed, socket.socket(socket.AF_INET, socket.SOCK_STREAM, 262) as listener:
    listener.bind(("192.0.2.1", 3128))
    listener.listen()
    listener.settimeout(12)
    feed.settimeout(12)
    Path("/tmp/listening").touch()
    paths = {b"/off", b"/on"}
    while paths:
        conn, _ = feed.accept()
        with conn, conn.makefile("rb") as request:
            paths.remove(request.readline().split()[1])
            while request.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(profile)).encode() + b"\r\n\r\n" + profile)
    Path("/tmp/feeds").touch()
    for port, enabled in [(9090, False), (9091, True), (9092, False), (9093, True)]:
        conn, peer = listener.accept()
        assert peer[0] == "192.0.2.2"
        with conn, conn.makefile("rb") as request:
            assert request.readline().split()[:2] == [b"CONNECT", f"10.13.0.200:{port}".encode()]
            while request.readline() not in (b"", b"\r\n"):
                pass
            negotiated = conn.getsockopt(socket.IPPROTO_TCP, TCP_IS_MPTCP)
            print("NEGOTIATED", port, negotiated, flush=True)
            assert negotiated == enabled
            if enabled:
                info = conn.getsockopt(SOL_MPTCP, MPTCP_INFO, 64)
                flags = struct.unpack_from("=I", info, 8)[0]
                assert flags & 3 == 2, flags  # REMOTE_KEY_RECEIVED without FALLBACK
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert request.read(4) == b"ping"
            conn.sendall(b"pong")
print("MPTCP_PEER_OK", flush=True)
"""

PROBE = fixture.PROBE.split("for port in (9101,")[0] + r"""
wait("feeds", 10)
for port in range(9090, 9094):
    with socket.create_connection(("10.13.0.200", port), timeout=5) as conn:
        conn.sendall(b"ping")
        assert conn.makefile("rb").read(4) == b"pong", port
print("MPTCP_CLIENT_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"MPTCP_PEER_OK", "MPTCP_CLIENT_OK", "MPTCP_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected or line.startswith("NEGOTIATED ")))
