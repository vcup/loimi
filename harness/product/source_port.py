#!/usr/bin/env python3
"""Offline KVM: fixed LAN source ports select direct or reject before WAN dial."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    rule { network "tcp"; source-port "23001-23003"; port "9101"; action "direct"; }
    rule { network "udp"; source-port "23004"; port "9101"; action "direct"; }
    rule { source-port "23001-23004"; action "reject"; }
    default "direct"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /tcx.py lan0 ingress 1
ip netns exec client python3 /probe.py
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo SOURCE_PORT_CLEAN
"""

CASES = """
import socket
from pathlib import Path

cases = [
    ("tcp", 23001, 9101, True),
    ("tcp", 23002, 9101, True),
    ("tcp", 23003, 9101, True),
    ("udp", 23004, 9101, True),
    ("tcp", 23004, 9101, False),
    ("udp", 23003, 9101, False),
    ("tcp", 23001, 9102, False),
    ("udp", 23004, 9102, False),
    ("tcp", 23000, 9102, True),
    ("udp", 23005, 9102, True),
]
"""

PEER = CASES + """
import select

listeners = {}
for port in (9101, 9102):
    endpoint = ("10.13.0.200", port)
    listeners["tcp", port] = socket.create_server(endpoint)
    udp = socket.socket(type=socket.SOCK_DGRAM)
    udp.bind(endpoint)
    listeners["udp", port] = udp
Path("/tmp/ready").touch()
for proto, source, port, allowed in cases:
    if not allowed:
        continue
    server = listeners[proto, port]
    ready = select.select(list(listeners.values()), [], [], 12)[0]
    assert ready == [server], (proto, source, port, ready)
    token = str(source).encode()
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
assert not select.select(list(listeners.values()), [], [], .5)[0]
print("SOURCE_PORT_WAN 192.0.2.2")
"""

PROBE = CASES + """
assert Path("/tmp/ready").exists()
for proto, source, port, allowed in cases:
    kind = socket.SOCK_STREAM if proto == "tcp" else socket.SOCK_DGRAM
    with socket.socket(type=kind) as client:
        client.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        client.bind(("10.14.0.100", source))
        client.settimeout(3 if allowed else 1)
        token = str(source).encode()
        try:
            client.connect(("10.13.0.200", port))
            client.sendall(token)
            data = client.recv(128)
        except (ConnectionResetError, ConnectionRefusedError, BrokenPipeError, TimeoutError):
            if allowed:
                raise
        else:
            assert data == (token if allowed else b""), (proto, source, port, data)
print("SOURCE_PORT_CLIENT_OK")
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"SOURCE_PORT_CLIENT_OK", "SOURCE_PORT_WAN 192.0.2.2",
                "SOURCE_PORT_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
