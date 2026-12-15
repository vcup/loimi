#!/usr/bin/env python3
"""Check authoritative and capped TTLs through the real LAN resolver."""
import fake_proxy
import wan_smoke as wan

PEER = r"""
import socket, select
import dns_server as dns
with socket.socket(type=socket.SOCK_DGRAM) as server:
    server.bind(("10.13.0.200", 53))
    server.settimeout(10)
    for ttl in (60, 3):
        query, client = server.recvfrom(4096)
        dns.ZONE, _ = dns.decode_name(query, 12)
        assert dns.ZONE == f"ttl{ttl}.test"
        answer = bytearray(dns.build_response(query))
        answer[-10:-6] = ttl.to_bytes(4, "big")
        server.sendto(answer, client)
    assert not select.select([server], [], [], .5)[0]
    print("REQUEST_COUNT_OK", flush=True)
"""
PROBE = fake_proxy.PROBE.split("fake = resolve")[0].split("return socket.inet_ntoa")[0] + r"""return int.from_bytes(answer[rr+4:rr+8], "big")
for ttl in (60, 3):
    first = resolve(f"ttl{ttl}.test")
    cached = resolve(f"ttl{ttl}.test")
    print("TTL", ttl, first, cached, flush=True)
    assert first == min(ttl, cap) and (0 < cached <= first if cap else cached == 0)
"""

if __name__ == "__main__":
    for cap in (60, 7, 0):
        config = wan.CONFIG if cap == 60 else wan.CONFIG.replace("dns {", "dns {\nmax-reply-ttl " + str(cap))
        prefix = f"cap={cap}\n"
        lines = wan.run_vm(config, fake_proxy.INIT, prefix + PEER, prefix + PROBE)
        if {"REQUEST_COUNT_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
            raise SystemExit("\n".join(lines[-25:]))
        print(*(line for line in lines if line.startswith("TTL ")))
