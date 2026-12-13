#!/usr/bin/env python3
"""Exercise lease DNS and split forwarding inside the isolated WAN guest."""
import wan_smoke as wan
from dns_smoke import WIRE

CONFIG = """
lease_domain = "home.arpa"
[[dns.routes]]
domain = "corp.test"
upstreams = ["10.13.0.200:5353"]
"""

SERVER = WIRE + r"""
if sys.argv[1:] == ["dns"]:
    import select

    expected = {
        "loimi.test": (53, "10.13.0.200"),
        "pc.corp.test": (5353, "192.0.2.10"),
        "end.notcorp.test": (53, "192.0.2.11"),
    }
    listeners = []
    for port in (53, 5353):
        for kind in (socket.SOCK_DGRAM, socket.SOCK_STREAM):
            sock = socket.socket(type=kind)
            sock.bind(("10.13.0.200", port))
            if kind == socket.SOCK_STREAM:
                sock.listen()
            listeners.append(sock)
    while True:
        sock = select.select(listeners, [], [], 30)[0][0]
        if sock.type == socket.SOCK_STREAM:
            stream, peer = sock.accept()
            stream.settimeout(3)
            query = receive(stream)
        else:
            query, peer = sock.recvfrom(4096)
        name, offset = dns.decode_name(query, 12)
        print("upstream", name, sock.getsockname(), peer, flush=True)
        port, address = expected[name]
        assert sock.getsockname()[1] == port and peer[0] == "192.0.2.2"
        reply = dns.header(query[:2], 0x8180, 1, 1) + query[12:offset+4]
        reply += struct.pack("!HHHIH", 0xc00c, 1, 1, 60, 4) + socket.inet_aton(address)
        if sock.type == socket.SOCK_STREAM:
            with stream:
                send(stream, reply)
        else:
            sock.sendto(reply, peer)
        if name == "end.notcorp.test":
            sys.exit(0)
"""

CLIENT = WIRE + r"""
import dhcp_client
import time

host = "pc-1.home.arpa"
reverse = "100.0.14.10.in-addr.arpa"
leased = "10.14.0.100"
gateway = "10.14.0.1"

def lookup(name, kind, *, tcp=False):
    question = dns.encode_name(name) + struct.pack("!HH", kind, 1)
    query = dns.header(b"LS", 0x0100, 1) + question
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as sock:
        sock.settimeout(4)
        sock.connect((gateway, 53))
        if tcp:
            send(sock, query)
            reply = receive(sock)
        else:
            sock.send(query)
            reply = sock.recv(4096)
    print(name, reply, flush=True)
    flags, qd, an, ns, ar = struct.unpack_from("!5H", reply, 2)
    assert reply[:2] == query[:2] and flags & 0x8200 == 0x8000
    assert qd == 1 and reply[12:12+len(question)] == question
    if name in (host, reverse):
        assert flags & 0x0400
    if flags & 15 == 3:
        assert an == 0 and ns == 1
        _, offset = dns.decode_name(reply, 12 + len(question))
        assert struct.unpack_from("!HH", reply, offset) == (6, 1)
        return None
    assert flags & 15 == 0 and an == 1
    owner, offset = dns.decode_name(reply, 12 + len(question))
    rrtype, rrclass, ttl, size = struct.unpack_from("!HHIH", reply, offset)
    assert (owner, rrtype, rrclass) == (name, kind, 1)
    start = offset + 10
    if kind == 12:
        target, end = dns.decode_name(reply, start)
        assert end == start + size
        return target
    return socket.inet_ntoa(reply[start:start+size])

assert lookup(host, 1) == leased
assert lookup(reverse, 12, tcp=True) == host
mac = bytes.fromhex("020000001464")
release = bytearray(dhcp_client.build_request(42, mac, 7, {54: socket.inet_aton(gateway)}))
release[10:12] = bytes(2)  # unicast
release[12:16] = socket.inet_aton(leased)  # ciaddr
with socket.socket(type=socket.SOCK_DGRAM) as sock:
    sock.bind((leased, 68))
    sock.sendto(release, (gateway, 67))

deadline = time.monotonic() + 3
while lookup(host, 1, tcp=True) is not None:
    assert time.monotonic() < deadline, "A still present after RELEASE"
    time.sleep(0.05)
assert lookup(reverse, 12) is None
assert lookup("pc.corp.test", 1) == "192.0.2.10"
# End the upstream observer only after both authority checks and split routing.
assert lookup("end.notcorp.test", 1) == "192.0.2.11"
"""


if __name__ == "__main__":
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    wan.INIT = wan.INIT.replace("/dhcp_client.py ", "/dhcp_client.py --hostname pc-1 ")
    wan.CONFIG = wan.CONFIG.replace("[network]", CONFIG + "[network]")
    wan.PEER = SERVER + wan.PEER
    wan.PROBE += CLIENT
    wan.main()
    print("DNS passed: DHCP hostname A/PTR, RELEASE removal, no leakage, split forwarding")
