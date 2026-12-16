#!/usr/bin/env python3
"""Offline KVM: either address exclusion falls through to reject, not default."""
import source_port as base

CONFIG = base.wan.CONFIG + """proxy {
    rule {
        port "9101"
        exclude-source "10.14.0.101"
        exclude-source "10.14.0.104/30"
        exclude-destination "10.13.0.201"
        exclude-destination "10.13.0.204/30"
        action "direct"
    }
    rule { port "9101"; action "reject"; }
    default "direct"
}
"""

INIT = base.INIT.replace("ip netns exec router python3 /peer.py", """
for host in 201 206 208; do
    ip -n router addr add 10.13.0.$host/32 dev lo
done
ip netns exec router python3 /peer.py""").replace("ip netns exec client python3 /probe.py", """
for host in 101 106 108; do
    ip -n client addr add 10.14.0.$host/32 dev eth1
done
ip netns exec client python3 /probe.py""")

CASES = """
import socket
from pathlib import Path

targets = (200, 201, 206, 208)
cases = [
    (proto, f"10.14.0.{src}", f"10.13.0.{dst}", src in (100, 108) and dst in (200, 208))
    for proto in ("tcp", "udp")
    for src in (100, 101, 106, 108)
    for dst in targets
]
"""

PEER = CASES + """
import select

listeners = {}
for host in targets:
    endpoint = (f"10.13.0.{host}", 9101)
    listeners["tcp", endpoint[0]] = socket.create_server(endpoint)
    udp = socket.socket(type=socket.SOCK_DGRAM)
    udp.bind(endpoint)
    listeners["udp", endpoint[0]] = udp
servers = list(listeners.values())
Path("/tmp/ready").touch()
for proto, src, dst, allowed in cases:
    if not allowed:
        continue
    server = listeners[proto, dst]
    ready = select.select(servers, [], [], 15)[0]
    assert ready == [server], (proto, src, dst, ready)
    token = f"{src}>{dst}".encode()
    if proto == "tcp":
        conn, addr = server.accept()
        with conn:
            conn.settimeout(3)
            assert conn.recv(len(token), socket.MSG_WAITALL) == token
            conn.sendall(token)
    else:
        data, addr = server.recvfrom(128)
        assert data == token, data
        server.sendto(token, addr)
    assert addr[0] == "192.0.2.2", addr
assert not select.select(servers, [], [], .5)[0]
print("EXCLUDE_ADDRESS_WAN 192.0.2.2")
"""

PROBE = CASES + """
assert Path("/tmp/ready").exists()
completed = {"tcp": 0, "udp": 0}
for proto, src, dst, allowed in cases:
    tcp = proto == "tcp"
    with socket.socket(type=socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as client:
        client.bind((src, 0))
        client.settimeout(3 if allowed else .75)
        token = f"{src}>{dst}".encode()
        try:
            client.connect((dst, 9101))
            client.sendall(token)
            data = client.recv(len(token), socket.MSG_WAITALL) if tcp else client.recv(128)
        except (ConnectionResetError, ConnectionRefusedError, BrokenPipeError, TimeoutError):
            if allowed:
                raise
        else:
            assert (data == token if allowed else tcp and not data), (proto, src, dst, data)
    completed[proto] += 1
for proto, count in completed.items():
    assert count == 16, (proto, count)
    print("EXCLUDE_ADDRESS_CLIENT_OK", proto)
"""

if __name__ == "__main__":
    lines = base.wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"EXCLUDE_ADDRESS_CLIENT_OK tcp", "EXCLUDE_ADDRESS_CLIENT_OK udp",
                "EXCLUDE_ADDRESS_WAN 192.0.2.2", "SOURCE_PORT_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("EXCLUDE_ADDRESS_OK")
