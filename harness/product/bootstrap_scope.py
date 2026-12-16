#!/usr/bin/env python3
"""KVM: remote bootstrap DNS cannot redirect node or LAN queries."""
import node_resolver as node
import wan_smoke as wan

CONFIG = node.CONFIG
INIT = node.INIT

PEER = r"""
import select, socket, struct

profile = b'''proxies:
  - {name: edge, type: http, server: proxy.test, port: 3128}
dns:
  enable: true
  default-nameserver: [udp://198.51.100.1:5353]
'''
host = "198.51.100.1"
http = socket.create_server((host, 8088))
relay = socket.create_server((host, 3128))
denied, node_candidate, local = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(3)]
for port, server in enumerate([denied, node_candidate, local], 5353):
    server.bind((host, port))
lan = socket.socket(type=socket.SOCK_DGRAM)
lan.bind(("10.13.0.200", 53))
open("/tmp/listening", "w").close()
def request(listener, expected, reply):
    listener.settimeout(10)
    conn, addr = listener.accept()
    with conn, conn.makefile("rb") as stream:
        assert addr[0] == "198.51.100.2"
        assert stream.readline().split()[:2] == expected
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(reply)
        if listener is relay:
            assert stream.read(1) == b"?"
            conn.sendall(b"resolved")

request(http, [b"GET", b"/main"], b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
        + str(len(profile)).encode() + b"\r\n\r\n" + profile)
open("/tmp/downloaded", "w").close()
types = set()
for _ in range(2):
    assert select.select([denied, local, node_candidate, relay], [], [], 10)[0] == [local]
    query, addr = local.recvfrom(4096)
    assert addr[0] == "198.51.100.2"
    name = b"\x05proxy\x04test\x00"
    assert query[12:].startswith(name)
    end = 12 + len(name) + 4
    kind, cls = struct.unpack("!HH", query[end-4:end])
    assert cls == 1 and kind in (1, 28)
    types.add(kind)
    answer = b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x3c\x00\x04" + socket.inet_aton(host) if kind == 1 else b""
    header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
    local.sendto(query[:2] + header + query[12:end] + answer, addr)
assert types == {1, 28}
request(relay, [b"CONNECT", b"10.13.0.200:9101"], b"HTTP/1.1 200 OK\r\n\r\n")
assert select.select([lan, denied, local, node_candidate], [], [], 6)[0] == [lan]
query, addr = lan.recvfrom(4096)
assert addr[0] == "192.0.2.2"
question = b"\x03lan\x04test\0\0\1\0\1"
assert query[12:].startswith(question)
header = struct.pack("!HHHHH", 0x8180, 1, 1, 0, 0)
answer = struct.pack("!HHHIH4s", 0xc00c, 1, 1, 60, 4, socket.inet_aton("203.0.113.42"))
lan.sendto(query[:2] + header + question + answer, addr)
assert not select.select([denied, local, node_candidate, lan], [], [], 1)[0]
print("BOOTSTRAP_SILENT", flush=True)
open("/tmp/control", "w").close()
denied.settimeout(4)
packet, addr = denied.recvfrom(4096)
assert addr[0] == "198.51.100.2" and packet == b"ZZ" + struct.pack("!HHHHH", 256, 1, 0, 0, 0) + question
print("CONTROL_OBSERVED", flush=True)
"""

PROBE = node.PROBE + r"""
import struct
with socket.socket(type=socket.SOCK_DGRAM) as client:
    client.settimeout(5)
    client.sendto(struct.pack("!6H", 123, 256, 1, 0, 0, 0) + b"\x03lan\x04test\0\0\1\0\1", ("10.14.0.1", 53))
    reply, addr = client.recvfrom(4096)
    assert addr == ("10.14.0.1", 53) and reply[:2] == b"\0{"
    assert reply[2:8] == struct.pack("!HHH", 0x8180, 1, 1)
    assert socket.inet_aton("203.0.113.42") in reply
print("LAN_DNS_OK", flush=True)
"""

INIT = INIT.replace('wait "$observer"', r"""
python3 - <<'PY'
import socket, struct, time
from pathlib import Path
for _ in range(100):
    if Path("/tmp/control").exists():
        break
    time.sleep(.05)
else:
    raise TimeoutError()
with socket.socket(type=socket.SOCK_DGRAM) as control:
    control.sendto(b"ZZ" + struct.pack("!HHHHH", 256, 1, 0, 0, 0) + b"\x03lan\x04test\0\0\1\0\1", ("198.51.100.1", 5353))
PY
wait "$observer"
""")

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"BOOTSTRAP_SILENT", "CONTROL_OBSERVED", "LAN_DNS_OK", "RESOLVED_CONNECT", "RESOLVER_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
