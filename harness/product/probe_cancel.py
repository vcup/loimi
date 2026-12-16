#!/usr/bin/env python3
"""KVM: publishing a feed cancels outstanding probes without recording failures."""
import probe_fairness as base
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "ok" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "held" { protocol "http"; host "192.0.2.1"; port 3129; }
    subscription "feed" { url "http://192.0.2.1:8088/main"; interval-secs 3600; }
    probe-http "10.13.0.200:80"
    default "node:ok"
}
'''

PEER = r"""
import select, socket, time
from pathlib import Path
def request(listener, prefix):
    listener.settimeout(8)
    conn, peer = listener.accept()
    assert peer[0] == "192.0.2.2"
    conn.settimeout(5)
    headers(conn, prefix)
    return conn

def headers(conn, prefix):
    with conn.makefile("rb") as stream:
        assert stream.readline().startswith(prefix)
        while stream.readline() not in (b"", b"\r\n"):
            pass

ok, held, feed = [socket.create_server(("192.0.2.1", p)) for p in (3128, 3129, 8088)]
Path("/tmp/ready").touch()
connect = b"CONNECT 10.13.0.200:80 "
with request(feed, b"GET /main ") as sub, request(held, connect) as pending:
    with request(ok, connect) as probe:
        probe.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        headers(probe, b"GET / HTTP/1.1")
        probe.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
    deadline = time.monotonic() + 4
    while not Path("/tmp/observed").exists():
        assert time.monotonic() < deadline
        time.sleep(.02)
    assert not select.select([pending], [], [], 0)[0]
    body = b"http://192.0.2.1:3130#added" if publish else b"[]"
    sub.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
    if publish:
        assert pending.recv(1) == b""
    else:
        while not Path("/tmp/rejected").exists():
            assert time.monotonic() < deadline
            time.sleep(.02)
        pending.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        headers(pending, b"GET / HTTP/1.1")
        pending.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
    Path("/tmp/finished").touch()
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import time
from pathlib import Path
for after in (False, True):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        time.sleep(.05)
        try:
            status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
        except ConnectionRefusedError:
            continue
        feed, = status["subscriptions"]
        if not status["probe_success"]:
            continue
        if after:
            if not publish and feed["last_error"]:
                Path("/tmp/rejected").touch()
            if not Path("/tmp/finished").exists() or (publish and not feed["cached"]):
                continue
            if not publish and status["probe_success"] != 2:
                continue
        assert status["probe_success"] == (2 if after and not publish else 1)
        assert status["probe_failure"] == 0
        assert status["generation"] == 1 and feed["content_revision"] == int(after and publish)
        if not after:
            Path("/tmp/observed").touch()
        break
    else:
        raise AssertionError(after)
print("CANCEL_UNCOUNTED" if publish else "REJECT_KEPT_PROBE", flush=True)
"""

def run(publish):
    setup = f"publish = {publish!r}\n"
    lines = wan.run_vm(CONFIG, base.INIT.replace("! -S", "! -f"), setup + PEER, setup + PROBE)
    expected = "CANCEL_UNCOUNTED" if publish else "REJECT_KEPT_PROBE"
    if not {expected, "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print(expected)


if __name__ == "__main__":
    run(True)
    run(False)
