#!/usr/bin/env python3
"""Check subscription status, refresh errors and guest console for synthetic secrets."""
import base64

import wan_smoke as wan

PATH = "/scopeToken94?key=scopeQuery87"
PASSWORD = "scopePassword36"
INVALID = "scopeInvalid58"
AUTH = base64.b64encode(f"fixture:{PASSWORD}".encode()).decode()
MARKERS = ("private-marker.test", "scopeToken94", "scopeQuery87", PASSWORD, INVALID, AUTH)

CONFIG = wan.CONFIG + f'''proxy {{
    subscription "feed" {{ url "http://private-marker.test:8088{PATH}"; interval-secs 2; }}
    default "group:feed"
}}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py wait
echo 192.0.2.1 private-marker.test >>/etc/hosts
RUST_LOG=trace,reqwest::connect=debug loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py status
wait "$observer"
kill -TERM "$pid"
wait "$pid"
"""

PEER = f"path, password, invalid = {PATH!r}, {PASSWORD!r}, {INVALID!r}\n" + r"""
import json, socket
from pathlib import Path

with socket.create_server(("192.0.2.1", 8088)) as server:
    server.settimeout(12)
    Path("/tmp/listening").touch()
    for name, port in [("relay", 3128), (invalid, 0), (invalid, None)]:
        conn, addr = server.accept()
        with conn, conn.makefile("rb") as request:
            assert addr[0] == "192.0.2.2"
            assert request.readline().split()[:2] == [b"GET", path.encode()]
            while request.readline() not in (b"", b"\r\n"):
                pass
            if port is None:
                conn.sendall(f"HTTP/1.1 503 {invalid}\r\nX-Private: {password}\r\nConnection: close\r\n\r\n{invalid}".encode())
                continue
            node = dict(name=name, protocol="http", host="192.0.2.1", port=port,
                        username="fixture", password=password)
            body = json.dumps([node]).encode()
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
"""

PROBE = f"token, markers = {wan.TOKEN!r}, {MARKERS!r}\n" + r"""
import http.client, json, sys, time
from pathlib import Path

deadline = time.monotonic() + 14
if sys.argv[1] == "wait":
    while not Path("/tmp/listening").exists():
        assert time.monotonic() < deadline
        time.sleep(.05)
    sys.exit(0)

for attempt, state in enumerate(("ready", "stale", "stale"), 1):
    while time.monotonic() < deadline:
        time.sleep(.1)
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        try:
            conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + token})
        except ConnectionRefusedError:
            conn.close()
            continue
        response = conn.getresponse()
        raw = response.read().decode()
        conn.close()
        assert response.status == 200
        status = json.loads(raw)
        assert not any(m in raw or m in str(status) for m in markers), "secret in status"
        feed, = status["subscriptions"]
        if feed["refresh_attempts"] != attempt or feed["state"] != state:
            continue
        assert feed["nodes"] == 1
        assert feed["last_refresh"]["published"] is (attempt == 1)
        assert feed["last_http_status"] == (503 if attempt == 3 else None)
        if attempt == 3:
            assert feed["last_error"] == "download"
            print("HTTP_STATUS_SAFE", flush=True)
        if attempt == 2:
            assert feed["last_error"] and feed["last_refresh"]["rejected_nodes"] == 1
        print("CLEAN", state, flush=True)
        break
    else:
        raise AssertionError(state)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if any(marker in line for line in lines for marker in MARKERS):
        for line in lines:
            if any(m in line for m in MARKERS):
                for m in MARKERS:
                    line = line.replace(m, "<redacted>")
                print(line[:180])
        raise SystemExit("secret in guest console")
    if not {"CLEAN ready", "CLEAN stale", "HTTP_STATUS_SAFE", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-20:]))
    print("SECRET_SCOPE_OK ready stale rejected=1 console=clean")
