#!/usr/bin/env python3
"""Check AXFR over the isolated LAN before the counting DNS fixture exits."""
import wan_smoke as wan
from dns_server_smoke import CLIENT, SERVER, WIRE, ZONE

TRANSFER = WIRE + r"""
question = dns.encode_name("home.arpa") + struct.pack("!HH", 252, 1)

service = "_sip._tcp.home.arpa"
srv = struct.pack("!HHH", 10, 25, 5060) + dns.encode_name("host.home.arpa")

def check_srv(tcp):
    question = dns.encode_name(service) + struct.pack("!HH", 33, 1)
    query = dns.header(b"SR", 0x0100, 1) + question
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as client:
        client.settimeout(5)
        client.connect(("10.14.0.1", 53))
        if tcp:
            send(client, query)
            reply = receive(client)
        else:
            client.send(query)
            reply = client.recv(4096)
    print("SRV", tcp, reply, flush=True)
    flags, qd, an, ns, ar = struct.unpack_from("!5H", reply, 2)
    assert reply[:2] == b"SR" and flags & 0x860f == 0x8400
    assert qd == an == 1 and reply[12:12+len(question)] == question
    owner, offset = dns.decode_name(reply, 12 + len(question))
    assert owner == service
    assert struct.unpack_from("!HHIH", reply, offset) == (33, 1, 60, len(srv))
    assert reply[offset+10:offset+10+len(srv)] == srv

def transfer(source, tcp, allowed):
    query = dns.header(b"XF", 0, 1) + question
    records = []
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as client:
        client.settimeout(5)
        client.bind((source, 0))
        client.connect(("10.14.0.1", 53))
        if tcp:
            send(client, query)
        else:
            client.send(query)
        while len(records) < 6:
            reply = receive(client) if tcp else client.recv(4096)
            flags, qd, an, ns, ar = struct.unpack_from("!5H", reply, 2)
            print("AXFR", source, tcp, hex(flags), an, flush=True)
            assert reply[:2] == b"XF" and flags & 0x8200 == 0x8000
            assert qd == 1 or (records and qd == 0)
            offset = 12 + qd * len(question)
            if qd:
                assert reply[12:offset] == question
            if not allowed:
                assert flags & 15 == 5 and an == ns == ar == 0 and offset == len(reply)
                return
            assert flags & 0x040f == 0x0400 and an and ns == ar == 0
            for _ in range(an):
                owner, offset = dns.decode_name(reply, offset)
                kind, cls, ttl, size = struct.unpack_from("!HHIH", reply, offset)
                assert cls == 1 and ttl == 60
                offset += 10
                end = offset + size
                data = reply[offset:end]
                if kind == 2:
                    data, offset = dns.decode_name(reply, offset)
                    assert offset == end
                elif kind == 6:
                    primary, offset = dns.decode_name(reply, offset)
                    mailbox, offset = dns.decode_name(reply, offset)
                    assert offset + 20 == end
                    data = primary, mailbox, struct.unpack("!5I", reply[offset:end])
                records.append((owner, kind, data))
                offset = end
            assert offset == len(reply)
    assert records[0][:2] == ("home.arpa", 6) and records[-1] == records[0]
    assert sorted(records[1:-1]) == [
        (service, 33, srv),
        ("home.arpa", 2, "ns.home.arpa"),
        ("host.home.arpa", 1, socket.inet_aton("10.14.0.12")),
        ("host.home.arpa", 28, socket.inet_pton(socket.AF_INET6, "fd00::12")),
    ], records

check_srv(False)
check_srv(True)
transfer("10.14.0.100", True, True)
transfer("10.14.0.120", True, False)
transfer("10.14.0.100", False, False)
transfer("10.14.0.120", False, False)
"""


if __name__ == "__main__":
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, "ip netns exec router python3 /peer.py dns &\ndns_pid=$!")
    wan.INIT = wan.INIT.replace('wait "$observer"', 'wait "$dns_pid"\nwait "$observer"')
    probe = "ip netns exec client python3 /probe.py\n"
    wan.INIT = wan.INIT.replace(probe, "ip -n client addr add 10.14.0.120/32 dev eth1\n" + probe)
    zone = ZONE.replace("records = [", 'records = [\n    {name="_sip._tcp", type="SRV", value="10 25 5060 host.home.arpa."},')
    zone += 'allow_transfer = ["10.14.0.100"]\n'
    wan.CONFIG = wan.CONFIG.replace("[network]", zone + "[network]")
    wan.PEER = SERVER + wan.PEER
    # Subsequent cache misses confirm the upstream stayed alive throughout AXFR.
    wan.PROBE += TRANSFER + CLIENT
    wan.main()
    print("AXFR passed with matching SOAs, A, AAAA, UDP/TCP SRV, TCP ACL, UDP refusal and no upstream leakage")
