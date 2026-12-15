#!/usr/bin/env python3
"""KVM: fixed affinity across round-robin dials, reload and path removal."""
import reload_proxy as fixture
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    strict-affinity-secs 6
    node "first" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "second" { protocol "http"; host "192.0.2.1"; port 3129; }
    group "pool" { strategy "round-robin"; member "first"; member "second"; }
    default "group:pool"
}
'''

PEER = r"""
import socketserver, threading

class Echo(socketserver.StreamRequestHandler):
    def handle(self):
        assert self.client_address[0] == "192.0.2.2"
        assert self.rfile.readline().startswith(b"CONNECT 10.13.0.200:")
        while self.rfile.readline() not in (b"", b"\r\n"):
            pass
        self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
        for line in self.rfile:
            self.wfile.write(str(self.server.server_address[1]).encode() + line)

servers = [socketserver.ThreadingTCPServer(("192.0.2.1", p), Echo) for p in (3128, 3129)]
threading.Thread(target=servers[0].serve_forever, daemon=True).start()
servers[1].serve_forever()
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, os, socket, time
from pathlib import Path

def reload(generation):
    os.setns(gateway.fileno())
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200, response.status
    assert json.loads(response.read())["generation"] == generation
    conn.close()
    os.setns(lan.fileno())

def dial(port):
    return socket.create_connection(("10.13.0.200", port), timeout=3)

def echo(conn, payload):
    conn.sendall(payload + b"\n")
    reply = conn.makefile("rb").readline()
    assert reply[4:] == payload + b"\n", reply
    return int(reply[:4])

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    start = time.monotonic()
    with dial(9090) as held:
        chosen = echo(held, b"initial")
        assert chosen in (3128, 3129)
        bound = time.monotonic()
        with dial(9091) as fresh:
            assert echo(fresh, b"again") == chosen
        reload(2)
        with dial(9092) as fresh:
            assert echo(fresh, b"reload") == chosen
        print("AFFINITY_BOUND", chosen, flush=True)
        removed = "first" if chosen == 3128 else "second"
        config = Path("/wan.kdl")
        text = config.read_text().replace(f' member "{removed}";', "")
        config.write_text("\n".join(line for line in text.splitlines() if f'node "{removed}"' not in line) + "\n")
        reload(3)
        try:
            with dial(9093) as stale:
                stale.sendall(b"blocked\n")
                assert stale.recv(1) == b""
        except (ConnectionResetError, ConnectionRefusedError):
            pass
        assert time.monotonic() < start + 6
        assert echo(held, b"after reload") == chosen
        print("AFFINITY_CONFLICT", flush=True)
        time.sleep(max(0, bound + 6.25 - time.monotonic()))
        with dial(9094) as fresh:
            remaining = echo(fresh, b"expired")
            assert {chosen, remaining} == {3128, 3129}
        assert echo(held, b"after expiry") == chosen
        print("AFFINITY_EXPIRED", remaining, flush=True)
        print("AFFINITY_HELD", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, fixture.INIT, PEER, PROBE)
    if not {"AFFINITY_CONFLICT", "AFFINITY_HELD", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line.startswith(("AFFINITY_", "LOIMI_VM_RESULT="))))
