#!/usr/bin/env python3
"""KVM: LAN DNS synthesis, bypass, and transparent domain-based TCP/UDP delivery."""
import wan_smoke as wan


CONFIG = wan.CONFIG + '''proxy {
    fake-ip-range "198.18.0.0/24"
    fake-ip-filter "bypass.test"
    rule { domain "origin.test"; action "direct"; }
    default "reject"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py
wait "$observer"
kill "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo FAKE_CLEAN
"""

PEER = r"""
import socket
import threading
import dns_server as dns

origin = "10.13.0.200"
def answer():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as server:
        server.bind((origin, 53))
        while True:
            q, client = server.recvfrom(4096)
            name, _ = dns.decode_name(q, 12)
            dns.ZONE = name if name in ("origin.test", "bypass.test") else "missing.invalid"
            server.sendto(dns.build_response(q), client)

with socket.socket() as tcp, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
    tcp.bind((origin, 9090))
    tcp.listen()
    udp.bind((origin, 9090))
    threading.Thread(target=answer, daemon=True).start()
    conn, client = tcp.accept()
    with conn:
        assert client[0] == "192.0.2.2", client
        assert conn.makefile("rb").read(3) == b"tcp"
        conn.sendall(b"origin-tcp")
    message, client = udp.recvfrom(4096)
    assert client[0] == "192.0.2.2" and message == b"udp", (client, message)
    udp.sendto(b"origin-udp", client)
    print("FAKE_ORIGIN", flush=True)
"""

PROBE = r"""
import socket
import dns_server as dns

def resolve(name):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(5)
        sock.connect(("10.14.0.1", 53))
        sock.send(dns.header(b"ab", 0x0100, 1) + dns.encode_name(name) + bytes.fromhex("00010001"))
        answer = sock.recv(4096)
        assert answer[:2] == b"ab" and answer[3] & 15 == 0 and answer[6:8] == b"\x00\x01", answer
        _, end = dns.decode_name(answer, 12)
        _, rr = dns.decode_name(answer, end + 4)
        assert answer[rr:rr+4] == bytes.fromhex("00010001") and answer[rr+8:rr+10] == b"\x00\x04"
        return socket.inet_ntoa(answer[rr+10:rr+14])

fake = resolve("origin.test")
assert fake.startswith("198.18.0."), fake
assert resolve("origin.test") == fake
assert resolve("bypass.test") == "10.13.0.200"
print("FAKE_DNS", flush=True)
with socket.create_connection((fake, 9090), timeout=5) as conn:
    conn.sendall(b"tcp")
    assert conn.makefile("rb").read(10) == b"origin-tcp"
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
    udp.settimeout(5)
    udp.sendto(b"udp", (fake, 9090))
    assert udp.recvfrom(4096) == (b"origin-udp", (fake, 9090))
print("FAKE_CLIENT", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"FAKE_DNS", "FAKE_ORIGIN", "FAKE_CLIENT", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line in required))
