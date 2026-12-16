#!/usr/bin/env python3
"""KVM: check DNS response policy and cache through two synthetic WAN resolvers."""
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG.replace('dns-upstream "10.13.0.200:53"', '''dns-upstream "10.13.0.200:53"
dns-upstream "10.13.0.200:5354"''').replace('upstream "10.13.0.200:53"', '''upstream "10.13.0.200:53"
upstream "10.13.0.200:5354"
route "single.test" { upstream "10.13.0.200:53"; }
response { domain-suffix "allow.test"; cidr "192.0.2.0/24"; action "accept"; }
response { domain-suffix "deny.test"; cidr "192.0.2.0/24"; action "reject"; }
response { cidr "192.0.2.0/24"; action "retry"; }''', 1)

PEER = r"""
import select
import socket
import dns_server as dns

servers = []
for port in (53, 5354):
    sock = socket.socket(type=socket.SOCK_DGRAM)
    sock.bind(("10.13.0.200", port))
    servers.append(sock)

for label, order in [("allow", [0]), ("deny", [0, 0]), ("retry", [0, 1]), ("exhaust", [0, 1, 0, 1]), ("single", [0, 0])]:
    seen = []
    for expected in order:
        ready = select.select(servers, [], [], 15)[0]
        assert ready == [servers[expected]], (label, expected, ready)
        server = ready[0]
        query, client = server.recvfrom(4096)
        dns.ZONE, _ = dns.decode_name(query, 12)
        assert dns.ZONE == label + ".test", (label, dns.ZONE)
        seen.append(servers.index(server))
        ip = "192.0.2.10" if server == servers[0] or label == "exhaust" else "198.51.100.20"
        server.sendto(dns.build_response(query)[:-4] + socket.inet_aton(ip), client)
    print("UPSTREAM", label, seen, flush=True)
assert not select.select(servers, [], [], .5)[0]
print("COUNTS_OK", flush=True)
"""

PROBE = r"""
import socket
import struct
import dns_server as dns

with socket.socket(type=socket.SOCK_DGRAM) as client:
    client.connect(("10.14.0.1", 53))
    client.settimeout(5)
    ident = 0
    for label, code, ip in [("allow", 0, "192.0.2.10"), ("deny", 5, None),
                            ("retry", 0, "198.51.100.20"), ("exhaust", 2, None), ("single", 2, None)]:
        question = bytes([len(label)]) + label.encode() + b"\x04test\x00\x00\x01\x00\x01"
        for _ in range(2):
            ident += 1
            client.send(struct.pack("!6H", ident, 0x100, 1, 0, 0, 0) + question)
            reply = client.recv(4096)
            rid, flags, qd, an, ns, ar = struct.unpack("!6H", reply[:12])
            assert rid == ident and flags & 0x8000 and flags & 15 == code, (label, reply)
            assert qd == 1 and an == int(ip is not None) and reply[12:].startswith(question), reply
            if ip:
                name, rr = dns.decode_name(reply, 12 + len(question))
                assert name == label + ".test" and reply[rr:rr+4] == b"\0\1\0\1", reply
                assert reply[rr+8:rr+14] == b"\0\4" + socket.inet_aton(ip), reply
print("RESPONSE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, fake_proxy.INIT, PEER, PROBE)
    if {"COUNTS_OK", "RESPONSE_OK", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print(*(line for line in lines if line.startswith("UPSTREAM ")), "RESPONSE_OK")
