#!/usr/bin/env python3
"""Observe negative TTLs on LAN and cache scope at the isolated WAN peer."""
import fake_proxy
import wan_smoke as wan

PEER = r"""
import socket
import struct
import dns_server as dns

with socket.socket(type=socket.SOCK_DGRAM) as server:
    server.bind(("10.13.0.200", 53))
    server.settimeout(10)
    for name, rcode, minimum, types in (
        ("nx.test", 3, 7, (28, 1, 28)),
        ("empty.test", 0, 7, (28, 1)),
        ("zero.test", 3, 0, (28, 1, 1, 28)),
    ):
        for i, expected in enumerate(types):
            query, client = server.recvfrom(4096)
            actual, end = dns.decode_name(query, 12)
            kind, cls = struct.unpack("!HH", query[end:])
            print("NEG_WAN", actual, kind, flush=True)
            assert (actual, kind, cls) == (name, expected, 1)
            if kind == 28:
                flags, answers, authority = 0x8180, 1, 0
                data = socket.inet_pton(socket.AF_INET6, "2001:db8::1" if not i else "2001:db8::2")
                rrtype, ttl = 28, 60
            else:
                flags, answers, authority = 0x8180 | rcode, 0, 1
                data = dns.encode_name("ns.test") + dns.encode_name("hostmaster.test")
                data += struct.pack("!5I", 1, 60, 60, 600, minimum)
                rrtype, ttl = 6, 300
            header = query[:2] + struct.pack("!5H", flags, 1, answers, authority, 0)
            rr = struct.pack("!HHHIH", 0xc00c, rrtype, 1, ttl, len(data))
            server.sendto(header + query[12:] + rr + data, client)
    print("NEG_WAN_OK", flush=True)
"""

PROBE = r"""
import itertools
import socket
import struct
import dns_server as dns

ids = itertools.count(1)

def ask(name, kind, rcode=0):
    ident = next(ids).to_bytes(2, "big")
    question = dns.encode_name(name) + struct.pack("!HH", kind, 1)
    client.send(dns.header(ident, 0x0100, 1) + question)
    reply = client.recv(4096)
    assert reply[:2] == ident and reply[3] & 15 == rcode, reply
    counts = struct.unpack_from("!HHH", reply, 4)
    assert counts == ((1, 1, 0) if kind == 28 else (1, 0, 1)), reply
    assert reply[12:12+len(question)] == question
    _, rr = dns.decode_name(reply, 12 + len(question))
    record, cls, ttl, size = struct.unpack_from("!HHIH", reply, rr)
    assert (record, cls) == (28 if kind == 28 else 6, 1)
    data = reply[rr+10:rr+10+size]
    return socket.inet_ntop(socket.AF_INET6, data) if kind == 28 else ttl

with socket.socket(type=socket.SOCK_DGRAM) as client:
    client.settimeout(4)
    client.connect(("10.14.0.1", 53))
    for name, code, expected in (("nx.test", 3, 7), ("empty.test", 0, 7), ("zero.test", 3, 0)):
        assert ask(name, 28) == "2001:db8::1"
        assert ask(name, 28) == "2001:db8::1"
        first = ask(name, 1, code)
        repeat = ask(name, 1, code)
        after = ask(name, 28)
        print("NEG_LAN", name, first, repeat, after, flush=True)
        assert first == repeat == expected, (name, first, repeat)
        assert after == ("2001:db8::2" if code else "2001:db8::1"), after
"""

if __name__ == "__main__":
    lines = wan.run_vm(wan.CONFIG, fake_proxy.INIT, PEER, PROBE)
    if {"NEG_WAN_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print(*(line for line in lines if line.startswith("NEG_")), sep="\n")
