#!/usr/bin/env python3
"""KVM: SOCKS5 encapsulation exceeding IPv4 datagram limits is not node failure."""
import partial_close
import wan_smoke as wan

CONFIG = partial_close.CONFIG.replace('protocol "http"', 'protocol "socks5"')
INIT = partial_close.INIT.replace("ip netns exec client python3 /probe.py client", """
ip link set lan0 mtu 65535
ip -n client link set eth1 mtu 65535
ip netns exec client python3 /probe.py client""")

PEER = r"""
import select, socket, struct
from pathlib import Path
primary, backup = [socket.create_server(("192.0.2.1", p)) for p in (3128, 3129)]
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind(("192.0.2.1", 1080))
relay.settimeout(6)
head = bytes([0,0,0,1]) + socket.inet_aton("10.13.0.200") + struct.pack("!H",9090)
def echo(request):
    packet, remote = relay.recvfrom(65536)
    assert packet == head + request
    relay.sendto(head + request.upper(), remote)
for stage in ("first", "later", "final"):
    ready = select.select([primary, backup, relay], [], [], 8)[0]
    assert ready == [primary], (stage, [s.getsockname() for s in ready])
    control, peer = primary.accept()
    assert peer[0] == "192.0.2.2"
    control.settimeout(5)
    with control, control.makefile("rb") as stream:
        assert stream.read(3) == bytes([5,1,0])
        control.sendall(bytes([5,0]))
        assert stream.read(4) == bytes([5,3,0,1])
        assert len(stream.read(6)) == 6
        control.sendall(bytes([5,0,0,1]) + socket.inet_aton("192.0.2.1") + struct.pack("!H",1080))
        if stage != "first":
            echo(b"ping")
        if stage != "final":
            assert stream.read(1) == b""
            assert not select.select([relay, backup], [], [], .1)[0]
            Path("/tmp/closed-" + stage).touch()
        else:
            # Keep the association alive until the final UDP reply reaches the LAN.
            import time
            deadline = time.monotonic() + 6
            while not Path("/tmp/delivered").exists():
                assert time.monotonic() < deadline
                time.sleep(.02)
print("PRIMARY_ONLY", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import sys, socket, time
from pathlib import Path
if sys.argv[1] == "client":
    for stage in ("first", "later", "final"):
        with socket.socket(type=socket.SOCK_DGRAM) as client:
            client.settimeout(5)
            client.connect(("10.13.0.200",9090))
            if stage != "first":
                client.send(b"ping")
                assert client.recv(32) == b"PING"
                if stage == "final":
                    Path("/tmp/delivered").touch()
            if stage != "final":
                assert client.send(bytes(65500)) == 65500
                deadline = time.monotonic() + 6
                while not Path("/tmp/closed-" + stage).exists():
                    assert time.monotonic() < deadline, stage
                    time.sleep(.02)
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    assert status["udp_message_too_large"] == 2
    traffic = status["traffic"]
    assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 2, traffic
    assert traffic["upload_bytes"] == traffic["download_bytes"] == 8, traffic
    print("SIZE_CLASSIFIED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"PRIMARY_ONLY", "SIZE_CLASSIFIED", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("UDP_SIZE_OK")
