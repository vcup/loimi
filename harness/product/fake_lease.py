#!/usr/bin/env python3
"""KVM: a late CONNECT failure must not forward an expired fake lease."""
import fake_proxy as fake
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    fake-ip-range "198.18.0.0/24"
    node "first" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "second" { protocol "http"; host "192.0.2.1"; port 3129; }
    group "pool" { strategy "fallback"; member "first"; member "second"; }
    default "group:pool"
}
'''

PEER = r"""
import select, socket, struct, time
import dns_server as dns

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as resolver, \
     socket.create_server(("192.0.2.1", 3128)) as first, \
     socket.create_server(("192.0.2.1", 3129)) as backup:
    resolver.bind(("10.13.0.200", 53))
    query, client = resolver.recvfrom(4096)
    name, end = dns.decode_name(query, 12)
    assert name == "origin.test"
    rr = struct.pack("!HHHIH", 0xc00c, 1, 1, 1, 4) + socket.inet_aton("10.13.0.200")
    resolver.sendto(dns.header(query[:2], 0x8180, 1, 1) + query[12:end+4] + rr, client)
    first.settimeout(5)
    conn, addr = first.accept()
    with conn, conn.makefile("rb") as stream:
        request = stream.readline()
        assert request.startswith(b"CONNECT 10.13.0.200:9090 "), request
        while stream.readline().strip():
            pass
        print("PRIMARY", request, flush=True)
        time.sleep(1.5)
        conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
    if select.select([backup], [], [], 2)[0]:
        stale, _ = backup.accept()
        with stale:
            stale.settimeout(2)
            raise AssertionError(("expired fallback", stale.recv(256)))
    print("NO_EXPIRED_FALLBACK", flush=True)
"""

PROBE = fake.PROBE.split("fake = resolve")[0].replace(
    "return socket.inet_ntoa",
    "assert int.from_bytes(answer[rr+4:rr+8], 'big') == 1\n        return socket.inet_ntoa",
) + r"""
fake = resolve("origin.test")
assert fake.startswith("198.18.0."), fake
with socket.create_connection((fake, 9090), timeout=6) as conn:
    conn.sendall(b"probe")
    try:
        assert conn.recv(1) == b""
    except ConnectionResetError:
        pass
print("CLIENT_CLOSED", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, fake.INIT, PEER, PROBE)
    expected = {"NO_EXPIRED_FALLBACK", "CLIENT_CLOSED", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in expected or line.startswith("PRIMARY")))
