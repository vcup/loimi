#!/usr/bin/env python3
"""EG-01: only explicit authorization lets a DNS sample rescue failed UDP routes."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "a" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    node "b" { protocol "socks5"; host "192.0.2.1"; port 1081; }
    group "pool" { strategy "fallback"; member "a"; member "b"; }
    probe-dns "10.13.0.200:53"
    borrow-dns-health #ENABLED
    rule { network "udp"; port "9000"; action "group:pool"; }
    default "reject"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
peer=$!
while ! test -e /tmp/ready; do sleep 0.05; done
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /probe.py baseline
ip netns exec client python3 /probe.py client
wait "$peer"
python3 /probe.py final
kill "$pid"
wait "$pid"
"""

COMMON = r"""
import socket, sys, time
from pathlib import Path
enabled = ENABLED
done = Path("/tmp/client-done")
"""

SOCKS = COMMON + r"""
import select
host = "192.0.2.1"
a, b = [socket.create_server((host, port)) for port in (1080, 1081)]
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind((host, 1081))
relay.settimeout(4)
Path("/tmp/ready").touch()

def associate(listener, success, port=1081):
    listener.settimeout(15)
    control, peer = listener.accept()
    print("ASSOC", listener.getsockname(), flush=True)
    control.settimeout(4)
    assert peer[0] == "192.0.2.2"
    assert control.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050100")
    control.sendall(bytes.fromhex("0500"))
    assert control.recv(10, socket.MSG_WAITALL) == bytes.fromhex("05030001000000000000")
    reply = bytes.fromhex("05000001c0000201") + port.to_bytes(2, "big")
    control.sendall(reply if success else bytes.fromhex("05010001000000000000"))
    return control

"""

PEER = SOCKS + r"""
# Only b has a valid active sample. Neither node can open the first data flow.
with associate(a, False):
    pass
with associate(b, True) as control:
    packet, source = relay.recvfrom(512)
    assert packet[:10] == bytes.fromhex("000000010a0d00c80035")
    assert packet[22:27] == bytes.fromhex("0000020001")
    answer = bytes.fromhex("81800001000100000000 0000020001 00000200010000003c0004026e7300")
    print("DNS", packet.hex(), answer.hex(), flush=True)
    relay.sendto(packet[:12] + answer, source)
    assert control.recv(1) == b""
for listener in (a, b):
    if closed_relay:
        # Each successful handshake commits a distinct flow to a closed UDP port.
        with associate(listener, True, 1082) as control:
            assert control.recv(1) == b""
    else:
        with associate(listener, False):
            pass
if enabled:
    control = associate(b, True)
    packet, source = relay.recvfrom(512)
    assert packet == bytes.fromhex("000000010a0d00c82328") + b"retry", packet
    relay.sendto(packet, source)
else:
    # Without a borrowable sample, the bounded cooling retry dials both cooled
    # members once and fails both handshakes (no relay packet is sent). This
    # happens both for an open relay and for a closed one: the handshake fails
    # before any relay packet.
    for listener in (a, b):
        with associate(listener, False):
            pass
deadline = time.monotonic() + 5
while not done.exists():
    assert time.monotonic() < deadline
    assert not select.select([a, b, relay], [], [], .05)[0], "unexpected UDP route"
print("PEER_OK", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + COMMON + r"""
def exchange(payload, echo):
    with socket.socket(type=socket.SOCK_DGRAM) as client:
        client.connect(("10.13.0.200", 9000))
        client.settimeout(2)
        client.send(payload)
        try:
            data = client.recv(512)
        except socket.timeout:
            assert not echo, "missing borrowed UDP reply"
        else:
            assert echo and data == payload, data

phase = sys.argv[1]
if phase == "client":
    exchange(b"fail", False)
    if closed_relay:
        exchange(b"second", False)
    exchange(b"retry", enabled)
    done.touch()
    print("UDP_ECHO", enabled, flush=True)
else:
    keys = ("probe_success", "probe_failure", "borrowed_dns_routes", "no_alive")
    expected = (1, 1, 0, 0) if phase == "baseline" else (1, 1, int(enabled), int(not enabled))
    deadline = time.monotonic() + 6
    while True:
        status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
        actual = tuple(status[k] for k in keys)
        if actual == expected:
            break
        assert time.monotonic() < deadline, (actual, expected, status)
        time.sleep(.05)
    if phase == "final":
        import subprocess
        rows = status["recent_decisions"]
        assert len(rows) == (3 if closed_relay else 2), rows
        retry, *failed = rows
        assert all(row["network"] == "udp" for row in rows), rows
        assert all(row["borrowed_dns_health"] is False for row in failed), failed
        assert status["udp_relay_refused"] == (2 if closed_relay else 0), status["udp_relay_refused"]
        if closed_relay:
            traffic = status["traffic"]
            assert traffic["udp_upload_packets"] == 2 + int(enabled), traffic
            assert traffic["udp_download_packets"] == int(enabled), traffic
        assert retry["borrowed_dns_health"] is enabled, retry
        report = json.loads(subprocess.check_output(
            ["loimi", "proxy", "diagnostics", "--config", "/wan.kdl"], timeout=5))
        exported = report["recent_decisions"]
        assert exported == rows and all(type(row["borrowed_dns_health"]) is bool for row in exported)
    print(phase, dict(zip(keys, actual)), flush=True)
"""


def run(setting, closed_relay=False):
    enabled = setting is True
    value = "omitted" if setting is None else str(setting).lower()
    print("borrow-dns-health", value, "closed_relay", closed_relay, flush=True)
    config = (CONFIG.replace("    borrow-dns-health #ENABLED\n", "") if setting is None
              else CONFIG.replace("ENABLED", value))
    setup = f"closed_relay = {closed_relay}\n"
    lines = wan.run_vm(config, INIT, setup + PEER.replace("ENABLED", str(enabled)),
                       setup + PROBE.replace("ENABLED", str(enabled)))
    if {"PEER_OK", f"UDP_ECHO {enabled}", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(line for line in lines[-200:] if "management request" not in line))
    for line in lines:
        if line.startswith(("baseline ", "UDP_ECHO ", "final ")):
            print(line, flush=True)


DEPENDENCY = SOCKS + r"""
for listener in (a, b):
    with associate(listener, True) as control:
        packet, source = relay.recvfrom(512)
        assert packet[:10] == bytes.fromhex("000000010a0d00c80035")
        relay.sendto(packet[:12] + bytes.fromhex("81820001000000000000 0000020001"), source)
        assert control.recv(1) == b""
with associate(a, True) as control:
    packet, source = relay.recvfrom(512)
    assert packet == bytes.fromhex("000000010a0d00c90035") + query
    relay.sendto(packet[:10] + answer, source)
    deadline = time.monotonic() + 5
    while not done.exists():
        assert time.monotonic() < deadline
        time.sleep(.05)
print("DNS_POOL_OK", flush=True)
"""

DNS_CLIENT = wan.MANAGEMENT.split("mime, html")[0] + COMMON + r"""
if sys.argv[1] == "client":
    with socket.socket(type=socket.SOCK_DGRAM) as client:
        client.settimeout(3)
        client.connect(("10.13.0.201", 53))
        client.send(query)
        assert client.recv(512) == answer
    done.touch()
    print("DNS_CLIENT_OK", flush=True)
else:
    deadline = time.monotonic() + 6
    while True:
        status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
        if status["probe_failure"] == 2:
            break
        assert time.monotonic() < deadline, status
        time.sleep(.05)
    assert status["probe_success"] == status["no_alive"] == status["borrowed_dns_routes"] == 0
"""


def dependency():
    wire = """
query = bytes.fromhex("142301000001000000000000 0000020001")
answer = bytes.fromhex("142381800001000100000000 0000020001 00000200010000003c0004026e7300")
"""
    config = CONFIG.replace("ENABLED", "false").replace('port "9000"', 'port "53"')
    lines = wan.run_vm(config, INIT, wire + DEPENDENCY.replace("ENABLED", "False"),
                       wire + DNS_CLIENT.replace("ENABLED", "False"))
    if {"DNS_POOL_OK", "DNS_CLIENT_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("SHARED_SERVFAIL_OK", flush=True)


if __name__ == "__main__":
    dependency()
    run(None)
    run(False)
    run(True)
    run(False, closed_relay=True)
    run(True, closed_relay=True)
