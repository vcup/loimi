#!/usr/bin/env python3
"""KVM: a closed SOCKS5 relay port cools the node without replaying payloads."""
import dual_connect
import udp_oversize
import wan_smoke as wan

CONFIG = udp_oversize.CONFIG.replace('default "group:pool"', 'rule { port "9091"; action "direct"; }\n    default "group:pool"')
INIT = dual_connect.INIT.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:2::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:2::1/64 dev edge nodad
ip -n router -6 addr add 2001:db8:2::3/64 dev edge nodad
ip netns exec router python3 /peer.py""").replace("ip netns exec client python3 /probe.py", """
ip netns exec client python3 /probe.py direct
python3 /probe.py check
ip netns exec client python3 /probe.py client""").replace('wait "$observer"', 'wait "$observer"\npython3 /probe.py status')

COMMON = r"""
import socket, struct, time
from pathlib import Path
v4, v6 = "10.13.0.200", "2001:db8:2::1"
direct_ip = v6 if ipv6 else v4
target, other = (v6, v4) if target_v6 else (v4, v6)
family = socket.AF_INET6 if ipv6 else socket.AF_INET
failed, alternate = (53, 9090) if fail_dns else (9090, 53)
flows = [(target, failed), (target, failed), (other, failed),
         (target, alternate), (other, alternate), (target, failed)]

def payload(index, port, reply=False):
    if port != 53:
        return bytes([index]) + (b"pong" if reply else b"ping")
    # One IN NS question for the root, with a unique ID per flow.
    flags = 0x8180 if reply else 0x0100
    return struct.pack("!6HBHH", 0x4000 + index, flags, 1, 0, 0, 0, 0, 2, 1)

def wait(name):
    deadline = time.monotonic() + 6
    while not Path("/tmp/" + name).exists():
        assert time.monotonic() < deadline, name
        time.sleep(.02)
"""

PEER = COMMON + r"""
import ipaddress, select
from contextlib import ExitStack
host = "2001:db8:2::3" if ipv6 else "192.0.2.1"
wan = "2001:db8:2::2" if ipv6 else "192.0.2.2"
primary, backup = [socket.create_server((host, p), family=family) for p in (3128, 3129)]
relay = socket.socket(family, socket.SOCK_DGRAM)
relay.bind((host, 1080))
relay.settimeout(5)
tap = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
tap.bind(("edge", 3))
Path("/tmp/tap-ready").touch()
def address(ip, port):
    addr = ipaddress.ip_address(ip)
    return bytes([4 if addr.version == 6 else 1]) + addr.packed + struct.pack("!H", port)
# Keep successful associations open: a control EOF would be another failure.
controls = ExitStack()
expected = [(direct_ip, 9091, b"direct")]
for index, (ip, dest) in enumerate(flows):
    body = payload(index, dest)
    server = backup if index and (ip, dest) == (target, failed) else primary
    port = 1081 if index == 0 else 1080
    head = bytes(3) + address(ip, dest)
    expected.append((host, port, head + body))
    assert select.select([primary, backup, relay], [], [], 8)[0] == [server]
    control, peer = server.accept()
    assert peer[0] == wan
    control.settimeout(5)
    controls.enter_context(control)
    with control.makefile("rb") as stream:
        assert stream.read(3) == bytes([5,1,0])
        control.sendall(bytes([5,0]))
        request = bytes([5, 3, 0]) + address("::" if ipv6 else "0.0.0.0", 0)
        assert stream.read(len(request)) == request
        control.sendall(bytes([5,0,0]) + address(host, port))
        if index == 0:
            assert stream.read(1) == b""
            assert not select.select([primary, backup, relay], [], [], .1)[0]
            Path("/tmp/closed").touch()
        else:
            print("ROUTE", index, ip, dest, server.getsockname(), flush=True)
            packet, remote = relay.recvfrom(1024)
            assert remote[0] == wan and packet == head + body
            relay.sendto(head + payload(index, dest, True), remote)
            wait("delivered" + str(index))
controls.close()
uploads, errors = [], []
def parse(packet):
    if ipv6:
        return packet[6], packet[8:24], packet[24:40], packet[40:]
    return packet[9], packet[12:16], packet[16:20], packet[(packet[0] & 15) * 4:]
def outgoing(fields):
    proto, src, dst, payload = fields
    if proto == 17 and socket.inet_ntop(family, src) == wan and socket.inet_ntop(family, dst) in (direct_ip, host):
        return (src, dst, payload[:4])
while select.select([tap], [], [], 0)[0]:
    packet, meta = tap.recvfrom(2048)
    if meta[1] != (0x86dd if ipv6 else 0x0800):
        continue
    fields = parse(packet)
    proto, src, dst, payload = fields
    if key := outgoing(fields):
        uploads.append((key, payload[8:]))
    if (proto, payload[:2]) == ((58, bytes([1,4])) if ipv6 else (1, bytes([3,3]))):
        if key := outgoing(parse(payload[8:])):
            assert dst == key[0] and src == key[1]
            errors.append(key)
assert [(socket.inet_ntop(family, dst), int.from_bytes(ports[2:], "big"), body)
        for (_, dst, ports), body in uploads] == expected, uploads
assert errors == [uploads[0][0], uploads[1][0]], errors
print("RELAY_ICMP_OK", flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import sys
if sys.argv[1] == "direct":
    wait("tap-ready")
    with socket.socket(family, socket.SOCK_DGRAM) as direct:
        direct.sendto(b"direct", (direct_ip, 9091))
elif sys.argv[1] == "check":
    deadline = time.monotonic() + 4
    while True:
        status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
        if status["udp_direct_refused"] == 1:
            break
        assert time.monotonic() < deadline, status["udp_direct_refused"]
        time.sleep(.05)
    assert status["udp_relay_refused"] == 0
elif sys.argv[1] == "client":
    with socket.socket(socket.AF_INET6 if target_v6 else socket.AF_INET, socket.SOCK_DGRAM) as old:
        old.bind(("", 41000))
        old.sendto(payload(0, failed), (target, failed))
        wait("closed")
        for index, (ip, dest) in enumerate(flows[1:], 1):
            af = socket.AF_INET6 if ":" in ip else socket.AF_INET
            with socket.socket(af, socket.SOCK_DGRAM) as new:
                new.bind(("", 41000 + index))
                new.settimeout(5)
                new.sendto(payload(index, dest), (ip, dest))
                data, peer = new.recvfrom(128)
                assert data == payload(index, dest, True) and peer[:2] == (ip, dest)
                Path("/tmp/delivered" + str(index)).touch()
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    traffic = status["traffic"]
    assert traffic["udp_upload_packets"] == 7 and traffic["udp_download_packets"] == 5, traffic
    assert status["dns_health_timeouts"] == 0
    assert status["udp_direct_refused"] == status["udp_relay_refused"] == 1
    print("REFUSED_COUNT_OK", flush=True)
"""

if __name__ == "__main__":
    from itertools import product
    for ipv6, target_v6, fail_dns in product((False, True), repeat=3):
        setup = f"ipv6, target_v6, fail_dns = {ipv6}, {target_v6}, {fail_dns}\n"
        config = CONFIG.replace('host "192.0.2.1"', 'host "2001:db8:2::3"') if ipv6 else CONFIG
        lines = wan.run_vm(config, INIT, setup + PEER, setup + PROBE)
        if not {"RELAY_ICMP_OK", "REFUSED_COUNT_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("UDP_REFUSED_OK", "relay_v6", ipv6, "target_v6", target_v6, "fail_dns", fail_dns, flush=True)
        print("\n".join(line for line in lines if line.startswith("ROUTE ")))
