#!/usr/bin/env python3
"""KVM: a locally authorized provider changes routing before the feed refresh."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "remote" {
        url "http://192.0.2.1:8088/main"
        interval-secs 3600
        policy "rules"
        provider-url "http://192.0.2.1:8088/ports"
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
echo RESOURCE_CLEAN
"""

PEER = r"""
import select, socket, time

profile = b'''proxies:
  - {name: relay, type: http, server: 192.0.2.1, port: 3128}
rule-providers:
  allowed: {type: http, behavior: classical, format: text, interval: 60, url: http://192.0.2.1:8088/ports}
  forbidden: {type: http, behavior: classical, format: text, interval: 60, url: http://192.0.2.1:8088/deny}
rules:
  - RULE-SET,allowed,relay
  - MATCH,REJECT
'''
http = socket.create_server(("192.0.2.1", 8088))
relay = socket.create_server(("192.0.2.1", 3128))
open("/tmp/listening", "w").close()
for i, path in enumerate([b"/main", b"/ports", None, b"/ports", None]):
    readable = select.select([http, relay], [], [], 70 if i == 3 else 12)[0]
    assert readable == [http if path else relay], i
    conn, addr = readable[0].accept()
    with conn:
        assert addr[0] == "192.0.2.2"
        request = conn.makefile("rb")
        start = request.readline().split()
        while request.readline() not in (b"", b"\r\n"):
            pass
        port = b"9101" if i <= 2 else b"9102"
        if path:
            assert start[:2] == [b"GET", path], start
            if i == 1:
                first = time.monotonic()
            if i == 3:
                assert 58 <= time.monotonic() - first < 70
            body = profile if i == 0 else b"DST-PORT," + port + b"\n"
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
            if i:
                open("/tmp/" + port.decode(), "w").close()
        else:
            assert start[:2] == [b"CONNECT", b"10.13.0.200:" + port], start
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert request.read(1) == b"?"
            conn.sendall(port)
        request.close()
assert not select.select([http, relay], [], [], 1)[0]
print("AUTHORIZED_REFRESH_ONLY", flush=True)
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
for port in (9101, 9102):
    wait(str(port), 70 if port == 9102 else 10)
    end = time.monotonic() + 4
    while True:
        with socket.create_connection(("10.13.0.200", port), timeout=2) as client:
            try:
                client.sendall(b"?")
                if client.makefile("rb").read(4) == str(port).encode():
                    break
            except ConnectionResetError:
                pass
        assert time.monotonic() < end, port
        time.sleep(.1)
    print("RESOURCE_ROUTE", port, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE, timeout=105)
    expected = {"AUTHORIZED_REFRESH_ONLY", "RESOURCE_ROUTE 9101", "RESOURCE_ROUTE 9102",
                "RESOURCE_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
