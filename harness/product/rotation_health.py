#!/usr/bin/env python3
"""A delayed empty reply follows the old dial identity, not just its name."""
import credential_proxy as base
import wan_smoke as wan

INIT = base.INIT.replace("ip netns exec client python3 /probe.py", """
ip netns exec client python3 /probe.py old
python3 /probe.py ended
ip netns exec client python3 /probe.py fresh""").replace('wait "$observer"', 'wait "$observer"\npython3 /probe.py status')
COMMON = r"""
import time
from pathlib import Path
target = "10.13.0.200"
def wait(name):
    deadline = time.monotonic() + 12
    while not Path("/tmp/" + name).exists():
        assert time.monotonic() < deadline, name
        time.sleep(.05)
"""

PEER = COMMON + base.PEER_HELPERS + r"""
import select
def entries(version):
    return [dict(name=name, protocol=protocol, host=node, port=3128+i, username="fixture",
                 password=version if i == rotated else "old")
            for i, name in enumerate(("primary", "backup"))]

listeners = [socket.create_server((node, p)) for p in (3128, 3129)]
threading.Thread(target=publish, daemon=True).start()
with tunnel(listeners[0], b"old", target) as old:
    assert old.recv(32, socket.MSG_WAITALL) == b"old"
    Path("/tmp/rotate").touch()
    wait("served-new")
    old.shutdown(socket.SHUT_WR)
assert select.select(listeners, [], [], 6)[0] == [listeners[rotated]]
with tunnel(listeners[rotated], b"new", target) as fresh:
    assert fresh.recv(32, socket.MSG_WAITALL) == b"fresh"
    fresh.sendall(b"ack")
assert not select.select(listeners, [], [], .2)[0]
print("ROTATED_EXIT", listeners[rotated].getsockname()[1], flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys
def exchange(payload):
    with socket.create_connection((target, 9090), timeout=18) as client:
        client.sendall(payload)
        client.shutdown(socket.SHUT_WR)
        return client.makefile("rb").read()

if sys.argv[1] == "old":
    wait("served-old")
    assert exchange(b"old") == b""
    assert Path("/tmp/served-new").exists()
elif sys.argv[1] == "fresh":
    assert exchange(b"fresh") == b"ack"
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    feed, = status["subscriptions"]
    assert feed["content_revision"] == 2 and status["generation"] == 1, feed
    traffic = status["traffic"]
    if sys.argv[1] == "ended":
        assert traffic["upload_bytes"] == 3 and traffic["download_bytes"] == 0, traffic
        end = status["last_tcp_end"]
        assert end == dict(upload_bytes=3, flushed_upload_bytes=3, download_bytes=0,
                           reason="unexpected_eof"), end
        sys.exit(0)
    assert traffic["upload_bytes"] == 8 and traffic["download_bytes"] == 3, traffic
    assert status["last_tcp_end"] == dict(upload_bytes=5, flushed_upload_bytes=5,
                                          download_bytes=3, reason="completed")
    print("TRAFFIC_OK", flush=True)
"""

if __name__ == "__main__":
    for protocol in ("http", "socks5"):
        for rotated in (0, 1):
            setup = f"ipv6 = False\nprotocol = {protocol!r}\nrotated = {rotated}\n"
            lines = wan.run_vm(base.CONFIG, INIT, setup + PEER, PROBE)
            if not {f"ROTATED_EXIT {3128+rotated}", "TRAFFIC_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
                raise SystemExit("\n".join(lines[-30:]))
            print("ROTATION_HEALTH_OK", protocol, 3128+rotated, flush=True)
