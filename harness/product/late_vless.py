#!/usr/bin/env python3
"""KVM: preserve a delayed VLESS response after LAN TCP half-close."""
import late_stream
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "local" { protocol "vless"; host "192.0.2.1"; port 8443; password "00010203-0405-0607-0809-0a0b0c0d0e0f"; tls #false; }
    rule { port "9090"; action "node:local"; }
    default "reject"
}
'''

PEER = r"""
import socket, time

with socket.create_server(("192.0.2.1", 8443)) as listener:
    conn, source = listener.accept()
    assert source[0] == "192.0.2.2", source
    conn.settimeout(5)
    with conn, conn.makefile("rb") as stream:
        # Version, UUID, no addons, TCP, port 9090, IPv4 10.13.0.200.
        header = b"\x00" + bytes(range(16)) + bytes.fromhex("00 01 2382 01 0a0d00c8")
        assert stream.read() == header + b"VLESS"
        print("VLESS WAN_EOF", flush=True)
        time.sleep(.25)
        conn.sendall(b"\x00\x00late:VLESS")
"""

PROBE = late_stream.PROBE.replace('[("HTTP", 9090), ("SOCKS5", 9091)]', '[("VLESS", 9090)]')

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, late_stream.INIT, PEER, PROBE)
    expected = ["VLESS WAN_EOF", "VLESS LAN_LATE_OK"]
    if [line for line in lines if line in expected] != expected or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-40:]))
    print(*expected, sep="\n")
