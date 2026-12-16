#!/usr/bin/env python3
"""KVM: verify fragmented LAN UDP against direct and reject policies."""
import dual_connect
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    rule { port "9090"; action "direct"; }
    default "reject"
}
'''
INIT = dual_connect.INIT.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:2::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:2::1/64 dev edge nodad
ip netns exec router python3 /peer.py""").replace('wait "$observer"', 'wait "$observer"\npython3 /probe.py status')

COMMON = r"""
import socket, select, struct, time
from pathlib import Path
targets = [(socket.AF_INET, "10.13.0.200", "192.0.2.2"),
           (socket.AF_INET6, "2001:db8:2::1", "2001:db8:2::2")]
ports = (9090, 9091)
done = Path("/tmp/probes-done")
"""
PEER = COMMON + r"""
servers = {}
for family, ip, source in targets:
    for port in ports:
        server = socket.socket(family, socket.SOCK_DGRAM)
        server.bind((ip, port))
        servers[server] = (ip, source, port)
tap = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
tap.bind(("edge", 3))
end = time.monotonic() + 15
received = []
frames = []
while True:
    assert time.monotonic() < end
    ready = select.select(list(servers) + [tap], [], [], .2)[0]
    if not ready and done.exists():
        break
    for sock in ready:
        data, addr = sock.recvfrom(4096)
        if sock is tap:
            if addr[1] == 0x0800 and data[16:20] == socket.inet_aton(targets[0][1]):
                assert data[9] == 17 and not int.from_bytes(data[6:8], "big") & 0x3fff
                frames.append(data[20:])
            if addr[1] == 0x86dd and data[24:40] == socket.inet_pton(socket.AF_INET6, targets[1][1]):
                assert data[6] == 17
                frames.append(data[40:])
            continue
        ip, source, port = servers[sock]
        assert data == b"a" * 64
        received.append((ip, port, addr[0], len(data)))
        sock.sendto(b"ack" + data[:1], addr)
assert received == [(ip, 9090, source, 64) for _, ip, source in targets], received
assert len(frames) == 2 and all(frame[8:] == b"a" * 64 for frame in frames)
print("WAN_OK", flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import sys
if len(sys.argv) > 1:
    view = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    assert view["udp_sessions"] == 2 and len(view["recent_decisions"]) == 4
    traffic = view["traffic"]
    assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 2, traffic
    print("STATUS_OK", flush=True)
    sys.exit()
tap = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
tap.bind(("eth1", 3))
for family, ip, _ in targets:
    for port in ports:
        for size in (64, 2000):
            with socket.socket(family, socket.SOCK_DGRAM) as client:
                if family == socket.AF_INET:
                    client.setsockopt(socket.IPPROTO_IP, 10, 0)  # IP_MTU_DISCOVER, DONT
                else:
                    client.setsockopt(socket.IPPROTO_IPV6, 23, 0)  # IPV6_MTU_DISCOVER, DONT
                client.settimeout(.6)
                client.sendto(b"a" * size, (ip, port))
                try:
                    reply, peer = client.recvfrom(256)
                    assert (port, size) == (9090, 64) and peer[:2] == (ip, port) and reply == b"acka"
                except TimeoutError:
                    assert (port, size) != (9090, 64)
fragments = {}
while select.select([tap], [], [], 0)[0]:
    data, addr = tap.recvfrom(4096)
    if addr[1] == 0x0800 and data[9] == 17:
        flags = int.from_bytes(data[6:8], "big")
        if not flags & 0x3fff:
            continue
        ip = socket.inet_ntoa(data[16:20])
        key, offset, more, body = data[4:6], (flags & 8191) * 8, bool(flags & 8192), data[20:]
    elif addr[1] == 0x86dd and data[6] == 44:
        assert data[40] == 17
        ip = socket.inet_ntop(socket.AF_INET6, data[24:40])
        flags = int.from_bytes(data[42:44], "big")
        key, offset, more, body = data[44:48], flags & 0xfff8, bool(flags & 1), data[48:]
    else:
        continue
    fragments.setdefault((ip, key), []).append((offset, more, body))
observed = []
for (ip, key), pieces in fragments.items():
    (zero, first, head), (offset, last, tail) = sorted(pieces)
    assert zero == 0 and first and offset == len(head) and not last
    port, length = struct.unpack("!HH", head[2:6])
    assert length == 2008 and head[8:] + tail == b"a" * 2000
    observed.append((ip, port))
assert sorted(observed) == sorted((ip, port) for _, ip, _ in targets for port in ports)
print("LAN_OK", flush=True)
done.touch()
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"LAN_OK", "WAN_OK", "STATUS_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-24:]))
    print("FRAGMENT_ENTRY_OK")
