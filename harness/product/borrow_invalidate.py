#!/usr/bin/env python3
"""KVM: matching SERVFAIL withdraws a previously usable DNS health sample."""
import borrow_health as base
import wan_smoke as wan

CONFIG = base.CONFIG.replace("ENABLED", "true")
INIT = base.INIT.replace("ip netns exec client python3 /probe.py client", """
ip netns exec client python3 /probe.py fail
python3 /probe.py cooled
ip netns exec client python3 /probe.py borrow
python3 /probe.py refreshed
ip netns exec client python3 /probe.py retry""").replace('wait "$peer"\npython3 /probe.py final', 'python3 /probe.py final\nwait "$peer"')

PEER = base.SOCKS.replace("ENABLED", "True") + r"""
def probe(servfail):
    assert select.select([a], [], [], 40)[0]
    with associate(a, False):
        pass
    with associate(b, True) as control:
        packet, source = relay.recvfrom(512)
        assert packet[:10] == bytes.fromhex("000000010a0d00c80035")
        assert packet[22:] == bytes.fromhex("0000020001")
        response = bytes.fromhex("81820001000000000000 0000020001" if servfail else
                                 "81800001000100000000 0000020001 00000200010000003c0004026e7300")
        relay.sendto(packet[:12] + response, source)
        assert control.recv(1) == b""

probe(False)
# Wait until both data cooldowns will extend beyond the next periodic probe.
assert select.select([a], [], [], 25)[0]
for listener in (a, b):
    with associate(listener, False):
        pass
# Only b has an active DNS sample. Its closed relay keeps the data lane cold.
assert select.select([a, b, relay], [], [], 6)[0] == [b]
with associate(b, True, 1082) as control:
    assert control.recv(1) == b""
if reload_case:
    for listener in (a, b):
        with associate(listener, True, 1082) as control:
            assert control.recv(1) == b""
else:
    probe(invalidate)
if not invalidate:
    assert select.select([a, b, relay], [], [], 5)[0] == [b]
    live = associate(b, True)
    packet, source = relay.recvfrom(512)
    assert packet == bytes.fromhex("000000010a0d00c82328") + b"retry"
    relay.sendto(packet, source)
else:
    # Every member is cooling and no DNS sample remains. The bounded recovery
    # attempt dials both members once; both handshakes are refused.
    for listener in (a, b):
        with associate(listener, False):
            pass
deadline = time.monotonic() + 6
while not done.exists():
    assert time.monotonic() < deadline
    assert not select.select([a, b, relay], [], [], .05)[0], "invalid sample used"
print("ROUTE_CHECKED", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + base.COMMON.replace("ENABLED", "True") + r"""
phase = sys.argv[1]
ports = {"fail": 41001, "borrow": 41002, "retry": 41003, "first": 41004, "second": 41005}
if phase in ports:
    with socket.socket(type=socket.SOCK_DGRAM) as client:
        client.bind(("", ports[phase]))
        client.sendto(phase.encode(), ("10.13.0.200", 9000))
        if phase == "retry" and not invalidate:
            client.settimeout(4)
            assert client.recvfrom(128) == (b"retry", ("10.13.0.200", 9000))
    sys.exit(0)

deadline = time.monotonic() + 35
while True:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    counts = tuple(status[k] for k in ("probe_success", "probe_failure", "borrowed_dns_routes", "udp_relay_refused", "no_alive"))
    rows = status["recent_decisions"]
    expected = {"baseline": (1,1,0,0,0), "cooled": (1,1,0,0,0),
                "refreshed": (1,3,1,1,0), "final": (1,3,1,1,1)}.get(phase)
    if reload_case:
        if phase == "refreshed":
            expected = (1,1,1,1,0)
        if phase in ("one_down", "both_down", "final"):
            expected = (0,0,0,2 if phase == "one_down" else 3,int(phase == "final"))
            assert status["generation"] == 2
    if not invalidate and phase in ("refreshed", "final"):
        expected = (2,2,1 + int(phase == "final"),1,0)
    cooled = status["last_dial_failure"] == {"network": "udp", "reason": "transport_failed"}
    if counts == expected and (phase != "cooled" or (cooled and len(rows) == 1)):
        break
    assert time.monotonic() < deadline, (phase, counts, expected)
    time.sleep(.1)
if phase == "baseline" and not reload_case:
    time.sleep(15)
if phase == "refreshed" and reload_case:
    assert [r["borrowed_dns_health"] for r in rows] == [True, False]
    path = Path("/wan.kdl")
    path.write_text(path.read_text().replace('    probe-dns "10.13.0.200:53"', ""))
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200 and json.load(response)["generation"] == 2
    conn.close()
if phase == "final":
    expected_flags = [False] * 3 if reload_case else [not invalidate, True, False]
    assert [row["borrowed_dns_health"] for row in rows] == expected_flags, rows
    assert status["traffic"]["udp_upload_packets"] == (3 if reload_case else 1 + int(not invalidate))
    assert status["traffic"]["udp_download_packets"] == int(not invalidate)
    done.touch()
    print("BORROW_CHECKED", flush=True)
"""

if __name__ == "__main__":
    for mode in ("reload", "SERVFAIL", "renewed"):
        setup = f"invalidate = {mode != 'renewed'}\nreload_case = {mode == 'reload'}\n"
        init = INIT
        if mode == "reload":
            init = init.replace("python3 /probe.py refreshed", """python3 /probe.py refreshed
ip netns exec client python3 /probe.py first
python3 /probe.py one_down
ip netns exec client python3 /probe.py second
python3 /probe.py both_down""")
        lines = wan.run_vm(CONFIG, init, setup + PEER, setup + PROBE, timeout=85)
        if not {"ROUTE_CHECKED", "BORROW_CHECKED", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("BORROW_CHECKED", mode, flush=True)
