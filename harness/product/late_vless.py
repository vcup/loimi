#!/usr/bin/env python3
"""KVM: preserve delayed dual-stack VLESS responses after LAN TCP half-close."""
import dual_connect
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "local" { protocol "vless"; host "192.0.2.1"; port 8443; password "00010203-0405-0607-0809-0a0b0c0d0e0f"; tls #false; }
    rule { port "9090"; action "node:local"; }
    default "reject"
}
'''

INIT = dual_connect.INIT + "python3 /tcx.py lan0 ingress 0\n"

PEER = r"""
import socket, time

with socket.create_server(("192.0.2.1", 8443)) as listener:
    # Version, UUID, no addons, TCP, port 9090.
    header = b"\x00" + bytes(range(16)) + bytes.fromhex("00 01 2382")
    for name, address in [
        ("VLESS", bytes.fromhex("01 0a0d00c8")),
        ("VLESS6", b"\x03" + socket.inet_pton(socket.AF_INET6, "2001:db8:2::200")),
    ]:
        conn, source = listener.accept()
        assert source[0] == "192.0.2.2", source
        conn.settimeout(5)
        with conn, conn.makefile("rb") as stream:
            assert stream.read() == header + address + name.encode()
            print(name, "WAN_EOF", flush=True)
            time.sleep(.25)
            conn.sendall(b"\x00\x00late:" + name.encode())
"""

PROBE = r"""
import socket

for name, host in [("VLESS", "10.13.0.200"), ("VLESS6", "2001:db8:2::200")]:
    with socket.create_connection((host, 9090), timeout=7) as client:
        client.sendall(name.encode())
        client.shutdown(socket.SHUT_WR)
        with client.makefile("rb") as stream:
            reply = stream.read()
            assert reply == b"late:" + name.encode(), (name, reply)
        print(name, "LAN_LATE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = [f"{name} {event}" for name in ("VLESS", "VLESS6")
                for event in ("WAN_EOF", "LAN_LATE_OK")]
    if [line for line in lines if line in expected] != expected or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-40:]))
    print(*expected, sep="\n")
