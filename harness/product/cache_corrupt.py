#!/usr/bin/env python3
"""KVM: offline restart must not publish a damaged but parseable subscription."""
import cache_failure as fixture
import wan_smoke as wan

INIT = fixture.INIT.replace("python3 /probe.py", "python3 /probe.py seed") + """
wait "$peer" || test "$?" = 143
python3 /probe.py corrupt
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py offline
ip netns exec router python3 /peer.py &
peer=$!
python3 /probe.py recover
kill "$pid"
wait "$pid"
kill "$peer"
python3 /tcx.py lan0 ingress 0
echo CORRUPT_CLEAN
"""
PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import sys, time
from pathlib import Path
mode = sys.argv[1]
root = Path("/tmp/network.toml.subscriptions")
def snapshot():
    path, = root.glob("*.snapshot")
    return path
if mode == "corrupt":
    original = snapshot().read_bytes()
    assert original[32:].count(b"3128") == 1
    changed = original[:32] + original[32:].replace(b"3128", b"3138")
    json.loads(changed[32:])
    snapshot().write_bytes(changed)
    sys.exit(0)
for _ in range(100):
    time.sleep(.1)
    try:
        _, raw = get("/api/v1/proxy/status", 200, True)
    except ConnectionRefusedError:
        continue
    status = json.loads(raw)
    feed, = status["subscriptions"]
    if mode == "offline":
        assert feed["nodes"] == status["nodes"] == 0 and not feed["cached"], feed
        if feed["state"] != "failed":
            continue
        assert feed["last_error"] == "download"
        assert b"3138" in snapshot().read_bytes()
    elif feed["cached"] and feed["state"] == "ready":
        assert feed["nodes"] == 1 and b"3128" in snapshot().read_bytes()
    else:
        continue
    print("CACHE", mode, flush=True)
    break
else:
    raise AssertionError(mode)
"""

if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG, INIT, fixture.PEER, PROBE)
    required = {"CACHE seed", "CACHE offline", "CACHE recover", "CORRUPT_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
