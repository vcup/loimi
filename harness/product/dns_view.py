#!/usr/bin/env python3
"""KVM: hold an upstream A reply across a successful proxy reload."""
import fake_proxy as fake
import wan_smoke as wan

INIT = fake.INIT.replace("ip netns exec client python3 /probe.py", "python3 /probe.py")

PEER = r"""
import os, socket, time
import dns_server as dns

dns.ZONE = "origin.test"
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as server:
    server.bind(("10.13.0.200", 53))
    server.settimeout(10)
    for i in range(2):
        query, client = server.recvfrom(4096)
        assert dns.decode_name(query, 12)[0] == dns.ZONE
        if i == 0:
            open("/tmp/old-query", "w").close()
            deadline = time.monotonic() + 5
            while not os.path.exists("/tmp/reloaded"):
                assert time.monotonic() < deadline
                time.sleep(.005)
        server.sendto(dns.build_response(query), client)
    print("FRESH_UPSTREAM_QUERY", flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + fake.PROBE.split("fake = resolve")[0] + r"""
import http.client, json, os, time

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as old:
        old.settimeout(5)
        old.connect(("10.14.0.1", 53))
        old.send(dns.header(b"xy", 0x0100, 1) + dns.encode_name("origin.test") + bytes.fromhex("00010001"))
        deadline = time.monotonic() + 5
        while not os.path.exists("/tmp/old-query"):
            assert time.monotonic() < deadline
            time.sleep(.005)
        os.setns(gateway.fileno())
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
        conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200, response.status
        assert json.loads(response.read())["generation"] == 2
        conn.close()
        os.setns(lan.fileno())
        open("/tmp/reloaded", "w").close()
        reply = old.recv(4096)
        assert reply[:2] == b"xy" and reply[2] & 128
        assert reply[3] & 15 == 2 and reply[6:8] == bytes(2), reply
        print("OLD_VIEW_SERVFAIL", flush=True)
    address = resolve("origin.test")
    assert address.startswith("198.18.0."), address
    print("NEW_VIEW_FAKE", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(fake.CONFIG, INIT, PEER, PROBE)
    required = {"OLD_VIEW_SERVFAIL", "NEW_VIEW_FAKE", "FRESH_UPSTREAM_QUERY",
                "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in required))
