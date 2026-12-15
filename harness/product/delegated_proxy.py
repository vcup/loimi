#!/usr/bin/env python3
"""KVM: local precedence and explicit DIRECT permission for remote policies."""
import wan_smoke as wan


CONFIG = wan.CONFIG + """proxy {
    subscription "pool" { url "http://192.0.2.1:8088/pool"; interval-secs 3600; policy "group:edge"; }
    subscription "closed" { url "http://192.0.2.1:8088/closed"; interval-secs 3600; policy "rules"; }
    subscription "rules" { url "http://192.0.2.1:8088/rules"; interval-secs 3600; policy "rules"; allow-direct #true; }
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
client() { ip netns exec client python3 /probe.py route "$1"; }
python3 /probe.py select
client 3129
python3 /probe.py refresh
client 3130
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py ready
python3 /probe.py restored
client 3130
python3 /probe.py reset
client 3128
echo MEMBER_SELECTION_OK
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
  - {name: backup, type: http, server: 192.0.2.1, port: 3129}
proxy-groups:
  - {name: edge, type: select, proxies: [relay, backup, DIRECT]}
  - {name: tcp-only, type: select, disable-udp: true, proxies: [DIRECT]}
rules:
  - DST-PORT,9101,REJECT
  - DST-PORT,9104,REJECT
  - AND,((DST-PORT,9105),(DOMAIN-REGEX,^edge[0-9]{1,3}[.]test$)),edge
  - AND,((DST-PORT,9106),(NOT,((DOMAIN,blocked.test)))),DIRECT
  - DST-PORT,9107,tcp-only
  - MATCH,DIRECT
'''

# Any unauthorized connection to the live origin or incorrect relay fails.
listeners = [socket.create_server(("10.13.0.200", p)) for p in range(9101, 9108)]
udp = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2)]
for sock, port in zip(udp, (9104, 9107)):
    sock.bind(("10.13.0.200", port))
listeners.extend(socket.create_server(("192.0.2.1", p)) for p in (3128, 3129, 3130))
with socket.create_server(("192.0.2.1", 8088)) as server:
    open("/tmp/listening", "w").close()
    requests = []
    def fetch(count):
        for _ in range(count):
            server.settimeout(10)
            conn, addr = server.accept()
            with conn:
                assert addr[0] == "192.0.2.2"
                request = conn.makefile("rb")
                requests.append(request.readline().split()[1])
                while request.readline() not in (b"", b"\r\n"):
                    pass
                current = profile
                if requests.count(b"/pool") > 1 and requests[-1] == b"/pool":
                    current = profile.replace(b"3129", b"3130").replace(b"backup, DIRECT", b"backup, relay2, DIRECT")
                    current = current.replace(b"proxy-groups:", b"  - {name: relay2, type: http, server: 192.0.2.1, port: 3131}\nproxy-groups:")
                conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                             + str(len(current)).encode() + b"\r\n\r\n" + current)
    fetch(3)
    assert set(requests) == {b"/pool", b"/closed", b"/rules"}
    for step, (port, expected) in enumerate([(9101, 3128), (9104, 9104), (9105, 3128), (9107, 9107),
                                             (9101, 3129), (9101, 3130), (9101, 3130), (9101, 3128)]):
        if step == 4:
            assert select.select(udp, [], [], 4)[0] == [udp[0]]
            assert udp[0].recv(64) == b"control"
        if step == 5:
            fetch(1)
            assert requests[-1] == b"/pool"
        if step == 6:
            fetch(3)
            assert set(requests[-3:]) == set(requests[:3])
        readable, _, _ = select.select(listeners, [], [], 8)
        relay = port != expected
        assert len(readable) == 1 and readable[0].getsockname()[1] == expected, (step, readable)
        conn, addr = readable[0].accept()
        with conn:
            assert addr[0] == "192.0.2.2"
            if relay:
                stream = conn.makefile("rb")
                assert stream.readline() == f"CONNECT 10.13.0.200:{port} HTTP/1.1\r\n".encode()
                while stream.readline() not in (b"", b"\r\n"):
                    pass
                conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            if port == 9105:
                assert stream.readline() == b"GET / HTTP/1.1\r\n"
                assert stream.readline() == b"Host: edge42.test\r\n"
                assert stream.readline() == b"\r\n"
            else:
                assert conn.recv(1) == b"?"
            conn.sendall(str(expected if step >= 4 else port).encode())
assert not select.select(listeners + udp, [], [], .5)[0]
print("NO_REMOTE_LEAK", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys, time

def post(path, data, expected=200):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    try:
        conn.request("POST", "/api/v1/proxy/" + path, json.dumps(data),
                     {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
        response = conn.getresponse()
        assert response.status == expected, (path, response.status)
        return json.loads(response.read())
    finally:
        conn.close()

if sys.argv[1] == "ready":
    feeds = []
    for _ in range(80):
        try:
            _, body = get("/api/v1/proxy/status", 200, True)
        except ConnectionRefusedError:
            time.sleep(.1)
            continue
        feeds = json.loads(body)["subscriptions"]
        if len(feeds) == 3 and all(f["state"] == "ready" for f in feeds):
            break
        time.sleep(.1)
    else:
        raise AssertionError([(f["name"], f["state"]) for f in feeds])
    sys.exit(0)

mode = sys.argv[1]
if mode == "route":
    with socket.create_connection(("10.13.0.200", 9101), timeout=3) as conn:
        conn.sendall(b"?")
        assert conn.makefile("rb").read(4) == sys.argv[2].encode()
    sys.exit(0)
if mode in ("select", "refresh", "reset", "restored"):
    member = None if mode == "reset" else "backup"
    if mode in ("select", "reset"):
        _, data = get("/api/v1/proxy/groups", 200, True)
        row, = [g for g in json.loads(data)["groups"] if g["subscription"] == "pool" and g["group"] == "edge"]
        change = dict(subscription="pool", group="edge", member=member, expected_revision=row["revision"])
        post("groups/select", change)
        refused = post("groups/select", {**change, "member": None if member else "backup"}, 409)
        assert (refused["stage"], refused["kind"]) == ("proxy_select", "revision_conflict"), refused
    if mode == "refresh":
        assert post("subscriptions/refresh", {"name": "pool"})["status"] == "queued"
    for _ in range(60):
        _, body = get("/api/v1/proxy/groups", 200, True)
        group, = [g for g in json.loads(body)["groups"] if g["subscription"] == "pool" and g["group"] == "edge"]
        if mode != "refresh" or "relay2" in group["members"]:
            break
        time.sleep(.05)
    else:
        raise AssertionError("refresh did not update group membership")
    assert group["override"] == (member is not None), group
    assert group["selected"] == (member or "relay"), group
    print("SELECTION", mode, group["selected"], flush=True)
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
            conn.sendall(b"GET / HTTP/1.1\r\nHost: edge42.test\r\n\r\n" if port == 9105 else b"?")
            assert conn.makefile("rb").read(4) == str(port).encode(), port
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
    udp.sendto(b"blocked", ("10.13.0.200", 9107))
    udp.sendto(b"control", ("10.13.0.200", 9104))
print("DELEGATION_OK", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"MEMBER_SELECTION_OK", "NO_REMOTE_LEAK", "DELEGATION_OK", "DELEGATION_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("Delegated groups, manual selection, refresh, restart, reset, rules, explicit DIRECT, local precedence and cleanup passed")
