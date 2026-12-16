#!/usr/bin/env python3
"""Verify per-suffix A and AAAA reply and cache lifetimes in an isolated gateway VM."""
import dns_ttl_cap
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG.replace("dns {", '''dns {
fixed-ttl { domain-suffix "example.test"; seconds 7; }
fixed-ttl { domain-suffix "fast.example.test"; seconds 3; }
fixed-ttl { domain-suffix "zero.example.test"; seconds 0; }
''')

PEER = r"""
import socket
import dns_server as dns

with socket.socket(type=socket.SOCK_DGRAM) as server:
    server.bind(("10.13.0.200", 53))
    server.settimeout(10)
    for expected, ttl in (
        ("www.fast.example.test", 60),
        ("example.test", 2),
        ("zero.example.test", 60),
        ("zero.example.test", 60),
        ("notexample.test", 60),
        ("v6.example.test", 60),
        ("www.fast.example.test", 60),
        ("example.test", 2),
    ):
        query, client = server.recvfrom(4096)
        dns.ZONE, _ = dns.decode_name(query, 12)
        assert dns.ZONE == expected, (dns.ZONE, expected)
        if expected == "v6.example.test":
            assert query[-4:] == bytes.fromhex("001c0001")
            answer = query[:2] + bytes.fromhex("81800001000100000000") + query[12:]
            answer += bytes.fromhex("c00c001c00010000003c0010") + socket.inet_pton(socket.AF_INET6, "2001:db8::40")
            server.sendto(answer, client)
            continue
        answer = bytearray(dns.build_response(query))
        answer[-10:-6] = ttl.to_bytes(4, "big")
        server.sendto(answer, client)
    print("FIXED_UPSTREAM_OK", flush=True)
"""

PROBE = dns_ttl_cap.PROBE.split("for ttl in")[0] + r"""
import time

def check(name, ttl):
    actual = resolve(name)
    print("FIXED_TTL", name, actual, flush=True)
    assert actual == ttl, (name, actual, ttl)

fast = "www.fast.example.test"
check(fast, 3)
check("example.test", 2)
time.sleep(1.1)
cached = resolve(fast)
print("FIXED_TTL cached", fast, cached, flush=True)
assert 0 < cached < 3, cached
check("zero.example.test", 0)
check("zero.example.test", 0)
check("notexample.test", 60)
import socket
question = bytes.fromhex("027636076578616d706c65047465737400001c0001")
with socket.socket(type=socket.SOCK_DGRAM) as client:
    client.settimeout(4)
    client.connect(("10.14.0.1", 53))
    for ident in (b"V1", b"V2"):
        client.send(ident + bytes.fromhex("01000001000000000000") + question)
        reply = client.recv(4096)
        assert reply[:2] == ident and reply[3] & 15 == 0 and reply[6:8] == bytes.fromhex("0001")
        assert reply[-16:] == socket.inet_pton(socket.AF_INET6, "2001:db8::40")
        ttl = int.from_bytes(reply[-22:-18], "big")
        assert ttl == 7, ttl
        print("FIXED_TTL AAAA", ident, ttl, flush=True)
time.sleep(2.2)
check(fast, 3)
check("example.test", 2)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, fake_proxy.INIT, PEER, PROBE)
    if {"FIXED_UPSTREAM_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print(*(line for line in lines if line.startswith("FIXED_TTL")), sep="\n")
