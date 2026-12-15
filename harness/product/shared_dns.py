#!/usr/bin/env python3
"""KVM: client DNS evidence, shared addresses, expiry and proxy reload."""
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    rule { domain "origin.test"; action "direct"; }
    default "reject"
}
'''
INIT = fake_proxy.INIT.replace("ip netns exec client python3 /probe.py",
                               "python3 /probe.py").replace("FAKE_CLEAN", "SHARED_CLEAN")

PEER = r"""
import select, socket, struct, time
import dns_server as dns

ip = "10.13.0.200"
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as ns, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as app:
    ns.bind((ip, 53))
    app.bind((ip, 9090))
    seen = []
    deadline = time.monotonic() + 22
    while len(seen) < 3:
        ready = select.select([ns, app], [], [], max(0, deadline - time.monotonic()))[0]
        assert ready, seen
        if ns in ready:
            q, peer = ns.recvfrom(4096)
            name, end = dns.decode_name(q, 12)
            ttl = {"origin.test": 60, "alias.test": 3}[name]
            rr = struct.pack("!HHHIH", 0xc00c, 1, 1, ttl, 4) + socket.inet_aton(ip)
            ns.sendto(dns.header(q[:2], 0x8180, 1, 1) + q[12:end+4] + rr, peer)
        if app in ready:
            data, peer = app.recvfrom(4096)
            assert peer[0] == "192.0.2.2"
            seen.append(data)
            assert seen == [b"single", b"expired", b"renewed"][:len(seen)], seen
            app.sendto(data, peer)
    print("SHARED_WAN_OK", flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + fake_proxy.PROBE.split("fake = resolve")[0] + r"""
import http.client, json, os, time
from contextlib import ExitStack

ip = "10.13.0.200"
with ExitStack() as stack:
    gateway = stack.enter_context(open("/proc/self/ns/net"))
    lan = stack.enter_context(open("/var/run/netns/client"))
    os.setns(lan.fileno())

    def probe(label, allow):
        # Keep all source ports allocated so every probe creates a new flow.
        sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        sock.settimeout(1)
        sock.connect((ip, 9090))
        sock.send(label)
        try:
            data = sock.recv(4096)
        except socket.timeout:
            assert not allow, label
        else:
            assert allow and data == label, (label, data)
        print("SHARED", label.decode(), flush=True)

    assert resolve("origin.test") == ip
    probe(b"single", True)
    assert resolve("alias.test") == ip
    until = time.monotonic() + 3.2
    probe(b"ambiguous", False)
    time.sleep(max(0, until - time.monotonic()))
    probe(b"expired", True)
    os.setns(gateway.fileno())
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200 and json.loads(response.read())["generation"] == 2
    conn.close()
    os.setns(lan.fileno())
    probe(b"cleared", False)
    assert resolve("origin.test") == ip
    probe(b"renewed", True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"SHARED_WAN_OK", "SHARED_CLEAN", "LOIMI_VM_RESULT=0"}
    expected.update("SHARED " + key for key in ("single", "ambiguous", "expired", "cleared", "renewed"))
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected))
