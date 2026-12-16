#!/usr/bin/env python3
"""EG-11: two periodic HTTP checks refresh the node used by fresh LAN dials."""
import dial_cycle
import node_resolver as node
import wan_smoke as wan

CONFIG = node.CONFIG.replace('proxy {', 'proxy {\n    probe-http "10.13.0.200:8080"')

PEER = node.PEER.split("types = set()")[0] + r"""
import time
other = socket.create_server(("198.51.100.3", 3128))
watch = [allowed, denied, fallback, relay, other]

def expect(sock, timeout=5):
    ready = select.select(watch, [], [], timeout)[0]
    assert ready == [sock], (sock, ready)

def connect(listener, port):
    expect(listener)
    conn, addr = listener.accept()
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(3)
        assert addr[0] == "198.51.100.2"
        assert stream.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:%d" % port]
        def headers():
            while (line := stream.readline()) != b"\r\n":
                assert line
        headers()
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        if port == 8080:
            assert stream.readline() == b"GET / HTTP/1.1\r\n"
            headers()
            conn.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
        else:
            assert stream.read(1) == b"?"
            conn.sendall(socket.inet_aton(listener.getsockname()[0]))

ttl = 15
for index, listener in enumerate([relay, other]):
    expect(allowed, 40)
    now = time.monotonic()
    if index:
        assert 25 < now - start < 35, now - start
        print("HEALTH_PERIOD %.2fs" % (now - start), flush=True)
    start = now
    ip = listener.getsockname()[0]
    kinds = set()
    for _ in range(2):
        expect(allowed)
        query, addr = allowed.recvfrom(4096)
        assert addr[0] == "198.51.100.2"
        name = b"\x05proxy\x04test\x00"
        assert query[12:].startswith(name)
        end = 12 + len(name) + 4
        kind, cls = struct.unpack("!HH", query[end-4:end])
        assert cls == 1 and kind in (1, 28) and kind not in kinds
        kinds.add(kind)
        answer = b""
        if kind == 1:
            answer = struct.pack("!HHHIH", 0xc00c, 1, 1, ttl, 4) + socket.inet_aton(ip)
        header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
        allowed.sendto(query[:2] + header + query[12:end] + answer, addr)
    connect(listener, 8080)
    open("/tmp/checked%d" % index, "w").close()
    connect(listener, 9101)
    assert time.monotonic() - start < ttl
    print("HEALTH_USER_SHARED", ip, flush=True)
assert not select.select(watch, [], [], .3)[0]
"""

PROBE = node.PROBE.split('wait("downloaded", 10)')[0] + wan.MANAGEMENT.split("mime, html =")[0] + r"""
if sys.argv[1] == "status":
    _, body = get("/api/v1/proxy/status", 200, True)
    cache = json.loads(body)["endpoint_cache"]
    for key, count in {"hits": 2, "misses": 2, "expired": 1, "invalidated": 0}.items():
        assert type(cache.get(key)) is int and cache[key] == count, (key, cache)
    print("HEALTH_CACHE_OK", flush=True)
    sys.exit(0)
for index, ip in enumerate(["198.51.100.1", "198.51.100.3"]):
    wait("checked%d" % index, 45)
    with socket.create_connection(("10.13.0.200", 9101), timeout=4) as client:
        client.sendall(b"?")
        assert client.recv(4, socket.MSG_WAITALL) == socket.inet_aton(ip)
print("LAN_CHANGED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, dial_cycle.COUNT_INIT, PEER, PROBE, timeout=100)
    expected = {"HEALTH_CACHE_OK", "LAN_CHANGED", "RESOLVER_CLEAN", "LOIMI_VM_RESULT=0",
                "HEALTH_USER_SHARED 198.51.100.1", "HEALTH_USER_SHARED 198.51.100.3"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(x for x in lines if x in expected or x.startswith("HEALTH_PERIOD")))
