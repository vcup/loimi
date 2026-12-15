#!/usr/bin/env python3
"""KVM: revoke nested subscription DIRECT while a LAN stream is alive."""
import wan_smoke as wan


CONFIG = wan.CONFIG + """proxy {
    subscription "rules" { url "http://192.0.2.1:8088/profile"; interval-secs 3600; policy "rules"; allow-direct #true; }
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
python3 /probe.py
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo NESTED_CLEAN
"""

PEER = r"""
import select, socket, threading

profile = b'''proxies:
  - {name: relay, type: http, server: 192.0.2.1, port: 3128}
proxy-groups:
  - {name: inner, type: select, proxies: [DIRECT]}
  - {name: outer, type: select, proxies: [inner]}
rules:
  - DST-PORT,9101,outer
  - MATCH,REJECT
'''

def serve(feed):
    while True:
        with feed.accept()[0] as conn:
            conn.recv(4096)
            conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % len(profile) + profile)

origin = socket.create_server(("10.13.0.200", 9101))
feed = socket.create_server(("192.0.2.1", 8088))
threading.Thread(target=serve, args=(feed,), daemon=True).start()
open("/tmp/listening", "w").close()
origin.settimeout(20)
with origin.accept()[0] as held:
    for marker in (b"A", b"B", b""):
        assert select.select([held, origin], [], [], 10)[0] == [held], "unexpected new connection or timeout"
        assert held.recv(1) == marker
        if marker:
            held.sendall(marker)
print("ONE_ORIGIN_STREAM", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, time
from pathlib import Path

def ready():
    feeds = []
    for _ in range(80):
        try:
            _, body = get("/api/v1/proxy/status", 200, True)
        except ConnectionRefusedError:
            time.sleep(.1)
            continue
        feeds = json.loads(body)["subscriptions"]
        if len(feeds) == 1 and all(f["state"] == "ready" for f in feeds):
            break
        time.sleep(.1)
    else:
        raise AssertionError([(f["name"], f["state"]) for f in feeds])

ready()
target = ("10.13.0.200", 9101)
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    with socket.create_connection(target, timeout=4) as held:
        held.sendall(b"A")
        assert held.recv(1) == b"A"
        os.setns(gateway.fileno())
        config = Path("/wan.kdl")
        config.write_text(config.read_text().replace("allow-direct #true", "allow-direct #false"))
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
        conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200, response.status
        assert json.loads(response.read())["generation"] == 2
        conn.close()
        ready()
        os.setns(lan.fileno())
        with socket.create_connection(target, timeout=4) as fresh:
            try:
                fresh.sendall(b"X")
                assert fresh.recv(1) == b""
            except ConnectionResetError:
                pass
        held.sendall(b"B")
        assert held.recv(1) == b"B"
print("NESTED_REVOKED", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"ONE_ORIGIN_STREAM", "NESTED_REVOKED", "NESTED_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("Nested DIRECT revoked for new connections, existing stream survived reload")
