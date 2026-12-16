#!/usr/bin/env python3
"""A stalled subscription must not prevent an independent route from changing."""
import cache_failure
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "slow" { url "http://192.0.2.1:8088/slow"; interval-secs 1; }
    subscription "fast" { url "http://192.0.2.1:8088/fast"; interval-secs 1; }
    rule { network "tcp"; port "9090"; action "group:slow"; }
    default "group:fast"
}
"""

PEER = r"""
import json, socketserver, threading, time
from pathlib import Path

class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        assert self.client_address[0] == "192.0.2.2"
        method, target, version = self.rfile.readline().split()
        while self.rfile.readline() not in (b"", b"\r\n"):
            pass
        if method == b"CONNECT":
            self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
            assert self.rfile.read(1) == b"?"
            self.wfile.write(str(self.server.server_port).encode())
            return
        assert target in (b"/slow", b"/fast")
        if target == b"/slow" and Path("/tmp/change").exists():
            Path("/tmp/held").touch()
            end = time.monotonic() + 10
            while not Path("/tmp/release").exists():
                assert time.monotonic() < end
                time.sleep(.02)
            self.wfile.write(b"HTTP/1.1 503 Failed\r\nContent-Length: 0\r\n\r\n")
            return
        port = 3128 if target == b"/slow" else (3130 if Path("/tmp/held").exists() else 3129)
        body = json.dumps([dict(name="relay", protocol="http", host="192.0.2.1", port=port)]).encode()
        self.wfile.write(b"HTTP/1.1 200 OK\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
for port in (3128, 3129, 3130):
    server = socketserver.ThreadingTCPServer(("192.0.2.1", port), Handler)
    server.server_port = port
    threading.Thread(target=server.serve_forever, daemon=True).start()
socketserver.ThreadingTCPServer(("192.0.2.1", 8088), Handler).serve_forever()
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, time
from pathlib import Path

def check_route(port, expected):
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            with socket.create_connection(("10.13.0.200", port), timeout=2) as sock:
                sock.sendall(b"?")
                assert sock.makefile("rb").read(4) == str(expected).encode()
        finally:
            os.setns(gateway.fileno())

def wait_for(state, port):
    end = time.monotonic() + 7
    while time.monotonic() < end:
        _, raw = get("/api/v1/proxy/status", 200, True)
        feeds = {f["name"]: f for f in json.loads(raw)["subscriptions"]}
        if (feeds["slow"]["state"] == state and feeds["fast"]["state"] == "ready"
                and all(f["cached"] for f in feeds.values())):
            files = list(Path("/tmp/network.toml.subscriptions").glob("*.snapshot"))
            if len(files) == 2 and any(str(port).encode() in f.read_bytes() for f in files):
                slow, fast = feeds["slow"], feeds["fast"]
                assert fast["last_http_status"] is None and fast["last_error"] is None
                assert slow["last_http_status"] == (503 if state == "stale" else None)
                assert slow["last_error"] == ("download" if state == "stale" else None)
                assert slow["content_revision"] == slow["persisted_revision"] == 1
                assert fast["content_revision"] == fast["persisted_revision"] == (2 if port == 3130 else 1)
                check_route(9090, 3128)
                check_route(9091, port)
                return
        time.sleep(.05)
    raise AssertionError(feeds)

wait_for("ready", 3129)
Path("/tmp/change").touch()
wait_for("ready", 3130)
assert Path("/tmp/held").exists()
Path("/tmp/release").touch()
wait_for("stale", 3130)
print("FEEDS_ISOLATED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, cache_failure.INIT, PEER, PROBE)
    if {"FEEDS_ISOLATED", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("FEEDS_ISOLATED")
