#!/usr/bin/env python3
"""KVM: local UDP bind pressure must not invalidate an active DNS sample."""
import borrow_health as base
import wan_smoke as wan

CONFIG = base.CONFIG.replace("ENABLED", "true")
INIT = base.INIT.replace("ip netns exec client python3 /probe.py client", """
ip netns exec client python3 /probe.py fail
python3 /probe.py cooled
ip netns exec client python3 /probe.py retry""")

PEER = base.SOCKS.replace("ENABLED", "True") + r"""
with associate(a, False):
    pass
with associate(b, True) as control:
    packet, source = relay.recvfrom(512)
    assert packet[:10] == bytes.fromhex("000000010a0d00c80035")
    assert packet[22:] == bytes.fromhex("0000020001")
    answer = bytes.fromhex("81800001000100000000 0000020001 00000200010000003c0004026e7300")
    relay.sendto(packet[:12] + answer, source)
    assert control.recv(1) == b""

# Manual check first, then the periodic round. None can bind a local UDP socket.
with associate(b, True) as control:
    assert control.recv(1) == b""
assert select.select([a, relay], [], [], 40)[0] == [a]
for listener in (a, b):
    local_failure = listener is b or not mixed
    with associate(listener, local_failure) as control:
        if local_failure:
            assert control.recv(1) == b""
assert not select.select([relay, a, b], [], [], .2)[0]
Path("/tmp/round-ended").touch()

# Both ordinary paths fail. Only the previous DNS sample can admit a retry.
for listener in (a, b):
    with associate(listener, False):
        pass
assert select.select([a, b, relay], [], [], 6)[0] == [b]
with associate(b, True) as control:
    packet, source = relay.recvfrom(512)
    assert packet == bytes.fromhex("000000010a0d00c82328") + b"retry", packet
    relay.sendto(packet, source)
    deadline = time.monotonic() + 5
    while not done.exists():
        assert time.monotonic() < deadline
        assert not select.select([a,b,relay], [], [], .05)[0]
print("SAMPLE_REUSED", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + base.COMMON.replace("ENABLED", "True") + r"""
from contextlib import ExitStack
def status():
    return json.loads(get("/api/v1/proxy/status", 200, True)[1])

def counts(view):
    return tuple(view[k] for k in ("probe_success", "probe_failure", "borrowed_dns_routes", "no_alive"))

phase = sys.argv[1]
deadline = time.monotonic() + 6
if phase == "baseline":
    while counts(status()) != (1,1,0,0):
        assert time.monotonic() < deadline
        time.sleep(.05)
    ports = Path("/proc/sys/net/ipv4/ip_local_port_range")
    original = ports.read_text()
    with ExitStack() as stack:
        for port in range(45000, 45032):
            reserved = stack.enter_context(socket.socket(type=socket.SOCK_DGRAM))
            reserved.bind(("", port))
        ports.write_text("45000 45031\n")
        try:
            conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
            conn.request("POST", "/api/v1/proxy/check", json.dumps(dict(name="b", network="udp")),
                         {"Content-Type":"application/json", "Authorization":"Bearer " + TOKEN})
            response = conn.getresponse()
            body = response.read()
            conn.close()
            assert response.status == 409 and json.loads(body)["kind"] == "check_unavailable", response.status
            deadline = time.monotonic() + 40
            while not Path("/tmp/round-ended").exists():
                assert time.monotonic() < deadline
                time.sleep(.05)
            observed = counts(status())
            assert observed == (1, 1 + int(mixed), 0, 0), observed
        finally:
            ports.write_text(original)
    print("ROUND_SKIPPED", flush=True)
elif phase in ("fail", "retry"):
    with socket.socket(type=socket.SOCK_DGRAM) as client:
        client.bind(("", 41000 if phase == "fail" else 41001))
        client.connect(("10.13.0.200", 9000))
        client.settimeout(4)
        client.send(phase.encode())
        if phase == "retry":
            assert client.recv(512) == b"retry"
            done.touch()
elif phase == "cooled":
    while status()["last_dial_failure"] != dict(network="udp", reason="transport_failed"):
        assert time.monotonic() < deadline
        time.sleep(.05)
else:
    view = status()
    assert counts(view) == (1, 1 + int(mixed), 1, 0), counts(view)
    assert [d["borrowed_dns_health"] for d in view["recent_decisions"]] == [True,False]
    assert view["traffic"]["udp_upload_packets"] == view["traffic"]["udp_download_packets"] == 1
    print("BORROW_OK", flush=True)
"""

if __name__ == "__main__":
    for mixed in (False, True):
        setup = f"mixed = {mixed}\n"
        lines = wan.run_vm(CONFIG, INIT, setup + PEER, setup + PROBE, timeout=80)
        if not {"ROUND_SKIPPED", "BORROW_OK", "SAMPLE_REUSED", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("PROBE_PORT_PRESSURE_OK", "mixed" if mixed else "local", flush=True)
