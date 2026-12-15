#!/usr/bin/env python3
"""KVM: remote node DNS may use only the locally authorized endpoint."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "remote" {
        url "http://198.51.100.1:8088/main"
        interval-secs 3600
        interface "wan1"
        resolver "198.51.100.1:5355"
        node-resolver "198.51.100.1:5354"
    }
    default "group:remote"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip link add wan1 type veth peer name second netns router
ip addr add 198.51.100.2/24 dev wan1
ip link set wan1 up
ip -n router addr add 198.51.100.1/24 dev second
ip -n router link set second up
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py listening
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py client
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo RESOLVER_CLEAN
"""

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
relay = socket.create_server((host, 3128))
denied, allowed, fallback = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(3)]
for port, server in enumerate([denied, allowed, fallback], 5353):
    server.bind((host, port))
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
    assert select.select([denied, allowed, fallback, relay], [], [], 10)[0] == [allowed]
    query, addr = allowed.recvfrom(4096)
    assert addr[0] == "198.51.100.2"
    name = b"\x05proxy\x04test\x00"
    assert query[12:].startswith(name)
    end = 12 + len(name) + 4
    kind, cls = struct.unpack("!HH", query[end-4:end])
    assert cls == 1 and kind in (1, 28)
    types.add(kind)
    answer = b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x3c\x00\x04" + socket.inet_aton(host) if kind == 1 else b""
    header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
    allowed.sendto(query[:2] + header + query[12:end] + answer, addr)
assert types == {1, 28}
request(relay, [b"CONNECT", b"10.13.0.200:9101"], b"HTTP/1.1 200 OK\r\n\r\n")
assert not select.select([denied, allowed, fallback], [], [], 1)[0]
print("AUTHORIZED_DNS_ONLY", flush=True)
"""

PROBE = r"""
import os, socket, sys, time

def wait(name, timeout):
    end = time.monotonic() + timeout
    while not os.path.exists("/tmp/" + name):
        assert time.monotonic() < end, name
        time.sleep(.05)

if sys.argv[1] == "listening":
    wait("listening", 4)
    sys.exit(0)
wait("downloaded", 10)
end = time.monotonic() + 4
while True:
    with socket.create_connection(("10.13.0.200", 9101), timeout=3) as client:
        try:
            client.sendall(b"?")
            if client.makefile("rb").read(8) == b"resolved":
                break
        except ConnectionResetError:
            pass
    assert time.monotonic() < end
    time.sleep(.1)
print("RESOLVED_CONNECT", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"AUTHORIZED_DNS_ONLY", "RESOLVED_CONNECT", "RESOLVER_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))