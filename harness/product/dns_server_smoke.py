#!/usr/bin/env python3
"""Exercise LAN authority and cache against a counting upstream in isolated KVM."""
import wan_smoke as wan
from dns_smoke import WIRE

ZONE = """
cache-entries 32
zone "home.arpa" {
    ttl 60
    record "host" {
        type "A"
        value "10.14.0.12"
    }
    record "host" {
        type "AAAA"
        value "fd00::12"
    }
}
"""

SERVER = WIRE + r"""
if sys.argv[1:] == ["dns"]:
    import select

    udp = socket.socket(type=socket.SOCK_DGRAM)
    tcp = socket.socket(type=socket.SOCK_STREAM)
    for sock in (udp, tcp):
        sock.bind(("10.13.0.200", 53))
    tcp.listen()
    answers = iter(["192.0.2.40", "192.0.2.41"])
    while True:
        sock = select.select([udp, tcp], [], [], 30)[0][0]
        if sock is tcp:
            conn, peer = tcp.accept()
            conn.settimeout(3)
            query = receive(conn)
        else:
            query, peer = udp.recvfrom(4096)
        name, offset = dns.decode_name(query, 12)
        print("upstream", name, peer, flush=True)
        assert peer[0] == "192.0.2.2"
        if name == "loimi.test":
            reply = dns.build_response(query)
        else:
            assert name == "cache.test", name
            address = next(answers)
            reply = dns.header(query[:2], 0x8180, 1, 1) + query[12:offset+4]
            reply += struct.pack("!HHHIH", 0xc00c, 1, 1, 4, 4) + socket.inet_aton(address)
        if sock is tcp:
            with conn:
                send(conn, reply)
        else:
            udp.sendto(reply, peer)
        if name == "cache.test" and address == "192.0.2.41":
            sys.exit(0)
"""

CLIENT = WIRE + r"""
import time

def check(txid, name, kind, address=None, *, tcp=False, rcode=0):
    question = dns.encode_name(name) + struct.pack("!HH", kind, 1)
    query = dns.header(txid, 0x0100, 1) + question
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as client:
        client.settimeout(5)
        client.connect(("10.14.0.1", 53))
        if tcp:
            send(client, query)
            reply = receive(client)
        else:
            client.send(query)
            reply = client.recv(4096)
    print(name, reply, flush=True)
    flags, qd, an, ns, ar = struct.unpack_from("!5H", reply, 2)
    assert reply[:2] == txid and flags & 0x820f == 0x8000 | rcode
    assert qd == 1 and reply[12:12+len(question)] == question
    if name.endswith(".home.arpa"):
        assert flags & 0x0400
    owner, offset = dns.decode_name(reply, 12 + len(question))
    rrtype, rrclass, ttl, size = struct.unpack_from("!HHIH", reply, offset)
    assert rrclass == 1
    if address is None:
        assert (an, ns, owner, rrtype) == (0, 1, "home.arpa", 6)
        return
    assert (an, owner, rrtype) == (1, name, kind)
    family = socket.AF_INET if kind == 1 else socket.AF_INET6
    assert reply[offset+10:offset+10+size] == socket.inet_pton(family, address)
    return ttl

assert check(b"A1", "host.home.arpa", 1, "10.14.0.12") == 60
assert check(b"A2", "host.home.arpa", 28, "fd00::12", tcp=True) == 60
check(b"N1", "host.home.arpa", 16)
check(b"N2", "missing.home.arpa", 1, tcp=True, rcode=3)
assert check(b"C1", "cache.test", 1, "192.0.2.40") == 4
time.sleep(1.2)
assert 0 < check(b"C2", "cache.test", 1, "192.0.2.40") < 4
time.sleep(3.1)
assert check(b"C3", "cache.test", 1, "192.0.2.41") == 4
"""


if __name__ == "__main__":
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    wan.CONFIG = wan.CONFIG.replace("dns {", "dns {" + ZONE)
    wan.PEER = SERVER + wan.PEER
    wan.PROBE += CLIENT
    wan.MANAGEMENT += r"""
path = "/api/v1/lan/status"
get(path, 401)
mime, body = get(path, 200, authenticated=True)
assert mime == "application/json", mime
stats = json.loads(body)["dns"]
# The WAN probe sends loimi.test before the two cache.test misses.
expected = {"authoritative": 4, "cache_hits": 1, "cache_misses": 3, "forwarded": 3}
for field, count in expected.items():
    assert type(stats[field]) is int and stats[field] == count, (field, stats)
print("DNS_STATS_OK", stats)
"""
    wan.main()
    print("DNS passed: authoritative A/AAAA, NODATA/NXDOMAIN with SOA, no leakage, TTL aging and refresh, authenticated DNS counters")
