#!/usr/bin/env python3
"""Compare authoritative SOA and authorized TCP AXFR across gateway restarts."""

import wan_smoke as wan
from dns_server_smoke import WIRE, ZONE

SERIAL = WIRE + r"""
def answers(kind, count):
    question = dns.encode_name("home.arpa") + struct.pack("!HH", kind, 1)
    records = []
    with socket.socket(type=socket.SOCK_STREAM) as client:
        client.settimeout(5)
        client.bind(("10.14.0.100", 0))
        client.connect(("10.14.0.1", 53))
        send(client, dns.header(b"SN", 0, 1) + question)
        while len(records) < count:
            reply = receive(client)
            flags, qd, an, ns, ar = struct.unpack_from("!5H", reply, 2)
            assert reply[:2] == b"SN" and flags & 0x860f == 0x8400
            assert an and (qd == 1 or (records and qd == 0))
            offset = 12 + qd * len(question)
            assert not qd or reply[12:offset] == question
            for _ in range(an):
                owner, offset = dns.decode_name(reply, offset)
                rr, cls, ttl, size = struct.unpack_from("!HHIH", reply, offset)
                assert cls == 1 and ttl == 60
                offset += 10
                end = offset + size
                assert end <= len(reply)
                data = reply[offset:end]
                if rr == 6:
                    primary, offset = dns.decode_name(reply, offset)
                    mailbox, offset = dns.decode_name(reply, offset)
                    data = primary, mailbox, struct.unpack("!5I", reply[offset:end])
                records.append((owner, rr, data))
                offset = end
    assert len(records) == count
    return records

if sys.argv[1:2] == ["serial"]:
    phase, expected = sys.argv[2:]
    soa, = answers(6, 1)
    zone = answers(252, 5)
    assert soa[:2] == ("home.arpa", 6) and zone[0] == soa == zone[-1], zone
    assert [(name, data) for name, rr, data in zone if rr == 1] == [
        ("host.home.arpa", socket.inet_aton(expected))], zone
    serial = soa[2][2][0]
    print(phase, expected, "SOA/AXFR", serial, flush=True)
    with open("/tmp/observed", "a") as f:
        print(serial, file=f)
    if phase == "unchanged":
        with open("/tmp/observed") as f:
            initial, changed, restarted = map(int, f)
        assert restarted == changed, (changed, restarted)
        assert 0 < (changed - initial) % 2**32 < 2**31, (initial, changed, restarted)
    sys.exit(0)
"""


if __name__ == "__main__":
    zone = ZONE.replace('ttl 60', 'ttl 60\n    serial 42\n    allow-transfer "10.14.0.100"')
    wan.CONFIG = wan.CONFIG.replace("dns {", "dns {" + zone)
    wan.PROBE = SERIAL + wan.PROBE
    # Keep the same guest, LAN lease path and configured serial throughout.
    start = wan.INIT.index("loimi serve --config /wan.kdl")
    restart = wan.INIT[start:wan.INIT.index("for direction", start)]
    probe = "ip netns exec client python3 /probe.py serial "
    stop = 'kill "$pid"\nwait "$pid"\ncheck_clean\n'
    change = """python3 -c 'p="/wan.kdl"; s=open(p).read(); open(p,"w").write(s.replace("10.14.0.12", "10.14.0.13"))'
"""
    for marker in ("echo CLEAN_WAN", "python3 /management.py\n"):
        if wan.INIT.count(marker) != 1:
            raise RuntimeError(f"expected one WAN restart hook: {marker!r}")
    wan.INIT = wan.INIT.replace("echo CLEAN_WAN", "".join([
        change, restart, probe, "changed 10.14.0.13\n", stop,
        restart, probe, "unchanged 10.14.0.13\n", stop, "echo CLEAN_WAN",
    ]))
    wan.INIT = wan.INIT.replace("python3 /management.py\n",
                                "python3 /management.py\n" + probe + "initial 10.14.0.12\n")
    wan.main()
    print("SOA and AXFR advanced on change and remained stable across restart")
