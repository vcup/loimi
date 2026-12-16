#!/usr/bin/env python3
"""KVM: refresh sibling resources together and publish only complete batches."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "remote" {
        url "http://192.0.2.1:8088/main"
        interval-secs 3600
        policy "rules"
        provider-url "http://192.0.2.1:8088/ports"
        node-provider-url "http://192.0.2.1:8088/nodes"
    }
    default "group:remote"
}
"""

PEER = r"""
import select, socket, time
from pathlib import Path

profile = b'''proxy-providers:
  pool: {type: http, interval: 60, url: http://192.0.2.1:8088/nodes}
proxy-groups:
  - {name: edge, type: select, use: [pool]}
rule-providers:
  allowed: {type: http, behavior: classical, format: text, interval: 60, url: http://192.0.2.1:8088/ports}
rules:
  - RULE-SET,allowed,edge
  - MATCH,REJECT
'''
http, first, second = listeners = [socket.create_server(("192.0.2.1", port))
                                   for port in (8088, 3128, 3129)]
Path("/tmp/listening").touch()
previous = {}
for phase, port in enumerate((3128, 3128, 3128, 3129)):
    pending = {b"/ports", b"/nodes"} if phase else {b"/main", b"/ports", b"/nodes"}
    while pending:
        ready = select.select(listeners, [], [], 70 if phase and len(pending) == 2 else 8)[0]
        assert ready == [http], (phase, pending, ready)
        conn, peer = http.accept()
        with conn, conn.makefile("rb") as request:
            assert peer[0] == "192.0.2.2"
            method, path = request.readline().split()[:2]
            assert method == b"GET" and path in pending, (phase, path, pending)
            pending.remove(path)
            while request.readline() not in (b"", b"\r\n"):
                pass
            status = b"200 OK"
            if path == b"/main":
                body = profile
            elif path == b"/ports":
                body = b"DST-PORT,9102\n" if phase == 2 else b"DST-PORT,9101\n"
                if phase == 1:
                    status, body = b"503 Unavailable", b""
            else:
                node = b"3129" if phase else b"3128"
                body = b"proxies:\n  - {name: relay, type: http, server: 192.0.2.1, port: " + node + b"}\n"
                if phase == 2:
                    status, body = b"503 Unavailable", b""
            # Both initial fetched_at values must land in the same wall-clock second.
            if phase == 0 and len(pending) == 1:
                time.sleep(1.02 - time.time() % 1)
                aligned = int(time.time())
            now = time.monotonic()
            print("PAIR_GET", phase, path.decode(), status.decode(), round(now, 3), flush=True)
            if phase:
                assert 58 <= now - previous[path] < 70, (phase, path, previous, now)
            previous[path] = now
            conn.sendall(b"HTTP/1.1 " + status + b"\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
    if not phase:
        assert int(time.time()) == aligned
    Path(f"/tmp/batch{phase}").touch()
    expected = second if phase == 3 else first
    ready = select.select(listeners, [], [], 10)[0]
    assert ready == [expected], (phase, ready)
    conn, peer = expected.accept()
    with conn, conn.makefile("rb") as request:
        assert peer[0] == "192.0.2.2"
        assert request.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:9101"]
        while request.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert request.read(1) == b"?"
        conn.sendall(str(port).encode())
assert not select.select(listeners, [], [], 1)[0]
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py listening
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
for phase in 0 1 2 3; do
    python3 /probe.py status "$phase"
    ip netns exec client python3 /probe.py client "$phase"
done
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo PAIR_CLEAN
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
    end = time.monotonic() + 4
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200
        feed, = json.load(response)["subscriptions"]
        conn.close()
        if (feed["state"] == ("stale" if phase in (1, 2) else "ready")
                and feed["refresh_attempts"] == 1 + phase):
            published = phase in (0, 3)
            assert feed["last_refresh"] == dict(candidate_nodes=1 if published else None,
                                                parsed_nodes=1 if published else None,
                                                rejected_nodes=0 if published else None,
                                                published=published, persisted=True if published else None)
            assert feed["content_revision"] == (2 if phase == 3 else 1)
            print("PAIR_REVISION", phase, feed["refresh_attempts"], feed["content_revision"], flush=True)
            assert feed["name"] == "remote" and feed["cached"] and feed["nodes"] == 1
            assert feed["last_error"] == ("provider" if phase in (1, 2) else None)
            assert feed["last_http_status"] is None, "resource response attributed to main feed"
            snapshot, = Path("/tmp/network.toml.subscriptions").glob("*.snapshot")
            baseline = Path("/tmp/original.snapshot")
            if phase == 0:
                baseline.write_bytes(snapshot.read_bytes())
            else:
                assert (baseline.read_bytes() == snapshot.read_bytes()) == (phase != 3)
            print("PAIR_STATUS", phase, feed["state"], feed["last_error"], flush=True)
            break
        assert time.monotonic() < end, feed["state"]
        time.sleep(.05)
else:
    with socket.create_connection(("10.13.0.200", 9101), timeout=3) as client:
        client.sendall(b"?")
        reply = client.makefile("rb").read(4)
        assert reply == (b"3129" if phase == 3 else b"3128"), (phase, reply)
        print("PAIR_ROUTE", phase, reply.decode(), flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE, timeout=245)
    expected = {"PAIR_ROUTE 0 3128", "PAIR_ROUTE 1 3128", "PAIR_ROUTE 2 3128", "PAIR_ROUTE 3 3129",
                "PAIR_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-45:]))
    print("\n".join(line for line in lines if line.startswith("PAIR_") or line in expected))
