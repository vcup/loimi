#!/usr/bin/env python3
"""KVM: a delayed subscription must not replace a reloaded feed or its cache."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    subscription "remote" { url "http://192.0.2.1:8088/old"; interval-secs 3600; }
    default "group:remote"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
python3 /probe.py listen
for mode in race restart; do
    loimi serve --config /wan.kdl --start-lan &
    pid=$!
    if [ "$mode" = race ]; then
        ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    fi
    python3 /probe.py "$mode"
    kill -TERM "$pid"
    wait "$pid"
    python3 /tcx.py lan0 ingress 0
done
"""

SYNC = r"""
from pathlib import Path
import time

def wait_for(name):
    end = time.monotonic() + 8
    while not Path("/tmp", name).exists():
        assert time.monotonic() < end, name
        time.sleep(.02)
"""

PEER = SYNC + r"""
import socketserver, threading, json

class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline().split()
        while self.rfile.readline() not in (b"", b"\r\n"):
            pass
        if line[0] == b"CONNECT":
            assert line[1] == b"10.13.0.200:9101"
            self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
            assert self.rfile.read(1) == b"?"
            self.wfile.write(b"new" if self.server.server_address[1] == 3128 else b"old")
            return
        assert line[0] == b"GET" and line[1] in (b"/old", b"/middle", b"/nodes", b"/rules")
        held = {b"/old": "main", b"/nodes": "provider", b"/rules": "rules"}.get(line[1])
        if held:
            rules_only = Path("/tmp/rules-only").exists()
            try:
                Path("/tmp/requested-" + held).touch(exist_ok=False)
            except FileExistsError:
                Path("/tmp/unexpected-fetch").touch()
            if Path("/tmp/revoked").exists() or (held == "rules") != rules_only:
                Path("/tmp/unexpected-fetch").touch()
        if Path("/tmp/offline").exists():
            self.wfile.write(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n")
            Path("/tmp/refused").touch()
            return
        body = json.dumps([dict(name="edge", protocol="http", host="192.0.2.1",
                                port=3129 if held else 3128)]).encode()
        if line[1] == b"/middle":
            body = b"proxy-providers:\n  pool: {type: http, url: http://192.0.2.1:8088/nodes}\n"
            body += b"rule-providers:\n  ports: {type: http, behavior: classical, format: text, url: http://192.0.2.1:8088/rules}\n"
            body += b"proxies:\n  - {name: edge, type: http, server: 192.0.2.1, port: 3128}\n"
        elif line[1] == b"/rules":
            body = b"DST-PORT,9101\n"
        elif line[1] == b"/nodes":
            body = b"proxies:\n  - {name: retired, type: http, server: 192.0.2.1, port: 3129}\n"
        self.wfile.write(b"HTTP/1.1 200 OK\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body[:1])
        if held:
            Path("/tmp/held-" + held).touch()
            wait_for("release-" + held)
        try:
            self.wfile.write(body[1:])
        except (BrokenPipeError, ConnectionResetError):
            assert held  # Cancelling the previous download is also safe.
        if held:
            Path("/tmp/released-" + held).touch()

for port in (3128, 3129, 8088):
    server = socketserver.ThreadingTCPServer(("192.0.2.1", port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
Path("/tmp/listen").touch()
threading.Event().wait()
"""

PROBE = SYNC + f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, os, socket, sys

def api(action="status"):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
    conn.request("GET" if action == "status" else "POST", "/api/v1/proxy/" + action,
                 headers={"Authorization": "Bearer " + TOKEN})
    res = conn.getresponse()
    assert res.status == 200, res.status
    data = json.loads(res.read())
    conn.close()
    return data

def check(generation, state):
    end = time.monotonic() + 4
    while True:
        data = api()
        assert data["generation"] == generation
        feed, = data["subscriptions"]
        if feed["state"] == state and feed["cached"] and data["nodes"] == 1:
            assert feed["content_revision"] == feed["persisted_revision"] == 1
            if generation == 4:
                assert feed["refresh_attempts"] == 1
                assert feed["last_refresh"] == dict(candidate_nodes=1, parsed_nodes=1, rejected_nodes=0,
                                                    published=True, persisted=True)
            break
        assert time.monotonic() < end, feed["state"]
        time.sleep(.05)
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            with socket.create_connection(("10.13.0.200", 9101), timeout=3) as sock:
                sock.sendall(b"?")
                assert sock.makefile("rb").read(3) == b"new"
        finally:
            os.setns(gateway.fileno())

mode = sys.argv[1]
if mode == "listen":
    wait_for(mode)
elif mode == "race":
    wait_for("held-main")
    assert api()["nodes"] == 0
    config = Path("/wan.kdl")
    original = config.read_text()
    config.write_text(original.replace('8088/old"',
        '8088/middle"; node-provider-url "http://192.0.2.1:8088/nodes"'))
    assert api("reload")["generation"] == 2
    wait_for("held-provider")
    assert api()["nodes"] == 0
    Path("/tmp/rules-only").touch()
    config.write_text(original.replace('8088/old"',
        '8088/middle"; provider-url "http://192.0.2.1:8088/rules"'))
    assert api("reload")["generation"] == 3
    wait_for("held-rules")
    assert api()["nodes"] == 0
    Path("/tmp/revoked").touch()
    config.write_text(original.replace("8088/old", "8088/middle"))
    assert api("reload")["generation"] == 4
    check(4, "ready")
    directory = Path("/tmp/network.toml.subscriptions")
    snapshot, = directory.glob("*.snapshot")
    baseline = snapshot.read_bytes()
    assert b"DST-PORT,9101" not in baseline and b"retired" not in baseline
    for name in ("rules", "provider", "main"):
        Path("/tmp/release-" + name).touch()
        wait_for("released-" + name)
        check(4, "ready")
    for _ in range(5):
        time.sleep(.1)
        check(4, "ready")
        assert list(directory.glob("*.snapshot")) == [snapshot]
        assert snapshot.read_bytes() == baseline
    Path("/tmp/offline").touch()
    print("OLD_REFRESH_DISCARDED", flush=True)
else:
    wait_for("refused")
    check(1, "stale")
    assert not Path("/tmp/unexpected-fetch").exists()
    print("NEW_CACHE_RESTORED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"OLD_REFRESH_DISCARDED", "NEW_CACHE_RESTORED", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
