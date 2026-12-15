#!/usr/bin/env python3
"""KVM: a locally provided GeoSite attribute limits subscription DIRECT routing."""
import resource_proxy as fixture
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    geosite "/tmp/geosite.dat"
    subscription "remote" {
        url "http://192.0.2.1:8088/main"
        interval-secs 3600
        policy "rules"
        allow-direct #true
    }
    default "group:remote"
}
'''
INIT = fixture.INIT.replace("RESOURCE_CLEAN", "GEO_CLEAN")

PEER = r"""
import select, socket
from pathlib import Path

profile = b'''proxies:
  - {name: relay, type: http, server: 192.0.2.1, port: 3128}
rules:
  - GEOSITE,test@cn,DIRECT
  - MATCH,REJECT
'''
with socket.create_server(("192.0.2.1", 8088)) as feed, socket.create_server(("10.13.0.200", 9090)) as origin:
    Path("/tmp/listening").touch()
    feed.settimeout(12)
    conn, peer = feed.accept()
    with conn, conn.makefile("rb") as request:
        assert peer[0] == "192.0.2.2"
        assert request.readline().split()[:2] == [b"GET", b"/main"]
        while request.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                     + str(len(profile)).encode() + b"\r\n\r\n" + profile)
    Path("/tmp/fetched").touch()
    origin.settimeout(12)
    for _ in range(2):
        conn, peer = origin.accept()
        with conn, conn.makefile("rb") as request:
            assert peer[0] == "192.0.2.2"
            assert request.readline() == b"GET / HTTP/1.1\r\n"
            assert request.readline() == b"Host: included.test\r\n"
            assert request.readline() == b"\r\n"
            conn.sendall(b"ok")
    assert not select.select([origin, feed], [], [], .5)[0]
    print("GEO_DIRECT_ONLY", flush=True)
"""

PROBE = fixture.PROBE.split('if sys.argv[1]')[0] + r"""
from pathlib import Path

def field(number, data):
    # This fixture uses only single-byte protobuf tags and lengths.
    assert len(data) < 128
    return bytes([number * 8 + 2, len(data)]) + data

if sys.argv[1] == "listening":
    site = field(1, b"TEST")
    for name, attr in [(b"included.test", b"cn"), (b"other.test", b"us"), (b"plain.test", None)]:
        domain = bytes([8, 3]) + field(2, name)  # Domain.Type.Full
        if attr:
            domain += field(3, field(1, attr) + bytes([16, 1]))
        site += field(2, domain)
    Path("/tmp/geosite.dat").write_bytes(field(1, site))
    wait("listening", 4)
    sys.exit(0)

def allowed(host):
    try:
        with socket.create_connection(("10.13.0.200", 9090), timeout=3) as conn:
            conn.sendall(f"GET / HTTP/1.1\r\nHost: {host}.test\r\n\r\n".encode())
            reply = conn.makefile("rb").read(2)
            assert reply in (b"ok", b"")
            return reply == b"ok"
    except (ConnectionResetError, ConnectionRefusedError):
        return False

wait("fetched", 8)
end = time.monotonic() + 5
while not allowed("included"):
    assert time.monotonic() < end, "cn attribute never matched"
    time.sleep(.1)
assert not allowed("other")
assert not allowed("plain")
assert allowed("included")
print("GEO_ATTR_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"GEO_DIRECT_ONLY", "GEO_ATTR_OK", "GEO_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected))
