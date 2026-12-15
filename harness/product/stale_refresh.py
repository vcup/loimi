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
        assert line[0] == b"GET" and line[1] in (b"/old", b"/new")
        old = line[1] == b"/old"
        if Path("/tmp/offline").exists():
            self.wfile.write(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n")
            Path("/tmp/refused").touch()
            return
        body = json.dumps([dict(name="edge", protocol="http", host="192.0.2.1",
                                port=3129 if old else 3128)]).encode()
        self.wfile.write(b"HTTP/1.1 200 OK\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body[:1])
        if old:
            Path("/tmp/held").touch()
            wait_for("release")
        try:
            self.wfile.write(body[1:])
        except (BrokenPipeError, ConnectionResetError):
            assert old  # Cancelling the previous download is also safe.
        if old:
            Path("/tmp/released").touch()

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
    wait_for("held")
    assert api()["nodes"] == 0
    config = Path("/wan.kdl")
    config.write_text(config.read_text().replace("8088/old", "8088/new"))
    assert api("reload")["generation"] == 2
    check(2, "ready")
    Path("/tmp/release").touch()
    wait_for("released")
    for _ in range(5):
        time.sleep(.1)
        check(2, "ready")
    Path("/tmp/offline").touch()
    print("OLD_REFRESH_DISCARDED", flush=True)
else:
    wait_for("refused")
    check(1, "stale")
    print("NEW_CACHE_RESTORED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"OLD_REFRESH_DISCARDED", "NEW_CACHE_RESTORED", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
