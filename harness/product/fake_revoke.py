#!/usr/bin/env python3
"""KVM: revoke a fake-IP lease without disrupting its existing TCP flow."""
import fake_proxy as fake
import wan_smoke as wan

INIT = fake.INIT.replace("ip netns exec client python3 /probe.py", "python3 /probe.py")

PEER = fake.PEER.split("with socket.socket() as tcp")[0] + r"""
import select
with socket.create_server((origin, 9090)) as server:
    threading.Thread(target=answer, daemon=True).start()
    first, addr = server.accept()
    assert addr[0] == "192.0.2.2"
    with first, first.makefile("rb") as stream:
        assert stream.read(1) == b"a"
        first.sendall(b"A")
        second, addr = server.accept()
        assert addr[0] == "192.0.2.2"
        with second:
            assert second.recv(1) == b"b"
            second.sendall(b"B")
        assert stream.read(1) == b"c"
        first.sendall(b"C")
        # A third connection must never reach the WAN after revocation.
        ready = select.select([first, server], [], [], 8)[0]
        assert ready == [first], "revoked lease reached the origin"
        assert stream.read(1) == b"d"
        first.sendall(b"D")
        assert not select.select([server], [], [], .5)[0]
print("REVOKED_NO_WAN", flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + fake.PROBE.split("fake = resolve")[0] + r"""
import http.client, json, os

def reload_proxy(expected):
    os.setns(gateway.fileno())
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    try:
        conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization":"Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200, response.status
        assert json.loads(response.read())["generation"] == expected
    finally:
        conn.close()
        os.setns(lan.fileno())

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    fake = resolve("origin.test")
    assert fake.startswith("198.18.0."), fake
    with socket.create_connection((fake, 9090), timeout=5) as held:
        held.sendall(b"a")
        assert held.recv(1) == b"A"
        reload_proxy(2)
        # Reuse the old lease before issuing any more DNS queries.
        with socket.create_connection((fake, 9090), timeout=5) as fresh:
            fresh.sendall(b"b")
            assert fresh.recv(1) == b"B"
        assert resolve("origin.test") == fake
        print("LEASE_PRESERVED", flush=True)
        config = open("/wan.kdl").read()
        rule = 'fake-ip-filter "bypass.test"'
        assert config.count(rule) == 1
        with open("/wan.kdl", "w") as out:
            out.write(config.replace(rule, rule + '\n    fake-ip-filter "origin.test"'))
        reload_proxy(3)
        held.sendall(b"c")
        assert held.recv(1) == b"C"
        try:
            with socket.create_connection((fake, 9090), timeout=3) as stale:
                stale.sendall(b"x")
                assert stale.recv(1) == b""
        except (ConnectionResetError, ConnectionRefusedError):
            pass
        assert resolve("origin.test") == "10.13.0.200"
        held.sendall(b"d")
        assert held.recv(1) == b"D"
        print("LEASE_REVOKED_STREAM_HELD", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(fake.CONFIG, INIT, PEER, PROBE)
    expected = {"LEASE_PRESERVED", "LEASE_REVOKED_STREAM_HELD", "REVOKED_NO_WAN",
                "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected))
