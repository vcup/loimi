#!/usr/bin/env python3
"""Stop the gateway while a zero-reply half-closed flow is still uploading."""
import late_stream as base
import wan_smoke as wan

CONFIG = base.CONFIG.replace('host "192.0.2.1"', 'host "2001:db8:3::1"')

# Keep a separate IPv6 path up for observing FIN after managed IPv4 teardown.
INIT = base.INIT.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:3::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:3::1/64 dev edge nodad
ip netns exec router python3 /peer.py""").split("ip netns exec client python3 /probe.py")[0].replace(
    "/peer.py &", "/peer.py &\nobserver=$!",
) + """
ip netns exec client python3 /probe.py client &
client=$!
python3 /probe.py status
kill -TERM "$pid"
wait "$pid"
echo DAEMON_EXITED
wait "$observer"
wait "$client"
python3 /tcx.py lan0 ingress 0
"""

PEER = r"""
import socket
from pathlib import Path
with socket.create_server(("2001:db8:3::1", 3128), family=socket.AF_INET6) as listener:
    listener.settimeout(12)
    conn, peer = listener.accept()
    assert peer[0] == "2001:db8:3::2"
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(10)
        assert stream.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read(1) == b"?"
        conn.shutdown(socket.SHUT_WR)
        assert stream.read(4) == b"tail"
        Path("/tmp/uploaded").touch()
        assert stream.read() == b""
        assert Path("/tmp/stopping").exists()
        print("STOP_RELEASED", flush=True)
        Path("/tmp/released").touch()
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys, time
from pathlib import Path
def wait(name):
    deadline = time.monotonic() + 8
    while not Path("/tmp", name).exists():
        assert time.monotonic() < deadline, name
        time.sleep(.05)
if sys.argv[1] == "client":
    with socket.create_connection(("10.13.0.200", 9090), timeout=5) as conn:
        conn.sendall(b"?")
        assert conn.recv(1) == b""
        conn.sendall(b"tail")
        wait("released")
else:
    wait("uploaded")
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    assert status["tcp_sessions"] == 1 and status["running"]
    print("HALF_OPEN_ACTIVE", flush=True)
    Path("/tmp/stopping").touch()
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    events = ["HALF_OPEN_ACTIVE", "STOP_RELEASED", "LOIMI_VM_RESULT=0"]
    if "DAEMON_EXITED" not in lines or [line for line in lines if line in events] != events:
        raise SystemExit("\n".join(lines[-40:]))
    print(*events, sep="\n")
