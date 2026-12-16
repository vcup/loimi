#!/usr/bin/env python3
"""KVM: reject login HTML and invalid nodes, then publish a new relay."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "feed" { url "http://192.0.2.1:8088/private"; interval-secs 4; }
    default "group:feed"
}
"""

PEER_BODY = r"""
import json, select, socket
from pathlib import Path

http, old, new = listeners = [socket.create_server(("192.0.2.1", port))
                            for port in (8088, 3128, 3129)]
direct = socket.create_server(("10.13.0.200", 9101))
listeners.append(direct)
Path("/tmp/listening").touch()
for phase in range(7):
    assert select.select(listeners, [], [], 12)[0] == [http]
    with http.accept()[0] as conn, conn.makefile("rb") as request:
        assert request.readline().startswith(b"GET /private ")
        while request.readline() not in (b"", b"\r\n"):
            pass
        relay = dict(name="relay", protocol="http", host="192.0.2.1", port=3128)
        body = (json.dumps([relay]).encode(),
                b"<html><form>Login<input type=password></form></html>",
                json.dumps([dict(relay, port=0), dict(relay, name="bad", port=65536)]).encode(),
                b"custom+v1://private.test:443",
                b"ss://YWVzLTEyOC1nY206aGlkZGVu@private.test:443/?plugin=unknown%3Bx",
                b"socks5://private.test:99999",
                json.dumps([dict(relay, port=3129)]).encode())[phase]
        status = statuses[phase] if statuses else 200
        if status != 200:
            body = b"private-http-body"
        conn.sendall(f"HTTP/1.1 {status} Response\r\nConnection: close\r\nContent-Length: ".encode()
                     + str(len(body)).encode() + b"\r\n\r\n" + body)
    Path(f"/tmp/batch{phase}").touch()
    proxy = new if phase == 6 else old
    assert select.select(listeners, [], [], 8)[0] == [proxy]
    conn, peer = proxy.accept()
    with conn, conn.makefile("rb") as request:
        assert peer[0] == "192.0.2.2"
        assert request.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:9101"]
        while request.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert request.read(1) == b"?"
        conn.sendall(str(proxy.getsockname()[1]).encode())
assert not select.select([direct], [], [], .3)[0]
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py listening
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
for phase in 0 1 2 3 4 5 6; do
    python3 /probe.py status "$phase"
    ip netns exec client python3 /probe.py client "$phase"
done
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
"""

PROBE_BODY = f"TOKEN = {wan.TOKEN!r}\n" + r"""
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
    wait(f"batch{phase}", 12)
    end = time.monotonic() + 4
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200
        feed, = json.load(response)["subscriptions"]
        conn.close()
        if feed["refresh_attempts"] == phase + 1 and feed["state"] == ("stale" if 0 < phase < 6 else "ready"):
            assert feed["cached"] and feed["nodes"] == 1
            assert feed["content_revision"] == (2 if phase == 6 else 1)
            snapshot, = Path("/tmp/network.toml.subscriptions").glob("*.snapshot")
            baseline = Path("/tmp/original.snapshot")
            data = snapshot.read_bytes()
            assert data
            result = feed["last_refresh"]
            assert result["published"] is (phase in (0, 6)), feed
            assert "private" not in json.dumps(feed)
            if statuses:
                code = statuses[phase]
                assert feed["last_http_status"] == (None if code == 200 else code)
                assert feed["last_error"] == (None if code == 200 else "download")
            counts = result["parsed_nodes"], result["rejected_nodes"]
            if statuses and 0 < phase < 6:
                assert counts == (None, None)
            else:
                assert counts == ((1, 0), (None, None), (0, 2), (0, 1), (0, 1), (0, 1), (1, 0))[phase], feed
            if not statuses and 3 <= phase <= 5:
                assert feed["last_error"] == ("unsupported_protocol", "unsupported_plugin", "invalid_node")[phase - 3], feed["last_error"]
            if phase == 0:
                baseline.write_bytes(data)
            else:
                assert (baseline.read_bytes() != data) == (phase == 6)
            print("FEED", phase, feed["state"], feed["last_refresh"], flush=True)
            break
        assert time.monotonic() < end, feed
        time.sleep(.05)
else:
    with socket.create_connection(("10.13.0.200", 9101), timeout=3) as client:
        client.sendall(b"?")
        reply = client.makefile("rb").read(4)
        assert reply == (b"3129" if phase == 6 else b"3128"), (phase, reply)
        print("ROUTE", phase, reply.decode(), flush=True)
"""

PEER = "statuses = None\n" + PEER_BODY
PROBE = "statuses = None\n" + PROBE_BODY


def run(statuses=None):
    setup = f"statuses = {statuses!r}\n"
    lines = wan.run_vm(CONFIG, INIT, setup + PEER_BODY, setup + PROBE_BODY)
    expected = {"ROUTE 0 3128", "ROUTE 1 3128", "ROUTE 2 3128", "ROUTE 3 3128", "ROUTE 4 3128", "ROUTE 5 3128", "ROUTE 6 3129", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected or line.startswith("FEED ")))


if __name__ == "__main__":
    run()
    run((200, 403, 429, 503, 302, 401, 200))
