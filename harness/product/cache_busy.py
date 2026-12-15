#!/usr/bin/env python3
"""KVM: a blocked subscription snapshot must not stall LAN TCP forwarding."""
import cache_failure as fixture
import wan_smoke as wan

PEER = r"""
import json, socket, threading
from pathlib import Path

def echo(conn):
    with conn, conn.makefile("rb") as reader:
        assert reader.readline().startswith(b"CONNECT 10.13.0.200:")
        while reader.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        for line in reader:
            conn.sendall(b"echo:" + line)

def accept():
    with socket.create_server(("192.0.2.1", 3128)) as server:
        while True:
            conn, peer = server.accept()
            assert peer[0] == "192.0.2.2"
            threading.Thread(target=echo, args=(conn,), daemon=True).start()

threading.Thread(target=accept, daemon=True).start()
with socket.create_server(("192.0.2.1", 8088)) as feed:
    while True:
        with feed.accept()[0] as conn, conn.makefile("rb") as reader:
            assert reader.readline().startswith(b"GET /private ")
            while reader.readline() not in (b"", b"\r\n"):
                pass
            count = 2 if Path("/tmp/updated").exists() else 1
            body = json.dumps([dict(name=f"relay-{i}", protocol="http", host="192.0.2.1", port=3128)
                               for i in range(count)]).encode()
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
            if count == 2:
                Path("/tmp/served").touch()
"""

PROBE = fixture.PROBE.split("os.chmod(directory")[0] + r"""
import fcntl, socket
from pathlib import Path

def dial(port):
    return socket.create_connection(("10.13.0.200", port), timeout=3)

def echo(conn, label):
    conn.sendall(label + b"\n")
    assert conn.makefile("rb").readline() == b"echo:" + label + b"\n", label
    print("ECHO", label.decode(), flush=True)

def blocked():
    os.setns(gateway.fileno())
    try:
        _, raw = get("/api/v1/proxy/status", 200, True)
        feed, = json.loads(raw)["subscriptions"]
        return (feed["state"] == "persisting" and not feed["cached"] and feed["nodes"] == 2
                and feed["content_revision"] == 2 and feed["persisted_revision"] == 1)
    finally:
        os.setns(client.fileno())

assert b"relay-1" not in original
fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as client:
    os.setns(client.fileno())
    with dial(9090) as held:
        echo(held, b"before")
        fcntl.flock(fd, fcntl.LOCK_EX)
        try:
            Path("/tmp/updated").touch()
            deadline = time.monotonic() + 8
            while not (Path("/tmp/served").exists() and blocked()):
                assert time.monotonic() < deadline, Path("/proc/locks").read_text()
                time.sleep(.05)
            print("CACHE_WRITER_BLOCKED", flush=True)
            echo(held, b"held")
            with dial(9091) as fresh:
                echo(fresh, b"fresh")
            assert blocked() and Path(snapshot).read_bytes() == original
            os.setns(gateway.fileno())
            expect(2, False)
            assert Path(snapshot).read_bytes() == original
            print("LOCK_TIMEOUT", flush=True)
        finally:
            fcntl.flock(fd, fcntl.LOCK_UN)
            os.close(fd)
        os.setns(gateway.fileno())
        expect(2, True)
        assert b"relay-1" in Path(snapshot).read_bytes()
        echo(held, b"released")
print("CACHE_PERSISTED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG, fixture.INIT, PEER, PROBE)
    required = {"ECHO before", "CACHE_WRITER_BLOCKED", "ECHO held", "ECHO fresh",
                "ECHO released", "LOCK_TIMEOUT", "CACHE_PERSISTED", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in required))
