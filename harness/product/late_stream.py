#!/usr/bin/env python3
"""KVM: LAN half-close must preserve delayed HTTP CONNECT and SOCKS5 replies."""
import reload_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "http" { protocol "http"; host "192.0.2.1"; port 3128; }
    node "socks" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    rule { port "9090"; action "node:http"; }
    rule { port "9091"; action "node:socks"; }
    default "reject"
}
'''
INIT = reload_proxy.INIT.replace("python3 /probe.py", "ip netns exec client python3 /probe.py")

PEER = r"""
import socket, time

http = socket.create_server(("192.0.2.1", 3128))
socks = socket.create_server(("192.0.2.1", 1080))
for name, listener in [("HTTP", http), ("SOCKS5", socks)]:
    conn, source = listener.accept()
    assert source[0] == "192.0.2.2", source
    conn.settimeout(5)
    with conn, conn.makefile("rb") as stream:
        if listener is http:
            assert stream.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
            for line in stream:
                if line == b"\r\n":
                    break
            else:
                raise AssertionError("incomplete headers")
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        else:
            assert stream.read(3) == bytes.fromhex("050100")
            conn.sendall(bytes.fromhex("0500"))
            assert stream.read(10) == bytes.fromhex("050100010a0d00c82383")
            conn.sendall(bytes.fromhex("05000001c00002010438"))
        assert stream.read() == name.encode()
        print(name, "WAN_EOF", flush=True)
        time.sleep(.25)
        conn.sendall(b"late:" + name.encode())
"""

PROBE = r"""
import socket

for name, port in [("HTTP", 9090), ("SOCKS5", 9091)]:
    with socket.create_connection(("10.13.0.200", port), timeout=7) as client:
        client.sendall(name.encode())
        client.shutdown(socket.SHUT_WR)
        with client.makefile("rb") as stream:
            reply = stream.read()
            assert reply == b"late:" + name.encode(), (name, reply)
        print(name, "LAN_LATE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = [f"{name} {event}" for name in ("HTTP", "SOCKS5")
                for event in ("WAN_EOF", "LAN_LATE_OK")]
    if [line for line in lines if line in expected] != expected or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-40:]))
    print(*expected, sep="\n")
