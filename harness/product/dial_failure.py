#!/usr/bin/env python3
"""Only the failed resolver entry should be evicted after TCP refusal."""
from dial_cycle import CONFIG, COUNT_INIT, STATUS, PEER as CYCLE_PEER
import wan_smoke as wan

PEER = CYCLE_PEER.split("watch = servers + relays")[0] + r"""
watch = servers + relays
for server, ip, relay, port in [
    (alpha, "198.51.100.1", 0, 9101),
    (beta, "198.51.100.3", 1, 9102),
    (None, None, 1, 9102),  # No DNS after alpha fails.
    (alpha, "198.51.100.4", 2, 9101),
]:
    types = set()
    while server is not None and types != {1, 28}:
        ready = select.select(watch, [], [], 8)[0]
        assert ready == [server], (port, ready)
        query, addr = server.recvfrom(4096)
        assert addr[0] == "198.51.100.2"
        name = b"\x05proxy\x04test\x00"
        assert query[12:].startswith(name)
        end = 12 + len(name) + 4
        kind, cls = struct.unpack("!HH", query[end-4:end])
        assert cls == 1 and kind in (1, 28)
        types.add(kind)
        answer = b""
        if kind == 1:
            answer = struct.pack("!HHHIH", 0xc00c, 1, 1, 60, 4) + socket.inet_aton(ip)
        header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
        server.sendto(query[:2] + header + query[12:end] + answer, addr)
    ready = select.select(watch, [], [], 8)[0]
    assert ready == [relays[relay]], (port, ready)
    conn, addr = ready[0].accept()
    with conn, conn.makefile("rb") as stream:
        conn.settimeout(3)
        assert addr[0] == "198.51.100.2"
        assert stream.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:%d" % port]
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read(1) == b"?"
        if relay == 0:
            watch.remove(relays[0])
            relays[0].close()
        conn.sendall(bytes([relay]))
    if server is None:
        print("BETA_REUSED", flush=True)
assert not select.select(watch, [], [], .3)[0]
print("ALPHA_REFRESHED", flush=True)
"""

PROBE = "failed = 1\n" + STATUS + r"""
wait("downloaded", 10)
time.sleep(.5)
for port, expected in [(9101, 0), (9102, 1), (9101, None), (9102, 1), (9101, 2)]:
    with socket.create_connection(("10.13.0.200", port), timeout=4) as client:
        client.sendall(b"?")
        if expected is None:
            try:
                assert client.recv(1) == b""
            except ConnectionResetError:
                pass
            print("ALPHA_FAILED", flush=True)
        else:
            assert client.recv(1) == bytes([expected])
print("RESOLVED_CONNECT", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, COUNT_INIT, PEER, PROBE)
    expected = {"ENDPOINT_CACHE_OK", "ALPHA_FAILED", "BETA_REUSED", "ALPHA_REFRESHED",
                "RESOLVED_CONNECT", "RESOLVER_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
