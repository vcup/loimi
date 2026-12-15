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

def handshake(server, expected="192.0.2.2"):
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
     socket.create_server(("192.0.2.1", 3128)) as first, \
     socket.create_server((backup, 3129), family=family) as second:
    tap.bind(("edge", 3))
    first.settimeout(12)
    second.settimeout(5)
    conn, reader = handshake(first)
    with conn, reader:
        conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
    print("PRIMARY_502", flush=True)
    if not deny:
        conn, reader = handshake(second, source)
        with conn, reader:
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert reader.read(4) == b"ping"
            conn.sendall(b"pong")
    counts = {"192.0.2.1": 0, backup: 0}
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
    assert done.exists() and counts["192.0.2.1"] > 0, counts
    print("UPSTREAM", counts, flush=True)
    assert (counts[backup] == 0) == deny, counts
    print("FALLBACK_CAPTURE_OK", flush=True)
"""

PROBE = r"""
import socket
from pathlib import Path
try:
    with socket.create_connection(("10.13.0.200", 9090), timeout=5) as conn:
        conn.sendall(b"ping")
        assert conn.makefile("rb").read(4) == (b"" if deny else b"pong")
except (ConnectionResetError, ConnectionRefusedError):
    assert deny
Path("/probe-done").touch()
print("CLIENT_OK", flush=True)
"""

def run(ipv6):
    backup = "2001:db8:14::3" if ipv6 else "192.0.2.3"
    source = "2001:db8:14::2" if ipv6 else "192.0.2.2"
    init = INIT
    if ipv6:
        init = init.replace("ip -n router addr add 192.0.2.3/32 dev edge",
                            f"ip -6 addr add {source}/64 dev wan0 nodad\n"
                            f"ip -n router -6 addr add {backup}/64 dev edge nodad")
    for deny in (False, True):
        config = CONFIG.replace("192.0.2.3", backup)
        if deny:
            config = config.replace("proxy {", f'proxy {{\n    deny-endpoint "{backup}/{128 if ipv6 else 32}"')
        flag = f"deny = {deny}\n"
        peer = f"import socket\nbackup = {backup!r}\nsource = {source!r}\nfamily = socket.AF_INET{6 if ipv6 else ''}\n"
        lines = wan.run_vm(config, init, flag + peer + PEER, flag + PROBE)
        required = {"CLIENT_OK", "PRIMARY_502", "FALLBACK_CAPTURE_OK", "FALLBACK_CLEAN", "LOIMI_VM_RESULT=0"}
        if required.difference(lines):
            raise SystemExit("\n".join(lines[-40:]))
        print(f"deny={deny}", next(line for line in lines if line.startswith("UPSTREAM")))


if __name__ == "__main__":
    run(False)
    run(True)
