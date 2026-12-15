#!/usr/bin/env python3
"""EG-11: consecutive dials must resolve a zero-TTL proxy again."""
from dial_cycle import CONFIG, INIT
import node_resolver as node
import wan_smoke as wan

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
server = alpha
port = 9101
ttl = 0
for relay, ip in enumerate(("198.51.100.1", "198.51.100.3", "198.51.100.4")):
    types = set()
    while types != {1, 28}:
        ready = select.select(watch, [], [], 8)[0]
        assert ready == [server], (port, ready)
        query, addr = server.recvfrom(4096)
        assert addr[0] == "198.51.100.2"
        name = b"\x05proxy\x04test\x00"
        assert query[12:].startswith(name)
        end = 12 + len(name) + 4
        kind, cls = struct.unpack("!HH", query[end-4:end])
        assert cls == 1 and kind in (1, 28)
        assert kind not in types
        types.add(kind)
        answer = b""
        if kind == 1:
            answer = struct.pack("!HHHIH", 0xc00c, 1, 1, ttl, 4) + socket.inet_aton(ip)
        header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
        server.sendto(query[:2] + header + query[12:end] + answer, addr)
    ready = select.select(watch, [], [], 8)[0]
    assert ready == [relays[relay]], (port, ready)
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
        print("ZERO_TTL_A_AAAA_CONNECT", ip, flush=True)
assert not select.select(watch, [], [], .3)[0]
print("ZERO_TTL_CHANGED", flush=True)
"""

PROBE = node.PROBE.split('wait("downloaded", 10)')[0] + r"""
wait("downloaded", 10)
time.sleep(.5)
port = 9101
for expected in range(3):
    with socket.create_connection(("10.13.0.200", port), timeout=4) as client:
        client.sendall(b"?")
        assert client.recv(1) == bytes([expected])
print("RESOLVED_CONNECT", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"ZERO_TTL_CHANGED", "RESOLVED_CONNECT", "RESOLVER_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected or line.startswith("ZERO_TTL_")))
