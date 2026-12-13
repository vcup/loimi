#!/usr/bin/env python3
"""Isolated KVM: both DHCP uplinks lost, LAN survives, then staged recovery."""
from dual_dhcp_health import TRANSITIONS, WAIT, fixture, insert

ZONE = '''[[dns.zones]]
name = "home.arpa"
ttl = 60
serial = 1
records = [{name = "host", type = "A", value = "10.14.0.1"}]
'''

OUTAGE = """        ip -n router1 link set edge down
        python3 /status.py offline
        for dev in wan0 wan1; do
            addr=$(ip -4 -o addr show dev "$dev")
            test -z "$addr"
        done
        routes=$(ip -4 route show default)
        test -z "$routes"
        read -r forwarding < /proc/sys/net/ipv4/ip_forward
        test "$forwarding" = 0
        ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 6 --apply
        ip netns exec client python3 /probe.py offline
        kill -0 "$pid"
        ip -n router1 link set edge up
"""

LOCAL = r"""if sys.argv[1] == "offline":
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
        dns.settimeout(4)
        dns.connect(("10.14.0.1", 53))
        dns.send(bytes.fromhex("123401000001000000000000") + b"\x04host\x04home\x04arpa\x00\x00\x01\x00\x01")
        reply = dns.recv(512)
        assert reply[:2] == b"\x12\x34" and reply[3] & 15 == 0, reply
        assert reply[6:8] == b"\x00\x01" and reply.endswith(socket.inet_aton("10.14.0.1")), reply
        print("VERIFIED offline LAN DHCP and local DNS")
        sys.exit(0)

"""

if __name__ == "__main__":
    fixture.CONFIG = insert(fixture.CONFIG, "[network]", ZONE)
    fixture.INIT = insert(fixture.INIT, "for phase in control active; do", """
for i in 0 1; do ip -n router$i link set edge down; done
test ! -e /tmp/leases.toml
loimi serve --config /active.toml --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /status.py offline
test -z "$(ip route show default)"
ip netns exec client python3 /probe.py offline
kill "$pid"
wait "$pid"
check_clean
echo VERIFIED cold-offline
for i in 0 1; do ip -n router$i link set edge up; done
""")
    transitions = insert(TRANSITIONS, "        python3 /status.py link1", OUTAGE)
    wait = WAIT.replace("expected = sys.argv[1:]", 'expected = [] if sys.argv[1] == "offline" else sys.argv[1:]')
    wait = insert(wait, '        if actual == expected and state["offline"] is False:',
                  '        if not expected and actual == [] and state["offline"] is True:\n'
                  '            print("VERIFIED offline empty active uplinks")\n            sys.exit(0)\n')
    fixture.PROBE = insert(fixture.PROBE, "with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:", LOCAL)
    fixture.INIT = insert(fixture.INIT, '    echo VERIFIED', transitions)
    fixture.STATUS = insert(fixture.STATUS, "routes = json.load", wait)
    # Disjoint tuples keep earlier ownct bindings out of each new phase.
    fixture.PROBE = insert(fixture.PROBE, "flows = []",
                           'base = {"active": 25000, "survivor": 26000, "recovered": 27000}[sys.argv[1]]\n')
    assert fixture.PROBE.count("range(25000, 25064)") == 1
    assert fixture.PROBE.count("assert all(counts), counts") == 1
    fixture.PROBE = fixture.PROBE.replace("range(25000, 25064)", "range(base, base + 64)").replace(
        "assert all(counts), counts",
        'assert (counts == [0, 64] if sys.argv[1] == "survivor" else all(counts)), counts',
    )
    fixture.main()
