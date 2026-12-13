#!/usr/bin/env python3
"""KVM: shared gateway and resolver migration across two unicast T1 renewals."""
from textwrap import indent

from shared_dhcp_dns import SERVERS, fixture, substitute


STATUS = r"""
import re, subprocess
stage = sys.argv[1]
for suffix in (53, 54):
    target = f"192.0.2.{suffix}/32"
    entries = json.loads(subprocess.check_output(["ip", "-j", "route", "show", "exact", target]))
    print("ONLINE route", stage, target, entries, flush=True)
    if suffix == int(stage):
        route, = entries
        assert sorted(h["dev"] for h in route["nexthops"]) == ["wan0", "wan1"]
    else:
        assert not entries
ids = {}
for dev in ("lan0", "wan0", "wan1"):
    for direction in ("ingress", "egress"):
        filters = subprocess.check_output(["tc", "filter", "show", "dev", dev, direction], text=True)
        programs = re.findall(r"\bid (\d+)", filters)
        if programs:
            ids[dev + direction] = sorted(map(int, programs))
print("ONLINE programs", stage, ids, flush=True)
assert len(ids) == 4
if stage == "53":
    with open("/ids", "w") as output:
        json.dump(ids, output)
else:
    with open("/ids") as original:
        assert ids == json.load(original)
    open("/ready", "w").close()
"""


def main():
    fixture.CONFIG = substitute(fixture.CONFIG, 'dns_upstreams = ["10.13.0.200:53"]', "")
    fixture.SETUP = (fixture.SETUP.splitlines(keepends=True)[0] + SERVERS
                     + SERVERS.replace("192.0.2.53", "192.0.2.54").replace("198.51.100.1", "198.51.100.2"))
    fixture.DHCP = substitute(fixture.DHCP, 'ip("192.0.2.53")',
                              'ip("192.0.2.54" if data[12:16] != bytes(4) else "192.0.2.53")')
    fixture.DHCP = substitute(fixture.DHCP, '"@LOCAL@ DNS 192.0.2.53"',
                              '"@LOCAL@ DNS", socket.inet_ntoa(options[options.index(bytes([6, 4]))+2:][:4])')
    before, query = fixture.PROBE.split("with socket.socket", 1)
    query, rest = query.split('if sys.argv[1] == "control":', 1)
    query = substitute("with socket.socket" + query, 'assert address == "10.13.0.200", reply',
                       'print("ONLINE DNS", address, flush=True)\n    assert address == expected, reply')
    fixture.PROBE = before + "def resolve(expected):\n" + indent(query, "    ") + '''
address = "10.13.0.200"
if sys.argv[1] == "control":
    resolve(address)''' + rest
    fixture.PROBE = substitute(fixture.PROBE, "bindings = {}", 'resolve("198.51.100.10")\nbindings = {}')
    fixture.PROBE += '''
    if epoch == 0:
        import os
        assert not any(os.path.exists(f"/renew-192.0.2.{i}") for i in (2, 3))
        for _ in range(200):
            if os.path.exists("/ready"):
                break
            time.sleep(0.1)
        else:
            raise AssertionError("renewal timeout")
        resolve("198.51.100.20")
'''
    fixture.STATUS += STATUS
    status = "        ip -j route show default | python3 /status.py"
    probe = '    ip netns exec client python3 /probe.py "$phase"'
    fixture.INIT = substitute(fixture.INIT, probe, '    if test "$phase" = control; then\n    ' + probe + "\n    fi")
    fixture.INIT = substitute(fixture.INIT, status, status + " 53\n    " + probe + " &\n        client=$!\n"
                              + fixture.WAIT + "        sleep 1\n" + fixture.LEASES + status + ' 54\n        wait "$client"')
    fixture.WAIT = ""
    clean = '    test -z "$(ip route show default)"'
    fixture.INIT = substitute(fixture.INIT, clean, clean + '''
    for dns in 192.0.2.53 192.0.2.54; do
        test -z "$(ip -4 route show exact $dns/32)"
    done''')
    fixture.main()


if __name__ == "__main__":
    main()
