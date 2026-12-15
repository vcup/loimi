#!/usr/bin/env python3
"""KVM: an authorized node provider backs a delegated group across an offline restart."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "remote" {
        url "http://192.0.2.1:8088/main"
        interval-secs 3600
        policy "group:edge"
        node-provider-url "http://192.0.2.1:8088/nodes"
    }
    default "group:remote"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py listening
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py online
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py offline
ip netns exec client python3 /probe.py restored
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo SOURCE_CLEAN
"""

PEER = r"""
import select, socket

profile = b'''proxy-providers:
  pool: {type: http, interval: 3600, url: http://192.0.2.1:8088/nodes}
  other: {type: http, interval: 3600, url: http://192.0.2.1:8088/nodes-denied}
proxy-groups:
  - {name: edge, type: select, use: [pool]}
'''
nodes = b"proxies:\n  - {name: relay, type: http, server: 192.0.2.1, port: 3128}\n"
http = socket.create_server(("192.0.2.1", 8088))
relay = socket.create_server(("192.0.2.1", 3128))
open("/tmp/listening", "w").close()
online = False
for path in (b"/main", b"/nodes", None, b"/main", None):
    readable = select.select([http, relay], [], [], 12)[0]
    assert readable == [http if path else relay], path
    conn, addr = readable[0].accept()
    with conn, conn.makefile("rb") as request:
        assert addr[0] == "192.0.2.2"
        start = request.readline().split()
        while request.readline() not in (b"", b"\r\n"):
            pass
        if path:
            assert start[:2] == [b"GET", path], start
            if path == b"/main" and online:
                conn.sendall(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n")
                open("/tmp/offline", "w").close()
                continue
            body = profile if path == b"/main" else nodes
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
            if path == b"/nodes":
                open("/tmp/online", "w").close()
        else:
            assert start[:2] == [b"CONNECT", b"10.13.0.200:9101"], start
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert request.read(1) == b"?"
            conn.sendall(b"restored" if online else b"online")
            online = True
assert not select.select([http, relay], [], [], 1)[0]
print("SOURCE_AUTHORIZED_ONLY", flush=True)
"""

PROBE = r"""
import os, socket, sys, time

def wait(name, timeout):
    end = time.monotonic() + timeout
    while not os.path.exists("/tmp/" + name):
        assert time.monotonic() < end, name
        time.sleep(.05)
mode = sys.argv[1]
if mode != "restored":
    wait(mode, 10)
if mode in ("listening", "offline"):
    sys.exit(0)
end = time.monotonic() + 5
while True:
    with socket.create_connection(("10.13.0.200", 9101), timeout=3) as client:
        try:
            client.sendall(b"?")
            if client.makefile("rb").read(len(mode)) == mode.encode():
                break
        except ConnectionResetError:
            pass
    assert time.monotonic() < end, mode
    time.sleep(.1)
print("SOURCE_ROUTE", mode, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"SOURCE_AUTHORIZED_ONLY", "SOURCE_ROUTE online", "SOURCE_ROUTE restored",
                "SOURCE_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
