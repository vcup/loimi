#!/usr/bin/env python3
"""Offline KVM: ordinary dual-stack LAN sockets through one HTTP node."""
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "up" { protocol "http"; host "192.0.2.1"; port 3128; }
    rule { network "tcp"; action "node:up"; }
    default "reject"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip -6 addr add 2001:db8:1::1/64 dev lan0 nodad
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip -n client -6 addr add 2001:db8:1::2/64 dev eth1 nodad
ip -n client -6 route add default via 2001:db8:1::1
python3 /tcx.py lan0 ingress 1
ip netns exec client python3 /probe.py
wait "$observer"
kill "$pid"
wait "$pid"
"""

# Neither target runs a service. Only the CONNECT listener can answer.
PEER = r"""
import socket
socket.setdefaulttimeout(12)
with socket.create_server(("192.0.2.1", 3128)) as server:
    for authority in (b"10.13.0.200:9090", b"[2001:db8:2::1]:9096"):
        with server.accept()[0] as conn, conn.makefile("rb") as stream:
            assert conn.getpeername()[0] == "192.0.2.2"
            line = stream.readline(1024)
            assert line == b"CONNECT " + authority + b" HTTP/1.1\r\n", line
            while (header := stream.readline(1024)) != b"\r\n":
                assert header
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert stream.readline(128) == b"request:" + authority + b"\n"
            conn.sendall(b"tunnel:" + authority + b"\n")
            print(line.decode().strip(), flush=True)
"""

PROBE = r"""
import socket
for host, port in (("10.13.0.200", 9090), ("2001:db8:2::1", 9096)):
    target = f"[{host}]" if ":" in host else host
    authority = f"{target}:{port}"
    with socket.create_connection((host, port), timeout=5) as client:
        client.sendall(f"request:{authority}\n".encode())
        with client.makefile("rb") as stream:
            reply = stream.readline(128)
            assert reply == f"tunnel:{authority}\n".encode(), reply
        print("TUNNEL_OK", authority, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"LOIMI_VM_RESULT=0", "TUNNEL_OK 10.13.0.200:9090", "TUNNEL_OK [2001:db8:2::1]:9096"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-50:]))
    print("\n".join(lines))
