#!/usr/bin/env python3
"""EG-11: resolver and exit isolation for two subscriptions sharing proxy.test:3128."""
import node_resolver as node
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "alpha" {
        url "http://198.51.100.1:8088/alpha"
        interval-secs 3600
        interface "wan1"
        resolver "198.51.100.1:5355"
        node-resolver "198.51.100.1:5353"
    }
    subscription "beta" {
        url "http://198.51.100.1:8088/beta"
        interval-secs 3600
        interface "wan1"
        resolver "198.51.100.1:5355"
        node-resolver "198.51.100.1:5354"
    }
    rule { port "9101"; action "group:alpha"; }
    default "group:beta"
}
"""

INIT = node.INIT.replace("ip netns exec router python3", """ip -n router addr add 198.51.100.3/24 dev second
ip -n router addr add 198.51.100.4/24 dev second
ip netns exec router python3""")

PEER = r"""
import select, socket, struct

profile = b'''proxies:
  - {name: edge, type: http, server: proxy.test, port: 3128}
dns:
  enable: true
  proxy-server-nameserver: [udp://198.51.100.1:5353, udp://198.51.100.1:5354]
'''
host = "198.51.100.1"
http = socket.create_server((host, 8088))

relays = [socket.create_server(("198.51.100." + str(i), 3128)) for i in (1, 3, 4)]
alpha, beta, fallback = servers = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(3)]
for port, server in enumerate(servers, 5353):
    server.bind((host, port))
open("/tmp/listening", "w").close()
paths = set()
for _ in range(2):
    http.settimeout(10)
    conn, addr = http.accept()
    with conn, conn.makefile("rb") as stream:
        paths.add(stream.readline().split()[1])
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                     + str(len(profile)).encode() + b"\r\n\r\n" + profile)
assert paths == {b"/alpha", b"/beta"}
open("/tmp/downloaded", "w").close()
watch = servers + relays
beta_seen = False
for server, ip, ttl, relay, port in [
    (alpha, "198.51.100.1", 1, 0, 9101),
    (beta, "198.51.100.3", 60, 1, 9102),
    (beta, "198.51.100.3", 60, 1, 9102),
    (alpha, "198.51.100.4", 1, 2, 9101),
    (beta, "198.51.100.3", 60, 1, 9102),
]:
    types = set()
    while types != {1, 28}:
        ready = select.select(watch, [], [], 8)[0]
        # A warm beta may reuse its address. Current builds query on every dial.
        if server is beta and not types and beta_seen and ready == [relays[relay]]:
            break
        assert ready == [server], (port, ready)
        query, addr = server.recvfrom(4096)
        assert addr[0] == "198.51.100.2"
        name = b"\x05proxy\x04test\x00"
        assert query[12:].startswith(name)
        end = 12 + len(name) + 4
        kind, cls = struct.unpack("!HH", query[end-4:end])
        assert cls == 1 and kind in (1, 28)
        types.add(kind)
        answer = b""
        if kind == 1:
            answer = struct.pack("!HHHIH", 0xc00c, 1, 1, ttl, 4) + socket.inet_aton(ip)
        header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
        server.sendto(query[:2] + header + query[12:end] + answer, addr)
    ready = select.select(watch, [], [], 8)[0]
    assert ready == [relays[relay]], (port, ready)
    if server is beta:
        beta_seen = True
        print("BETA_QUERY" if types else "BETA_REUSED", flush=True)
    conn, addr = ready[0].accept()
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(3)
        assert addr[0] == "198.51.100.2"
        assert stream.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:%d" % port]
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read(1) == b"?"
        conn.sendall(bytes([relay]))
assert not select.select(watch, [], [], .3)[0]
print("ALPHA_CHANGED_BETA_STABLE", flush=True)
"""

STATUS = node.PROBE.split('wait("downloaded", 10)')[0] + r"""
""" + wan.MANAGEMENT.split("mime, html =")[0] + r"""
if sys.argv[1] == "status":
    _, body = get("/api/v1/proxy/status", 200, True)
    cache = json.loads(body)["endpoint_cache"]
    assert isinstance(cache, dict), cache
    for key, count in {"hits": 2, "misses": 3, "expired": 1 - failed, "invalidated": failed}.items():
        assert type(cache.get(key)) is int and cache[key] == count, (key, cache)
    print("ENDPOINT_CACHE_OK", flush=True)
    sys.exit(0)
"""

PROBE = "failed = 0\n" + STATUS + r"""
wait("downloaded", 10)
time.sleep(.5)
for port, expected in [(9101, 0), (9102, 1), (9102, 1), (9101, 2), (9102, 1)]:
    if expected == 2:
        time.sleep(2)
    with socket.create_connection(("10.13.0.200", port), timeout=4) as client:
        client.sendall(b"?")
        assert client.recv(1) == bytes([expected])
print("RESOLVED_CONNECT", flush=True)
"""

COUNT_INIT = INIT.replace('wait "$observer"', 'wait "$observer"\npython3 /probe.py status')

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, COUNT_INIT, PEER, PROBE)
    expected = {"ENDPOINT_CACHE_OK", "ALPHA_CHANGED_BETA_STABLE", "RESOLVED_CONNECT", "RESOLVER_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines) or [x for x in lines if x.startswith("BETA_")] != ["BETA_QUERY", "BETA_REUSED", "BETA_REUSED"]:
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected or line.startswith("BETA_")))