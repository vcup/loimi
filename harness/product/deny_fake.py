#!/usr/bin/env python3
"""KVM: compare upstream packets for a restored fake-IP target with/without a deny."""
import fake_proxy as fake
import wan_smoke as wan

PEER = fake.PEER.split("with socket.socket() as tcp")[0] + r"""
import os, select, time
with socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(0x0800)) as tap, \
     socket.create_server((origin, 9090)) as tcp, \
     socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
    tap.bind(("edge", 0x0800))
    udp.bind((origin, 9090))
    threading.Thread(target=answer, daemon=True).start()
    counts = {6: 0, 17: 0}
    seen_dns = False
    end = time.monotonic() + 18
    while time.monotonic() < end:
        readable = select.select([tap, tcp, udp], [], [], .05)[0]
        if tap in readable:
            packet = tap.recv(65535)
            if packet[16:20] == socket.inet_aton(origin) and packet[9] in counts:
                pos = (packet[0] & 15) * 4
                port = int.from_bytes(packet[pos+2:pos+4], "big")
                if port == 53:
                    seen_dns = True
                if port == 9090:
                    counts[packet[9]] += 1
        if tcp in readable:
            conn, _ = tcp.accept()
            with conn:
                assert conn.recv(8) == b"tcp"
                conn.sendall(b"ok")
        if udp in readable:
            data, peer = udp.recvfrom(64)
            assert data == b"udp"
            udp.sendto(b"ok", peer)
        if os.path.exists("/probe-done") and not readable:
            break
    assert seen_dns and os.path.exists("/probe-done")
    print("UPSTREAM", counts, flush=True)
    assert all(n == 0 if deny else n > 0 for n in counts.values()), counts
    print("CAPTURE_OK", flush=True)
"""

PROBE = fake.PROBE.split('with socket.create_connection')[0] + r"""
import time
try:
    with socket.create_connection((fake, 9090), timeout=4) as conn:
        conn.sendall(b"tcp")
        assert conn.recv(8) == (b"" if deny else b"ok")
except (ConnectionRefusedError, ConnectionResetError):
    assert deny
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
    udp.settimeout(2)
    udp.sendto(b"udp", (fake, 9090))
    try:
        data, peer = udp.recvfrom(64)
        assert not deny and data == b"ok" and peer == (fake, 9090)
    except socket.timeout:
        assert deny
time.sleep(.5)
open("/probe-done", "w").close()
print("PROBE_OK", flush=True)
"""


if __name__ == "__main__":
    for deny in (False, True):
        config = fake.CONFIG
        if deny:
            config = config.replace("proxy {", 'proxy {\n    deny-target "10.13.0.200/32"')
        flag = f"deny = {deny}\n"
        lines = wan.run_vm(config, fake.INIT, flag + PEER, flag + PROBE)
        if {"FAKE_DNS", "CAPTURE_OK", "PROBE_OK", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}.difference(lines):
            raise SystemExit("\n".join(lines[-45:]))
        print(f"deny={deny}", next(line for line in lines if line.startswith("UPSTREAM")))
