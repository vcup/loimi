#!/usr/bin/env python3
"""KVM: a late first reply cannot overwrite a newer TCP health observation."""
from partial_close import CONFIG
from late_stream import INIT
import wan_smoke as wan

PEER = r"""
import select, socket, time
from pathlib import Path
first, backup, origin = watch = [socket.create_server(addr) for addr in [
    ("192.0.2.1", 3128), ("192.0.2.1", 3129), ("10.13.0.200", 9090)]]

def accept(listener, tag):
    assert select.select(watch, [], [], 10)[0] == [listener]
    conn, peer = listener.accept()
    assert peer[0] == "192.0.2.2"
    conn.settimeout(5)
    with conn.makefile("rb") as stream:
        assert stream.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read() == tag
    return conn

with accept(first, b"old") as old:
    Path("/tmp/old-ready").touch()
    with accept(first, b"new") as new:
        if newer_ok:
            new.sendall(b"new")
        new.shutdown(socket.SHUT_WR)
    deadline = time.monotonic() + 5
    while not Path("/tmp/new-done").exists():
        assert time.monotonic() < deadline
        time.sleep(.02)
    if not newer_ok:
        old.sendall(b"old")
    old.shutdown(socket.SHUT_WR)
with accept(first if newer_ok else backup, b"next") as next_conn:
    next_conn.sendall(str(next_conn.getsockname()[1]).encode())
assert not select.select(watch, [], [], .25)[0]
print("HEALTH_ORDER_OK", flush=True)
"""

PROBE = r"""
import socket, time
from pathlib import Path

def send(tag):
    conn = socket.create_connection(("10.13.0.200", 9090), timeout=7)
    conn.sendall(tag)
    conn.shutdown(socket.SHUT_WR)
    return conn

with send(b"old") as old:
    deadline = time.monotonic() + 5
    while not Path("/tmp/old-ready").exists():
        assert time.monotonic() < deadline
        time.sleep(.02)
    with send(b"new") as new:
        assert new.makefile("rb").read() == (b"new" if newer_ok else b"")
    Path("/tmp/new-done").touch()
    assert old.makefile("rb").read() == (b"" if newer_ok else b"old")
with send(b"next") as conn:
    assert conn.makefile("rb").read() == (b"3128" if newer_ok else b"3129")
print("NEXT_ROUTE_OK", flush=True)
"""

if __name__ == "__main__":
    init = INIT.replace("/peer.py &", "/peer.py &\nobserver=$!").replace('kill "$pid"', 'wait "$observer"\nkill "$pid"')
    for newer_ok in (True, False):
        setup = f"newer_ok = {newer_ok!r}\n"
        lines = wan.run_vm(CONFIG, init, setup + PEER, setup + PROBE)
        if not {"NEXT_ROUTE_OK", "HEALTH_ORDER_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("HEALTH_ORDER_OK newer_ok", newer_ok, flush=True)
