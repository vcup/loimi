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

HELD_MANAGEMENT = r"""    if expected == ["link0", "link1"]:
        import subprocess
        from pathlib import Path
        ack = Path("/tmp/dhcp-192.0.2.2.ack")
        ack.unlink(missing_ok=True)
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
        try:
            conn.connect()
            peer = f"0100007F:{conn.sock.getsockname()[1]:04X}"
            # A nonzero server inode distinguishes accept() from the listen backlog.
            while True:
                with open("/proc/net/tcp") as table:
                    next(table)
                    if any(row[1:4] == ["0100007F:20FB", peer, "01"] and row[9] != "0"
                           for row in map(str.split, table)):
                        break
                assert time.monotonic() < deadline, "management TCP was not accepted"
                time.sleep(0.02)
            subprocess.run(["ip", "-n", "router0", "link", "set", "edge", "up"], check=True)
            while not ack.exists():
                assert time.monotonic() < deadline, "wan0 did not reacquire its DHCP lease"
                time.sleep(0.02)
            # Let the recovered lease start the handoff before sending the first GET.
            time.sleep(0.35)
            conn.request("GET", "/api/v1/wan/status", headers={"Connection": "close", "Authorization": "Bearer @TOKEN@"})
            response = conn.getresponse()
            assert response.status == 200, response.status
            assert isinstance(json.load(response)["active_uplink_ids"], list)
            print("ONLINE held-management HTTP 200 after DHCP ACK", flush=True)
        finally:
            conn.close()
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
    import sys
    transitions, wait = TRANSITIONS, WAIT
    if not any(flag in sys.argv for flag in ("--no-dns", "--lease-only")):
        up = "        ip -n router0 link set edge up\n"
        assert transitions.count(up) == 1
        transitions = transitions.replace(up, "")
        wait = insert(wait, "    while True:\n", HELD_MANAGEMENT)
        # Each DHCP namespace shares the guest filesystem but has its own address.
        ack = '    if request == 3: open("/tmp/dhcp-192.0.3.2.ack", "w").close()\n'
        report = '    print("DHCP_OFFER" if request == 1 else "DHCP_ACK"'
        fixture.DHCP = insert(fixture.DHCP, report, ack)
    fixture.INIT = insert(fixture.INIT, "    echo VERIFIED", transitions)
    fixture.STATUS = insert(fixture.STATUS, "routes = json.load", wait)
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
