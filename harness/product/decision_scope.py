#!/usr/bin/env python3
"""D-OBS-01: correlate bounded, redacted decisions with offline WAN observations."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "privateRelay" { protocol "http"; host "192.0.2.1"; port 3128; }
    rule { port "9091"; action "direct"; }
    rule { port "9092"; action "reject"; }
    default "node:privateRelay"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py first
python3 /probe.py initial
ip netns exec client python3 /probe.py client
wait "$observer"
python3 /probe.py status
kill -TERM "$pid"
wait "$pid"
"""

PEER = r"""
import select, socket
origin = "10.13.0.200"
traps = [socket.create_server((origin, port)) for port in (9092, 9093, 9094)]
relay = socket.create_server(("192.0.2.1", 3128))
direct = socket.create_server((origin, 9091))
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.bind((origin, 9091))
for _ in range(17):
    with direct.accept()[0] as conn:
        assert conn.recv(1) == b"x"
        conn.sendall(b"d")
data, addr = udp.recvfrom(32)
assert data == b"privatePayload"
udp.sendto(b"u", addr)
for port in (9093, 9094):
    with relay.accept()[0] as conn, conn.makefile("rb") as stream:
        assert stream.readline() == f"CONNECT {origin}:{port} HTTP/1.1\r\n".encode()
        while stream.readline() not in (b"", b"\r\n"):
            pass
        if port == 9094:
            conn.sendall(b"HTTP/1.1 403 Forbidden\r\n\r\n")
        else:
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert stream.read(1) == b"x"
            conn.sendall(b"p")
assert not select.select(traps, [], [], .3)[0], "unexpected direct connection"
print("WAN_PATHS_OK")
"""

PROBE = f"token = {wan.TOKEN!r}\n" + r"""
import http.client, json, socket, sys

def exchange(port, expected):
    try:
        with socket.create_connection(("10.13.0.200", port), timeout=3) as conn:
            conn.sendall(b"x")
            reply = conn.recv(1)
    except (ConnectionResetError, BrokenPipeError, ConnectionRefusedError):
        reply = b""
    assert reply == expected, port

if sys.argv[1] == "first":
    exchange(9091, b"d")
    sys.exit(0)

if sys.argv[1] == "client":
    for _ in range(16):
        exchange(9091, b"d")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(3)
        udp.connect(("10.13.0.200", 9091))
        udp.send(b"privatePayload")
        assert udp.recv(1) == b"u"
    exchange(9092, b"")
    exchange(9093, b"p")
    exchange(9094, b"")
    sys.exit(0)

conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + token})
response = conn.getresponse()
assert response.status == 200
status = json.load(response)
import subprocess
report = json.loads(subprocess.check_output(["loimi", "proxy", "diagnostics", "--config", "/wan.kdl"], timeout=5))
assert report["redacted"] is True
for key in ("recent_decisions", "decisions_evicted", "endpoint_cache"):
    assert report[key] == status[key], key
rows = status.get("recent_decisions")
assert isinstance(rows, list), "missing recent_decisions array"
initial = sys.argv[1] == "initial"
evicted = 0 if initial else 5
assert type(status["decisions_evicted"]) is int and status["decisions_evicted"] == evicted
expected = [("tcp", "direct", "connected")]
if not initial:
    expected = expected * 12 + [("udp", "direct", "connected"),
                                ("tcp", "reject", "rejected"),
                                ("tcp", "proxy", "connected"),
                                ("tcp", "proxy", "failed")]
assert len(rows) == len(expected), len(rows)
for sequence, (row, decision) in enumerate(zip(reversed(rows), expected), evicted + 1):
    fields = {"sequence", "network", "action", "result", "attempts", "reason", "domain_source"}
    fields.add("borrowed_dns_health")
    assert set(row) == fields, "unexpected decision fields"
    assert row["borrowed_dns_health"] is False, sequence
    assert row["reason"] == {"rejected": "policy_denied", "failed": "transport_failed"}.get(decision[2])
    assert row["attempts"] == int(decision[1] != "reject")
    assert type(row["sequence"]) is int and row["sequence"] == sequence
    assert type(row["attempts"]) is int and row["attempts"] >= 0
    assert (row["network"], row["action"], row["result"]) == decision, sequence
if not initial:
    print("DECISIONS_OK")
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"WAN_PATHS_OK", "DECISIONS_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-18:]))
    print("DECISION_SCOPE_OK retained=16 direct reject proxy failed")
