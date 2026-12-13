#!/usr/bin/env python3
"""KVM: preferred DHCP DNS changes at T1 without replacing ownct or held mappings."""
import dual_dhcp as fixture
from dual_dhcp_dns import CHECK, insert


SNAPSHOT = """
snapshot() {
    python3 -c 'import re, subprocess, sys
ids = {}
for dev in ("wan0", "wan1"):
    for hook in ("ingress", "egress"):
        out = subprocess.check_output(["tc", "filter", "show", "dev", dev, hook], text=True)
        ids[dev, hook] = re.findall(r" id ([0-9]+)", out)
    assert ids[dev, "ingress"] or ids[dev, "egress"], ids
print("ONLINE BPF", ids, flush=True)
if sys.argv[1] == "active":
    open("/ids", "w").write(str(ids))
else:
    assert open("/ids").read() == str(ids), "ownct replaced during renewal"' "$1"
}
"""


if __name__ == "__main__":
    fixture.CONFIG = fixture.CONFIG.replace('dns_upstreams = ["10.13.0.200:53"]', "")
    fixture.SETUP = insert(fixture.SETUP, "d.main()", "d.ANSWER_A=d.LISTEN; ")
    fixture.SETUP += """    if test "$i" = 0; then
        ip -n "$ns" addr add 192.0.2.54/32 dev lo
        ip netns exec "$ns" python3 -c 'import dns_server as d; d.LISTEN=d.ANSWER_A="192.0.2.54"; d.main()' &
    fi
"""
    # dual_dhcp substitutes the subnet separately for each server.
    fixture.DHCP = insert(fixture.DHCP, "    header =", '''    primary = __file__.endswith("dhcp0.py")
    renewed = primary and request == 3 and data[12:16] == ip("192.0.3.2")
    dns = "192.0.3.54" if renewed else "192.0.3.53"
    t1 = 6 if primary else 150
''')
    fixture.DHCP = fixture.DHCP.replace('ip("192.0.3.53")', 'ip(dns)').replace(
        '1, 44, 255]', '1, 44, 58, 4, 0, 0, 0, t1, 255]').replace(
        'DNS 192.0.3.53"', 'DNS", dns')
    fixture.DHCP += '    if renewed: open("/renewed", "w").close()\n'
    fixture.PROBE = fixture.PROBE.replace('    assert address == "10.13.0.200", reply',
        CHECK.replace('"survivor": "192.0.3.53"', '"renewed": "192.0.2.54"'))
    fixture.PROBE = insert(fixture.PROBE, "flows = []",
                           'if sys.argv[1] == "renewed": sys.exit(0)\n')
    fixture.PEER = insert(fixture.PEER, "udp = socket.socket", '''import os
if os.fork() == 0:
    with socket.create_server(("10.13.0.200", 9000)) as listener:
        conn, (host, port) = listener.accept()
        with conn, conn.makefile("rb") as stream:
            for line in stream:
                conn.sendall(f"{sys.argv[1]} {host} {port} ".encode() + line)
    sys.exit(0)
''')
    fixture.PROBE = insert(fixture.PROBE, "bindings = {}", '''tcp = socket.create_connection((address, 9000), timeout=3)
stream = tcp.makefile("rb")
mapping = None
''')
    fixture.PROBE = insert(fixture.PROBE, "    time.sleep(0.5)", '''    tcp.sendall(f"echo-{epoch}\\n".encode())
    slot, host, port, token = stream.readline().decode().split()
    assert token == f"echo-{epoch}", token
    assert slot in ("0", "1") and host == f"192.0.{2+int(slot)}.2", (slot, host)
    assert 0 < int(port) <= 65535, port
    if epoch == 0:
        mapping = (slot, host, port)
    assert mapping == (slot, host, port), (mapping, slot, host, port)
    print("ROUNDTRIP TCP", epoch, slot, host, port, flush=True)
''')
    fixture.PROBE = insert(fixture.PROBE, "    time.sleep(0.5)", '''    if epoch == 0:
        import os
        assert not os.path.exists("/renewed")
        deadline = time.monotonic() + 12
        while not os.path.exists("/renewed"):
            assert time.monotonic() < deadline, "missing T1"
            time.sleep(0.1)
''')
    fixture.INIT = insert(fixture.INIT, "for phase in control active; do", SNAPSHOT)
    # Collect DNS and tc evidence even when a held mapping changes.
    probe = '    ip netns exec client python3 /probe.py "$phase"'
    assert fixture.INIT.count(probe) == 1
    fixture.INIT = fixture.INIT.replace(probe, '''    failed=0
    if test "$phase" = active; then snapshot active; fi
''' + probe + ' || failed=1')
    fixture.INIT = insert(fixture.INIT, '    echo VERIFIED', '''    if test "$phase" = active; then
        ip netns exec client python3 /probe.py renewed
        snapshot renewed
    fi
    test "$failed" = 0
''')
    fixture.main()
