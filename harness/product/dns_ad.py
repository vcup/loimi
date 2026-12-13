#!/usr/bin/env python3
"""Check that forwarded and cached answers clear upstream AD in isolated KVM."""
import wan_smoke as wan
from dns_smoke import WIRE

SERVER = WIRE + r"""
if sys.argv[1:] == ["dns"]:
    import select

    udp = socket.socket(type=socket.SOCK_DGRAM)
    tcp = socket.socket(type=socket.SOCK_STREAM)
    for sock in (udp, tcp):
        sock.bind(("10.13.0.200", 53))
    tcp.listen()

    expected = iter(["udp.test", "tcp.test"])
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
            assert name == next(expected), name
            address = "192.0.2.40"
            reply = dns.header(query[:2], 0x81A0, 1, 1) + query[12:offset+4]
            reply += struct.pack("!HHHIH", 0xc00c, 1, 1, 60, 4) + socket.inet_aton(address)
        if sock is tcp:
            with conn:
                send(conn, reply)
        else:
            udp.sendto(reply, peer)

        if name == "tcp.test":
            assert not select.select([udp, tcp], [], [], 0.3)[0]
            sys.exit(0)
"""

CLIENT = WIRE + r"""
def check(txid, name, tcp):
    question = dns.encode_name(name) + struct.pack("!HH", 1, 1)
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

    assert reply[:2] == txid and flags & 0x820f == 0x8000
    assert not flags & 0x0020, (txid, name, hex(flags))
    assert qd == an == 1 and reply[12:12+len(question)] == question
    owner, pos = dns.decode_name(reply, 12 + len(question))
    assert owner == name and reply[pos+10:pos+14] == socket.inet_aton("192.0.2.40")

check(b"U1", "udp.test", False)
check(b"U2", "udp.test", False)
check(b"T1", "tcp.test", True)
check(b"T2", "tcp.test", True)
"""


if __name__ == "__main__":
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    wan.CONFIG = wan.CONFIG.replace("[network]", "cache_entries = 32\n" + "[network]")
    wan.PEER = SERVER + wan.PEER
    wan.PROBE += CLIENT
    wan.MANAGEMENT += r"""
path = "/api/v1/lan/status"
get(path, 401)
mime, body = get(path, 200, authenticated=True)
assert mime == "application/json", mime
stats = json.loads(body)["dns"]
# The WAN probe sends loimi.test before the UDP and TCP misses.
expected = {"authoritative": 0, "cache_hits": 2, "cache_misses": 3, "forwarded": 3}
for field, count in expected.items():
    assert type(stats[field]) is int and stats[field] == count, (field, stats)
print("DNS_STATS_OK", stats)
"""

    wan.main()
    print("DNS AD passed for UDP and TCP on misses and cache hits")
