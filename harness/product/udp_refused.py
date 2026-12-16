#!/usr/bin/env python3
"""KVM: a closed SOCKS5 relay port cools the node without replaying payloads."""
import partial_close
import udp_oversize
import wan_smoke as wan

CONFIG = udp_oversize.CONFIG.replace('default "group:pool"', 'rule { port "9091"; action "direct"; }\n    default "group:pool"')
INIT = partial_close.INIT.replace('ip netns exec client python3 /probe.py client', '''
ip netns exec client python3 /probe.py direct
python3 /probe.py check
ip netns exec client python3 /probe.py client''')

COMMON = r"""
import socket, time
from pathlib import Path
def wait(name):
    deadline = time.monotonic() + 6
    while not Path("/tmp/" + name).exists():
        assert time.monotonic() < deadline, name
        time.sleep(.02)
"""

PEER = COMMON + r"""
import select, struct
host = "192.0.2.1"
wan = "192.0.2.2"
primary, backup = [socket.create_server((host, p)) for p in (3128, 3129)]
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind((host, 1080))
relay.settimeout(5)
tap = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
tap.bind(("edge", 3))
Path("/tmp/tap-ready").touch()
head = bytes([0,0,0,1]) + socket.inet_aton("10.13.0.200") + struct.pack("!H",9090)
for server, port in [(primary, 1081), (backup, 1080)]:
    assert select.select([primary, backup, relay], [], [], 8)[0] == [server]
    control, peer = server.accept()
    assert peer[0] == wan
    control.settimeout(5)
    with control, control.makefile("rb") as stream:
        assert stream.read(3) == bytes([5,1,0])
        control.sendall(bytes([5,0]))
        assert stream.read(4) == bytes([5,3,0,1])
        assert len(stream.read(6)) == 6
        control.sendall(bytes([5,0,0,1]) + socket.inet_aton(host) + struct.pack("!H",port))
        if server is primary:
            assert stream.read(1) == b""
            assert not select.select([primary, backup, relay], [], [], .1)[0]
            Path("/tmp/closed").touch()
        else:
            packet, remote = relay.recvfrom(1024)
            assert remote[0] == wan and packet == head + b"next"
            relay.sendto(head + b"NEXT", remote)
            wait("delivered")
uploads, errors = [], []
peers = {socket.inet_aton(ip) for ip in (host, "10.13.0.200")}
while select.select([tap], [], [], 0)[0]:
    packet, meta = tap.recvfrom(2048)
    if meta[1] != 0x0800:
        continue
    offset = (packet[0] & 15) * 4
    if packet[9] == 17 and packet[12:16] == socket.inet_aton(wan) and packet[16:20] in peers:
        uploads.append((packet[12:20] + packet[offset:offset+4], packet[offset+8:]))
    if packet[9] == 1 and packet[offset:offset+2] == bytes([3,3]):
        quoted = packet[offset+8:]
        if quoted[9] == 17 and quoted[12:16] == socket.inet_aton(wan) and quoted[16:20] in peers:
            start = (quoted[0] & 15) * 4
            errors.append(quoted[12:20] + quoted[start:start+4])
assert [(socket.inet_ntoa(p[4:8]), int.from_bytes(p[-2:], "big"), body) for p, body in uploads] == [
    ("10.13.0.200", 9091, b"direct"), (host, 1081, head + b"lost"), (host, 1080, head + b"next")
], uploads
assert errors == [uploads[0][0], uploads[1][0]], errors
print("RELAY_ICMP_OK", flush=True)
"""

PROBE = COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
import sys
if sys.argv[1] == "direct":
    wait("tap-ready")
    with socket.socket(type=socket.SOCK_DGRAM) as direct:
        direct.sendto(b"direct", ("10.13.0.200", 9091))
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
    with socket.socket(type=socket.SOCK_DGRAM) as old, socket.socket(type=socket.SOCK_DGRAM) as new:
        target = ("10.13.0.200", 9090)
        old.sendto(b"lost", target)
        wait("closed")
        new.settimeout(5)
        new.sendto(b"next", target)
        assert new.recvfrom(128) == (b"NEXT", target)
        Path("/tmp/delivered").touch()
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    traffic = status["traffic"]
    assert traffic["udp_upload_packets"] == 3 and traffic["udp_download_packets"] == 1, traffic
    assert status["udp_direct_refused"] == status["udp_relay_refused"] == 1
    print("REFUSED_COUNT_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"RELAY_ICMP_OK", "REFUSED_COUNT_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("UDP_REFUSED_OK")
