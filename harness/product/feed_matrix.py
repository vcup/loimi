#!/usr/bin/env python3
"""KVM: URI feed import and transparent TCP target encoding."""
import wan_smoke as wan
CONFIG = wan.CONFIG + '''proxy {
    fake-ip-range "198.18.0.0/24"
    subscription "feed" { url "http://192.0.2.1:8088/nodes"; interval-secs 1; }
    default "group:feed"
}
'''
INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 -c 'import dns_server; dns_server.LISTEN="10.13.0.200"; dns_server.ZONE="origin.test"; dns_server.main()' &
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py
wait "$observer"
kill "$pid"
wait "$pid"
echo FEED_MATRIX_OK
"""
PEER = r"""
import socket
def request(listener):
    conn, addr = listener.accept()
    assert addr[0] == "192.0.2.2"
    conn.settimeout(15)
    header = b""
    while not header.endswith(b"\r\n\r\n"):
        byte = conn.recv(1)
        assert byte and len(header) < 4096
        header += byte
    return conn, header.split(b"\r\n")

user = "fixture@" if protocol.startswith("socks4") else ""
body = f"{protocol}://{user}192.0.2.1:3128#node\n".encode()
with socket.create_server(("192.0.2.1", 3128)) as proxy, socket.create_server(("192.0.2.1", 8088)) as feed:
    for _ in range(2):  # Next fetch fences the initial import.
        conn, lines = request(feed)
        with conn:
            assert lines[0].startswith(b"GET /nodes ")
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
    open("/tmp/imported", "w").close()
    proxy.settimeout(12)
    if protocol == "http":
        conn, lines = request(proxy)
        assert lines[0] == b"CONNECT 10.13.0.200:9090 HTTP/1.1", lines
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
    else:
        conn, addr = proxy.accept()
        assert addr[0] == "192.0.2.2"
        conn.settimeout(5)
        def expect(data):
            actual = conn.recv(len(data), socket.MSG_WAITALL)
            assert actual == data, actual
        if protocol == "socks5":
            expect(bytes.fromhex("050100"))
            conn.sendall(bytes.fromhex("0500"))
            expect(bytes.fromhex("050100010a0d00c82382"))
            conn.sendall(bytes.fromhex("05000001000000000000"))
        else:
            if protocol == "socks4":
                expect(bytes.fromhex("040123820a0d00c8") + b"fixture\0")
            else:
                expect(bytes.fromhex("0401238200000001") + b"fixture\x0010.13.0.200\0")
            conn.sendall(bytes.fromhex("005a000000000000"))
    with conn:
        assert conn.recv(4, socket.MSG_WAITALL) == b"ping"
        conn.sendall(protocol.encode() + b":ping")
"""

PROBE = r"""
import os, socket, time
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

deadline = time.monotonic() + 12
while not os.path.exists("/tmp/imported"):
    assert time.monotonic() < deadline
    time.sleep(0.05)
target = "10.13.0.200"
# The gateway restores the upstream A record before outbound dialing.
if protocol != "socks4":
    target = resolve("origin.test")
    assert target.startswith("198.18.0."), target
with socket.create_connection((target, 9090), timeout=5) as conn:
    conn.sendall(b"ping")
    expected = protocol.encode() + b":ping"
    assert conn.recv(len(expected), socket.MSG_WAITALL) == expected
"""

if __name__ == "__main__":
    for protocol in ("socks4", "socks4a", "socks5", "http"):
        prefix = f"protocol = {protocol!r}\n"
        lines = wan.run_vm(CONFIG, INIT, prefix + PEER, prefix + PROBE)
        if not {"FEED_MATRIX_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit(protocol + "\n" + "\n".join(lines[-35:]))
        print("FEED_MATRIX_OK", protocol, flush=True)
