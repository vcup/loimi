#!/usr/bin/env python3
"""Check DNS views over the isolated LAN before the counting DNS fixture exits."""
import wan_smoke as wan
from dns_server_smoke import CLIENT, SERVER, WIRE, ZONE


VIEWS = ZONE + """
zone "split.test" {
    ttl 60
    record "host" {
        type "A"
        value "192.0.2.10"
    }
}
zone "split.test" {
    ttl 60
    client "10.14.0.100/32"
    record "host" {
        type "A"
        value "192.0.2.11"
    }
}
zone "private.test" {
    ttl 60
    client "10.14.0.100/32"
    record "host" {
        type "A"
        value "192.0.2.12"
    }
}
"""

PROBE = WIRE + r"""
def view(source, tcp, name, expected):
    question = dns.encode_name(name) + struct.pack("!HH", 1, 1)
    query = dns.header(b"VW", 0x0100, 1) + question
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as client:
        client.settimeout(5)
        client.bind((source, 0))
        client.connect(("10.14.0.1", 53))

        if tcp:
            send(client, query)
            reply = receive(client)
        else:
            client.send(query)
            reply = client.recv(4096)
    print("view", source, tcp, name, reply, flush=True)
    flags, qd, an, ns, ar = struct.unpack_from("!5H", reply, 2)
    assert reply[:2] == b"VW" and flags & 0x8200 == 0x8000
    offset = 12 + len(question)
    assert qd == 1 and reply[12:offset] == question
    if expected is None:
        assert (flags & 15, an, ns, ar) == (5, 0, 0, 0)
        assert len(reply) == offset
        return
    assert flags & 0x040f == 0x0400 and (an, ns, ar) == (1, 0, 0)
    owner, offset = dns.decode_name(reply, offset)
    assert owner == name
    assert reply[offset:] == struct.pack("!HHIH", 1, 1, 60, 4) + socket.inet_aton(expected)

for tcp in (False, True):
    for _ in range(2):
        view("10.14.0.100", tcp, "host.split.test", "192.0.2.11")
        view("10.14.0.101", tcp, "host.split.test", "192.0.2.10")
    view("10.14.0.100", tcp, "host.private.test", "192.0.2.12")
    view("10.14.0.101", tcp, "host.private.test", None)
"""


if __name__ == "__main__":
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    probe = "ip netns exec client python3 /probe.py\n"
    wan.INIT = wan.INIT.replace(probe, "ip -n client addr add 10.14.0.101/32 dev eth1\n" + probe)
    wan.CONFIG = wan.CONFIG.replace("dns {", "dns {" + VIEWS)
    wan.PEER = SERVER + wan.PEER
    # Subsequent cache misses confirm the upstream stayed alive throughout the view checks.
    wan.PROBE += PROBE + CLIENT
    wan.main()
    print("DNS views passed over UDP and TCP with fallback, REFUSED and no upstream leakage")
