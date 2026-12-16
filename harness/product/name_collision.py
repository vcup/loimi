#!/usr/bin/env python3
"""KVM: reject duplicate effective names without replacing the live feed."""
from feed_reject import CONFIG, INIT, PEER as HTTP_PEER
import wan_smoke as wan

# Keep the seven-round HTTP observer and replace only its response selection.
BATCHES = (
    "http://192.0.2.1:3128#old",
    "http://192.0.2.1:3129#A\nhttp://192.0.2.1:3128#A",
    "http://192.0.2.1:3129#A\nhttp://192.0.2.1:3128#%41",
    "http://192.0.2.1:3129#%41\nhttp://192.0.2.1:3128#A",
    "http://192.0.2.1:3129\nhttp://192.0.2.1:3128#192.0.2.1:3129",
    "http://192.0.2.1:3129#%20\nhttp://192.0.2.1:3128#192.0.2.1:3129",
    "http://192.0.2.1:3129#A\nhttp://192.0.2.1:3129#a",
)
prefix, responses = HTTP_PEER.split("        relay = ", 1)
_, observer = responses.split("[phase]\n", 1)
PEER = prefix + f"        body = {BATCHES!r}[phase].encode()\n" + observer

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
            assert feed["cached"] and feed["nodes"] == (2 if phase == 6 else 1)
            assert feed["content_revision"] == (2 if phase == 6 else 1)
            snapshot, = Path("/tmp/network.toml.subscriptions").glob("*.snapshot")
            baseline = Path("/tmp/original.snapshot")
            data = snapshot.read_bytes()
            assert data
            result = feed["last_refresh"]
            assert result["published"] is (phase in (0, 6)), feed
            if 0 < phase < 6:
                assert feed["last_error"] == "invalid_node", feed
                assert (result["parsed_nodes"], result["rejected_nodes"]) == (1, 1), feed
                assert result["persisted"] is None, feed
            else:
                assert result["parsed_nodes"] == feed["nodes"] and result["rejected_nodes"] == 0, feed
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

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"ROUTE 0 3128", "ROUTE 1 3128", "ROUTE 2 3128", "ROUTE 3 3128", "ROUTE 4 3128", "ROUTE 5 3128", "ROUTE 6 3129", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected or line.startswith("FEED ")))