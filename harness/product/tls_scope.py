#!/usr/bin/env python3
import secret_scope as fixture
import wan_smoke as wan

PEER = r"""
import socket
from pathlib import Path
with socket.create_server(("192.0.2.1", 8088)) as server:
    server.settimeout(12)
    Path("/tmp/listening").touch()
    conn, _ = server.accept()
    with conn:
        conn.settimeout(4)
        size = int.from_bytes(conn.recv(5, socket.MSG_WAITALL)[3:], "big")
        assert b"private-marker.test" in conn.recv(size, socket.MSG_WAITALL)
        print("HELLO_OK", flush=True)
"""
PROBE = fixture.PROBE.split("for attempt, state")[0] + r"""
while time.monotonic() < deadline:
    time.sleep(.1)
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
    try:
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + token})
    except ConnectionRefusedError:
        continue
    raw = conn.getresponse().read().decode()
    assert not any(m in raw for m in markers)
    if json.loads(raw)["subscriptions"][0]["last_error"]:
        print("STATUS_OK", flush=True)
        break
"""

if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG.replace("http://", "https://"), fixture.INIT, PEER, PROBE)
    if any(m in line for m in fixture.MARKERS for line in lines):
        raise SystemExit("TLS secret in guest console")
    assert {"HELLO_OK", "STATUS_OK", "LOIMI_VM_RESULT=0"}.issubset(lines), lines[-10:]
    print("TLS_SCOPE_OK")
