#!/usr/bin/env python3
"""KVM: replacing a feed URL invalidates same-name selection requests."""
import delegated_proxy as base
import wan_smoke as wan


INIT = base.INIT.split("python3 /probe.py ready")[0] + """
client() { ip netns exec client python3 /probe.py route "$1"; }
python3 /probe.py snapshot
client 3128
python3 /probe.py swap
client 3128
python3 /probe.py choose
client 3130
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo SWAP_OK
"""

PEER = base.PEER.split("                current = profile")[0] + r"""
                current = profile.replace(b"3129", b"3130") if requests[-1] == b"/new" else profile
                conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                             + str(len(current)).encode() + b"\r\n\r\n" + current)
    fetch(3)
    assert set(requests) == {b"/pool", b"/closed", b"/rules"}
    for step, expected in enumerate((3128, 3128, 3130)):
        while server in select.select([server] + listeners, [], [], 10)[0]:
            fetch(1)
        if step:
            assert b"/new" in requests
        sock, = select.select(listeners, [], [], 1)[0]
        assert sock.getsockname()[1] == expected
        conn, addr = sock.accept()
        with conn:
            assert addr[0] == "192.0.2.2"
            stream = conn.makefile("rb")
            assert stream.readline() == b"CONNECT 10.13.0.200:9101 HTTP/1.1\r\n"
            while stream.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert conn.recv(1) == b"?"
            conn.sendall(str(expected).encode())
            print("EXIT", step, expected, flush=True)
"""

PROBE = base.PROBE.split('if mode in ("select"')[0] + r"""
from pathlib import Path

def group(old=None):
    for _ in range(80):
        try:
            _, body = get("/api/v1/proxy/groups", 200, True)
            for row in json.loads(body)["groups"]:
                if row["subscription"] == "pool" and row["group"] == "edge" and row["revision"] != old:
                    return row
        except ConnectionRefusedError:
            pass
        time.sleep(.1)
    raise AssertionError("group revision did not appear")

snapshot = Path("/tmp/old.json")
if mode == "snapshot":
    snapshot.write_text(json.dumps(group()))
    sys.exit(0)

old = json.loads(snapshot.read_text())
change = dict(subscription="pool", group="edge", member="backup")
if mode == "swap":
    config = Path("/wan.kdl")
    config.write_text(config.read_text().replace("8088/pool", "8088/new"))
    post("reload", {})
    current = group(old["revision"])
    assert current["members"] == old["members"]
    assert current["selected"] == old["selected"] == "relay"
    for member in ("backup", None):
        request = dict(change, member=member)
        refused = post("groups/select", dict(request, expected_revision=old["revision"]), 409)
        assert refused["kind"] == "revision_conflict", refused
        post("groups/select", request, 400)
    assert group()["revision"] == current["revision"]
    print("REPLAY_OK", flush=True)
elif mode == "choose":
    post("groups/select", dict(change, expected_revision=group()["revision"]))
    assert group()["selected"] == "backup"
"""


if __name__ == "__main__":
    lines = wan.run_vm(base.CONFIG, INIT, PEER, PROBE)
    if {"REPLAY_OK", "SWAP_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print(*(line for line in lines if line.startswith(("EXIT ", "REPLAY_OK", "SWAP_OK"))))
