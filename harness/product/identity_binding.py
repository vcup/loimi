#!/usr/bin/env python3
"""KVM: equal resource, group and node labels across independent subscriptions."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "alpha" {
        url "http://192.0.2.1:8088/alpha/main"
        interval-secs 3600
        policy "rules"
        provider-url "http://192.0.2.1:8088/alpha/ports"
        node-provider-url "http://192.0.2.1:8088/alpha/nodes"
    }
    subscription "beta" {
        url "http://192.0.2.1:8088/beta/main"
        interval-secs 3600
        policy "rules"
        provider-url "http://192.0.2.1:8088/beta/ports"
        node-provider-url "http://192.0.2.1:8088/beta/nodes"
    }
    rule { port "9101"; action "group:alpha"; }
    default "group:beta"
}
"""

PEER = r"""
import select, socket
from pathlib import Path

profile = b'''proxy-providers:
  pool: {type: http, interval: 60, url: http://192.0.2.1:8088/FEED/nodes}
proxy-groups:
  - {name: edge, type: select, use: [pool]}
rule-providers:
  allowed: {type: http, behavior: classical, format: text, interval: 3600, url: http://192.0.2.1:8088/FEED/ports}
rules:
  - RULE-SET,allowed,edge
  - MATCH,REJECT
'''

http, *relays = listeners = [socket.create_server(("192.0.2.1", port))
                            for port in (8088, 3128, 3129, 3130)]
Path("/tmp/listening").touch()
for phase in range(3):
    paths = [(name, kind) for name in (b"alpha", b"beta")
             for kind in ((b"main", b"ports", b"nodes") if not phase else
                          (b"nodes",) if phase == 1 else (b"main",))]
    while paths:
        assert select.select(listeners, [], [], 72)[0] == [http], paths
        conn, peer = http.accept()
        with conn, conn.makefile("rb") as request:
            assert peer[0] == "192.0.2.2"
            method, path = request.readline().split()[:2]
            _, name, kind = path.split(b"/")
            assert method == b"GET"
            paths.remove((name, kind))
            while request.readline() not in (b"", b"\r\n"):
                pass
            status = b"200 OK"
            if phase == 2 or (phase and name == b"beta"):
                status, body = b"503 Unavailable", b""
            elif kind == b"main":
                body = profile.replace(b"FEED", name)
            elif kind == b"ports":
                body = b"DST-PORT,9101\n" if name == b"alpha" else b"DST-PORT,9102\n"
            else:
                node = b"3130" if phase else b"3128" if name == b"alpha" else b"3129"
                body = b"proxies:\n  - {name: relay, type: http, server: 192.0.2.1, port: " + node + b"}\n"
            conn.sendall(b"HTTP/1.1 " + status + b"\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
    Path(f"/tmp/batch{phase}").touch()
    for dest, expected in ((9101, relays[2 if phase else 0]), (9102, relays[1])):
        ready = select.select(listeners, [], [], 10)[0]
        assert ready == [expected], (phase, ready)
        conn, peer = expected.accept()
        with conn, conn.makefile("rb") as request:
            assert peer[0] == "192.0.2.2"
            assert request.readline().split()[:2] == [b"CONNECT", f"10.13.0.200:{dest}".encode()]
            while request.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert request.read(1) == b"?"
            conn.sendall(str(expected.getsockname()[1]).encode())
# Subscription fetches may retry after 503. Only extra tunnels are unexpected.
assert not select.select(relays, [], [], 1)[0]
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py listening
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
for phase in 0 1 2; do
    if [ "$phase" = 2 ]; then
        kill -TERM "$pid"
        wait "$pid"
        loimi serve --config /wan.kdl --start-lan &
        pid=$!
    fi
    python3 /probe.py status "$phase"
    ip netns exec client python3 /probe.py client "$phase"
done
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo IDENTITY_CLEAN
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, socket, sys, time
from pathlib import Path

def wait(name, timeout):
    end = time.monotonic() + timeout
    while not Path("/tmp", name).exists():
        assert time.monotonic() < end, name
        time.sleep(.05)

if sys.argv[1] == "listening":
    wait("listening", 4)
    sys.exit(0)
phase = int(sys.argv[2])
if sys.argv[1] == "status":
    wait(f"batch{phase}", 74 if phase else 10)
    end = time.monotonic() + 5
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200
        feeds = {f["name"]: f for f in json.load(response)["subscriptions"]}
        conn.close()
        states = [feeds[n]["state"] for n in ("alpha", "beta")]
        if states == [["ready", "ready"], ["ready", "stale"], ["stale", "stale"]][phase] and all(
                f["refresh_attempts"] == (2 if phase == 1 else 1) for f in feeds.values()):
            break
        assert time.monotonic() < end, feeds
        time.sleep(.05)
    assert all(f["cached"] and f["nodes"] == 1 for f in feeds.values())
    if phase == 1:
        assert feeds["alpha"]["last_refresh"]["published"]
        assert not feeds["beta"]["last_refresh"]["published"]
    snapshots = {p.name: p.read_bytes() for p in Path("/tmp/network.toml.subscriptions").glob("*.snapshot")}
    assert len(snapshots) == 2
    for name, data in snapshots.items():
        previous = Path("/tmp", name)
        if phase:
            assert (previous.read_bytes() != data) == (phase == 1 and b"3130" in data)
        previous.write_bytes(data)
    print("IDENTITY_STATUS", phase, states, flush=True)
else:
    for dest, expected in ((9101, b"3130" if phase else b"3128"), (9102, b"3129")):
        with socket.create_connection(("10.13.0.200", dest), timeout=3) as client:
            client.sendall(b"?")
            reply = client.makefile("rb").read(4)
            assert reply == expected, (phase, dest, reply)
            print("IDENTITY_ROUTE", phase, dest, reply.decode(), flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE, timeout=110)
    if not {"IDENTITY_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-45:]))
    print("\n".join(line for line in lines if line.startswith("IDENTITY_")))
