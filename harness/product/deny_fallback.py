#!/usr/bin/env python3
"""KVM: validate deny-endpoint on fallback after a failed HTTP CONNECT."""
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "first" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "second" { protocol "http"; host "192.0.2.3"; port 3129; }
    group "pool" { strategy "fallback"; member "first"; member "second"; }
    default "group:pool"
}
'''
INIT = fake_proxy.INIT.replace("ip netns exec router python3 /peer.py",
    "ip -n router addr add 192.0.2.3/32 dev edge\nip netns exec router python3 /peer.py"
    ).replace("FAKE_CLEAN", "FALLBACK_CLEAN")

PEER = r"""
import select, socket, time
from pathlib import Path

def resolve(server, address):
    import struct
    kinds = set()
    server.settimeout(4)
    for _ in range(2):
        query, addr = server.recvfrom(4096)
        assert addr[0] == "192.0.2.2"
        name = b"\x05proxy\x04test\x00"
        assert query[12:].startswith(name)
        end = 12 + len(name) + 4
        kind, cls = struct.unpack("!HH", query[end-4:end])
        assert cls == 1 and kind in (1, 28)
        kinds.add(kind)
        answer = b""
        if kind == (28 if family == socket.AF_INET6 else 1):
            packed = socket.inet_pton(family, address)
            answer = struct.pack("!HHHIH", 0xc00c, kind, 1, 1, len(packed)) + packed
        header = struct.pack("!HHHHH", 0x8180, 1, int(bool(answer)), 0, 0)
        server.sendto(query[:2] + header + query[12:end] + answer, addr)
    assert kinds == {1, 28}

def handshake(server, expected=primary_source):
    conn, client = server.accept()
    assert client[0] == expected
    conn.settimeout(4)
    reader = conn.makefile("rb")
    assert reader.readline().startswith(b"CONNECT 10.13.0.200:9090 ")
    while line := reader.readline():
        if line == b"\r\n":
            return conn, reader
    raise AssertionError("truncated CONNECT")

with socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3)) as tap, \
     socket.create_server((primary, 3128), family=primary_family) as first, \
     socket.create_server((backup, 3129), family=family) as second:
    tap.bind(("edge", 3))
    if dynamic:
        dns = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        dns.bind(("192.0.2.1", 5354))
    first.settimeout(12)
    second.settimeout(5)
    conn, reader = handshake(first)
    with conn, reader:
        conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
    print("PRIMARY_502", flush=True)
    if dynamic:
        resolve(dns, backup)
    if not deny:
        conn, reader = handshake(second, source)
        with conn, reader:
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert reader.read(4) == b"ping"
            conn.sendall(b"pong")
    counts = {primary: 0, backup: 0}
    if dynamic and not deny:
        resolve(dns, changed)
        counts[changed] = 0
        conn, reader = handshake(first)
        with conn, reader:
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert reader.read(4) == b"ping"
            conn.sendall(b"back")
    done = Path("/probe-done")
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        if select.select([tap], [], [], .2)[0]:
            packet, meta = tap.recvfrom(65535)
            if meta[1] == 0x0800:
                dst = socket.inet_ntoa(packet[16:20])
            elif meta[1] == 0x86DD:
                dst = socket.inet_ntop(socket.AF_INET6, packet[24:40])
            else:
                continue
            if dst in counts:
                counts[dst] += 1
        elif done.exists():
            break
    assert done.exists() and counts[primary] > 0, counts
    print("UPSTREAM", counts, flush=True)
    assert (counts[backup] == 0) == deny, counts
    if dynamic and not deny:
        assert counts[changed] == 0 and not select.select([second], [], [], 0)[0]
        print("CHANGED_ADDRESS_DENIED", flush=True)
    print("FALLBACK_CAPTURE_OK", flush=True)
"""

PROBE = r"""
import socket
from pathlib import Path
def exchange(deny, expected=b"pong"):
    try:
        with socket.create_connection(("10.13.0.200", 9090), timeout=5) as conn:
            conn.sendall(b"ping")
            assert conn.makefile("rb").read(4) == (b"" if deny else expected)
    except (ConnectionResetError, ConnectionRefusedError):
        assert deny

exchange(deny)
if dynamic and not deny:
    import time
    time.sleep(1.25)  # Expire the first address before testing the changed address.
    exchange(False, b"back")
Path("/probe-done").touch()
print("CLIENT_OK", flush=True)
"""

def run(ipv6, dynamic=False, primary_v6=False):
    primary = "2001:db8:15::1" if primary_v6 else "192.0.2.1"
    primary_source = "2001:db8:15::2" if primary_v6 else "192.0.2.2"
    backup = "2001:db8:14::3" if ipv6 else "192.0.2.3"
    source = "2001:db8:14::2" if ipv6 else "192.0.2.2"
    init = INIT
    if ipv6:
        init = init.replace("ip -n router addr add 192.0.2.3/32 dev edge",
                            f"ip -6 addr add {source}/64 dev wan0 nodad\n"
                            f"ip -n router -6 addr add {backup}/64 dev edge nodad")
    changed = "2001:db8:14::4" if ipv6 else "192.0.2.4"
    if dynamic:
        add = (f"ip -n router -6 addr add {changed}/64 dev edge nodad" if ipv6
               else f"ip -n router addr add {changed}/32 dev edge")
        init = init.replace("ip netns exec router python3 /peer.py", add + "\nip netns exec router python3 /peer.py")
    if primary_v6:
        init = init.replace("ip netns exec router python3 /peer.py",
                            f"ip -6 addr add {primary_source}/64 dev wan0 nodad\n"
                            f"ip -n router -6 addr add {primary}/64 dev edge nodad\nip netns exec router python3 /peer.py")
    for deny in (False, True):
        config = CONFIG.replace("192.0.2.3", backup).replace('host "192.0.2.1"', f'host "{primary}"')
        if dynamic:
            config = config.replace(f'host "{backup}"', 'host "proxy.test"; interface "wan0"; resolver "192.0.2.1:5354"')
        if deny:
            config = config.replace("proxy {", f'proxy {{\n    deny-endpoint "{backup}/{128 if ipv6 else 32}"')
        if dynamic and not deny:
            config = config.replace("proxy {", f'proxy {{\n    deny-endpoint "{changed}/{128 if ipv6 else 32}"')
        flag = f"deny = {deny}\ndynamic = {dynamic}\nchanged = {changed!r}\n"
        peer = f"import socket\nbackup = {backup!r}\nsource = {source!r}\nfamily = socket.AF_INET{6 if ipv6 else ''}\n"
        peer += f"primary = {primary!r}\nprimary_source = {primary_source!r}\nprimary_family = socket.AF_INET{6 if primary_v6 else ''}\n"
        lines = wan.run_vm(config, init, flag + peer + PEER, flag + PROBE)
        required = {"CLIENT_OK", "PRIMARY_502", "FALLBACK_CAPTURE_OK", "FALLBACK_CLEAN", "LOIMI_VM_RESULT=0"}
        if dynamic and not deny:
            required.add("CHANGED_ADDRESS_DENIED")
        if required.difference(lines):
            raise SystemExit("\n".join(lines[-40:]))
        print(f"dynamic={dynamic} deny={deny}", next(line for line in lines if line.startswith("UPSTREAM")))


if __name__ == "__main__":
    run(False)
    run(True)
    run(True, dynamic=True)
    run(False, primary_v6=True)
    run(False, dynamic=True, primary_v6=True)
