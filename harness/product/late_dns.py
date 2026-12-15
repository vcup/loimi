#!/usr/bin/env python3
"""Verify transparent UDP association lifetime across a late DNS response in KVM."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "relay" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    rule { network "udp"; port "53"; action "node:relay"; }
    default "reject"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
peer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py
wait "$peer"
python3 /probe.py status
kill "$pid"
wait "$pid"
"""

COMMON = r"""
import socket, time
question = b"\x04late\x04test\0\0\x01\0\x01"
counts = bytes.fromhex("0001000000000000")
def query(tx):
    return tx.to_bytes(2, "big") + bytes.fromhex("0100") + counts + question
def reply(tx):
    return tx.to_bytes(2, "big") + bytes.fromhex("8180") + counts + question
"""

PEER = COMMON + r"""
import select
address = ("192.0.2.1", 1080)
listener = socket.create_server(address)
listener.settimeout(15)
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind(address)
relay.settimeout(5)
control, peer = listener.accept()
control.settimeout(5)
assert peer[0] == "192.0.2.2"
assert control.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050100")
control.sendall(bytes.fromhex("0500"))
assert control.recv(10, socket.MSG_WAITALL) == bytes.fromhex("05030001000000000000")
control.sendall(bytes.fromhex("05000001c00002010438"))
header = bytes.fromhex("000000010a0d00c80035")
packet, source = relay.recvfrom(512)
assert source[0] == peer[0] and packet == header + query(1)
relay.sendto(header + reply(99), source)
assert not select.select([control, listener, relay], [], [], 22)[0], "control closed, reconnected or replayed"
relay.sendto(header + reply(1), source)
packet, second = relay.recvfrom(512)
assert second == source and packet == header + query(2)
assert not select.select([control, listener], [], [], 0)[0]
relay.sendto(header + reply(2), source)
# Keep the control stream alive until the LAN client received the last datagram.
from pathlib import Path
deadline = time.monotonic() + 6
while not Path("/tmp/second-received").exists():
    assert time.monotonic() < deadline
    time.sleep(.02)
print("ASSOCIATION_HELD", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + COMMON + r"""
import json, sys
if sys.argv[1:] == ["status"]:
    _, raw = get("/api/v1/proxy/status", 200, True)
    status = json.loads(raw)
    assert status["dns_health_timeouts"] == 1, status
    print("DNS_TIMEOUT_ONCE", flush=True)
    sys.exit(0)
client = socket.socket(type=socket.SOCK_DGRAM)
client.connect(("10.13.0.200", 53))
client.settimeout(5)
start = time.monotonic()
client.send(query(1))
assert client.recv(512) == reply(99)
client.settimeout(28)
assert client.recv(512) == reply(1)
assert time.monotonic() - start > 20
client.settimeout(5)
client.send(query(2))
assert client.recv(512) == reply(2)
from pathlib import Path
Path("/tmp/second-received").touch()
print("LATE_DNS_OK", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"LATE_DNS_OK", "ASSOCIATION_HELD", "DNS_TIMEOUT_ONCE", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("LATE_DNS_OK ASSOCIATION_HELD DNS_TIMEOUT_ONCE")
