#!/usr/bin/env python3
"""KVM: HTTP health checks select by final headers, not content identity."""
import dual_connect
import wan_smoke as wan

INIT = dual_connect.INIT.replace("observer=$!", "observer=$!\nwhile [ ! -e /tmp/ready ]; do sleep .05; done").replace(
    "ip netns exec client python3 /probe.py", "python3 /probe.py")


def config(host):
    lines = [wan.CONFIG, "proxy {", f'    probe-http "{host}:80"']
    for i in range(8):
        lines.append(f'    node "n{i}" {{ protocol "http"; host "192.0.2.1"; port {3120+i}; }}')
    for i in range(1, 8):
        lines.append(f'    group "g{i}" {{ strategy "fallback"; member "n{i}"; member "n0"; }}')
        lines.append(f'    rule {{ port "{9000+i}"; action "group:g{i}"; }}')
    return "\n".join(lines + ['    default "reject"', "}", ""])


PEER = r"""
import socket, select
from pathlib import Path
listeners = {socket.create_server(("192.0.2.1", 3120+i)): i for i in range(8)}
responses = [
    b"204 No Content\r\n\r\n",
    b"200 OK\r\nContent-Type: text/html\r\n\r\n<form>Sign in</form>",
    b"103 Early Hints\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n",
    b"302 Found\r\nLocation: /login\r\n\r\n",
    b"407 Proxy Authentication Required\r\n\r\n",
    b"200 OK\r\nX-Truncated: true\r\n",
    b"101 Switching Protocols\r\n\r\n",
    b"103 Early Hints\r\n\r\nHTTP/1.1 503 Busy\r\n\r\n",
]
def headers(stream):
    while (line := stream.readline()) != b"\r\n":
        assert line

Path("/tmp/ready").touch()
seen = set()
for n in range(15):
    ready = select.select(list(listeners), [], [], 10)[0]
    assert ready, (n, seen)
    server = ready[0]
    index = listeners[server]
    conn, peer = server.accept()
    assert peer[0] == "192.0.2.2"
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(4)
        port = 80 if n < 8 else 9000 + n - 7
        authority = f"{host}:{port}".encode()
        assert stream.readline().split()[:2] == [b"CONNECT", authority]
        headers(stream)
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        if n < 8:
            assert index not in seen
            seen.add(index)
            assert stream.readline() == b"GET / HTTP/1.1\r\n"
            assert stream.readline().strip() == b"Host: " + authority
            headers(stream)
            conn.sendall(b"HTTP/1.1 " + responses[index])
        else:
            assert index == (n-7 if n < 10 else 0), (n, index)
            assert stream.read(1) == b"?"
            conn.sendall(bytes([index]))
assert not select.select(list(listeners), [], [], .2)[0]
print("HTTP_ROUTE_OK", flush=True)
"""

STATUS = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, time
deadline = time.monotonic() + 8
while True:
    view = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    if view["probe_success"] + view["probe_failure"] == 8:
        break
    assert time.monotonic() < deadline
    time.sleep(.05)
"""

PROBE = STATUS + r"""
assert (view["probe_success"], view["probe_failure"]) == (3, 5)
assert not view["recent_decisions"]
with open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
for i in range(1, 8):
    with socket.create_connection((host.strip("[]"), 9000+i), timeout=5) as conn:
        conn.sendall(b"?")
        assert conn.recv(1) == bytes([i if i < 3 else 0])
print("HTTP_CHECK_OK", flush=True)
"""

if __name__ == "__main__":
    for host in ("10.13.0.200", "[2001:db8:2::1]"):
        setup = f"host = {host!r}\n"
        lines = wan.run_vm(config(host), INIT, setup + PEER, setup + PROBE)
        if not {"HTTP_ROUTE_OK", "HTTP_CHECK_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("HTTP_PROBE_STATUS_OK", host, flush=True)
