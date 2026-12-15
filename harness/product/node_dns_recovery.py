#!/usr/bin/env python3
"""Return to primary DNS after expiry of a fallback answer."""
import node_dns_retry as base
import wan_smoke as wan

INIT = base.fixture.INIT.replace("ip netns exec router python3", "ip -n router addr add 192.0.2.4/24 dev edge\nip netns exec router python3")
PEER = base.PEER.split("seen =")[0] + r"""
primary = socket.create_server(("192.0.2.4", 3128))
watch.append(primary)
def respond(server, address):
    kinds = set()
    for _ in range(2):
        assert select.select(watch, [], [], 6)[0] == [server]
        query, addr = server.recvfrom(4096)
        assert addr[0] == "192.0.2.2" and query[12:].startswith(b"\x05proxy\x04test\x00")
        kind = int.from_bytes(query[24:26], "big")
        kinds.add(kind)
        rr = b""
        if address and kind == 1:
            rr = struct.pack("!HHHIH", 0xc00c, 1, 1, 2, 4) + socket.inet_aton(address)
        head = struct.pack("!HHHHH", 0x8180 if address else 0x8182, 1, int(bool(rr)), 0, 0)
        server.sendto(query[:2] + head + query[12:28] + rr, addr)
    assert kinds == {1, 28}, kinds
respond(allowed, None)
respond(retry, host)
for index, listener in enumerate((relay, relay, primary)):
    if index == 2:
        respond(allowed, "192.0.2.4")
    assert select.select(watch, [], [], 6)[0] == [listener]
    relay = listener
    request(listener, [b"CONNECT", b"10.13.0.200:9101"], b"HTTP/1.1 200 OK\r\n\r\n")
    print("DIAL", index, listener.getsockname()[0], flush=True)
"""
PROBE = base.PROBE.split("with socket.create_connection")[0] + r"""
time.sleep(.5)
for delay in (0, 0, 2.2):
    time.sleep(delay)
    with socket.create_connection(("10.13.0.200", 9101), timeout=5) as client:
        client.sendall(b"?")
        assert client.makefile("rb").read(8) == b"resolved"
print("RECOVERY_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(base.CONFIG, INIT, PEER, PROBE)
    if {"RECOVERY_OK", "WAN0_CLEAN", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print(*(s for s in lines if s.startswith("DIAL ")))
