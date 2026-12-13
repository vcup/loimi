#!/usr/bin/env python3
"""KVM preferred client failover and recovery across two DHCP leases."""
from dual_dhcp_health import TRANSITIONS, WAIT, fixture, insert


POLICY = r"""rules=$(ip -4 rule show)
initial_routes=$(ip -4 route show table all)
sed -i '/^id = "link0"$/a prefer_clients = ["10.14.0.100"]' /active.toml
sed -i '/^id = "link1"$/a prefer_clients = ["10.14.0.101"]' /active.toml
"""

CLEAN = r"""    test "$(ip -4 rule show)" = "$rules"
    test "$(ip -4 route show table all)" = "$initial_routes"
"""


if __name__ == "__main__":
    fixture.INIT = insert(fixture.INIT, "for phase in control active", POLICY)
    fixture.INIT = insert(fixture.INIT, "    check_clean", CLEAN)
    transitions = insert(TRANSITIONS, '        ip netns exec client python3 /probe.py survivor',
        """        ip -4 rule show | python3 -c 'import sys; rules=sys.stdin.read(); assert "21001:" in rules and "lookup 41001" in rules and "21000:" not in rules, rules'
""")
    fixture.INIT = insert(fixture.INIT, '    echo VERIFIED', transitions)
    fixture.STATUS = insert(fixture.STATUS, "routes = json.load", WAIT)
    # Disjoint tuples keep earlier ownct bindings out of each new phase.
    fixture.PROBE = insert(fixture.PROBE, "flows = []",
                           'base = {"active": 25000, "survivor": 26000, "recovered": 27000}[sys.argv[1]]\n')
    assert fixture.PROBE.count("range(25000, 25064)") == 1
    assert fixture.PROBE.count("assert all(counts), counts") == 1
    fixture.PROBE = fixture.PROBE.replace("range(25000, 25064)", "range(base, base + 64)").replace(
        "assert all(counts), counts",
        'assert (counts == [0, 64] if sys.argv[1] == "survivor" else counts == [64, 0]), counts',
    )

    fixture.main()
