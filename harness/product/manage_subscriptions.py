#!/usr/bin/env python3
"""KVM: authenticated subscription edits require local opt-in and explicit reload."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    default "reject"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
for mode in denied enabled; do
    loimi serve --config /wan.kdl --start-lan &
    pid=$!
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    python3 /probe.py "$mode"
    kill -TERM "$pid"
    wait "$pid"
    python3 /tcx.py lan0 ingress 0
done
"""

PEER = r"""
import socket
from pathlib import Path

with socket.create_server(("192.0.2.1", 8088)) as server:
    Path("/tmp/listening").touch()
    while True:
        with server.accept()[0] as conn:
            req = conn.makefile("rb")
            assert req.readline().split()[:2] == [b"GET", b"/private-test-url"]
            assert conn.getpeername()[0] == "192.0.2.2"
            while req.readline() not in (b"", b"\r\n"):
                pass
            body = b'[{"name":"test-node","protocol":"socks5","host":"192.0.2.1","port":1080}]'
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
            Path("/tmp/downloaded").touch()
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client
import json
import sys
import time
from pathlib import Path

config = Path("/wan.kdl")
fragment = 'subscription "feed" { url "http://192.0.2.1:8088/private-test-url"; interval-secs 3600; }'

def call(action, payload=None, expected=200, auth=True):
    headers = {"Content-Type": "application/json"}
    if auth:
        headers["Authorization"] = "Bearer " + TOKEN
    method = "GET" if action in ("subscriptions", "status") else "POST"
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    body = json.dumps(payload) if payload is not None else None
    conn.request(method, "/api/v1/proxy/" + action, body=body, headers=headers)
    response = conn.getresponse()
    raw = response.read()
    conn.close()
    assert response.status == expected, (action, response.status, expected)
    assert TOKEN.encode() not in raw and b"private-test-url" not in raw and b":8088" not in raw
    if expected == 200:
        data = json.loads(raw)
        assert data["schema_version"] == 1
        if action.startswith("subscriptions"):
            assert set(data) == {"schema_version", "revision", "subscriptions"}
            assert isinstance(data["revision"], str) and data["revision"]
        return data

def edit(action, revision, expected=200, auth=True):
    body = {"name": "feed", "expected_revision": revision}
    if action == "put":
        body["fragment"] = fragment
    return call("subscriptions/" + action, body, expected, auth)

def denied(code, revision):
    before = config.read_bytes()
    call("subscriptions", expected=code, auth=code != 401)
    for action in ("put", "delete"):
        edit(action, revision, code, auth=code != 401)
    assert config.read_bytes() == before

def runtime(generation, names):
    current = call("status")
    assert current["generation"] == generation
    assert [item["name"] for item in current["subscriptions"]] == names
    return current

deadline = time.monotonic() + 4
while not Path("/tmp/listening").exists():
    assert time.monotonic() < deadline
    time.sleep(.05)
runtime(1, [])
if sys.argv[1] == "denied":
    denied(403, "0" * 64)
    config.write_text(config.read_text().replace("proxy {", "proxy {\n    manage-subscriptions #true"))
    assert call("reload")["generation"] == 2
    denied(403, "0" * 64)
    print("MANAGEMENT_NO_ESCALATION", flush=True)
    sys.exit(0)
initial = call("subscriptions")
assert initial["subscriptions"] == []
denied(401, initial["revision"])
before = config.read_bytes()
call("subscriptions/put", {"name": "feed", "expected_revision": initial["revision"],
                           "fragment": fragment + "\nmanage-subscriptions #false"}, 400)
assert config.read_bytes() == before
print("MANAGEMENT_AUTH_OK", flush=True)

added = edit("put", initial["revision"])
assert added["subscriptions"] == ["feed"] and added["revision"] != initial["revision"]
assert call("subscriptions") == added
saved = config.read_bytes()
assert b"private-test-url" in saved
for action in ("put", "delete"):
    edit(action, initial["revision"], 409)
assert saved == config.read_bytes()
runtime(1, [])
assert not Path("/tmp/downloaded").exists()
print("MANAGEMENT_CAS_OK", flush=True)

assert call("reload")["generation"] == 2
deadline = time.monotonic() + 5
while runtime(2, ["feed"])["nodes"] != 1 or not Path("/tmp/downloaded").exists():
    assert time.monotonic() < deadline
    time.sleep(.05)
deleted = edit("delete", added["revision"])
assert deleted["subscriptions"] == [] and deleted == call("subscriptions")
assert deleted["revision"] != added["revision"] and b"private-test-url" not in config.read_bytes()
assert runtime(2, ["feed"])["nodes"] == 1
assert call("reload")["generation"] == 3
assert runtime(3, [])["nodes"] == 0
print("MANAGEMENT_RELOAD_OK", flush=True)

text = config.read_text()
assert "manage-subscriptions #true" in text and TOKEN in text
config.write_text(text.replace(TOKEN, TOKEN + "-rotated"))
denied(403, deleted["revision"])
config.write_text(text.replace("manage-subscriptions #true", "manage-subscriptions #false"))
denied(403, deleted["revision"])
assert call("reload")["generation"] == 4
denied(403, deleted["revision"])
print("MANAGEMENT_REVOKED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"MANAGEMENT_NO_ESCALATION", "MANAGEMENT_AUTH_OK", "MANAGEMENT_CAS_OK", "MANAGEMENT_RELOAD_OK",
                "MANAGEMENT_REVOKED", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
