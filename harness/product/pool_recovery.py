#!/usr/bin/env python3
"""EG-03: two SOCKS peers recover before the TCP and UDP cooldowns expire."""
import reload_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "a" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    node "b" { protocol "socks5"; host "192.0.2.1"; port 1081; }
    group "pool" { strategy "round-robin"; member "a"; member "b"; }
    default "group:pool"
}
'''

PEER = r"""
import socket, socketserver, threading
from pathlib import Path

class Peer(socketserver.StreamRequestHandler):
    def handle(self):
        assert self.client_address[0] == "192.0.2.2"
        port = self.server.server_address[1]
        assert self.rfile.read(3) == bytes([5, 1, 0])
        self.wfile.write(bytes([5, 0]))
        request = self.rfile.read(10)
        cmd = request[1]
        assert cmd in (1, 3)
        with open("/tmp/dials", "a") as log:
            print(cmd, port, file=log)
        if not Path("/tmp/up").exists():
            self.wfile.write(bytes([5, 1, 0, 1]) + bytes(6))
            return
        with socket.socket(type=socket.SOCK_DGRAM) as relay:
            relay.bind(("192.0.2.1", 0))
            relay.settimeout(4)
            self.wfile.write(bytes([5, 0, 0, 1, 192, 0, 2, 1]) + relay.getsockname()[1].to_bytes(2, "big"))
            if cmd == 1:
                assert request[4:] == bytes([10, 13, 0, 200, 35, 130])
                self.wfile.write(self.rfile.read(4))
            else:
                packet, addr = relay.recvfrom(1024)
                assert packet[3:10] == bytes([1, 10, 13, 0, 200, 35, 130])
                relay.sendto(packet, addr)
                self.rfile.read(1)

servers = [socketserver.ThreadingTCPServer(("192.0.2.1", p), Peer) for p in (1080, 1081)]
for server in servers:
    threading.Thread(target=server.serve_forever, daemon=True).start()
Path("/tmp/dials").touch()
threading.Event().wait()
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, time
from pathlib import Path

def count():
    return json.loads(get("/api/v1/proxy/status", 200, True)[1])["no_alive"]

def attempt(cmd, success=False):
    os.setns(lan.fileno())
    try:
        with socket.socket(type=socket.SOCK_STREAM if cmd == 1 else socket.SOCK_DGRAM) as s:
            s.settimeout(3 if success or cmd == 1 else 1)
            s.connect(("10.13.0.200", 9090))
            s.sendall(b"ping")
            if success:
                assert s.recv(4, socket.MSG_WAITALL if cmd == 1 else 0) == b"ping"
            elif cmd == 1:
                assert s.recv(1) == b""
            else:
                s.recv(16)
                raise AssertionError("unexpected UDP response")
    except (ConnectionResetError, ConnectionRefusedError):
        if success:
            raise
    except TimeoutError:
        if success or cmd == 1:
            raise
    finally:
        os.setns(gateway.fileno())

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    log = Path("/tmp/dials")
    start = time.monotonic()
    assert count() == 0 and log.exists()
    attempt(1)
    attempt(3)
    failed = log.read_text().splitlines()
    assert sorted(failed) == ["1 1080", "1 1081", "3 1080", "3 1081"], failed
    assert count() == 0
    # Both members are cooling. The bounded recovery attempt still dials up to
    # two candidates (earliest cooldown expiry first) for every request; both
    # fail and the request is counted as no_alive. Retries extend the cooldown.
    for delay in (0, 26):
        time.sleep(max(0, start + delay - time.monotonic()))
        for cmd in (1, 3):
            before = count()
            attempt(cmd)
            after = count()
            assert after == before + 1, (cmd, before, after)
            failed += [f"{cmd} 1080", f"{cmd} 1081"]
            assert log.read_text().splitlines() == failed, (log.read_text(), failed)
            print("POOL_REJECT", cmd, after, round(time.monotonic()-start, 2), flush=True)
    assert time.monotonic() < start + 30
    cooled = time.monotonic()
    # Only the peer's recovery lets the next cooled attempt succeed; the
    # cooldown was extended by the last failed bounded attempt.
    Path("/tmp/up").touch()
    for cmd in (1, 3):
        attempt(cmd, True)
    recovered = log.read_text().splitlines()[len(failed):]
    assert [row.split()[0] for row in recovered] == ["1", "3"], recovered
    assert count() == 4
    print("POOL_RECOVERED", recovered, count(), round(time.monotonic()-start, 2), flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, reload_proxy.INIT, PEER, PROBE, timeout=80)
    if "LOIMI_VM_RESULT=0" not in lines or not any(s.startswith("POOL_RECOVERED") for s in lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(s for s in lines if s.startswith(("POOL_", "LOIMI_VM_RESULT="))))
