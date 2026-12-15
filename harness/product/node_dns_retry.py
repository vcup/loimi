#!/usr/bin/env python3
"""KVM: node DNS retries transient failures, not authoritative negatives."""
import node_resolver
import node_resolver_wan0 as fixture
import wan_smoke as wan

CONFIG = fixture.CONFIG.replace('node-resolver "192.0.2.1:5354"',
    'node-resolver "192.0.2.1:5354"\n        node-resolver "192.0.2.1:5356"')

PEER = fixture.primary(node_resolver.PEER).split("types = set()")[0].replace(
    "udp://192.0.2.1:5354]", "udp://192.0.2.1:5354, udp://192.0.2.1:5356]"
).replace('open("/tmp/listening"', 'retry = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)\nretry.bind((host, 5356))\nopen("/tmp/listening"') + r"""
import os, time
watch = [denied, allowed, fallback, retry, relay]
seen = {allowed: set(), retry: set()}
deadline = time.monotonic() + 8
while True:
    ready = select.select(watch, [], [], .2)[0]
    assert time.monotonic() < deadline, seen
    if not ready and os.path.exists("/tmp/client-done"):
        break
    for server in ready:
        assert server in seen, server
        query, addr = server.recvfrom(4096)
        assert addr[0] == "192.0.2.2"
        name = b"\x05proxy\x04test\x00"
        assert query[12:].startswith(name)
        end = 12 + len(name) + 4
        kind, cls = struct.unpack("!HH", query[end-4:end])
        assert cls == 1 and kind in (1, 28)
        assert kind not in seen[server]
        seen[server].add(kind)
        print("NODE_QUERY", server.getsockname()[1], kind, flush=True)
        answer = b""
        if server is allowed:
            status = rcode
        else:
            assert rcode == 2 and kind in seen[allowed]
            status = 0
            if kind == 1:
                answer = struct.pack("!HHHIH", 0xc00c, 1, 1, 60, 4) + socket.inet_aton(host)
        flags = 0x8580 if status == 3 else 0x8180  # AA for authoritative NXDOMAIN
        header = struct.pack("!HHHHH", flags | status, 1, int(bool(answer)), 0, 0)
        server.sendto(query[:2] + header + query[12:end] + answer, addr)
    if seen[retry] == {1, 28}:
        request(relay, [b"CONNECT", b"10.13.0.200:9101"], b"HTTP/1.1 200 OK\r\n\r\n")
        break
assert seen[allowed] == {1, 28}
assert seen[retry] == ({1, 28} if rcode == 2 else set())
assert not select.select(watch, [], [], .5)[0]
print("DNS_SEQUENCE_OK", flush=True)
"""

PROBE = node_resolver.PROBE.split('end = time.monotonic() + 4')[0] + r"""
with socket.create_connection(("10.13.0.200", 9101), timeout=5) as client:
    try:
        client.sendall(b"?")
        reply = client.makefile("rb").read(8)
    except ConnectionResetError:
        reply = b""
    open("/tmp/client-done", "w").close()
    assert reply == (b"resolved" if rcode == 2 else b""), reply
print("NODE_RESULT_OK", flush=True)
"""

if __name__ == "__main__":
    for rcode in (2, 3):
        flag = f"rcode = {rcode}\n"
        lines = wan.run_vm(CONFIG, fixture.INIT, flag + PEER, flag + PROBE)
        expected = {"DNS_SEQUENCE_OK", "NODE_RESULT_OK", "WAN0_CLEAN", "LOIMI_VM_RESULT=0"}
        if expected.difference(lines):
            raise SystemExit("\n".join(lines[-40:]))
        print("SERVFAIL" if rcode == 2 else "NXDOMAIN", [line for line in lines if line.startswith("NODE_QUERY")])
