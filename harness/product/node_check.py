#!/usr/bin/env python3
"""KVM: only authorized manual checks may reach the named relay and configured target."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "other" { protocol "http"; host "192.0.2.1"; port 3129; }
    probe-http "10.13.0.200:80"
    default "node:other"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
while [ ! -S /tmp/ready ]; do sleep 0.05; done
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo NODE_CHECK_CLEAN
"""

PEER = r"""
import os, select, socket

edge = socket.create_server(("192.0.2.1", 3128))
other = socket.create_server(("192.0.2.1", 3129))
direct = socket.create_server(("10.13.0.200", 80))
override = socket.create_server(("10.13.0.200", 81))
listeners = [edge, other, direct, override]
control = socket.socket(socket.AF_UNIX)
control.bind("/tmp/control")
control.listen()
os.rename("/tmp/control", "/tmp/ready")

def serve(server):
    conn, peer = server.accept()
    conn.settimeout(3)
    assert peer[0] == "192.0.2.2", peer
    with conn, conn.makefile("rb") as request:
        for start in (b"CONNECT 10.13.0.200:80", b"GET /"):
            assert request.readline().split()[:2] == start.split(), start
            headers = []
            while True:
                line = request.readline()
                assert line
                if line == b"\r\n":
                    break
                headers.append(line.strip().lower())
            if start == b"GET /":
                assert b"host: 10.13.0.200:80" in headers
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")

# Drain the immediate health round, then finish before the next 30s tick.
pending = {edge, other}
while pending:
    ready = select.select(listeners, [], [], 10)[0]
    assert ready, "missing initial health probe"
    for server in ready:
        assert server in pending, server
        pending.remove(server)
        serve(server)
channel = control.accept()[0]
channel.settimeout(8)
for phase in (b"api", b"cli"):
    channel.sendall(b"R")
    assert channel.recv(1) == b"A"
    assert not select.select(listeners, [], [], .2)[0], phase
    channel.sendall(b"K")
    assert select.select(listeners, [], [], 5)[0] == [edge], phase
    serve(edge)
channel.sendall(b"R")
assert channel.recv(1) == b"D"
assert not select.select(listeners, [], [], .5)[0]
print("NODE_CHECK_EGRESS", flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, socket, subprocess

def post(body, expected, auth=True, action="check"):
    headers = {"Content-Type": "application/json"}
    if auth:
        headers["Authorization"] = "Bearer " + TOKEN
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/proxy/" + action, json.dumps(body), headers)
    response = conn.getresponse()
    raw = response.read()
    conn.close()
    assert response.status == expected, (action, expected, response.status)
    if expected == 200 and action == "check":
        return json.loads(raw)

def arm():
    channel.sendall(b"A")
    assert channel.recv(1) == b"K"

channel = socket.socket(socket.AF_UNIX)
channel.connect("/tmp/ready")
channel.settimeout(12)
assert channel.recv(1) == b"R"
check = dict(name="edge", network="tcp")
post(check, 401, auth=False)
post(dict(check, target="10.13.0.200:81"), 400)
post(dict(check, name="missing"), 409)
arm()
expected = dict(network="tcp", ok=True)
assert post(check, 200) == expected
assert channel.recv(1) == b"R"
arm()
out = subprocess.check_output(["loimi", "proxy", "check", "edge", "--network", "tcp",
                               "--config", "/wan.kdl"], timeout=5)
assert json.loads(out) == expected
assert channel.recv(1) == b"R"
post({}, 200, action="pause")
post(check, 409)
channel.sendall(b"D")
print("NODE_CHECK_PERMISSIONS", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE, timeout=55)
    expected = {"NODE_CHECK_PERMISSIONS", "NODE_CHECK_EGRESS", "NODE_CHECK_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
