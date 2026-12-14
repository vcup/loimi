#!/usr/bin/env python3
"""Extend the offline WAN smoke with wire-level DNS checks on both links."""
import wan_smoke as wan

WIRE = r"""
import socket
import struct
import sys
import dns_server as dns

def receive(stream):
    size, = struct.unpack("!H", stream.recv(2, socket.MSG_WAITALL))
    packet = stream.recv(size, socket.MSG_WAITALL)
    assert len(packet) == size
    return packet

def send(stream, packet):
    stream.sendall(struct.pack("!H", len(packet)) + packet)
"""

CLIENT = WIRE + r"""
def check(name, tcp, expected):
    question = dns.encode_name(name) + struct.pack("!HH", 1, 1)
    query = dns.header(b"XY", 0x0100, 1) + question
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as client:
        client.settimeout(6)
        client.connect(("10.14.0.1", 53))
        if tcp:
            send(client, query)
            reply = receive(client)
        else:
            client.send(query)
            reply = client.recv(4096)
    print(name, reply, flush=True)
    assert reply[:12] == dns.header(b"XY", 0x8180 if expected else 0x8183, 1, int(bool(expected)))
    assert reply[12:12 + len(question)] == question
    if expected:
        owner, offset = dns.decode_name(reply, 12 + len(question))
        assert owner == name and reply[offset:offset+4] == struct.pack("!HH", 1, 1)
        assert reply[offset+8:] == b"\x00\x04" + socket.inet_aton(expected)

check("truncate.test", False, "192.0.2.30")
check("fail.test", True, "192.0.2.31")
check("missing.test", False, None)
check("recover.test", True, "192.0.2.32")
"""

SERVER = WIRE + r"""
if sys.argv[1:] == ["dns"]:
    import select

    def bind(ip, kind):
        sock = socket.socket(type=kind)
        sock.bind((ip, 53))
        return sock

    primary = bind("10.13.0.200", socket.SOCK_DGRAM)
    backup = bind("10.13.0.201", socket.SOCK_DGRAM)
    tcp = bind("10.13.0.200", socket.SOCK_STREAM)
    tcp.listen()
    steps = iter([
        (primary, "truncate.test", 0x8380),
        (tcp, "truncate.test", "192.0.2.30"),
        (primary, "fail.test", 0x8182),
        (backup, "fail.test", "192.0.2.31"),
        (primary, "missing.test", 0x8183),
        (primary, "recover.test", "192.0.2.32"),
    ])
    while True:
        sock = select.select([primary, backup, tcp], [], [], 30)[0][0]
        if sock is tcp:
            conn, peer = tcp.accept()
            conn.settimeout(3)
            query = receive(conn)
        else:
            query, peer = sock.recvfrom(4096)
        assert peer[0] == "192.0.2.2", peer
        name, offset = dns.decode_name(query, 12)
        print(name, sock, peer, flush=True)
        if name == "loimi.test":
            reply = dns.build_response(query)
        else:
            expected, zone, result = next(steps)
            assert sock is expected and name == zone, (expected, zone)
            if isinstance(result, int):
                reply = dns.header(query[:2], result, 1) + query[12:offset + 4]
            else:
                dns.ZONE, dns.ANSWER_A = zone, result
                reply = dns.build_response(query)
        if sock is tcp:
            with conn:
                send(conn, reply)
        else:
            sock.sendto(reply, peer)
        if name == "recover.test":
            sys.exit(0)
"""


if __name__ == "__main__":
    # Use the existing guest payload slots and retain all baseline WAN checks.
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip -n router addr add 10.13.0.201/32 dev lo\n"
                                "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    # LAN resolvers override the global list. Exercise failover on that path.
    primary = 'dns-upstream "10.13.0.200:53"'
    assert wan.CONFIG.count(primary) == 1
    wan.CONFIG = wan.CONFIG.replace(primary, primary + '\ndns-upstream "10.13.0.201:53"')
    wan.PEER = SERVER + wan.PEER
    wan.PROBE += CLIENT
    wan.main()
    print("DNS passed: LAN UDP/TCP, TC to TCP, SERVFAIL failover, NXDOMAIN, primary recovery")
