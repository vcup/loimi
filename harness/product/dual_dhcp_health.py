#!/usr/bin/env python3
"""Isolated KVM dual DHCP carrier loss and recovery with fresh NAT flows."""
import dual_dhcp as fixture


TRANSITIONS = """    if test "$phase" = active; then
        ip -n router0 link set edge down
        python3 /status.py link1
        ip netns exec client python3 /probe.py survivor
        kill -0 "$pid"
        ip -n router0 link set edge up
        python3 /status.py link0 link1
        ip -j route show default | python3 /status.py
        ip netns exec client python3 /probe.py recovered
    fi
"""

WAIT = r"""
import time
if len(sys.argv) > 1:
    expected = sys.argv[1:]
    deadline = time.monotonic() + 15
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
        conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
        response = conn.getresponse()
        assert response.status == 200, response.status
        state = json.load(response)
        conn.close()
        actual = sorted(state["active_uplink_ids"])
        if actual == expected and state["offline"] is False:
            rows = state["uplink_status"]
            assert isinstance(rows, list) and sorted(row["id"] for row in rows) == ["link0", "link1"], rows
            for row in rows:
                selected = row["id"] in expected
                assert row["selected"] is selected, row
                reasons = ("active",) if selected else ("awaiting_lease", "carrier_down")
                assert row["reason"] in reasons, row
            for dev in ("wan0", "wan1"):
                with open(f"/proc/sys/net/ipv4/conf/{dev}/rp_filter") as value:
                    assert int(value.read()) == 1, dev
            print("ONLINE", *actual, "strict on both")
            sys.exit(0)
        if time.monotonic() >= deadline:
            raise AssertionError((expected, actual, state["offline"]))
        time.sleep(0.25)
"""


def insert(source, anchor, addition):
    assert source.count(anchor) == 1, anchor
    return source.replace(anchor, addition + anchor)


if __name__ == "__main__":
    fixture.INIT = insert(fixture.INIT, '    echo VERIFIED', TRANSITIONS)
    fixture.STATUS = insert(fixture.STATUS, "routes = json.load", WAIT)
    # Disjoint tuples keep earlier ownct bindings out of each new phase.
    fixture.PROBE = insert(fixture.PROBE, "flows = []",
                           'base = {"active": 25000, "survivor": 26000, "recovered": 27000}[sys.argv[1]]\n')
    assert fixture.PROBE.count("range(25000, 25064)") == 1
    assert fixture.PROBE.count("assert all(counts), counts") == 1
    fixture.PROBE = fixture.PROBE.replace("range(25000, 25064)", "range(base, base + 64)").replace(
        "assert all(counts), counts",
        'assert (counts == [0, 64] if sys.argv[1] == "survivor" else all(counts)), counts',
    )
    fixture.DHCP = fixture.DHCP.replace("data, _ = sock.recvfrom", "data, peer = sock.recvfrom")
    fixture.DHCP = insert(fixture.DHCP, "    header = bytes",
                          '    if not any(data[12:16]): assert peer == ("0.0.0.0", 68), peer\n')
    fixture.main()
