#!/usr/bin/env python3
"""KVM: DHCP DNS loss and recovery with an established WAN TCP flow."""
import dual_dhcp as fixture


SERVERS = r"""    ip netns exec "$ns" python3 -c '
import socket, sys, dns_server as dns
host = sys.argv[1]
dns.ANSWER_A = host
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as upstream:
    upstream.bind((host, 53))
    while True:
        query, peer = upstream.recvfrom(512)
        dns.ZONE, _ = dns.decode_name(query, 12)
        if host == "192.0.2.53" and dns.ZONE == "loss.test":
            open("/tmp/loss-observed", "w").close()
            continue
        upstream.sendto(dns.build_response(query), peer)
' 192.0.$((2+i)).53 &
    if test "$i" = 0; then
        ip netns exec "$ns" python3 -c '
import socket
with socket.socket() as server:
    server.bind(("192.0.2.53", 9001))
    server.listen(1)
    conn, peer = server.accept()
    assert peer[0] == "192.0.2.2", peer
    with conn:
        for _ in range(3):
            conn.sendall(conn.recv(1))
' &
    fi
"""


PROBE = r"""
import os
with socket.create_connection(("192.0.2.53", 9001), timeout=4) as stream:
    for label, expected in [(b"first", "192.0.2.53"), (b"loss", "192.0.3.53"),
                            (b"again", "192.0.2.53")]:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
            dns.settimeout(4)
            dns.connect(("10.14.0.1", 53))
            dns.send(bytes.fromhex("abcd01000001000000000000") + bytes([len(label)])
                     + label + b"\x04test\x00\x00\x01\x00\x01")
            reply = dns.recv(512)
            assert reply[:4] == bytes.fromhex("abcd8180") and reply[6:8] == b"\x00\x01", reply
            assert socket.inet_ntoa(reply[-4:]) == expected, reply
            if label == b"loss":
                assert os.path.exists("/tmp/loss-observed")
        stream.sendall(label[:1])
        assert stream.recv(1) == label[:1]
        print("ONLINE DNS", label.decode(), expected, "WAN0 TCP held", flush=True)
"""


if __name__ == "__main__":
    fixed = 'dns-upstream "10.13.0.200:53"'
    assert fixture.CONFIG.count(fixed) == 1
    fixture.CONFIG = fixture.CONFIG.replace(fixed, "dns-timeout-ms 500")
    before, marker, _ = fixture.SETUP.partition('    ip netns exec "$ns" python3 -c')
    assert marker
    fixture.SETUP = before + SERVERS
    marker = 'assert address == "10.13.0.200", reply'
    assert fixture.PROBE.count(marker) == fixture.PROBE.count("flows = []") == 1
    fixture.PROBE = fixture.PROBE.replace(marker,
        'assert address == ("10.13.0.200" if sys.argv[1] == "control" else "192.0.2.53"), reply\n'
        '    address = "10.13.0.200"')
    fixture.PROBE = fixture.PROBE.replace("flows = []", PROBE + "flows = []")
    fixture.main()
