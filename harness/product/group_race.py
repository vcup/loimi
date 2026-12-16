#!/usr/bin/env python3
"""Two writers select different members using one revision; only one may win."""
import revision_swap as base
import wan_smoke as wan

INIT = base.INIT.split("python3 /probe.py snapshot")[0] + r"""
python3 /probe.py ready
python3 /probe.py race
client "$(cat /tmp/winner)"
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo GROUP_RACE_CLEAN
"""
PEER = base.PEER.split("    for step, expected")[0] + r"""
    sock, = select.select(listeners, [], [], 12)[0]
    with open("/tmp/winner") as f:
        expected = int(f.read())
    assert sock.getsockname()[1] == expected
    conn, addr = sock.accept()
    with conn, conn.makefile("rb") as stream:
        assert addr[0] == "192.0.2.2"
        assert stream.readline() == b"CONNECT 10.13.0.200:9101 HTTP/1.1\r\n"
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read(1) == b"?"
        conn.sendall(str(expected).encode())
        print("EXIT", expected, flush=True)
"""

PROBE = base.PROBE.split("snapshot = Path")[0].replace(
    "assert response.status == expected, (path, response.status)\n        return json.loads(response.read())",
    "return response.status, json.loads(response.read())",
) + r"""
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
revision = group()["revision"]
barrier = Barrier(2)
def choose(member):
    barrier.wait(timeout=3)
    return post("groups/select", dict(subscription="pool", group="edge", member=member, expected_revision=revision))
ports = {"relay":3128, "backup":3129}
with ThreadPoolExecutor(max_workers=2) as pool:
    results = dict(zip(ports, pool.map(choose, ports)))
assert sorted(code for code, _ in results.values()) == [200, 409], results
winner, = [name for name, (code, _) in results.items() if code == 200]
assert group(revision)["selected"] == winner
for code, data in results.values():
    if code == 409:
        assert data["kind"] == "revision_conflict"
Path("/tmp/winner").write_text(str(ports[winner]))
print("GROUP_RACE_OK", winner, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(base.base.CONFIG, INIT, PEER, PROBE)
    if "GROUP_RACE_CLEAN" not in lines or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-30:]))
    print(*(line for line in lines if line.startswith(("GROUP_RACE", "EXIT "))))
