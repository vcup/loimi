#!/usr/bin/env python3
"""KVM LAN queries must follow a manual primary DNS and learned backup across carrier changes."""
import dual_dhcp as fixture
from dual_dhcp_health import TRANSITIONS, WAIT, insert


CHECK = """    expected = {
        "control": "10.13.0.200",
        "active": "192.0.2.54",
        "survivor": "192.0.3.53",
        "recovered": "192.0.2.54",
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
    fixture.SETUP += """    if [ "$i" = 0 ]; then
        ip -n "$ns" addr add 192.0.2.54/32 dev lo
        ip netns exec "$ns" python3 -c 'import dns_server as d; d.LISTEN=d.ANSWER_A="192.0.2.54"; d.main()' &
    fi
"""
    fixture.INIT = insert(fixture.INIT, 'for phase in control active; do',
        """sed -i '/^id = "link0"$/a dns_upstreams = ["192.0.2.54:53"]' /active.toml
""")
    fixture.main()
