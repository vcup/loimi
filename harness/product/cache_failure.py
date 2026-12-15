#!/usr/bin/env python3
"""KVM only. Reject an insecure cache directory and recover on the next refresh."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    subscription "feed" { url "http://192.0.2.1:8088/private"; interval-secs 1; }
    default "group:feed"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
peer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /probe.py
kill "$pid"
wait "$pid"
kill "$peer"
"""

PEER = r"""
import json, os, socket
listener = socket.create_server(("192.0.2.1", 8088))
while True:
    with listener.accept()[0] as conn:
        conn.settimeout(4)
        assert conn.makefile("rb").readline().startswith(b"GET /private ")
        count = 2 if os.path.exists("/tmp/updated") else 1
        body = json.dumps([dict(name=str(i), protocol="http", host="192.0.2.1", port=3128)
                           for i in range(count)]).encode()
        conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                     + str(len(body)).encode() + b"\r\n\r\n" + body)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import json, os, time
directory = "/tmp/network.toml.subscriptions"
def expect(nodes, cached):
    for _ in range(80):
        time.sleep(.1)
        _, raw = get("/api/v1/proxy/status", 200, True)
        assert b"/private" not in raw
        status = json.loads(raw)
        feed, = status["subscriptions"]
        if feed["state"] == "ready" and feed["nodes"] == nodes and feed["cached"] is cached:
            assert status["running"] and status["nodes"] == nodes
            assert feed["last_refresh"] == dict(candidate_nodes=nodes, parsed_nodes=nodes, rejected_nodes=0,
                                                 published=True, persisted=cached)
            assert feed["content_revision"] == nodes
            assert feed["persisted_revision"] == (nodes if cached else 1)
            return
    raise AssertionError((nodes, cached, feed))

expect(1, True)
snapshot, = [directory + "/" + f for f in os.listdir(directory) if f.endswith(".snapshot")]
original = open(snapshot, "rb").read()
assert original
os.chmod(directory, 0o755)  # cache::directory refuses group or other permissions.
open("/tmp/updated", "w").close()
expect(2, False)
assert open(snapshot, "rb").read() == original
print("CACHE_WRITE_REFUSED", flush=True)
os.chmod(directory, 0o700)
expect(2, True)
assert open(snapshot, "rb").read() != original
print("CACHE_WRITE_RECOVERED", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"CACHE_WRITE_REFUSED", "CACHE_WRITE_RECOVERED", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("CACHE_WRITE_REFUSED CACHE_WRITE_RECOVERED")
