#!/usr/bin/env python3
"""KVM: revoke a pending CONNECT before the proxy confirms the tunnel."""
import reload_proxy as fixture
import wan_smoke as wan

INIT = fixture.INIT.replace("/peer.py &", "/peer.py &\nobserver=$!").replace(
    'kill "$pid"', 'wait "$observer"\nkill "$pid"'
)

BARRIER = r"""
import socket, time
from pathlib import Path

def wait_for(marker):
    deadline = time.monotonic() + 4
    while not marker.exists():
        assert time.monotonic() < deadline, marker
        time.sleep(.005)

pending = Path("/tmp/pending")
reloaded = Path("/tmp/reloaded")
"""

PEER = BARRIER + r"""
with socket.create_server(("192.0.2.1", 3128)) as server:
    server.settimeout(10)
    conn, addr = server.accept()
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(4)
        assert addr[0] == "192.0.2.2"
        assert stream.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
        for line in stream:
            if line == b"\r\n":
                break
        else:
            raise AssertionError("incomplete CONNECT")
        pending.touch()
        wait_for(reloaded)
        try:
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        except (ConnectionResetError, BrokenPipeError):
            pass
        try:
            payload = stream.read(1)
        except ConnectionResetError:
            payload = b""
        assert not payload, "revoked tunnel received application data"
        print("REVOKED_NO_PAYLOAD", flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + BARRIER + r"""
import http.client, json, os

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    with socket.create_connection(("10.13.0.200", 9090), timeout=5) as client:
        client.sendall(b"GET /pending HTTP/1.1\r\nHost: example.test\r\n\r\n")
        wait_for(pending)
        os.setns(gateway.fileno())
        config = Path("/wan.kdl")
        original = config.read_text()
        assert original.count('default "node:edge"') == 1
        config.write_text(original.replace('default "node:edge"', 'default "reject"'))
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
        conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization":"Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200, response.status
        assert json.loads(response.read())["generation"] == 2
        conn.close()
        print("RELOADED_PENDING", flush=True)
        reloaded.touch()
        try:
            assert client.recv(1) == b""
        except ConnectionResetError:
            pass
        print("PENDING_CLOSED", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG, INIT, PEER, PROBE)
    required = {"RELOADED_PENDING", "REVOKED_NO_PAYLOAD", "PENDING_CLOSED", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
