#!/usr/bin/env python3
"""KVM: identical static resolvers must fail over while both WANs stay online."""
import same_subnet as fixture
from same_subnet import substitute


SERVERS = """    ip -n "$ns" addr add 192.0.2.53/32 dev lo
    ip netns exec "$ns" python3 -c '
import dns_server as d
import os, socket, sys
slot = sys.argv[1]
d.ANSWER_A = "198.51.100.1" + slot
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("192.0.2.53", 53))
while True:
    packet, peer = s.recvfrom(4096)
    d.ZONE = d.decode_name(packet, 12)[0].lower()
    drop = slot == "0" and os.path.exists("/tmp/dns-off")
    print("ONLINE upstream", slot, peer, d.ZONE, "drop" if drop else "answer", flush=True)
    if not drop:
        s.sendto(d.build_response(packet), peer)
' "$i" &
"""

CHECK = r'''if sys.argv[1] == "active":
    import dns_server
    import os
    for stage, expected in (("primary", "198.51.100.10"), ("fallback", "198.51.100.11"),
                            ("restored", "198.51.100.10")):
        if stage == "fallback":
            open("/tmp/dns-off", "w").close()
        elif stage == "restored":
            os.unlink("/tmp/dns-off")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
            dns.settimeout(10)
            dns.connect(("10.14.0.1", 53))
            name = dns_server.encode_name(stage + ".test")
            dns.send(bytes.fromhex("abcd01000001000000000000") + name + b"\x00\x01\x00\x01")
            reply = dns.recv(4096)
            assert reply[:4] == bytes.fromhex("abcd8180") and reply[6:8] == b"\x00\x01", (stage, reply)
            answer = socket.inet_ntoa(reply[-4:])
            print("ONLINE DNS", stage, answer, flush=True)
            assert answer == expected, (stage, expected, answer)
    address = "10.13.0.200"
else:
'''


if __name__ == "__main__":
    fixture.CONFIG = substitute(fixture.CONFIG, 'dns_upstreams = ["10.13.0.200:53"]', "")
    fixture.INIT = substitute(fixture.INIT, '    ip netns exec "$ns" python3 /peer.py "$i" &',
                              SERVERS + '    ip netns exec "$ns" python3 /peer.py "$i" &')
    fixture.INIT = substitute(fixture.INIT, "for phase in control active; do",
                              """sed -i '/^id = "link[01]"$/a dns_upstreams = ["192.0.2.53:53"]' /active.toml
for phase in control active; do""")
    fixture.STATUS += r'''
import subprocess, time

target = "192.0.2.53/32"
def dns_routes():
    return json.loads(subprocess.check_output(["ip", "-j", "route", "show", "exact", target]))

original = dns_routes()
print("DNS host route", original, flush=True)
assert len(original) == 1 and {h["dev"] for h in original[0]["nexthops"]} == {"wan0", "wan1"}
subprocess.run(["ip", "route", "del", target], check=True)
start = time.monotonic()
while True:
    current = dns_routes()
    elapsed = time.monotonic() - start
    if elapsed > 8:
        raise AssertionError(("DNS host route not restored within 8s", original, current))
    if current == original:
        print("DNS host route restored", elapsed, flush=True)
        break
    time.sleep(0.1)
'''
    before, query = fixture.PROBE.split("with socket.socket", 1)
    query, after = query.split('if sys.argv[1] == "control":', 1)
    from textwrap import indent
    fixture.PROBE = before + CHECK + indent("with socket.socket" + query, "    ") + 'if sys.argv[1] == "control":' + after
    fixture.main()
