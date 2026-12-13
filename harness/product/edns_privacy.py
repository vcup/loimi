#!/usr/bin/env python3
"""Verify EDNS privacy on the LAN and WAN wires in isolated KVM."""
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
            assert struct.unpack_from("!4H", query, 4) == (1, 0, 0, 1)
            opt = query[offset+4:]
            root, kind, payload, flags, size = struct.unpack("!BHHIH", opt)
            assert (root, kind, size) == (0, 41, 0) and flags & 0x8000, opt
            address = "192.0.2.40"
            reply = dns.header(query[:2], 0x8180, 1, 1) + query[12:offset+4]
            reply += struct.pack("!HHHIH", 0xc00c, 1, 1, 4, 4) + socket.inet_aton(address)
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
def check(txid, name, tcp, malformed):
    question = dns.encode_name(name) + struct.pack("!HH", 1, 1)
    ecs = struct.pack("!HHHBB3s", 8, 7, 1, 24, 0, b"\xc0\x00\x02")
    cookie = struct.pack("!HH8s", 10, 8, b"abcdefgh")
    options = ecs + (cookie[:-1] if malformed else cookie)
    query = dns.header(txid, 0x0100, 1, arcount=1) + question
    query += struct.pack("!BHHIH", 0, 41, 1232, 0x8000, len(options)) + options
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

    assert reply[:2] == txid and flags & 0x820f == (0x8001 if malformed else 0x8000)
    if malformed:
        assert an == 0
        return
    assert qd == an == 1 and reply[12:12+len(question)] == question
    owner, pos = dns.decode_name(reply, 12 + len(question))
    assert owner == name and reply[pos+10:pos+14] == socket.inet_aton("192.0.2.40")

# Each valid query also confirms the upstream remained live after FORMERR.
check(b"U0", "bad-udp.test", False, True)
check(b"U1", "udp.test", False, False)
check(b"T0", "bad-tcp.test", True, True)
check(b"T1", "tcp.test", True, False)
"""


if __name__ == "__main__":
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    wan.PEER = SERVER + wan.PEER
    wan.PROBE += CLIENT
    wan.main()
    print("EDNS passed: UDP/TCP stripped ECS and COOKIE, preserved DO, local FORMERR")
