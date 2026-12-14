#!/usr/bin/env python3
"""KVM: local precedence and explicit DIRECT permission for remote policies."""
import wan_smoke as wan


CONFIG = wan.CONFIG + """proxy {
    subscription "pool" { url "http://192.0.2.1:8088/pool"; interval-secs 3; policy "group:edge"; }
    subscription "closed" { url "http://192.0.2.1:8088/closed"; interval-secs 3; policy "rules"; }
    subscription "rules" { url "http://192.0.2.1:8088/rules"; interval-secs 3; policy "rules"; allow-direct #true; }
    rule { port "9101"; action "group:pool"; }
    rule { port "9102"; action "group:closed"; }
    rule { port "9103"; action "reject"; }
    rule { port "9104"; action "direct"; }
    default "group:rules"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
python3 -c 'import os,time; end=time.monotonic()+4
while not os.path.exists("/tmp/listening"):
    assert time.monotonic()<end
    time.sleep(.05)'
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /probe.py ready
ip netns exec client python3 /probe.py client
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo DELEGATION_CLEAN
"""

PEER = r"""
import select, socket

profile = b'''proxies:
  - {name: relay, type: http, server: 192.0.2.1, port: 3128}
proxy-groups:
  - {name: edge, type: select, proxies: [relay, DIRECT]}
rules:
  - DST-PORT,9101,REJECT
  - DST-PORT,9104,REJECT
  - DST-PORT,9105,edge
  - DST-PORT,9106,REJECT
  - MATCH,DIRECT
'''

# Any unauthorized connection to the live origin or incorrect relay fails.
listeners = [socket.create_server(("10.13.0.200", p)) for p in range(9101, 9108)]
listeners.append(socket.create_server(("192.0.2.1", 3128)))
with socket.create_server(("192.0.2.1", 8088)) as server:
    open("/tmp/listening", "w").close()
    paths = set()
    while len(paths) < 3:
        server.settimeout(10)
        conn, addr = server.accept()
        with conn:
            assert addr[0] == "192.0.2.2"
            request = conn.makefile("rb")
            paths.add(request.readline().split()[1])
            while request.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(profile)).encode() + b"\r\n\r\n" + profile)
    assert paths == {b"/pool", b"/closed", b"/rules"}

for port in (9101, 9104, 9105, 9107):
    readable, _, _ = select.select(listeners, [], [], 8)
    relay = port in (9101, 9105)
    assert len(readable) == 1 and readable[0].getsockname()[1] == (3128 if relay else port), readable
    conn, addr = readable[0].accept()
    with conn:
        assert addr[0] == "192.0.2.2"
        if relay:
            stream = conn.makefile("rb")
            assert stream.readline() == f"CONNECT 10.13.0.200:{port} HTTP/1.1\r\n".encode()
            while stream.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert conn.recv(1) == b"?"
        conn.sendall(str(port).encode())
assert not select.select(listeners, [], [], .5)[0]
print("NO_REMOTE_LEAK", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys, time

if sys.argv[1] == "ready":
    for _ in range(80):
        _, body = get("/api/v1/proxy/status", 200, True)
        feeds = json.loads(body)["subscriptions"]
        if len(feeds) == 3 and all(f["state"] == "ready" for f in feeds):
            break
        time.sleep(.1)
    else:
        raise AssertionError([(f["name"], f["state"]) for f in feeds])
    sys.exit(0)

for port in range(9101, 9108):
    with socket.create_connection(("10.13.0.200", port), timeout=3) as conn:
        if port in (9102, 9103, 9106):
            try:
                conn.sendall(b"?")
                assert conn.recv(1) == b"", port
            except ConnectionResetError:
                pass
        else:
            conn.sendall(b"?")
            assert conn.makefile("rb").read(4) == str(port).encode(), port
print("DELEGATION_OK", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"NO_REMOTE_LEAK", "DELEGATION_OK", "DELEGATION_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("Delegated groups, rules, explicit DIRECT, local precedence and cleanup passed")
