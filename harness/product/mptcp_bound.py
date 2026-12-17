#!/usr/bin/env python3
"""Observe extra MPTCP subflows on two guest-only WAN links."""
import resource_proxy as fixture
import wan_smoke as wan

CONFIG = wan.CONFIG + """proxy {
    node "free" { protocol "http"; host "192.0.2.1"; port 3128; mptcp #true; }
    node "bound" { protocol "http"; host "192.0.2.1"; port 3128; interface "wan0"; mptcp #true; }
    rule { port "9090"; action "node:free"; }
    rule { port "9091"; action "node:bound"; }
    default "reject"
}
"""

INIT = fixture.INIT.replace("ip netns exec router python3", """
if loimi config check --config /wan.kdl; then exit 1; fi
echo BOUND_REJECTED
python3 -c 'from pathlib import Path; p=Path("/wan.kdl"); p.write_text(p.read_text().replace(chr(34)+"wan0"+chr(34)+"; mptcp #true",chr(34)+"wan0"+chr(34)+"; mptcp #false"))'
loimi config check --config /wan.kdl
ip link add wan1 type veth peer name edge1 netns router
ip addr add 198.51.100.2/24 dev wan1
ip link set wan1 up
ip -n router addr add 198.51.100.1/24 dev edge1
ip -n router link set edge1 up
ip route add 192.0.2.0/24 via 198.51.100.1 dev wan1 metric 500
ip mptcp limits set subflows 2
ip mptcp endpoint add 198.51.100.2 dev wan1 subflow
ip -n router mptcp limits set subflows 2
ip netns exec router python3""")

PEER = r"""
import socket, time, struct
from pathlib import Path

with socket.socket(socket.AF_INET, socket.SOCK_STREAM, 262) as listener:
    listener.bind(("192.0.2.1", 3128))
    listener.listen()
    listener.settimeout(15)
    Path("/tmp/listening").touch()
    for port in (9090, 9091):
        conn, peer = listener.accept()
        assert peer[0] == "192.0.2.2", peer
        with conn, conn.makefile("rb") as request:
            assert request.readline().split()[:2] == [b"CONNECT", f"10.13.0.200:{port}".encode()]
            while request.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert request.read(4) == b"ping"
            if port==9091:
                assert conn.getsockopt(socket.IPPROTO_TCP, 43) == 0
                print("SUBFLOWS", port, 0, peer[0], flush=True)
                conn.sendall(b"pong")
                continue
            peak = 0
            for _ in range(40):
                info = conn.getsockopt(284, 1, 64)  # SOL_MPTCP, MPTCP_INFO
                assert struct.unpack_from("=I", info, 8)[0] & 3 == 2
                peak = max(peak, info[0])
                time.sleep(.05)
            # Linux MPTCP_SUBFLOW_ADDRS returns local and remote sockaddr_storage pairs.
            header = struct.pack("=IIII", 16, 0, 0, 256)
            import ctypes
            buf = ctypes.create_string_buffer(header, 16 + 3 * 256)
            length = ctypes.c_uint(len(buf))
            assert ctypes.CDLL(None).getsockopt(conn.fileno(), 284, 3, buf, ctypes.byref(length)) == 0
            count = struct.unpack_from("=I", buf, 4)[0]
            peers = {socket.inet_ntoa(buf[148+i*256:152+i*256]) for i in range(count)}
            print("SUBFLOWS", port, peak, *sorted(peers), flush=True)
            assert "192.0.2.2" in peers
            conn.sendall(b"pong")
"""

PROBE = fixture.PROBE.split("for port in (9101,")[0] + r"""
for port in (9090, 9091):
    with socket.create_connection(("10.13.0.200", port), timeout=6) as conn:
        conn.sendall(b"ping")
        assert conn.makefile("rb").read(4) == b"pong"
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    observed = [s for s in lines if s.startswith("SUBFLOWS ")]
    if "LOIMI_VM_RESULT=0" not in lines or "RESOURCE_CLEAN" not in lines or len(observed) != 2:
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(observed))
    if "198.51.100.2" not in observed[0].split():
        raise SystemExit("missing second path in control")
    if "198.51.100.2" in observed[1].split():
        raise SystemExit("bound node established an extra subflow")
