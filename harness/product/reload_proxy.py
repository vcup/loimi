#!/usr/bin/env python3
"""KVM: a live LAN stream survives authenticated pause, resume and reload."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "http"; host "192.0.2.1"; port 3128; }
    default "node:edge"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /probe.py
kill "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
"""

PEER = r"""
import socketserver

class Echo(socketserver.StreamRequestHandler):
    def handle(self):
        assert self.client_address[0] == "192.0.2.2"
        assert self.rfile.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
        for line in self.rfile:
            if line == b"\r\n":
                break
        else:
            return
        self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
        for line in self.rfile:
            if line == b"half-close\n":
                import socket
                from pathlib import Path
                self.request.shutdown(socket.SHUT_WR)
                assert self.rfile.read() == b"after policy change"
                Path("/tmp/late-upload-ok").touch()
                return
            self.wfile.write(b"proxied:" + line)

# A bypassed connection must also make the negative check fail.
import threading

class Origin(socketserver.StreamRequestHandler):
    def handle(self):
        self.rfile.readline()
        self.wfile.write(b"direct path\n")

origin = socketserver.ThreadingTCPServer(("10.13.0.200", 9090), Origin)
threading.Thread(target=origin.serve_forever, daemon=True).start()
socketserver.ThreadingTCPServer(("192.0.2.1", 3128), Echo).serve_forever()
"""

API = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client
import json
import os
import socket
from pathlib import Path

def api(action, expected=200, authenticated=True, body=None):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    headers = {"Authorization": "Bearer " + TOKEN} if authenticated else {}
    method = "GET" if action == "status" else "POST"
    conn.request(method, "/api/v1/proxy/" + action, body=body, headers=headers)
    response = conn.getresponse()
    data = response.read()
    conn.close()
    assert response.status == expected, (action, response.status)
    if expected == 200:
        global last_tcp
        status = json.loads(data)
        last_tcp = status["last_tcp_end"]
        assert status["running"] is True and type(status["generation"]) is int
        assert type(status["paused"]) is bool
        check_traffic(status["traffic"])
        return status["generation"], status["paused"]

"""

PROBE = API + r"""
def check_traffic(actual):
    assert actual == expected_traffic, actual

def client():
    # Keep management requests on gateway loopback. Only LAN sockets change namespace.
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            return socket.create_connection(("10.13.0.200", 9090), timeout=3)
        finally:
            os.setns(gateway.fileno())

expected_traffic = dict(upload_bytes=0, download_bytes=0, udp_upload_packets=0, udp_download_packets=0,
                        udp_capacity_rejections=0, udp_queue_full_drops=0)

def echo(sock, message):
    expected_traffic["upload_bytes"] += len(message) + 1
    expected_traffic["download_bytes"] += len(b"proxied:") + len(message) + 1
    sock.sendall(message + b"\n")
    assert sock.makefile("rb").readline() == b"proxied:" + message + b"\n"

def rejected():
    try:
        with client() as sock:
            sock.sendall(b"must not reach upstream\n")
            assert sock.recv(1) == b""
    except ConnectionResetError:
        pass

config = Path("/wan.kdl")
original = config.read_text()
generation, paused = api("status")
assert generation == 1 and not paused
for action in ("reload", "pause", "resume"):
    api(action, 401, False)
api("reload", 400, body=b'{"path":"/control.kdl"}')
assert api("status") == (generation, False)
print("CONTROL_AUTH_OK", flush=True)

with client() as held:
    echo(held, b"before")
    assert api("pause")[1] is True
    rejected()
    echo(held, b"during pause")
    assert api("resume")[1] is False
    with client() as fresh:
        echo(fresh, b"after resume")
    print("PAUSE_RESUME_OK", flush=True)
    before = api("status")
    changed = original.replace('default "node:edge"', 'tcx-order "first"; default "node:edge"')
    assert changed != original
    config.write_text(changed)
    api("reload", 409)
    assert api("status") == before
    echo(held, b"tcx order unchanged")
    config.write_text(original.replace('default "node:edge"', 'default "node:missing"'))
    api("reload", 409)
    assert api("status") == before
    with client() as fresh:
        echo(fresh, b"last good config")
    print("RELOAD_ROLLBACK_OK", flush=True)
    config.write_text(original.replace('default "node:edge"', 'default "reject"'))
    assert api("reload") == (before[0] + 1, False)
    rejected()
    echo(held, b"after reload")
    config.write_text(original)
    assert api("reload") == (before[0] + 2, False)
    with client() as fresh:
        echo(fresh, b"restored")
    api("status")
    import time
    deadline = time.monotonic() + 4
    while last_tcp != dict(upload_bytes=9, flushed_upload_bytes=9, download_bytes=17, reason="completed"):
        assert time.monotonic() < deadline, last_tcp
        time.sleep(.05)
        api("status")
    print("RELOAD_SWITCH_OK", flush=True)

with client() as half:
    half.sendall(b"half-close\n")
    assert half.recv(1) == b""
    expected_traffic["upload_bytes"] += len(b"half-close\n")
    before = api("status")
    config.write_text(original.replace('default "node:edge"', 'default "reject"'))
    assert api("reload") == (before[0] + 1, False)
    rejected()
    half.sendall(b"after policy change")
    half.shutdown(socket.SHUT_WR)
    expected_traffic["upload_bytes"] += len(b"after policy change")
    deadline = time.monotonic() + 4
    while not Path("/tmp/late-upload-ok").exists():
        assert time.monotonic() < deadline
        time.sleep(.05)
    total = len(b"half-close\nafter policy change")
    while True:
        api("status")
        if last_tcp == dict(upload_bytes=total, flushed_upload_bytes=total, download_bytes=0, reason="unexpected_eof"):
            break
        assert time.monotonic() < deadline, last_tcp
        time.sleep(.05)
    print("HALF_RELOAD_OK", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"CONTROL_AUTH_OK", "PAUSE_RESUME_OK", "RELOAD_ROLLBACK_OK",
                "RELOAD_SWITCH_OK", "HALF_RELOAD_OK", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("\n".join(line for line in lines if line in required))
