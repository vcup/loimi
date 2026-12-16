#!/usr/bin/env python3
"""Offline KVM checks for expired LAN DNS answers during upstream silence."""
import fake_proxy
import wan_smoke as wan

COMMON = r"""
import socket
import struct
import time
import dns_server as dns

def record(kind, ttl, data):
    return struct.pack("!HHHIH", 0xc00c, kind, 1, ttl, len(data)) + data

address = socket.inet_aton("192.0.2.37")
"""

PEER = COMMON + r"""
with socket.socket(type=socket.SOCK_DGRAM) as server:
    server.bind(("10.13.0.200", 53))
    server.settimeout(20)
    while True:
        packet, client = server.recvfrom(4096)
        name, end = dns.decode_name(packet, 12)
        assert name == "stale.test", name
        question = packet[12:end+4]
        with open("/tmp/phase") as f:
            phase = f.read()
        with open("/tmp/seen", "a") as f:
            print(phase, file=f)
        if phase == "seed":
            response = struct.pack("!5H", 0x8580, 1, 1, 0, 0) + question + record(1, 1, address)
        elif phase == "negative":
            soa = dns.encode_name("ns.test") + dns.encode_name("admin.test")
            soa += struct.pack("!5I", 1, 60, 60, 600, 1)
            response = struct.pack("!5H", 0x8583, 1, 0, 1, 0) + question + record(6, 1, soa)
        else:
            continue
        server.sendto(packet[:2] + response, client)
"""

PROBE = COMMON + r"""
def check(phase, code, ttl=None):
    with open("/tmp/phase", "w") as f:
        f.write(phase)
    ident = phase[:2].encode()
    question = dns.encode_name("stale.test") + struct.pack("!HH", 1, 1)
    with socket.socket(type=socket.SOCK_DGRAM) as client:
        client.connect(("10.14.0.1", 53))
        client.settimeout(10)
        start = time.monotonic()
        client.send(dns.header(ident, 0x0100, 1) + question)
        answer = client.recv(4096)
    print("STALE", phase, round(time.monotonic()-start, 3), answer.hex(), flush=True)
    with open("/tmp/seen") as f:
        assert phase in f.read().splitlines(), phase
    assert answer[:2] == ident and answer[2] & 128 and answer[3] & 15 == code
    assert int.from_bytes(answer[6:8], "big") == int(ttl is not None)
    if ttl is not None:
        _, end = dns.decode_name(answer, 12)
        _, rr = dns.decode_name(answer, end+4)
        assert answer[rr:rr+14] == record(1, ttl, address)[2:]

check("seed", 0, 1)
seeded = time.monotonic()
time.sleep(1.3)
if case == "default":
    check("disabled", 2)
elif case == "replace":
    check("recover", 0, 7)
    check("negative", 3)
    time.sleep(1.3)
    check("withdrawn", 2)
    assert time.monotonic() - seeded < 60
else:
    check("recover", 0, 30)
    time.sleep(max(0, seeded + 9.3 - time.monotonic()))
    check("expired", 2)
print("STALE_OK", flush=True)
"""

if __name__ == "__main__":
    init = fake_proxy.INIT.replace('wait "$observer"', 'kill "$observer"')
    for case, settings in (
        ("replace", "stale-if-timeout 60; max-reply-ttl 7;"),
        ("window", "stale-if-timeout 8;"),
        ("default", ""),
    ):
        config = wan.CONFIG.replace("dns {", "dns {\n" + settings)
        lines = wan.run_vm(config, init, PEER, f"case = {case!r}\n" + PROBE)
        if {"STALE_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print(case, *(line for line in lines if line.startswith("STALE ")), flush=True)
