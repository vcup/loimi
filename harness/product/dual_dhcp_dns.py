#!/usr/bin/env python3
"""KVM LAN queries must follow preferred DHCP DNS across carrier changes."""
import dual_dhcp as fixture
from dual_dhcp_health import TRANSITIONS, WAIT, insert


CHECK = """    expected = {
        "control": "10.13.0.200",
        "active": "192.0.2.53",
        "survivor": "192.0.3.53",
        "recovered": "192.0.2.53",
    }[sys.argv[1]]
    print("ONLINE DNS", sys.argv[1], address, flush=True)
    assert address == expected, (sys.argv[1], address, expected)
    # Keep the UDP echo target independent of the resolver marker.
    address = "10.13.0.200"
"""


if __name__ == "__main__":
    fixed = 'dns_upstreams = ["10.13.0.200:53"]'
    assert fixture.CONFIG.count(fixed) == 1
    fixture.CONFIG = fixture.CONFIG.replace(fixed, "")
    fixture.SETUP = insert(fixture.SETUP, "d.main()", "d.ANSWER_A=d.LISTEN; ")
    old = '    assert address == "10.13.0.200", reply'
    assert fixture.PROBE.count(old) == 1
    fixture.PROBE = fixture.PROBE.replace(old, CHECK)
    # Repeat the same name to catch cached answers from the previous uplink.
    fixture.PROBE = insert(fixture.PROBE, "flows = []",
                           'if sys.argv[1] != "active": sys.exit(0)\n')
    fixture.INIT = insert(fixture.INIT, "    echo VERIFIED", TRANSITIONS)
    fixture.STATUS = insert(fixture.STATUS, "routes = json.load", WAIT)
    import sys
    if "--no-dns" in sys.argv:
        sys.argv[sys.argv.index("--no-dns")] = "--lease-only"
        option = '+ bytes([6, 4]) + ip("192.0.3.53")'
        assert option in fixture.DHCP
        fixture.DHCP = fixture.DHCP.replace(option, "")
        begin = fixture.PROBE.index("    assert reply[:4]")
        end = fixture.PROBE.index('if sys.argv[1] == "control":', begin)
        fixture.PROBE = fixture.PROBE[:begin] + '''    if sys.argv[1] != "control":
        assert reply[3] & 15 == 5 and not any(reply[6:8]), reply
        print("ONLINE DNS refused", sys.argv[1], flush=True)
    address = "10.13.0.200"
    if sys.argv[1] in ("survivor", "recovered"): sys.exit(0)
''' + fixture.PROBE[end:]
    if "--lease-only" in sys.argv:
        sys.argv.remove("--lease-only")
        fixture.INIT = insert(fixture.INIT, 'for phase in control active; do',
            """python3 -c 'p="/active.toml"; lines=open(p).readlines(); open(p,"w").writelines(l for l in lines if not l.startswith("upstreams ="))'
""")
    fixture.main()
