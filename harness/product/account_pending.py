#!/usr/bin/env python3
"""KVM: a subscription expires while its HTTP CONNECT is pending."""
import account_proxy as fixture
import wan_smoke as wan

PEER = r"""
import json, socket, time
from pathlib import Path

with socket.create_server(("192.0.2.1", 8088)) as feed, socket.create_server(("192.0.2.1", 3128)) as proxy:
    feed.settimeout(10)
    proxy.settimeout(8)
    Path("/tmp/listening").touch()
    conn, _ = feed.accept()
    with conn, conn.makefile("rb") as request:
        assert request.readline().startswith(b"GET /nodes ")
        while request.readline() not in (b"", b"\r\n"):
            pass
        body = json.dumps([dict(name="edge", protocol="http", host="192.0.2.1", port=3128)]).encode()
        expiry = int(time.time()) + 4
        conn.sendall(f"HTTP/1.1 200 OK\r\nSubscription-Userinfo: expire={expiry}\r\n"
                     f"Connection: close\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body)
    Path("/tmp/published").touch()
    conn, addr = proxy.accept()
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(6)
        assert addr[0] == "192.0.2.2"
        assert stream.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
        for line in stream:
            if line == b"\r\n":
                break
        else:
            raise AssertionError("incomplete CONNECT")
        assert time.time() < expiry
        time.sleep(max(0, expiry + .1 - time.time()))
        assert time.time() >= expiry
        print("EXPIRED_DURING_CONNECT", flush=True)
        try:
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            data = stream.read(1)
        except ConnectionResetError:
            data = b""
        if enforce:
            assert not data, "expired proxy received application data"
            print("EXPIRED_NO_PAYLOAD", flush=True)
        else:
            assert data == b"?"
            conn.sendall(b"!")
            print("EXPIRED_ALLOWED", flush=True)
"""

PROBE = r"""
import socket, time
from pathlib import Path

deadline = time.monotonic() + 6
while not Path("/tmp/published").exists():
    assert time.monotonic() < deadline
    time.sleep(.01)
time.sleep(.15)
with socket.create_connection(("10.13.0.200", 9090), timeout=7) as client:
    client.sendall(b"?")
    try:
        reply = client.recv(1)
    except ConnectionResetError:
        reply = b""
    assert reply == (b"" if enforce else b"!")
"""

INIT = fixture.INIT.replace("observer=$!", "observer=$!\nwhile [ ! -f /tmp/listening ]; do sleep .1; done")

if __name__ == "__main__":
    for enforce in (False, True):
        config = fixture.CONFIG.replace("interval-secs 1;", "interval-secs 3600;")
        config = config.replace("enforce-account #true", "enforce-account #" + str(enforce).lower())
        flag = f"enforce = {enforce}\n"
        lines = wan.run_vm(config, INIT, flag + PEER, flag + PROBE)
        marker = "EXPIRED_NO_PAYLOAD" if enforce else "EXPIRED_ALLOWED"
        required = {marker, "EXPIRED_DURING_CONNECT", "LOIMI_VM_RESULT=0"}
        if required.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("\n".join(line for line in lines if line in required))
