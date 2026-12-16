#!/usr/bin/env python3
"""KVM: unavailable outer names fall back only to unique client DNS evidence."""
import ech_records
import fake_proxy
import quic_split
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    rule { domain "origin.test"; action "reject"; }
    rule { domain "service.test"; action "direct"; }
    default "reject"
}
'''
INIT = fake_proxy.INIT.replace('wait "$observer"', 'wait "$observer"\npython3 /probe.py status')
PEER = ech_records.COMMON + r"""
import dns_server as dns
from pathlib import Path
import time
with socket.create_server(target) as tcp, socket.socket(type=socket.SOCK_DGRAM) as udp, socket.socket(type=socket.SOCK_DGRAM) as ns:
    ns.bind((target[0], 53))
    udp.bind(target)
    received = []
    deadline = time.monotonic() + 20
    while True:
        assert time.monotonic() < deadline
        ready = select.select([tcp, udp, ns], [], [], .2)[0]
        if not ready and Path("/tmp/done").exists():
            break
        for server in ready:
            if server == ns:
                q, src = ns.recvfrom(1024)
                dns.ZONE, _ = dns.decode_name(q, 12)
                assert dns.ZONE in ("service.test", "alias.test")
                ns.sendto(dns.build_response(q), src)
            elif server == tcp:
                conn, src = tcp.accept()
                with conn:
                    expected = b"".join(records(True))
                    conn.settimeout(3)
                    assert conn.recv(len(expected), socket.MSG_WAITALL) == expected
                    received.append("tls")
                    conn.sendall(b"ok")
            else:
                pair = pairs[2][len(received)-1]
                udp.settimeout(3)
                packet, src = udp.recvfrom(4096)
                assert packet == pair[0] and udp.recvfrom(4096) == (pair[1], src)
                received.append("quic")
                udp.sendto(b"ok", src)
    assert received == ["tls", "quic", "quic"], received
    print("DNS_WIRE_OK", flush=True)
"""

PROBE = ech_records.COMMON + fake_proxy.PROBE.split("fake = resolve")[0] + wan.MANAGEMENT.split("mime, html")[0] + r"""
import sys
from pathlib import Path
if len(sys.argv) > 1:
    view = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    rows = list(reversed(view["recent_decisions"]))
    expected = [(net, source, "direct" if source == "dns" else "reject")
                for source in ("none", "sniff", "dns", "ambiguous") for net in ("tcp", "udp", "udp")]
    assert [(r["network"], r["domain_source"], r["action"]) for r in rows] == expected, rows
    print("DNS_EVIDENCE_OK", flush=True)
    sys.exit()

clients = []
def check(index, ech, allow):
    for tcp, packets in [(True, records(ech)), (False, pairs[index][0]), (False, pairs[index][1])]:
        client = socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM)
        clients.append(client)
        client.settimeout(3)
        client.connect(target)
        for packet in packets:
            client.sendall(packet)
        client.settimeout(3 if allow or tcp else .35)
        try:
            reply = client.recv(2, socket.MSG_WAITALL)
            assert reply == (b"ok" if allow else b"")
        except ConnectionResetError:
            assert tcp and not allow
        except TimeoutError:
            assert not tcp and not allow

check(0, True, False)
assert resolve("service.test") == target[0]
check(1, False, False)
check(2, True, True)
assert resolve("alias.test") == target[0]
check(3, True, False)
Path("/tmp/done").touch()
print("DNS_CLIENT_OK", flush=True)
"""

if __name__ == "__main__":
    pairs = [[list(quic_split.packets(b"origin.test", bytes([index, version]) * 4, version=version, ech=ech))
              for version in (1, 2)] for index, ech in enumerate((True, False, True, True))]
    prefix = f"pairs = {pairs!r}\n"
    lines = wan.run_vm(CONFIG, INIT, prefix + PEER, prefix + PROBE)
    if not {"DNS_WIRE_OK", "DNS_CLIENT_OK", "DNS_EVIDENCE_OK", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-28:]))
    print("ECH_DNS_OK")
