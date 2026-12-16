#!/usr/bin/env python3
"""KVM: preserve delayed SOCKS4 and SOCKS4a replies after LAN half-close."""
from late_stream import INIT, PROBE
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "four" { protocol "socks4"; host "192.0.2.1"; port 1080; }
    node "foura" { protocol "socks4a"; host "192.0.2.1"; port 1081; }
    rule { port "9090"; action "node:four"; }
    rule { port "9091"; action "node:foura"; }
    default "reject"
}
'''

PEER = r"""
import socket, time

cases = [
    ("SOCKS4", socket.create_server(("192.0.2.1", 1080)), bytes.fromhex("0401 2382 0a0d00c8 00")),
    ("SOCKS4a", socket.create_server(("192.0.2.1", 1081)),
     bytes.fromhex("0401 2383 00000001 00") + b"10.13.0.200\0"),
]
for name, listener, request in cases:
    conn, source = listener.accept()
    assert source[0] == "192.0.2.2", source
    conn.settimeout(5)
    with listener, conn, conn.makefile("rb") as stream:
        assert stream.read(len(request)) == request, name
        conn.sendall(bytes.fromhex("005a 0000 00000000"))
        assert stream.read() == name.encode(), name
        print(name, "WAN_EOF", flush=True)
        time.sleep(.25)
        conn.sendall(b"late:" + name.encode())
"""

if __name__ == "__main__":
    probe = PROBE.replace("HTTP", "SOCKS4").replace("SOCKS5", "SOCKS4a")
    lines = wan.run_vm(CONFIG, INIT, PEER, probe)
    expected = [f"{name} {event}" for name in ("SOCKS4", "SOCKS4a")
                for event in ("WAN_EOF", "LAN_LATE_OK")]
    if [line for line in lines if line in expected] != expected or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-40:]))
    print(*expected, sep="\n")
