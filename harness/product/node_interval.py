#!/usr/bin/env python3
"""KVM: refresh only the authorized node provider and observe a new CONNECT endpoint."""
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
ip netns exec client python3 /probe.py client
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo NODE_INTERVAL_CLEAN
"""

PEER = r"""
import select, socket, time

profile = b'''proxy-providers:
  pool: {type: http, interval: 60, url: http://192.0.2.1:8088/nodes}
  other: {type: http, interval: 60, url: http://192.0.2.1:8088/nodes-denied}
proxy-groups:
  - {name: edge, type: select, proxies: [stable]}
  - {name: stable, type: load-balance, strategy: consistent-hashing, use: [pool]}
'''
http = socket.create_server(("192.0.2.1", 8088))
first = socket.create_server(("192.0.2.1", 3128))
second = socket.create_server(("192.0.2.1", 3129))
listeners = [http, first, second]
open("/tmp/listening", "w").close()
for step, expected in enumerate((http, http, first, http, second)):
    ready = select.select(listeners, [], [], 70 if step == 3 else 12)[0]
    assert ready == [expected], (step, ready)
    conn, peer = expected.accept()
    with conn, conn.makefile("rb") as request:
        assert peer[0] == "192.0.2.2"
        start = request.readline().split()
        while request.readline() not in (b"", b"\r\n"):
            pass
        port = b"3128" if step < 3 else b"3129"
        if expected is http:
            assert start[:2] == [b"GET", b"/main" if step == 0 else b"/nodes"], start
            if step == 1:
                fetched = time.monotonic()
            if step == 3:
                assert 58 <= time.monotonic() - fetched < 70
            body = profile if not step else (
                b"proxies:\n  - {name: relay, type: http, server: 192.0.2.1, port: " + port + b"}\n")
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
            if step:
                open("/tmp/" + port.decode(), "w").close()
        else:
            assert start[:2] == [b"CONNECT", b"10.13.0.200:9101"], start
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert request.read(1) == b"?"
            conn.sendall(port)
assert not select.select(listeners, [], [], 1)[0]
print("NODE_REFRESH_ONLY", flush=True)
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
for port in (3128, 3129):
    wait(str(port), 70 if port == 3129 else 10)
    time.sleep(.2)  # Allow the gateway to publish the just-served node snapshot.
    end = time.monotonic() + 4
    while True:
        with socket.create_connection(("10.13.0.200", 9101), timeout=2) as client:
            try:
                client.sendall(b"?")
                if client.makefile("rb").read(4) == str(port).encode():
                    break
            except ConnectionResetError:
                pass
        assert time.monotonic() < end, port
        time.sleep(.1)
    print("NODE_RELAY", port, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE, timeout=105)
    expected = {"NODE_REFRESH_ONLY", "NODE_RELAY 3128", "NODE_RELAY 3129",
                "NODE_INTERVAL_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
