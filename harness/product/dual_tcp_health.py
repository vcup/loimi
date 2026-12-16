#!/usr/bin/env python3
"""Offline KVM: TCP fallback health follows the target family, not the proxy IP."""
import dual_connect
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "a" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "b" { protocol "http"; host "192.0.2.1"; port 3129; }
    group "pool" { strategy "fallback"; member "a"; member "b"; }
    rule { network "tcp"; action "group:pool"; }
    default "reject"
}
"""

PEER = r"""
import select
import socket
socket.setdefaulttimeout(12)
with socket.create_server(("192.0.2.1", 3128)) as a, socket.create_server(("192.0.2.1", 3129)) as b:
    for step, (server, host) in enumerate(((a, bad), (b, bad), (a, good), (b, bad))):
        ready = select.select([a, b], [], [], 12)[0]
        assert ready == [server], (step, ready)
        node = "A" if server is a else "B"
        authority = f"[{host}]:9090" if ":" in host else f"{host}:9090"
        with server.accept()[0] as conn, conn.makefile("rb") as stream:
            assert conn.getpeername()[0] == "192.0.2.2"
            line = stream.readline(1024)
            assert line == f"CONNECT {authority} HTTP/1.1\r\n".encode(), line
            while (header := stream.readline(1024)) != b"\r\n":
                assert header
            print(node, authority, 502 if step == 0 else 200, flush=True)
            if step == 0:
                conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                continue
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert stream.readline(128) == f"{step}:{host}\n".encode()
            conn.sendall(f"{node}:{step}:{host}\n".encode())
"""

PROBE = r"""
import socket
for step, (host, expected) in enumerate(((bad, "B"), (good, "A"), (bad, "B")), 1):
    with socket.create_connection((host, 9090), timeout=5) as client:
        client.sendall(f"{step}:{host}\n".encode())
        with client.makefile("rb") as stream:
            reply = stream.readline(128)
            assert reply == f"{expected}:{step}:{host}\n".encode(), reply
print("TCP_HEALTH_OK", bad, flush=True)
"""

if __name__ == "__main__":
    v4, v6 = "10.13.0.200", "2001:db8:2::1"
    for bad, good in ((v4, v6), (v6, v4)):
        targets = f"bad, good = {bad!r}, {good!r}\n"
        lines = wan.run_vm(CONFIG, dual_connect.INIT, targets + PEER, targets + PROBE)
        if {"LOIMI_VM_RESULT=0", f"TCP_HEALTH_OK {bad}"}.difference(lines):
            raise SystemExit("\n".join(lines[-50:]))
        print("\n".join(lines))
