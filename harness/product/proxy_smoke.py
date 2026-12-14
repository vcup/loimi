#!/usr/bin/env python3
"""KVM only. Ordinary LAN sockets, HTTP CONNECT and SOCKS5 UDP on the WAN."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "up" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "su" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    subscription "feed" { url "http://192.0.2.1:8088/secret-key"; interval-secs 1; }
    rule { port "9091"; action "direct"; }
    rule { port "9092"; action "reject"; }
    rule { port "9093"; action "group:feed"; }
    rule { network "tcp"; action "node:up"; }
    rule { network "udp"; action "node:su"; }
    default "reject"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip -6 addr add 2001:db8:1::1/64 dev lan0 nodad
ip netns exec router python3 /peer.py &
observer=$!
check_clean() {
    for dev in lan0 wan0; do
        for direction in ingress egress; do
            python3 /tcx.py "$dev" "$direction" 0
        done
    done
    for family in -4 -6; do
        ip "$family" rule show
        ip "$family" route show table all > /tmp/routes
        python3 -c 'print([r for r in open("/tmp/routes") if "table 19536 " in r])'
    done
}
check_clean > /tmp/before
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
# dhcp_client --apply flushes all global addresses, including IPv6.
ip -n client -6 addr add 2001:db8:1::2/64 dev eth1 nodad
ip -n client -6 route add default via 2001:db8:1::1
ip -n client -6 route get 2001:db8:2::1
python3 /tcx.py lan0 ingress 1
client() { ip netns exec client python3 /probe.py "$@"; }
client direct
client reject
ip addr add 10.13.0.200/32 dev lo
python3 /probe.py local-server &
local_pid=$!
python3 -c "import time; time.sleep(1)"
client local
wait "$local_pid"
ip addr del 10.13.0.200/32 dev lo
python3 -c "import time; time.sleep(1)"
client direct
client reject
echo DYNAMIC_LOCAL_OK
kill -9 "$pid"
wait "$pid" || test "$?" = 137
python3 -c "import time; time.sleep(1)"
check_clean > /tmp/crash
python3 -c 'a,b = (open("/tmp/"+f).read() for f in ("before", "crash")); assert a == b, (a,b)'
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py ready
python3 /tcx.py lan0 ingress 1
client feed
python3 /probe.py stale
client feed
echo REFRESH_RESTART_OK
client
wait "$observer"
kill "$pid"
wait "$pid"
check_clean > /tmp/after
python3 -c 'a,b = (open("/tmp/"+f).read() for f in ("before", "after")); assert a == b, (a,b)'
echo CLEAN_PROXY
"""

PEER = r"""
import socket, struct, select
socket.setdefaulttimeout(15)
wan = "192.0.2.1"
http = socket.create_server((wan, 3128))
socks = socket.create_server((wan, 1080))
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind((wan, 1080))
trap = socket.create_server(("10.13.0.200", 9090))
import threading, os
origin = "10.13.0.200"
direct = socket.create_server((origin, 9091))
reject = socket.create_server((origin, 9092))
feed = socket.create_server((wan, 3129))
subscription = socket.create_server((wan, 8088))

def refresh():
    while True:
        with subscription.accept()[0] as conn:
            with conn.makefile("rb") as stream:
                assert stream.readline().startswith(b"GET /secret-key ")
                while (header := stream.readline()) != b"\r\n":
                    assert header
            data = b'[{"name":"dynamic","protocol":"http","host":"192.0.2.1","port":3129}]'
            if os.path.exists("/tmp/invalid"):
                data = b"invalid"
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %d\r\n\r\n" % len(data) + data)

threading.Thread(target=refresh, daemon=True).start()
for _ in range(2):
    with direct.accept()[0] as conn:
        assert conn.getpeername()[0] == "192.0.2.2"
        assert conn.makefile("rb").read(6) == b"direct"
        conn.sendall(b"origin")
for _ in range(2):
    with feed.accept()[0] as conn:
        with conn.makefile("rb") as stream:
            assert stream.readline() == b"CONNECT 10.13.0.200:9093 HTTP/1.1\r\n"
            while (header := stream.readline()) != b"\r\n":
                assert header
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert stream.read(4) == b"feed"
            conn.sendall(b"subscribed")
    open("/tmp/invalid", "w").close()
controls = []
for host, family, atyp in [("10.13.0.200", socket.AF_INET, 1), ("2001:db8:2::1", socket.AF_INET6, 4)]:
    with http.accept()[0] as conn:
        assert conn.getpeername()[0] == "192.0.2.2"
        stream = conn.makefile("rb")
        authority = host if atyp == 1 else "[" + host + "]"
        line = stream.readline(1024)
        print(line, flush=True)
        assert line == f"CONNECT {authority}:9090 HTTP/1.1\r\n".encode()
        while (header := stream.readline(1024)) != b"\r\n":
            assert header
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        data = (host + "SOCK_STREAM").encode()
        assert stream.read(len(data)) == data
        conn.sendall(b"proxied:" + data)
        stream.close()
    ready, _, _ = select.select([socks, relay], [], [], 10)
    if socks in ready:
        conn, peer = socks.accept()
        controls.append(conn)
        assert peer[0] == "192.0.2.2"
        stream = conn.makefile("rb")
        assert stream.read(3) == bytes([5, 1, 0])
        conn.sendall(bytes([5, 0]))
        assert stream.read(3) == bytes([5, 3, 0])
        stream.read({1: 6, 4: 18}[stream.read(1)[0]])
        conn.sendall(bytes([5, 0, 0, 1]) + socket.inet_aton(wan) + struct.pack("!H", 1080))
    packet, source = relay.recvfrom(2048)
    head = bytes([0, 0, 0, atyp]) + socket.inet_pton(family, host) + struct.pack("!H", 9090)
    data = (host + "SOCK_DGRAM").encode()
    assert source[0] == "192.0.2.2" and packet == head + data, packet
    relay.sendto(head + b"proxied:" + data, source)
http.close()
open("/tmp/offline", "w").close()
assert not select.select([trap, reject], [], [], 6)[0], "direct TCP leak"
print("NO_DIRECT_LEAK", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, sys, time
mode = sys.argv[1] if len(sys.argv) > 1 else None
origin = "10.13.0.200"
if mode in ("ready", "stale"):
    path = "/api/v1/proxy/status"
    for _ in range(60):
        time.sleep(.1)
        try:
            get(path, 401)
            _, raw = get(path, 200, True)
        except ConnectionRefusedError:
            continue
        assert b"secret-key" not in raw
        status = json.loads(raw)
        assert status["running"] and status["schema_version"] == 1
        feed, = status["subscriptions"]
        if feed["state"] == mode:
            assert feed["name"] == "feed" and feed["nodes"] == 1
            print("STATUS", mode, flush=True)
            sys.exit(0)
    raise RuntimeError("subscription did not reach " + mode)
if mode == "local-server":
    with socket.create_server((origin, 9092)) as server:
        server.settimeout(6)
        with server.accept()[0] as conn:
            assert conn.getpeername()[0] == "10.14.0.100"
            conn.sendall(b"gateway")
    sys.exit(0)
if mode:
    port = {"direct":9091, "local":9092, "reject":9092, "feed":9093}[mode]
    with socket.create_connection((origin, port), timeout=3) as conn:
        if mode == "reject":
            try:
                conn.sendall(b"reject")
                assert not conn.recv(1)
            except ConnectionResetError:
                pass
        else:
            if mode != "local":
                conn.sendall(mode.encode())
            expected = {"direct":b"origin", "feed":b"subscribed", "local":b"gateway"}[mode]
            assert conn.makefile("rb").read(len(expected)) == expected
    print("POLICY", mode, flush=True)
    sys.exit(0)

for family, host in [(socket.AF_INET, "10.13.0.200"), (socket.AF_INET6, "2001:db8:2::1")]:
    for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
        with socket.socket(family, kind) as client:
            client.settimeout(5)
            client.connect((host, 9090))
            request = (host + kind.name).encode()
            client.sendall(request)
            expected = b"proxied:" + request
            reply = client.makefile("rb").read(len(expected)) if kind == socket.SOCK_STREAM else client.recv(2048)
            assert reply == expected, reply
            print("PROXIED", host, kind.name, flush=True)

for _ in range(100):
    if os.path.exists("/tmp/offline"):
        break
    time.sleep(0.01)
else:
    raise RuntimeError("proxy did not stop")
with socket.create_connection(("10.13.0.200", 9090), timeout=3) as client:
    try:
        client.sendall(b"offline")
        assert not client.recv(1)
    except ConnectionResetError:
        pass
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"CLEAN_PROXY", "NO_DIRECT_LEAK", "LOIMI_VM_RESULT=0"}
    required.update({"STATUS ready", "STATUS stale", "DYNAMIC_LOCAL_OK", "REFRESH_RESTART_OK"})
    missing = required.difference(lines)
    if missing or sum(line.startswith("PROXIED ") for line in lines) != 4:
        raise SystemExit("\n".join(lines[-50:]))
    print("\n".join(lines))
