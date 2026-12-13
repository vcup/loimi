#!/usr/bin/env python3
"""Dual DHCP: reject wan0 at T1, then verify new NAT flows on both links."""
import dual_dhcp as fixture
from dual_dhcp_health import insert


RENEW = r"""    if short and request == 3 and data[12:16] == ip(lease):
        assert peer == (lease, 68), peer
        nak = bytes([2]) + data[1:12] + bytes(16) + data[28:240]
        nak += bytes([53, 1, 6, 54, 4]) + server + bytes([255])
        sock.sendto(nak.ljust(300, b"\0"), ("255.255.255.255", 68))
        print("DHCP_NAK T1", lease, flush=True)
        short = False
        lease = "192.0.3.9"
        continue
"""

CHECK = """    if test "$phase" = active; then
        python3 - <<'PY'
import json, subprocess, time
deadline = time.monotonic() + 25
while True:
    addresses = {}
    for dev in ("wan0", "wan1"):
        info, = json.loads(subprocess.check_output(["ip", "-j", "-4", "addr", "show", "dev", dev]))
        addresses[dev] = [a["local"] for a in info.get("addr_info", [])]
    assert addresses["wan1"] == ["192.0.3.2"], addresses
    routes = json.loads(subprocess.check_output(["ip", "-j", "route", "show", "default"]))
    hops = [(h["dev"], h["gateway"], h["weight"]) for r in routes for h in r.get("nexthops", [])]
    if addresses["wan0"] == ["192.0.2.9"] and sorted(hops) == [
        ("wan0", "192.0.2.1", 1), ("wan1", "192.0.3.1", 2)
    ]:
        break
    assert time.monotonic() < deadline, (addresses, routes)
    time.sleep(0.25)
print("LEASE replaced", addresses)
PY
        ip -j route show default | python3 /status.py
        ip netns exec client python3 /probe.py replaced
        kill -0 "$pid"
    fi
"""


if __name__ == "__main__":
    fixture.INIT = insert(fixture.INIT, "    echo VERIFIED", CHECK)
    fixture.STATUS += "assert len(routes) == 1 and len(routes[0]['nexthops']) == 2, routes\n"
    fixture.PROBE = insert(fixture.PROBE, "flows = []",
                           'base = 26000 if sys.argv[1] == "replaced" else 25000\n')
    fixture.PROBE = fixture.PROBE.replace("range(25000, 25064)", "range(base, base + 64)").replace(
        'f"192.0.{2+int(slot)}.2"',
        '("192.0.2.9" if slot == "0" and sys.argv[1] == "replaced" else f"192.0.{2+int(slot)}.2")',
    )
    server = fixture.DHCP.replace("data, _ =", "data, peer =").replace(
        'ip("192.0.3.2")', "ip(lease)",
    ).replace('"192.0.3.2 DNS', 'f"{lease} DNS')
    server = insert(server, "while True:",
                    'lease = "192.0.3.2"\nshort = server == ip("192.0.2.1")\n')
    # 20 second lease with T1 at 10 seconds, then normal 300 second leases.
    fixture.DHCP = insert(server, "    header = bytes", RENEW).replace(
        "bytes([51, 4, 0, 0, 1, 44, 255])",
        "bytes([51, 4, 0, 0] + ([0, 20] if short else [1, 44]) + [255])",
    )
    fixture.main()
