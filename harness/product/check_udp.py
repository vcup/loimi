#!/usr/bin/env python3
"""KVM: a manual UDP check must use the named SOCKS relay and honor DNS failure."""
import node_check
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    probe-dns "10.13.0.200:53"
    default "reject"
}
'''

PEER = r"""
import os, select, socket

edge = socket.create_server(("192.0.2.1", 1080))
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind(("192.0.2.1", 1081))
dns = socket.socket(type=socket.SOCK_DGRAM)
dns.bind(("10.13.0.200", 53))
sync = socket.socket(socket.AF_UNIX)
sync.bind("/tmp/control")
sync.listen()
os.rename("/tmp/control", "/tmp/ready")

def exchange(phase, answer):
    assert select.select([edge, dns, relay], [], [], 10)[0] == [edge], phase
    conn, peer = edge.accept()
    with conn:
        conn.settimeout(4)
        assert peer[0] == "192.0.2.2", peer
        assert conn.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050100")
        conn.sendall(bytes.fromhex("0500"))
        assert conn.recv(10, socket.MSG_WAITALL) == bytes.fromhex("05030001000000000000")
        conn.sendall(bytes.fromhex("05000001c00002010439"))
        assert select.select([relay, dns], [], [], 4)[0] == [relay], phase
        packet, source = relay.recvfrom(65535)
        assert source[0] == "192.0.2.2", source
        assert packet[:10] == bytes.fromhex("000000010a0d00c80035"), packet.hex()
        assert packet[12:] == bytes.fromhex("01000001000000000000 0000020001"), packet.hex()
        with socket.socket(type=socket.SOCK_DGRAM) as upstream:
            upstream.bind(("192.0.2.1", 0))
            upstream.settimeout(3)
            upstream.sendto(packet[10:], dns.getsockname())
            dns.settimeout(3)
            query, addr = dns.recvfrom(65535)
            assert addr == upstream.getsockname() and query == packet[10:], (addr, query)
            dns.sendto(query[:2] + bytes.fromhex(answer), addr)
            relay.sendto(packet[:10] + upstream.recv(512), source)
        assert conn.recv(1) == b""
        print("UDP_DNS", phase, source, addr, packet.hex(), flush=True)

ok = "81800001000100000000 0000020001 00000200010000003c0004026e7300"
fail = "81820001000000000000 0000020001"
# Consume the startup health check before arming each CLI invocation.
exchange("startup", ok)
channel = sync.accept()[0]
channel.settimeout(8)
for phase, answer in [("servfail", fail), ("success", ok)]:
    assert not select.select([edge, relay, dns], [], [], .2)[0]
    channel.sendall(b"R")
    exchange(phase, answer)
    assert channel.recv(1) == b"D"
assert not select.select([edge, relay, dns], [], [], .2)[0]
print("UDP_EGRESS_OK", flush=True)
"""

PROBE = r"""
import json, socket, subprocess

channel = socket.socket(socket.AF_UNIX)
channel.connect("/tmp/ready")
channel.settimeout(12)
for expected in (False, True):
    assert channel.recv(1) == b"R"
    cli = subprocess.run(["loimi", "proxy", "check", "edge", "--network", "udp",
                          "--config", "/wan.kdl"], capture_output=True, timeout=6)
    assert cli.returncode == (0 if expected else 1), cli
    result = json.loads(cli.stdout if expected else cli.stderr)
    print("UDP_CLI", cli.returncode, result, flush=True)
    if expected:
        assert result == dict(network="udp", ok=True), result
    else:
        assert result["status"] == "failed" and result["error"] == "HTTP 409: check_failed", result
    channel.sendall(b"D")
print("UDP_CHECK_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, node_check.INIT, PEER, PROBE, timeout=55)
    expected = {"UDP_CHECK_OK", "UDP_EGRESS_OK", "NODE_CHECK_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-45:]))
    print("\n".join(line for line in lines if line.startswith("UDP_") or line in expected))
