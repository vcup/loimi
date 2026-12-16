#!/usr/bin/env python3
"""KVM: pause and reload revoke a manual check awaiting its HTTP response."""
import node_check
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "http"; host "192.0.2.1"; port 3128; }
    probe-http "10.13.0.200:80"
    default "node:edge"
}
'''

PEER = r"""
import os, socket

edge = socket.create_server(("192.0.2.1", 3128))
edge.settimeout(8)
control = socket.socket(socket.AF_UNIX)
control.bind("/tmp/control")
control.listen()
os.rename("/tmp/control", "/tmp/ready")

def serve(hold=False):
    conn, peer = edge.accept()
    conn.settimeout(2)
    assert peer[0] == "192.0.2.2", peer
    with conn, conn.makefile("rb") as request:
        for verb, target in ((b"CONNECT", b"10.13.0.200:80"), (b"GET", b"/")):
            assert request.readline().split()[:2] == [verb, target]
            while True:
                line = request.readline()
                assert line
                if line == b"\r\n":
                    break
            if hold and verb == b"GET":
                channel.sendall(b"H")
                assert request.read(1) == b"", "expected EOF before probe timeout"
                channel.sendall(b"C")
                return
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")

serve()  # Drain startup health check before allowing the manual request.
channel = control.accept()[0]
channel.sendall(b"R")
for action in ("pause", "reload"):
    serve(hold=True)
    serve()  # Manual check after recovery.
    print("CHECK_CLOSED_" + action.upper(), flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, socket

def post(action):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
    body = {"name": "edge", "network": "tcp"} if action == "check" else {}
    conn.request("POST", "/api/v1/proxy/" + action, json.dumps(body),
                 {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
    return conn

def result(conn, expected=200):
    response = conn.getresponse()
    body = json.loads(response.read())
    conn.close()
    assert response.status == expected, (response.status, body)
    return body

channel = socket.socket(socket.AF_UNIX)
channel.settimeout(10)
channel.connect("/tmp/ready")
assert channel.recv(1) == b"R"
for action in ("pause", "reload"):
    pending = post("check")
    assert channel.recv(1) == b"H"
    status = result(post(action))
    error = result(pending, 409)
    assert error["error"] == "check_unavailable", error
    assert channel.recv(1) == b"C"
    if action == "pause":
        assert status["paused"] is True
        assert result(post("resume"))["paused"] is False
    else:
        assert status["generation"] == 2, status
    assert result(post("check")) == {"ok": True, "network": "tcp"}
    print("CHECK_RECOVERED_" + action.upper(), flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, node_check.INIT, PEER, PROBE, timeout=55)
    expected = {"CHECK_CLOSED_PAUSE", "CHECK_CLOSED_RELOAD", "CHECK_RECOVERED_PAUSE",
                "CHECK_RECOVERED_RELOAD", "NODE_CHECK_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected))
