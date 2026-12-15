#!/usr/bin/env python3
"""KVM only: one HTTP CONNECT survives loss of the original MPTCP path."""
import mptcp
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "multi" { protocol "http"; host "192.0.2.1"; port 3128; mptcp #true; }
    default "node:multi"
}
'''

INIT = mptcp.INIT.replace("ip netns exec router python3 /peer.py", """
ip link add alternate type veth peer name backup netns router
ip addr add 198.51.100.2/24 dev alternate
ip link set alternate up
ip -n router addr add 198.51.100.1/24 dev backup
ip -n router link set backup up
ip mptcp limits set subflows 2 add_addr_accepted 1
ip -n router mptcp limits set subflows 2 add_addr_accepted 1
ip -n router mptcp endpoint add 198.51.100.1 dev backup signal
ip netns exec router python3 /peer.py""")

PEER = r"""
import select, socket, struct, subprocess, time
from pathlib import Path

def info(conn):
    raw = conn.getsockopt(284, 1, 64)  # SOL_MPTCP, MPTCP_INFO
    flags, token = struct.unpack_from("=II", raw, 8)
    assert flags & 3 == 2, flags
    return raw[0], token

def traffic(sock, src, dst, marker):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        packet = sock.recv(65535)
        if packet[9] != 6 or packet[12:20] != socket.inet_aton(src) + socket.inet_aton(dst):
            continue
        tcp = (packet[0] & 15) * 4
        if packet[tcp+2:tcp+4] != struct.pack("!H", 3128):
            continue
        data = packet[tcp + (packet[tcp+12] >> 4)*4:]
        if marker in data:
            return
    raise AssertionError((src,dst,marker))

with socket.socket(socket.AF_INET, socket.SOCK_STREAM, 262) as listener, \
     socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(0x0800)) as primary, \
     socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(0x0800)) as secondary:
    for tap, dev in [(primary, "edge"), (secondary, "backup")]:
        tap.bind((dev, 0x0800))
        tap.settimeout(4)
    listener.bind(("0.0.0.0", 3128))
    listener.listen()
    listener.settimeout(12)
    Path("/tmp/listening").touch()
    conn, peer = listener.accept()
    assert peer[0] == "192.0.2.2"
    conn.settimeout(12)
    with conn, conn.makefile("rb") as stream:
        assert stream.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:9090"]
        while stream.readline() not in (b"", b"\r\n"):
            pass
        assert conn.getsockopt(socket.IPPROTO_TCP, 43) == 1
        traffic(primary, "192.0.2.2", "192.0.2.1", b"CONNECT")
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read(6) == b"before"
        deadline = time.monotonic() + 6
        while True:
            extra, token = info(conn)
            if extra >= 1:
                break
            assert time.monotonic() < deadline, "no additional subflow"
            time.sleep(.05)
        print("TWO_SUBFLOWS", flush=True)
        subprocess.run(["ip", "link", "set", "edge", "down"], check=True)
        conn.sendall(b"switch")
        assert stream.read(5) == b"after"
        traffic(secondary, "198.51.100.2", "198.51.100.1", b"after")
        assert info(conn)[1] == token
        conn.sendall(b"done")
        assert not select.select([listener], [], [], .5)[0], "redial"
        print("BACKUP_SAME_CONNECT", flush=True)
"""

PROBE = mptcp.PROBE.split('wait("feeds"')[0] + r"""
with socket.create_connection(("10.13.0.200", 9090), timeout=15) as client, client.makefile("rb") as stream:
    client.sendall(b"before")
    assert stream.read(6) == b"switch"
    client.sendall(b"after")
    assert stream.read(4) == b"done"
print("FAILOVER_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"TWO_SUBFLOWS", "BACKUP_SAME_CONNECT", "FAILOVER_OK", "MPTCP_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-42:]))
    print("\n".join(line for line in lines if line in required))
